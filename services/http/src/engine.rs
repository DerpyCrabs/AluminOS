//! Real Manager owner behind the independent request Supervisor (ADR0118).
//! No foreign callbacks, locks, scheduler or transport-copy protocol here.
use crate::{
    client::{Event, Manager, RequestId},
    worker::{Completion, Data, Key, Output, Submission, Supervisor, Terminal},
};
use alloc::{collections::VecDeque, vec::Vec};
use aluminos_net::NetworkDevice;
use aluminos_network::Network;
use aluminos_tls::{Runtime, TimeSource};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Pending,
    Capacity,
    Duplicate,
    Missing,
    Event,
    OutputBudget,
    Failed,
}
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct Diagnostics {
    pub retries: u64,
    pub tls_failures: u64,
}
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct Flushed {
    pub published: usize,
    pub blocked: bool,
}

use crate::http_ffi as ffi;

fn check(r: ffi::Reply) -> Result<ffi::Reply, Error> {
    match r.error {
        0 => Ok(r),
        1 => Err(Error::Pending),
        2 => Err(Error::Capacity),
        3 => Err(Error::Duplicate),
        4 => Err(Error::Missing),
        5 => Err(Error::Event),
        6 => Err(Error::OutputBudget),
        _ => Err(Error::Failed),
    }
}

