#![forbid(unsafe_code)]
//! Fixed storage for transfers across a runtime-provided mailbox lock.
//! Take a Submission under the lock, release it, then call Worker::accept/poll.
//! Publish replies under the lock; wake/park clients only after releasing it.
//! Tickets identify operations, not security principals. The runtime must bind
//! them to clients and must not discard accepted operations on client timeout.
use crate::e4m_ffi as ffi;
use crate::{
    Error, ReplyMeta, SessionEvent,
    owner::{MAX_REQUESTS, Owner, Request, RequestId},
};
use aluminos_block::BlockDevice;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ticket {
    mailbox: u64,
    sequence: u64,
    lane: usize,
}
impl Ticket {
    #[inline]
    pub const fn lane_hint(self) -> usize {
        self.lane
    }
}
impl From<ffi::Key> for Ticket {
    fn from(key: ffi::Key) -> Self {
        Self {
            mailbox: key.owner,
            sequence: key.sequence,
            lane: ffi::e4m_lane_hint(key),
        }
    }
}
impl From<Ticket> for ffi::Key {
    fn from(ticket: Ticket) -> Self {
        Self {
            owner: ticket.mailbox,
            sequence: ticket.sequence,
        }
    }
}
enum Payload {
    Request(Request),
    Reply(Result<SessionEvent, Error>, ReplyMeta),
}
pub struct Submission {
    ticket: Ticket,
    request: Request,
}
pub struct Reply {
    ticket: Ticket,
    result: Result<SessionEvent, Error>,
    meta: ReplyMeta,
}
impl Reply {
    pub fn ticket(&self) -> Ticket {
        self.ticket
    }
}

/// No allocation, I/O or waiting in transfer methods. Accepted payload remains
/// charged while in the worker and after publication until the client takes it.
pub struct Mailbox {
    mail: ffi::Mail,
    slots: [Option<Payload>; MAX_REQUESTS],
}
impl Mailbox {
    pub fn new() -> Result<Self, Error> {
        Ok(Self {
            mail: ffi::Mail::new()?,
            slots: core::array::from_fn(|_| None),
        })
    }
    pub fn queued(&self) -> bool {
        self.mail.state(0).queued
    }
    pub fn outstanding(&self) -> usize {
        self.mail.state(0).outstanding
    }
    pub fn reserved_payload(&self) -> usize {
        self.mail.state(0).reserved
    }
    pub fn temporarily_full(&self, request: &Request) -> bool {
        request
            .charge()
            .is_ok_and(|charge| self.mail.state(charge).temporary)
    }
    pub fn submit(&mut self, request: Request) -> Result<Ticket, (Error, Request)> {
        match request.charge().and_then(|charge| self.mail.submit(charge)) {
            Ok((key, index)) => {
                self.slots[index] = Some(Payload::Request(request));
                Ok(key.into())
            }
            Err(err) => Err((err, request)),
        }
    }
    pub fn dispatch(&mut self) -> Option<Submission> {
        let (key, index) = self.mail.dispatch()?;
        let Some(Payload::Request(request)) = self.slots[index].take() else {
            unreachable!()
        };
        Some(Submission {
            ticket: key.into(),
            request,
        })
    }
    pub fn publish(&mut self, reply: Reply) -> Result<Ticket, Reply> {
        let Some(index) = self.mail.publish(reply.ticket.into()) else {
            return Err(reply);
        };
        self.slots[index] = Some(Payload::Reply(reply.result, reply.meta));
        Ok(reply.ticket)
    }
    pub fn fail_next(&mut self, error: Error) -> Option<(Ticket, Option<Request>)> {
        let (key, index) = self.mail.fail_next()?;
        let old = self.slots[index].replace(Payload::Reply(Err(error), ReplyMeta::default()));
        let request = match old {
            Some(Payload::Request(request)) => Some(request),
            None => None,
            _ => unreachable!(),
        };
        Some((key.into(), request))
    }
    pub fn ready(&self, ticket: Ticket) -> Result<bool, Error> {
        self.mail.ready(ticket.into())
    }
    pub fn take(&mut self, ticket: Ticket) -> Result<Option<Result<SessionEvent, Error>>, Error> {
        Ok(self.take_with_meta(ticket)?.map(|(result, _)| result))
    }
    pub fn take_with_meta(
        &mut self,
        ticket: Ticket,
    ) -> Result<Option<(Result<SessionEvent, Error>, ReplyMeta)>, Error> {
        let Some(index) = self.mail.take(ticket.into())? else {
            return Ok(None);
        };
        let Some(Payload::Reply(result, meta)) = self.slots[index].take() else {
            unreachable!()
        };
        Ok(Some((result, meta)))
    }
}

