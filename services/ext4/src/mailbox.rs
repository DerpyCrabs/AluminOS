#![forbid(unsafe_code)]
//! Fixed storage for transfers across a runtime-provided mailbox lock.
//! Take a Submission under the lock, release it, then call Worker::accept/poll.
//! Publish replies under the lock; wake/park clients only after releasing it.
//! Tickets identify operations, not security principals. The runtime must bind
//! them to clients and must not discard accepted operations on client timeout.
use core::sync::atomic::{AtomicU64, Ordering};
use aluminos_block::BlockDevice;
use crate::{Error, ReplyMeta, SessionEvent, owner::{Owner, Request, RequestId, MAX_REQUESTS, MAX_PAYLOAD_BYTES}};

static NEXT_MAILBOX: AtomicU64 = AtomicU64::new(1);
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ticket { mailbox: u64, sequence: u64 }
impl Ticket {
    #[inline]
    pub const fn lane_hint(self) -> usize { (self.sequence as usize) & 7 }
}
enum State { Queued(Request), Dispatched, Finished(Result<SessionEvent, Error>, ReplyMeta) }
struct Slot { ticket: Ticket, charge: usize, state: State }
pub struct Submission { ticket: Ticket, request: Request }
pub struct Reply { ticket: Ticket, result: Result<SessionEvent, Error>, meta: ReplyMeta }
impl Reply { pub fn ticket(&self) -> Ticket { self.ticket } }

/// No allocation, I/O or waiting in transfer methods. Accepted payload remains
/// charged while in the worker and after publication until the client takes it.
pub struct Mailbox {
    identity: u64,
    next: u64,
    payload: usize,
    slots: [Option<Slot>; MAX_REQUESTS],
}
impl Mailbox {
    pub fn new() -> Result<Self, Error> {
        let identity = NEXT_MAILBOX.try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1)).map_err(|_| Error::State)?;
        Ok(Self { identity, next: 1, payload: 0, slots: core::array::from_fn(|_| None) })
    }
    pub fn queued(&self)->bool {self.slots.iter().flatten().any(|s|matches!(s.state,State::Queued(_)))}
    pub fn outstanding(&self) -> usize { self.slots.iter().flatten().count() }
    pub fn reserved_payload(&self) -> usize { self.payload }
    /// True when admission failed only because in-flight requests currently
    /// occupy the slot or payload budget, so waiting for a completion can succeed.
    pub fn temporarily_full(&self, request: &Request) -> bool {
        let Ok(charge) = request.charge() else { return false };
        self.next != 0
            && charge <= MAX_PAYLOAD_BYTES
            && self.outstanding() > 0
            && (charge > MAX_PAYLOAD_BYTES - self.payload || self.slots.iter().all(Option::is_some))
    }
    pub fn submit(&mut self, request: Request) -> Result<Ticket, (Error, Request)> {
        let charge = match request.charge() { Ok(n) => n, Err(e) => return Err((e, request)) };
        if self.next == 0 || charge > MAX_PAYLOAD_BYTES - self.payload { return Err((Error::Io(aluminos_block::Error::Resources), request)) }
        let Some(slot) = self.slots.iter_mut().find(|s| s.is_none()) else { return Err((Error::Io(aluminos_block::Error::Resources), request)) };
        let ticket = Ticket { mailbox: self.identity, sequence: self.next };
        self.next = self.next.checked_add(1).unwrap_or(0);
        *slot = Some(Slot { ticket, charge, state: State::Queued(request) });
        self.payload += charge;
        Ok(ticket)
    }
    /// FIFO, including when freed slots are reused. Moving a request out does
    /// not release admission capacity or permit reuse of its ticket.
    pub fn dispatch(&mut self) -> Option<Submission> {
        let slot = self.slots.iter_mut().flatten().filter(|s| matches!(s.state, State::Queued(_))).min_by_key(|s| s.ticket.sequence)?;
        let State::Queued(request) = core::mem::replace(&mut slot.state, State::Dispatched) else { unreachable!() };
        Some(Submission { ticket: slot.ticket, request })
    }
    /// Invalid/foreign delivery returns the reply intact; no destructor runs
    /// under the mailbox lock. Publication alone does not wake a client.
    pub fn publish(&mut self, reply: Reply) -> Result<Ticket, Reply> {
        let Some(slot) = self.slots.iter_mut().flatten().find(|s| s.ticket == reply.ticket && matches!(s.state, State::Dispatched)) else { return Err(reply) };
        slot.state = State::Finished(reply.result, reply.meta);
        Ok(reply.ticket)
    }
    /// Terminal owner failure. Complete one unfinished ticket without
    /// disturbing published results. Drop any queued payload outside the lock.
    pub fn fail_next(&mut self, error: Error) -> Option<(Ticket, Option<Request>)> {
        let slot = self.slots.iter_mut().flatten()
            .find(|slot| !matches!(slot.state, State::Finished(..)))?;
        let old = core::mem::replace(&mut slot.state, State::Finished(Err(error), ReplyMeta::default()));
        Some((slot.ticket, match old { State::Queued(request) => Some(request), _ => None }))
    }

    /// Non-consuming condition for scheduler compare-and-park. Invalid tickets
    /// are errors rather than a condition that could sleep forever.
    pub fn ready(&self, ticket: Ticket) -> Result<bool, Error> {
        let slot = self.slots.iter().flatten().find(|s| s.ticket == ticket).ok_or(Error::State)?;
        Ok(matches!(slot.state, State::Finished(_, _)))
    }
    /// None means still queued/in flight. An invalid or already consumed
    /// ticket is an error, never an indefinite wait. Completion is consumed once.
    pub fn take(&mut self, ticket: Ticket) -> Result<Option<Result<SessionEvent, Error>>, Error> {
        Ok(self.take_with_meta(ticket)?.map(|(result, _)| result))
    }
    pub fn take_with_meta(&mut self, ticket: Ticket) -> Result<Option<(Result<SessionEvent, Error>, ReplyMeta)>, Error> {
        let Some(index) = self.slots.iter().position(|s| s.as_ref().is_some_and(|s| s.ticket == ticket)) else { return Err(Error::State) };
        if !matches!(self.slots[index].as_ref().unwrap().state, State::Finished(_, _)) { return Ok(None) }
        let slot = self.slots[index].take().unwrap();
        self.payload -= slot.charge;
        let State::Finished(result, meta) = slot.state else { unreachable!() };
        Ok(Some((result, meta)))
    }
}