/// The registry stores the ledger. Rust keeps the reverse mapping needed
/// to attach owned event buffers to the worker's keys.
pub struct Engine {
    owner: Option<ffi::Handle>,
    websockets: Vec<(WsId, crate::client::WsClientSession)>,
    manager: Manager,
    keys: Vec<(RequestId, Key)>,
    payloads: VecDeque<Completion>,
}
impl Engine {
    pub fn network_mut(&mut self) -> &mut Network {
        self.manager.network_mut()
    }
    pub fn new(network: Network) -> Self {
        Self {
            owner: Some(ffi::Handle::new(ffi::http_engine_new())),
            websockets: Vec::new(),
            manager: Manager::new(network),
            keys: Vec::new(),
            payloads: VecDeque::new(),
        }
    }
    fn id(&self) -> usize {
        // Zero cannot name an owner. Calls after a local I/O failure
        // get MISSING from the registry and cannot publish more work.
        self.owner.as_ref().map_or(0, ffi::Handle::id)
    }
    fn invalidate(&mut self, error: Error) -> Error {
        self.owner = None;
        error
    }
    fn info(&self) -> ffi::Reply {
        ffi::http_engine_inspect(self.id(), 0, 0)
    }
    fn lookup(&self, key: Key) -> ffi::Reply {
        ffi::http_engine_inspect(self.id(), 2, key.raw())
    }
    pub fn owns(&self, key: Key) -> bool {
        self.lookup(key).kind != 0
    }
    pub fn active(&self) -> usize {
        self.info().value
    }
    pub fn pending(&self) -> usize {
        self.info().detail
    }
    pub fn live(&self) -> usize {
        ffi::http_engine_inspect(self.id(), 3, 0).value
    }
    pub fn diagnostics(&self) -> Diagnostics {
        let r = ffi::http_engine_inspect(self.id(), 1, 0);
        Diagnostics {
            retries: r.value as u64,
            tls_failures: r.detail as u64,
        }
    }
    pub fn ready(&self) -> bool {
        self.info().kind == 1
    }
    pub fn poll_at(&mut self, now_ms: u64) -> Result<Option<u64>, Error> {
        if check(ffi::http_engine_ready(self.id(), now_ms as usize, false))?.value == 0 {
            return Ok(None);
        }
        let deadline = self
            .manager
            .poll_at(now_ms)
            .map_err(|_| self.invalidate(Error::Failed))?;
        let net = self.manager.network_mut();
        Ok(deadline
            .into_iter()
            .chain(
                self.websockets
                    .iter()
                    .filter_map(|(_, ws)| ws.wake(net, now_ms)),
            )
            .min())
    }
    pub fn accept(
        &mut self,
        submission: Submission,
        time: &'static dyn TimeSource,
        runtime: &'static Runtime,
        now_ms: u64,
    ) -> Result<(), Error> {
        let Submission {
            key,
            work,
            needs_decision,
            response_paused,
        } = submission;
        if !self.ready() || self.owns(key) {
            return check(ffi::http_engine_accept(self.id(), key.raw(), 0, false, 0)).map(|_| ());
        }
        self.keys
            .try_reserve(1)
            .map_err(|_| self.invalidate(Error::Capacity))?;
        self.payloads
            .try_reserve(1)
            .map_err(|_| self.invalidate(Error::Capacity))?;
        let result = self.manager.start_destination_with_policy(
            work.destination,
            work.request,
            work.roots,
            time,
            runtime,
            work.limits,
            now_ms,
            needs_decision,
        );
        let id = result.as_ref().map_or(0, |id| id.get() as usize);
        check(ffi::http_engine_accept(
            self.id(),
            key.raw(),
            id,
            response_paused.is_some(),
            key.raw(),
        ))?;
        match result {
            Ok(request) => {
                if let Some(paused) = response_paused
                    && (!self.manager.disable_session_resumption(request)
                        || !self.manager.set_response_paused(request, paused))
                {
                    return Err(self.invalidate(Error::Event));
                }
                self.keys.push((request, key));
            }
            Err(error) => self.payloads.push_back(Completion {
                key,
                output: Output::Terminal(Terminal::Http(error)),
            }),
        }
        Ok(())
    }
    pub fn allow_destination(&mut self, key: Key) -> Result<(), Error> {
        if self.owner.is_none() || self.info().kind == 2 {
            return Err(Error::Failed);
        }
        let r = self.lookup(key);
        if r.value != 0 && !self.manager.allow_destination(RequestId::from_raw(r.value)) {
            return Err(self.invalidate(Error::Event));
        }
        Ok(())
    }
    pub fn pause_response(&mut self, key: Key, paused: bool) -> Result<(), Error> {
        if self.owner.is_none() || self.info().kind == 2 {
            return Err(Error::Failed);
        }
        let r = self.lookup(key);
        if r.value != 0
            && r.detail != 0
            && !self
                .manager
                .set_response_paused(RequestId::from_raw(r.value), paused)
        {
            return Err(self.invalidate(Error::Event));
        }
        Ok(())
    }
    pub fn poll(&mut self, device: &mut impl NetworkDevice, now_ms: u64) -> Result<(), Error> {
        check(ffi::http_engine_ready(self.id(), now_ms as usize, true))?;
        let events = match self.manager.poll_checked(device, now_ms) {
            Ok(events) => {
                for (_, ws) in &mut self.websockets {
                    ws.poll(self.manager.network_mut(), now_ms);
                }
                events
            }
            Err(error) => {
                for (_, ws) in &mut self.websockets {
                    ws.fail(self.manager.network_mut(), WsError::Transport);
                }
                self.manager.fail_all(error)
            }
        };
        self.payloads
            .try_reserve(events.len())
            .map_err(|_| self.invalidate(Error::OutputBudget))?;
        for event in events {
            let (id, output) = match event {
                Event::Destination { id, answer } => (id, Output::Data(Data::Destination(answer))),
                Event::Retrying { id, .. } | Event::TlsFailure { id, .. } => {
                    let kind = if matches!(event, Event::Retrying { .. }) {
                        9
                    } else {
                        10
                    };
                    check(ffi::http_engine_enqueue(
                        self.id(),
                        ffi::Record {
                            key: id.get() as usize,
                            kind,
                            ..Default::default()
                        },
                    ))?;
                    continue;
                }
                Event::Headers {
                    id,
                    status,
                    headers,
                } => (
                    id,
                    Output::Data(Data::Headers {
                        status,
                        fields: headers,
                    }),
                ),
                Event::Body { id, bytes } => (id, Output::Data(Data::Body(bytes))),
                Event::Finish { id, result } => (
                    id,
                    Output::Terminal(match result {
                        Ok(()) => Terminal::Complete,
                        Err(e) => Terminal::Http(e),
                    }),
                ),
            };
            let index = self
                .keys
                .iter()
                .position(|(request, _)| *request == id)
                .ok_or_else(|| self.invalidate(Error::Event))?;
            let key = self.keys[index].1;
            let mut item = output.record(key.raw());
            item.key = id.get() as usize;
            if check(ffi::http_engine_enqueue(self.id(), item))?.value != 0 {
                self.manager.set_response_paused(id, true);
            }
            if matches!(output, Output::Terminal(_)) {
                self.keys.swap_remove(index);
            }
            self.payloads.push_back(Completion { key, output });
        }
        Ok(())
    }
    pub fn cancel(&mut self, key: Key) -> Result<(), Error> {
        let r = check(ffi::http_engine_cancel(self.id(), key.raw()))?;
        if r.value != 0 && self.manager.cancel(RequestId::from_raw(r.value)).is_none() {
            return Err(self.invalidate(Error::Event));
        }
        self.keys.retain(|(_, k)| *k != key);
        self.payloads.retain(|c| c.key != key);
        Ok(())
    }
    pub fn flush(&mut self, supervisor: &mut Supervisor, budget: usize) -> Result<Flushed, Error> {
        if self.owner.is_none() {
            return Err(Error::Failed);
        }
        let r = ffi::http_engine_flush(self.id(), supervisor.id(), budget);
        // A later rejection can follow successfully published records.
        let consumed = if r.error == 0 {
            r.detail
        } else {
            self.payloads.len() - self.pending()
        };
        for item in self.payloads.drain(..consumed) {
            supervisor.transfer(item);
        }
        check(r)?;
        Ok(Flushed {
            published: r.value,
            blocked: r.kind != 0,
        })
    }
}