enum Binding {
    Running(RequestId),
    Rejected(Ticket, Error),
}
pub struct Worker<D: BlockDevice> {
    owner: Owner<D>,
    work: ffi::Work,
    bindings: [Option<Binding>; MAX_REQUESTS],
    internal: Option<RequestId>,
    internal_result: Option<Result<SessionEvent, Error>>,
}
impl<D: BlockDevice> Worker<D> {
    pub fn new(owner: Owner<D>) -> Result<Self, Owner<D>> {
        let Some(work) = ffi::Work::new(owner.outstanding()) else {
            return Err(owner);
        };
        Ok(Self {
            owner,
            work,
            bindings: core::array::from_fn(|_| None),
            internal: None,
            internal_result: None,
        })
    }
    fn state(&self) -> ffi::WorkerState {
        self.work.state(
            self.owner.failed(),
            self.owner.outstanding(),
            self.owner.has_background_work(),
        )
    }
    pub fn submit_internal(&mut self, request: Request) -> Result<(), (Error, Request)> {
        if self.internal_active() {
            return Err((Error::State, request));
        }
        let id = self.owner.submit_internal(request)?;
        self.work.accept(MAX_REQUESTS, ffi::Key::default(), false);
        self.internal = Some(id);
        Ok(())
    }
    pub fn internal_active(&self) -> bool {
        self.state().internal
    }
    pub fn take_internal(&mut self) -> Option<Result<SessionEvent, Error>> {
        self.work.poll(true)?;
        self.internal_result.take()
    }
    pub fn accept(&mut self, submission: Submission) -> Result<(), Submission> {
        let Some(index) = self.bindings.iter().position(Option::is_none) else {
            return Err(submission);
        };
        let Submission { ticket, request } = submission;
        let result = self.owner.submit(request);
        self.work.accept(index, ticket.into(), result.is_err());
        self.bindings[index] = Some(match result {
            Ok(id) => Binding::Running(id),
            Err((err, _)) => Binding::Rejected(ticket, err),
        });
        Ok(())
    }
    pub fn has_background_reads(&self) -> bool {
        self.owner.has_background_reads()
    }
    pub fn has_background_work(&self) -> bool {
        self.owner.has_background_work() || self.internal_active()
    }
    pub fn has_uncheckpointed_journal(&self) -> bool {
        self.owner.has_uncheckpointed_journal()
    }
    pub fn begin_checkpoint(&mut self, clean: bool) -> Result<bool, Error> {
        self.owner.begin_checkpoint(clean)
    }
    /// No accepted request, speculative DMA, or background checkpoint remains.
    pub fn quiescent(&self) -> bool {
        self.state().quiescent
    }
    pub fn failure(&self) -> Option<(&'static str, Error)> {
        self.owner.failure()
    }
    pub fn failed(&self) -> bool {
        self.state().failed
    }
    pub fn device(&self) -> &D {
        self.owner.device()
    }
    pub fn tx_flushes(&self) -> u64 {
        self.owner.tx_flushes()
    }
    pub fn volume_space_bytes(&self) -> (u64, u64) {
        self.owner.volume_space_bytes()
    }
    pub fn prepare_progress(&mut self) -> Result<crate::ProgressState, Error> {
        match self.state().progress {
            ffi::READY => Ok(crate::ProgressState::Ready),
            ffi::COOPERATIVE => Ok(crate::ProgressState::Cooperative),
            _ => self.owner.prepare_progress(),
        }
    }
    pub fn prepare_read_wait(&mut self) -> Result<bool, Error> {
        if self.state().ready {
            return Ok(true);
        }
        self.owner.prepare_read_wait()
    }
    pub fn poll(&mut self) -> Option<Reply> {
        if let Some(key) = self.work.poll(false) {
            let ticket = Ticket::from(key);
            let slot = self
                .bindings
                .iter_mut()
                .find(|b| matches!(b,Some(Binding::Rejected(t,_)) if *t==ticket))
                .unwrap();
            let Some(Binding::Rejected(_, err)) = slot.take() else {
                unreachable!()
            };
            return Some(Reply {
                ticket,
                result: Err(err),
                meta: ReplyMeta::default(),
            });
        }
        self.owner.poll();
        let (id, result, meta) = self.owner.take_with_meta()?;
        let index = if self.internal == Some(id) {
            self.internal = None;
            MAX_REQUESTS
        } else {
            let i = self
                .bindings
                .iter()
                .position(|b| matches!(b,Some(Binding::Running(found)) if *found==id))
                .expect("worker owns all accepted requests");
            self.bindings[i] = None;
            i
        };
        if let Some(key) = self.work.complete(index) {
            Some(Reply {
                ticket: key.into(),
                result,
                meta,
            })
        } else {
            self.internal_result = Some(result);
            None
        }
    }
    pub fn into_owner(self) -> Result<Owner<D>, Self> {
        let state = self.state();
        if state.count != 0 || state.internal {
            return Err(self);
        }
        Ok(self.owner)
    }
}