enum Work { Running(RequestId, Ticket), Ready(Reply) }
enum InternalWork { Running(RequestId), Ready(Result<SessionEvent, Error>) }
/// Private device/session owner. This type deliberately contains no reference
/// to Mailbox, making disk I/O independent of its runtime lock's lifetime.
pub struct Worker<D: BlockDevice> {
    owner: Owner<D>,
    work: [Option<Work>; MAX_REQUESTS],
    internal: Option<InternalWork>,
}
impl<D: BlockDevice> Worker<D> {
    pub fn new(owner: Owner<D>) -> Result<Self, Owner<D>> {
        if owner.outstanding() != 0 { return Err(owner) }
        Ok(Self { owner, work: core::array::from_fn(|_| None), internal: None })
    }
    /// Submit one internal owner-driven request (e.g. background writeback).
    pub fn submit_internal(&mut self, request: Request) -> Result<(), (Error, Request)> {
        if self.internal.is_some() { return Err((Error::State, request)) }
        match self.owner.submit_internal(request) {
            Ok(id) => { self.internal = Some(InternalWork::Running(id)); Ok(()) }
            Err(e) => Err(e),
        }
    }
    pub fn internal_active(&self) -> bool { self.internal.is_some() }
    pub fn take_internal(&mut self) -> Option<Result<SessionEvent, Error>> {
        if matches!(self.internal, Some(InternalWork::Ready(_))) {
            let Some(InternalWork::Ready(res)) = self.internal.take() else { unreachable!() };
            return Some(res);
        }
        None
    }
    /// Outside the mailbox lock. A full worker returns ownership for retry;
    /// filesystem admission errors become ordinary replies to the client.
    pub fn accept(&mut self, submission: Submission) -> Result<(), Submission> {
        let Some(slot) = self.work.iter_mut().find(|s| s.is_none()) else { return Err(submission) };
        let Submission { ticket, request } = submission;
        *slot = Some(match self.owner.submit(request) {
            Ok(id) => Work::Running(id, ticket),
            Err((error, _request)) => Work::Ready(Reply { ticket, result: Err(error), meta: ReplyMeta::default() }),
        });
        Ok(())
    }
    pub fn has_background_reads(&self)->bool{self.owner.has_background_reads()}
    pub fn has_background_work(&self)->bool{self.owner.has_background_work() || self.internal.is_some()}
    pub fn has_uncheckpointed_journal(&self)->bool{self.owner.has_uncheckpointed_journal()}
    pub fn begin_checkpoint(&mut self,clean:bool)->Result<bool,Error>{self.owner.begin_checkpoint(clean)}
    /// No accepted request, speculative DMA, or background checkpoint remains.
    pub fn quiescent(&self)->bool{
        !self.owner.failed()&&self.work.iter().all(Option::is_none)&&self.internal.is_none()&&self.owner.outstanding()==0&&!self.has_background_work()
    }
    pub fn failure(&self) -> Option<(&'static str, Error)> { self.owner.failure() }
    pub fn failed(&self)->bool{self.owner.failed()&&self.work.iter().all(Option::is_none)}
    pub fn device(&self)->&D{self.owner.device()}
    pub fn tx_flushes(&self)->u64{self.owner.tx_flushes()}
    pub fn volume_space_bytes(&self)->(u64,u64){self.owner.volume_space_bytes()}
    pub fn prepare_progress(&mut self) -> Result<crate::ProgressState, Error> {
        if self.work.iter().any(|w| matches!(w, Some(Work::Ready(_))))
            || matches!(self.internal, Some(InternalWork::Ready(_)))
        {
            return Ok(crate::ProgressState::Ready);
        }
        // Published replies belong to clients. Without live owner work, give
        // them a scheduler turn instead of bursting on an idle session.
        if self.work.iter().all(Option::is_none)&&!self.has_background_work() { return Ok(crate::ProgressState::Cooperative) }
        self.owner.prepare_progress()
    }
    pub fn prepare_read_wait(&mut self) -> Result<bool, Error> {
        if self.work.iter().any(|w| matches!(w, Some(Work::Ready(_))))
            || matches!(self.internal, Some(InternalWork::Ready(_)))
        {
            return Ok(true);
        }
        self.owner.prepare_read_wait()
    }
    pub fn poll(&mut self) -> Option<Reply> {
        if let Some(slot) = self.work.iter_mut().find(|s| matches!(s, Some(Work::Ready(_)))) {
            let Some(Work::Ready(reply)) = slot.take() else { unreachable!() };
            return Some(reply)
        }
        self.owner.poll();
        let (id, result, meta) = self.owner.take_with_meta()?;
        if matches!(self.internal, Some(InternalWork::Running(expected)) if expected == id) {
            self.internal = Some(InternalWork::Ready(result));
            return None;
        }
        let slot = self.work.iter_mut().find(|s| matches!(s, Some(Work::Running(found, _)) if *found == id)).expect("worker owns all accepted requests");
        let Some(Work::Running(_, ticket)) = slot.take() else { unreachable!() };
        Some(Reply { ticket, result, meta })
    }
    pub fn into_owner(self) -> Result<Owner<D>, Self> {
        if self.work.iter().any(Option::is_some) || self.internal.is_some() { return Err(self) }
        Ok(self.owner)
    }
}

#[cfg(test)]
mod tests {
    extern crate alloc;
    use super::*;

