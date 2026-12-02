//! Real Manager owner behind the independent request Supervisor (ADR0118).
//! No foreign callbacks, locks, scheduler or transport-copy protocol here.
use alloc::{collections::VecDeque, vec::Vec};
use aluminos_net::NetworkDevice;
use aluminos_network::Network;
use aluminos_tls::{Runtime, TimeSource};
use crate::{client::{Event, Manager, RequestId}, worker::{
    Completion, Data, Key, Output, Rejection, Submission, Supervisor, Terminal,
}};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error { Pending, Capacity, Duplicate, Missing, Event, OutputBudget, Failed }
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct Diagnostics { pub retries: u64, pub tls_failures: u64 }
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct Flushed { pub published: usize, pub blocked: bool }
struct Entry { key: Key, request: Option<RequestId>, streamed: bool }
/// The complete value must be destroyed if an owned operation fails. It cannot
/// mint accepted keys; submissions come from the separately locked Supervisor.
pub struct Engine {
    websockets: Vec<(WsId, crate::client::WsClientSession)>,
    next_ws: u64,
    manager: Manager,
    entries: Vec<Entry>,
    pending: VecDeque<Completion>,
    diagnostics: Diagnostics,
    failed: bool,
}
impl Engine {
    pub fn network_mut(&mut self) -> &mut Network { self.manager.network_mut() }
    pub fn new(network: Network) -> Self {
        Self { websockets: Vec::new(), next_ws: 1, manager: Manager::new(network), entries: Vec::new(),
            pending: VecDeque::new(), diagnostics: Diagnostics::default(), failed: false }
    }
    pub fn owns(&self, key: Key) -> bool { self.entries.iter().any(|entry| entry.key == key) }
    pub fn active(&self) -> usize { self.entries.len() }
    pub fn pending(&self) -> usize { self.pending.len() }
    /// Requests whose actual Manager session/query has not yet finished.
    pub fn live(&self) -> usize { self.entries.iter().filter(|e| e.request.is_some()).count() }
    pub fn diagnostics(&self) -> Diagnostics { self.diagnostics }
    pub fn ready(&self) -> bool { !self.failed && self.pending.is_empty() }
    /// Readiness is queried on the owned worker, outside Supervisor exclusion.
    /// A retained output batch forbids further Manager work until it is drained.
    pub fn poll_at(&mut self, now_ms: u64) -> Result<Option<u64>, Error> {
        self.checked()?;
        if !self.pending.is_empty() { return Ok(None); }
        match self.manager.poll_at(now_ms) {
            Ok(deadline) => {
                let net = self.manager.network_mut();
                Ok(deadline.into_iter().chain(self.websockets.iter().filter_map(|(_, ws)| ws.wake(net, now_ms))).min())
            },
            Err(_) => self.fail(Error::Failed),
        }
    }
    fn fail<T>(&mut self, error: Error) -> Result<T, Error> { self.failed = true; Err(error) }
    fn checked(&self) -> Result<(), Error> { if self.failed { Err(Error::Failed) } else { Ok(()) } }
    /// Consumes an already accepted request. Any Engine Error invalidates this
    /// owner; the caller drops it before failing the independent Supervisor.
    /// Ordinary route/TLS/request rejection instead becomes one owned terminal.
    pub fn accept(&mut self, submission: Submission, time: &'static dyn TimeSource,
        runtime: &'static Runtime, now_ms: u64) -> Result<(), Error> {
        self.checked()?;
        if !self.pending.is_empty() { return self.fail(Error::Pending); }
        if self.entries.try_reserve(1).is_err() || self.pending.try_reserve(1).is_err() {
            return self.fail(Error::Capacity);
        }
        if self.entries.iter().any(|e| e.key == submission.key) { return self.fail(Error::Duplicate); }
        let Submission { key, work, needs_decision, response_paused } = submission;
        let result = self.manager.start_destination_with_policy(work.destination, work.request, work.roots, time, runtime, work.limits, now_ms, needs_decision);
        match result {
            Ok(request) => {
                if let Some(paused) = response_paused {
                    if !self.manager.disable_session_resumption(request) || !self.manager.set_response_paused(request, paused) {
                        return self.fail(Error::Event);
                    }
                }
                self.entries.push(Entry { key, request: Some(request), streamed: response_paused.is_some() });
            },
            Err(error) => {
                self.entries.push(Entry { key, request: None, streamed: response_paused.is_some() });
                self.pending.push_back(Completion { key, output: Output::Terminal(Terminal::Http(error)) });
            }
        }
        Ok(())
    }
    pub fn allow_destination(&mut self, key: Key) -> Result<(), Error> {
        self.checked()?;
        if let Some(id) = self.entries.iter().find(|e| e.key == key).and_then(|e| e.request) {
            if !self.manager.allow_destination(id) { return self.fail(Error::Event); }
        }
        Ok(())
    }
    pub fn pause_response(&mut self, key: Key, paused: bool) -> Result<(), Error> {
        self.checked()?;
        // Completion/cancellation can retire the actual session before an
        // already-published consumer credit update reaches this owner.
        if let Some(id) = self.entries.iter().find(|e| e.key == key && e.streamed).and_then(|e| e.request) {
            if !self.manager.set_response_paused(id, paused) { return self.fail(Error::Event); }
        }
        Ok(())
    }
    pub fn poll(&mut self, device: &mut impl NetworkDevice, now_ms: u64) -> Result<(), Error> {
        self.checked()?;
        if !self.pending.is_empty() { return self.fail(Error::Pending); }
        let events = match self.manager.poll_checked(device, now_ms) {
            Ok(events) => {
                for (_, ws) in &mut self.websockets { ws.poll(self.manager.network_mut(), now_ms); }
                events
            }
            Err(error) => {
                for (_, ws) in &mut self.websockets { ws.fail(self.manager.network_mut(), WsError::Transport); }
                self.manager.fail_all(error)
            }
        };
        if self.pending.try_reserve(events.len()).is_err() { return self.fail(Error::OutputBudget); }
        for event in events {
            let id = match &event {
                Event::Destination { id, .. } | Event::Retrying { id, .. } | Event::TlsFailure { id, .. } | Event::Headers { id, .. }
                | Event::Body { id, .. } | Event::Finish { id, .. } => *id,
            };
            let Some(index) = self.entries.iter().position(|e| e.request == Some(id)) else {
                return self.fail(Error::Event);
            };
            let key = self.entries[index].key;
            let output = match event {
                Event::Destination { answer, .. } => Output::Data(Data::Destination(answer)),
                Event::Retrying { .. } => { self.diagnostics.retries = self.diagnostics.retries.saturating_add(1); continue; }
                Event::TlsFailure { .. } => { self.diagnostics.tls_failures = self.diagnostics.tls_failures.saturating_add(1); continue; }
                Event::Headers { status, headers, .. } => Output::Data(Data::Headers { status, fields: headers }),
                Event::Body { bytes, .. } => {
                    if self.entries[index].streamed { self.manager.set_response_paused(id, true); }
                    Output::Data(Data::Body(bytes))
                },
                Event::Finish { result, .. } => {
                    // Manager::finish/cancel already released its session and
                    // connection/query before returning this owned event.
                    self.entries[index].request = None;
                    Output::Terminal(match result { Ok(()) => Terminal::Complete, Err(e) => Terminal::Http(e) })
                }
            };
            self.pending.push_back(Completion { key, output });
        }
        Ok(())
    }
    /// Called for Supervisor::cancellation only, outside its lock. A successful
    /// return proves actual session and unpublished output destruction; caller
    /// may then acknowledge worker_finished while preserving the winning terminal.
    pub fn cancel(&mut self, key: Key) -> Result<(), Error> {
        self.checked()?;
        let Some(index) = self.entries.iter().position(|e| e.key == key) else { return self.fail(Error::Missing); };
        if let Some(id) = self.entries[index].request {
            if !matches!(self.manager.cancel(id), Some(Event::Finish { id: got, .. }) if got == id) {
                return self.fail(Error::Event);
            }
        }
        self.pending.retain(|completion| completion.key != key);
        self.entries.remove(index);
        Ok(())
    }
    /// Only metadata/owned-buffer transfer under the Supervisor lock. At most64
    /// records per call, even when many stale body chunks follow cancellation.
    /// No Manager, device, TLS, callback or scheduler operation occurs here.
    pub fn flush(&mut self, supervisor: &mut Supervisor, budget: usize) -> Result<Flushed, Error> {
        self.checked()?;
        let mut result = Flushed::default();
        for _ in 0..budget.min(64) {
            let Some(completion) = self.pending.pop_front() else { break; };
            let key = completion.key;
            match completion.output {
                Output::Data(data) => match supervisor.publish(key, data) {
                    Ok(()) => result.published += 1,
                    Err(rejected) if rejected.reason == Rejection::OutputFull => {
                        self.pending.push_front(Completion { key, output: Output::Data(rejected.value) });
                        result.blocked = true; break;
                    }
                    Err(rejected) if rejected.reason == Rejection::Finished => { drop(rejected); }
                    Err(_) => return self.fail(Error::OutputBudget),
                },
                Output::Terminal(terminal) => {
                    let Some(index) = self.entries.iter().position(|e| e.key == key && e.request.is_none()) else {
                        return self.fail(Error::Event);
                    };
                    if !supervisor.worker_live(key) { return self.fail(Error::Missing); }
                    supervisor.worker_finished(key, terminal);
                    self.entries.remove(index);
                    result.published += 1;
                }
            }
        }
        Ok(result)
    }
}