#[cfg(test)]
mod tests {
    extern crate alloc;
    use super::*;
    use crate::owner::MAX_PAYLOAD_BYTES;

    #[test]
    fn owner_failure_completes_pending_tickets_and_preserves_a_published_reply() {
        let mut mailbox = Mailbox::new().unwrap();
        let mut submit = || {
            mailbox
                .submit(Request::PathMetadata {
                    path: "/test".into(),
                    follow: true,
                })
                .ok()
                .unwrap()
        };
        let (done, active, queued) = (submit(), submit(), submit());
        mailbox.dispatch().unwrap();
        mailbox.dispatch().unwrap();
        mailbox
            .publish(Reply {
                ticket: done,
                result: Err(Error::Unsupported),
                meta: ReplyMeta::default(),
            })
            .ok()
            .unwrap();
        let failure = Error::Io(aluminos_block::Error::Resources);
        assert!(matches!(mailbox.fail_next(failure), Some((t, None)) if t == active));
        assert!(matches!(mailbox.fail_next(failure), Some((t, Some(_))) if t == queued));
        assert!(mailbox.fail_next(failure).is_none());
        for (ticket, error) in [
            (done, Error::Unsupported),
            (active, failure),
            (queued, failure),
        ] {
            assert!(mailbox.ready(ticket).unwrap());
            assert!(matches!(mailbox.take(ticket), Ok(Some(Err(e))) if e == error));
        }
        assert_eq!((mailbox.outstanding(), mailbox.reserved_payload()), (0, 0));
    }

    #[test]
    fn temporarily_full_distinguishes_transient_pressure_from_oversized() {
        let mut mailbox = Mailbox::new().unwrap();
        let small = Request::PathMetadata {
            path: alloc::string::String::from("/a"),
            follow: true,
        };
        let mut oversized_path = alloc::string::String::with_capacity(MAX_PAYLOAD_BYTES + 1);
        oversized_path.push('/');
        let oversized = Request::PathMetadata {
            path: oversized_path,
            follow: true,
        };

        assert!(!mailbox.temporarily_full(&small));
        assert!(!mailbox.temporarily_full(&oversized));

        for _ in 0..MAX_REQUESTS {
            mailbox
                .submit(Request::PathMetadata {
                    path: alloc::string::String::from("/a"),
                    follow: true,
                })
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
        let mut foreign_mailbox = Mailbox::new().unwrap();
        let foreign_ticket = foreign_mailbox
            .submit(Request::PathMetadata {
                path: "/other".into(),
                follow: true,
            })
            .ok()
            .unwrap();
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
                            assert!(
                                sub.ticket.sequence > last_seq,
                                "FIFO violated: {} <= {}",
                                sub.ticket.sequence,
                                last_seq
                            );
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
                        let rejected = mb.publish(Reply {
                            ticket: foreign_ticket,
                            result: Ok(SessionEvent::Path(alloc::vec![])),
                            meta: ReplyMeta::default(),
                        });
                        assert!(rejected.is_err());
                        let published = mb.publish(Reply {
                            ticket,
                            result: Ok(SessionEvent::Path(bytes)),
                            meta: ReplyMeta::default(),
                        });
                        assert_eq!(published.ok(), Some(ticket));
                        // Duplicate publication for the same finished ticket must fail cleanly.
                        assert!(
                            mb.publish(Reply {
                                ticket,
                                result: Err(Error::State),
                                meta: ReplyMeta::default()
                            })
                            .is_err()
                        );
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
                        let cap = if (client + seq) % 4 == 0 {
                            heavy_capacity
                        } else {
                            64
                        };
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