    #[test]
    fn owner_failure_completes_pending_tickets_and_preserves_a_published_reply() {
        let mut mailbox = Mailbox::new().unwrap();
        let mut submit = || mailbox.submit(Request::PathMetadata { path: "/test".into(), follow: true }).ok().unwrap();
        let (done, active, queued) = (submit(), submit(), submit());
        mailbox.dispatch().unwrap();
        mailbox.dispatch().unwrap();
        mailbox.publish(Reply { ticket: done, result: Err(Error::Unsupported), meta: ReplyMeta::default() }).ok().unwrap();
        let failure = Error::Io(aluminos_block::Error::Resources);
        assert!(matches!(mailbox.fail_next(failure), Some((t, None)) if t == active));
        assert!(matches!(mailbox.fail_next(failure), Some((t, Some(_))) if t == queued));
        assert!(mailbox.fail_next(failure).is_none());
        for (ticket, error) in [(done, Error::Unsupported), (active, failure), (queued, failure)] {
            assert!(mailbox.ready(ticket).unwrap());
            assert!(matches!(mailbox.take(ticket), Ok(Some(Err(e))) if e == error));
        }
        assert_eq!((mailbox.outstanding(), mailbox.reserved_payload()), (0, 0));
    }

    #[test]
    fn temporarily_full_distinguishes_transient_pressure_from_oversized() {
        let mut mailbox = Mailbox::new().unwrap();
        let small = Request::PathMetadata { path: alloc::string::String::from("/a"), follow: true };
        let mut oversized_path = alloc::string::String::with_capacity(MAX_PAYLOAD_BYTES + 1);
        oversized_path.push('/');
        let oversized = Request::PathMetadata { path: oversized_path, follow: true };

        assert!(!mailbox.temporarily_full(&small));
        assert!(!mailbox.temporarily_full(&oversized));

        for _ in 0..MAX_REQUESTS {
            mailbox
                .submit(Request::PathMetadata { path: alloc::string::String::from("/a"), follow: true })
                .ok()
                .expect("slot admission");
        }
        assert!(mailbox.temporarily_full(&small));
        assert!(!mailbox.temporarily_full(&oversized));
    }