use crate::worker::{WsCommand, WsError, WsOutput, WsWork};

/// WebSocket IDs are scoped to this Engine, independent of HTTP supervisor keys.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WsId(u64);
impl Engine {
    pub fn submit_ws(&mut self, work: WsWork, tls: Option<(&'static dyn TimeSource, &'static Runtime)>,
        entropy: &'static dyn aluminos_tls::Entropy, now_ms: u64) -> Result<WsId, WsError> {
        if self.failed { return Err(WsError::Closed); }
        self.websockets.try_reserve(1).map_err(|_| WsError::Limit)?;
        let id = WsId(self.next_ws);
        let next = self.next_ws.checked_add(1).ok_or(WsError::Limit)?;
        let ws = crate::client::WsClientSession::new(self.manager.network_mut(), work, tls, entropy, now_ms)?;
        self.websockets.push((id, ws));
        self.next_ws = next;
        Ok(id)
    }
    pub fn decide_ws_destination(&mut self, id: WsId, allowed: bool) -> Result<(), WsError> {
        let (_, ws) = self.websockets.iter_mut().find(|(k,_)| *k == id).ok_or(WsError::Closed)?;
        ws.decide(self.manager.network_mut(), allowed)
    }
    pub fn ws_command(&mut self, id: WsId, command: WsCommand, now_ms: u64) -> Result<(), WsError> {
        let (_, ws) = self.websockets.iter_mut().find(|(k,_)| *k == id).ok_or(WsError::Closed)?;
        ws.command(command, now_ms)
    }
    /// Drain after polling, including policy decisions and terminal events.
    pub fn take_ws_output(&mut self) -> Option<(WsId, WsOutput)> {
        let index = self.websockets.iter().position(|(_,ws)| !ws.output.is_empty())?;
        let (id, ws) = &mut self.websockets[index];
        let result = (*id, ws.output.pop_front()?);
        if ws.done && ws.output.is_empty() { self.websockets.remove(index); }
        Some(result)
    }
    /// Release immediately when the calling application goes away.
    pub fn cancel_ws(&mut self, id: WsId) -> bool {
        let Some((_, ws)) = self.websockets.iter_mut().find(|(k,ws)| *k == id && !ws.done) else { return false; };
        ws.fail(self.manager.network_mut(), WsError::Closed);
        true
    }
    pub fn live_ws(&self) -> usize { self.websockets.iter().filter(|(_,ws)| !ws.done).count() }
}
