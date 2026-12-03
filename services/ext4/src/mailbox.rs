#![forbid(unsafe_code)]
//! Fixed storage for transfers across a runtime-provided mailbox lock.
//! Take a Submission under the lock, release it, then call Worker::accept/poll.
//! Publish replies under the lock; wake/park clients only after releasing it.
//! Tickets identify operations, not security principals. The runtime must bind
//! them to clients and must not discard accepted operations on client timeout.
use core::sync::atomic::{AtomicU64, Ordering};
use aluminos_block::BlockDevice;
use crate::{Error, SessionEvent, owner::{Owner, Request, RequestId, MAX_REQUESTS, MAX_PAYLOAD_BYTES}};

static NEXT_MAILBOX: AtomicU64 = AtomicU64::new(1);
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ticket { mailbox: u64, sequence: u64 }
enum State { Queued(Request), Dispatched, Finished(Result<SessionEvent, Error>) }
struct Slot { ticket: Ticket, charge: usize, state: State }
pub struct Submission { ticket: Ticket, request: Request }
pub struct Reply { ticket: Ticket, result: Result<SessionEvent, Error> }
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
        slot.state = State::Finished(reply.result);
        Ok(reply.ticket)
    }
    /// Non-consuming condition for scheduler compare-and-park. Invalid tickets
    /// are errors rather than a condition that could sleep forever.
    pub fn ready(&self, ticket: Ticket) -> Result<bool, Error> {
        let slot = self.slots.iter().flatten().find(|s| s.ticket == ticket).ok_or(Error::State)?;
        Ok(matches!(slot.state, State::Finished(_)))
    }
    /// None means still queued/in flight. An invalid or already consumed
    /// ticket is an error, never an indefinite wait. Completion is consumed once.
    pub fn take(&mut self, ticket: Ticket) -> Result<Option<Result<SessionEvent, Error>>, Error> {
        let Some(index) = self.slots.iter().position(|s| s.as_ref().is_some_and(|s| s.ticket == ticket)) else { return Err(Error::State) };
        if !matches!(self.slots[index].as_ref().unwrap().state, State::Finished(_)) { return Ok(None) }
        let slot = self.slots[index].take().unwrap();
        self.payload -= slot.charge;
        let State::Finished(result) = slot.state else { unreachable!() };
        Ok(Some(result))
    }
}

enum Work { Running(RequestId, Ticket), Ready(Reply) }
/// Private device/session owner. This type deliberately contains no reference
/// to Mailbox, making disk I/O independent of its runtime lock's lifetime.
pub struct Worker<D: BlockDevice> { owner: Owner<D>, work: [Option<Work>; MAX_REQUESTS] }
impl<D: BlockDevice> Worker<D> {
    pub fn new(owner: Owner<D>) -> Result<Self, Owner<D>> {
        if owner.outstanding() != 0 { return Err(owner) }
        Ok(Self { owner, work: core::array::from_fn(|_| None) })
    }
    /// Outside the mailbox lock. A full worker returns ownership for retry;
    /// filesystem admission errors become ordinary replies to the client.
    pub fn accept(&mut self, submission: Submission) -> Result<(), Submission> {
        let Some(slot) = self.work.iter_mut().find(|s| s.is_none()) else { return Err(submission) };
        let Submission { ticket, request } = submission;
        *slot = Some(match self.owner.submit(request) {
            Ok(id) => Work::Running(id, ticket),
            Err((error, _request)) => Work::Ready(Reply { ticket, result: Err(error) }),
        });
        Ok(())
    }
    pub fn has_background_reads(&self)->bool{self.owner.has_background_reads()}
    /// No accepted request or speculative DMA remains to be serviced.
    pub fn quiescent(&self)->bool{
        !self.owner.failed()&&self.work.iter().all(Option::is_none)&&self.owner.outstanding()==0&&!self.has_background_reads()
    }
    pub fn failed(&self)->bool{self.owner.failed()&&self.work.iter().all(Option::is_none)}
    pub fn prepare_progress(&mut self) -> Result<crate::ProgressState, Error> {
        if self.work.iter().any(|w| matches!(w, Some(Work::Ready(_)))) { return Ok(crate::ProgressState::Ready) }
        // Published replies belong to clients. Without live owner work, give
        // them a scheduler turn instead of bursting on an idle session.
        if self.work.iter().all(Option::is_none)&&!self.has_background_reads() { return Ok(crate::ProgressState::Cooperative) }
        self.owner.prepare_progress()
    }
    pub fn prepare_read_wait(&mut self) -> Result<bool, Error> {
        if self.work.iter().any(|w| matches!(w, Some(Work::Ready(_)))) { return Ok(true) }
        self.owner.prepare_read_wait()
    }
    pub fn poll(&mut self) -> Option<Reply> {
        if let Some(slot) = self.work.iter_mut().find(|s| matches!(s, Some(Work::Ready(_)))) {
            let Some(Work::Ready(reply)) = slot.take() else { unreachable!() };
            return Some(reply)
        }
        self.owner.poll();
        let (id, result) = self.owner.take()?;
        let slot = self.work.iter_mut().find(|s| matches!(s, Some(Work::Running(found, _)) if *found == id)).expect("worker owns all accepted requests");
        let Some(Work::Running(_, ticket)) = slot.take() else { unreachable!() };
        Some(Reply { ticket, result })
    }
    pub fn into_owner(self) -> Result<Owner<D>, Self> {
        if self.work.iter().any(Option::is_some) { return Err(self) }
        Ok(self.owner)
    }
}

#[cfg(test)]
mod tests {
    extern crate alloc;
    use super::*;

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
}