    #[test]
    fn stress_concurrent_mailbox_submit_dispatch_publish_take_under_pressure() {
        extern crate std;
        use std::sync::{Arc, Condvar, Mutex};
        use std::vec::Vec;

        let shared = Arc::new((Mutex::new(Mailbox::new().unwrap()), Condvar::new()));
        let clients = 6usize;
        let per_client = 200usize;
        let total = clients * per_client;
        let foreign_mailbox = Mailbox::new().unwrap();
        let foreign_ticket = Ticket { mailbox: foreign_mailbox.identity, sequence: 1 };
        let heavy_capacity = (MAX_PAYLOAD_BYTES / 3).max(64);

        std::thread::scope(|scope| {
            // Worker thread: FIFO dispatch verification, out-of-order completion publication.
            let worker_shared = shared.clone();
            scope.spawn(move || {
                let (lock, cv) = &*worker_shared;
                let mut completed = 0usize;
                let mut last_seq = 0u64;
                let mut in_flight: Vec<(Ticket, alloc::vec::Vec<u8>)> = Vec::new();
                while completed < total {
                    {
                        let mut mb = lock.lock().unwrap();
                        while in_flight.is_empty() && !mb.queued() && completed < total {
                            mb = cv.wait(mb).unwrap();
                        }
                        while let Some(sub) = mb.dispatch() {
                            assert!(sub.ticket.sequence > last_seq, "FIFO violated: {} <= {}", sub.ticket.sequence, last_seq);
                            last_seq = sub.ticket.sequence;
                            let bytes = match sub.request {
                                Request::PathMetadata { path, .. } => path.into_bytes(),
                                _ => unreachable!(),
                            };
                            in_flight.push((sub.ticket, bytes));
                        }
                    }
                    // Publish completions out-of-order (LIFO) to stress slot/ticket matching.
                    if let Some((ticket, bytes)) = in_flight.pop() {
                        let mut mb = lock.lock().unwrap();
                        // Foreign ticket must always be rejected without disturbing live slots.
                        let rejected = mb.publish(Reply { ticket: foreign_ticket, result: Ok(SessionEvent::Path(alloc::vec![])), meta: ReplyMeta::default() });
                        assert!(rejected.is_err());
                        let published = mb.publish(Reply { ticket, result: Ok(SessionEvent::Path(bytes)), meta: ReplyMeta::default() });
                        assert_eq!(published.ok(), Some(ticket));
                        // Duplicate publication for the same finished ticket must fail cleanly.
                        assert!(mb.publish(Reply { ticket, result: Err(Error::State), meta: ReplyMeta::default() }).is_err());
                        completed += 1;
                        cv.notify_all();
                    }
                }
            });

            // 6 concurrent client threads racing submit (under slot+payload pressure), ready(), and take().
            for client in 0..clients {
                let client_shared = shared.clone();
                scope.spawn(move || {
                    let (lock, cv) = &*client_shared;
                    for seq in 0..per_client {
                        let cap = if (client + seq) % 4 == 0 { heavy_capacity } else { 64 };
                        let mut path = alloc::string::String::with_capacity(cap);
                        path.push('/');
                        use core::fmt::Write as _;
                        let _ = write!(&mut path, "c{client}_s{seq}");
                        let expected_bytes = path.as_bytes().to_vec();
                        let mut req = Request::PathMetadata { path, follow: true };
                        let ticket = loop {
                            let mut mb = lock.lock().unwrap();
                            match mb.submit(req) {
                                Ok(t) => {
                                    cv.notify_all();
                                    break t;
                                }
                                Err((Error::Io(aluminos_block::Error::Resources), returned)) => {
                                    assert!(mb.temporarily_full(&returned));
                                    req = returned;
                                    drop(cv.wait(mb).unwrap());
                                }
                                Err((other, _)) => panic!("unexpected submit error: {other:?}"),
                            }
                        };
                        let reply = loop {
                            let mut mb = lock.lock().unwrap();
                            if mb.ready(ticket).unwrap() {
                                let taken = mb.take(ticket).unwrap().expect("ready reply missing");
                                // Second take must report Error::State, never duplicate or hang.
                                assert_eq!(mb.take(ticket).err(), Some(Error::State));
                                assert_eq!(mb.ready(ticket).err(), Some(Error::State));
                                cv.notify_all();
                                break taken;
                            }
                            drop(cv.wait(mb).unwrap());
                        };
                        match reply.unwrap() {
                            SessionEvent::Path(actual) => assert_eq!(actual, expected_bytes),
                            _ => panic!("unexpected reply variant"),
                        }
                    }
                });
            }
        });

        let mb = shared.0.lock().unwrap();
        assert_eq!(mb.outstanding(), 0);
        assert_eq!(mb.reserved_payload(), 0);
        assert!(!mb.queued());
    }
}