use crate::worker::{WsCommand, WsError, WsOutput, WsWork};

/// WebSocket IDs are scoped to this Engine, independent of HTTP supervisor keys.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WsId(u64);
impl Engine {
    pub fn submit_ws(
        &mut self,
        work: WsWork,
        tls: Option<(&'static dyn TimeSource, &'static Runtime)>,
        entropy: &'static dyn aluminos_tls::Entropy,
        now_ms: u64,
    ) -> Result<WsId, WsError> {
        if self.owner.is_none() || self.info().kind == 2 {
            return Err(WsError::Closed);
        }
        self.websockets.try_reserve(1).map_err(|_| WsError::Limit)?;
        let ws = crate::client::WsClientSession::new(
            self.manager.network_mut(),
            work,
            tls,
            entropy,
            now_ms,
        )?;
        let id = WsId(ws.id() as u64);
        self.websockets.push((id, ws));
        Ok(id)
    }
    pub fn decide_ws_destination(&mut self, id: WsId, allowed: bool) -> Result<(), WsError> {
        let (_, ws) = self
            .websockets
            .iter_mut()
            .find(|(k, _)| *k == id)
            .ok_or(WsError::Closed)?;
        ws.decide(self.manager.network_mut(), allowed)
    }
    pub fn ws_command(&mut self, id: WsId, command: WsCommand, now_ms: u64) -> Result<(), WsError> {
        let (_, ws) = self
            .websockets
            .iter_mut()
            .find(|(k, _)| *k == id)
            .ok_or(WsError::Closed)?;
        ws.command(command, now_ms)
    }
    /// Drain after polling, including policy decisions and terminal events.
    pub fn take_ws_output(&mut self) -> Option<(WsId, WsOutput)> {
        let index = self
            .websockets
            .iter()
            .position(|(_, ws)| !ws.output.is_empty())?;
        let (id, ws) = &mut self.websockets[index];
        let result = (*id, ws.output.pop_front()?);
        if ws.done && ws.output.is_empty() {
            self.websockets.remove(index);
        }
        Some(result)
    }
    /// Release immediately when the calling application goes away.
    pub fn cancel_ws(&mut self, id: WsId) -> bool {
        let Some((_, ws)) = self
            .websockets
            .iter_mut()
            .find(|(k, ws)| *k == id && !ws.done)
        else {
            return false;
        };
        ws.fail(self.manager.network_mut(), WsError::Closed);
        true
    }
    pub fn live_ws(&self) -> usize {
        self.websockets.iter().filter(|(_, ws)| !ws.done).count()
    }
}
