//! One serialized RCS ring with GPU-owned completion and bounded retirement.
//! The owner retains every batch/mapping and serializes CPU writes through
//! execute. A fence retires payload accesses, not the final arbitration words:
//! the next packet never overwrites any byte of the preceding packet.
#![forbid(unsafe_code)]
use super::intel_lrc as lrc;
use crate::derpl_bridge::intel_gpu_exec as igpu;
use igpu::{RcsCmd, RcsResult, Sample};
pub const MAX_STREAM_DEPTH: usize = 16;
pub(crate) const TIMEOUT_NS: u64 = 10_000_000_000;
/// Only the active VM can consult the hardware page. A root switch drains
/// the outgoing VM, so its saved render prefix is already final.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Wait {
    Active,
    Retired(u64),
    Invalid,
}
pub(crate) fn client_wait(target: u64, active: u64, parked: Option<u64>) -> Wait {
    let drained = parked.unwrap_or_default();
    match igpu::wait(target, active, parked.is_some(), drained) {
        1 => Wait::Active,
        2 => Wait::Retired(drained),
        _ => Wait::Invalid,
    }
}

pub struct Packet {
    pub start: usize,
    pub padding: core::ops::Range<usize>,
    pub tail: u32,
    pub words: [u32; 40],
}
pub trait Io {
    type Error;
    type Scheduled;
    /// Publish NOOP padding, packet, then LRC tail. The owner has installed the IRQ route.
    fn publish(&mut self, packet: &Packet) -> Result<(), Self::Error>;
    fn kick(&mut self) -> Result<Self::Scheduled, Self::Error>;
    fn fence(&mut self) -> Result<u64, Self::Error>;
    fn fence_slot(&mut self, offset: usize) -> Result<u64, Self::Error> {
        let _ = offset;
        self.fence()
    }
    fn irq_count(&mut self) -> Result<u64, Self::Error>;
    /// Must acknowledge this RCS user interrupt, not an unrelated GT source.
    fn acknowledge(&mut self) -> Result<u32, Self::Error>;
    /// Drain one pending RCS user interrupt if present without failing when none.
    fn try_acknowledge(&mut self) -> Result<Option<u32>, Self::Error> {
        Ok(None)
    }
    fn now_ns(&mut self) -> u64;
    fn relax(&mut self);
    /// Wake on a change to the sampled IRQ count, bounded by the submission
    /// deadline. Bootstrap callers can only poll until the scheduler is ready.
    fn wait_irq(&mut self, _baseline: u64, _deadline: u64) {
        self.relax();
    }
    fn on_stall(&mut self, _sequence: u64, _elapsed_ns: u64, _fence: u64, _irqs: u64) {}
}
#[derive(Debug, PartialEq, Eq)]
pub enum Failure {
    Lost,
    Pending,
    Idle,
    Sequence,
    Command(lrc::Error),
    Clock,
    Timeout { fence: u64, irqs: u64 },
    IrqCount(u64),
    Identity(u32),
}
#[derive(Debug, PartialEq, Eq)]
pub enum Error<E> {
    Io(E),
    Protocol(Failure),
}
#[derive(Debug)]
pub struct Receipt<S> {
    pub sequence: u64,
    pub identity: u32,
    pub tail: u32,
    pub scheduled: S,
}
// The GuC reply may own Rust data. Only the terminal kick has a receipt,
// even when another prefix is issued before that receipt is collected.
struct Callbacks<'a, I: Io> {
    io: &'a mut I,
    scheduled: Option<I::Scheduled>,
    error: Option<I::Error>,
}

impl<I: Io> Callbacks<'_, I> {
    fn sample(&mut self, result: Result<u64, I::Error>) -> Sample {
        match result {
            Ok(value) => Sample { value, fault: 0 },
            Err(error) => {
                self.error = Some(error);
                Sample { value: 0, fault: 1 }
            }
        }
    }
}

impl<I: Io> igpu::RcsIo for Callbacks<'_, I> {
    fn publish(&mut self, packet: &igpu::Packet) -> u32 {
        let result = self.io.publish(&Packet {
            start: packet.start as usize,
            padding: packet.pad_start as usize..packet.pad_end as usize,
            tail: packet.tail,
            words: packet.words,
        });
        self.sample(result.map(|()| 0)).fault
    }

    fn step(&mut self, op: u32, a: u64, b: u64, c: u64, d: u64) -> Sample {
        let result = match op {
            igpu::KICK => self.io.kick().map(|reply| {
                self.scheduled = Some(reply);
                1
            }),
            igpu::FENCE => self.io.fence(),
            igpu::FENCE_SLOT => self.io.fence_slot(a as usize),
            igpu::IRQ => self.io.irq_count(),
            igpu::ACK => self.io.acknowledge().map(u64::from),
            igpu::TRY_ACK => self.io.try_acknowledge().map(|id| u64::from(id.is_some())),
            igpu::NOW => Ok(self.io.now_ns()),
            igpu::RELAX => {
                self.io.relax();
                Ok(0)
            }
            igpu::WAIT => {
                self.io.wait_irq(a, b);
                Ok(0)
            }
            igpu::STALL => {
                self.io.on_stall(a, b, c, d);
                Ok(0)
            }
            _ => return Sample { value: 0, fault: 1 },
        };
        self.sample(result)
    }
}

pub struct Queue<S> {
    key: u64,
    view: RcsResult,
    scheduled: Option<S>,
}

impl<S> Default for Queue<S> {
    fn default() -> Self {
        let key = igpu::open();
        Self { key, view: RcsResult { idle: key != 0, ..Default::default() }, scheduled: None }
    }
}

impl<S> Drop for Queue<S> {
    fn drop(&mut self) {
        if self.key != 0 {
            igpu::close(self.key, true);
        }
    }
}

fn batch_cmd(op: u32, batch: u64, status: u64, sequence: u64) -> RcsCmd {
    RcsCmd { op, batch, status, sequence, offset: 0 }
}

impl<S> Queue<S> {
    pub fn pending_sequence(&self) -> Option<u64> {
        (self.view.pending != 0).then_some(self.view.pending)
    }
    pub fn prefix_sequence(&self) -> Option<u64> {
        (self.view.prefix != 0).then_some(self.view.prefix)
    }
    pub fn stream_depth(&self) -> usize {
        self.view.depth
    }
    pub fn stream_tail_sequence(&self) -> Option<u64> {
        (self.view.last_stream != 0).then_some(self.view.last_stream)
    }
    pub fn needs_flush(&self) -> bool {
        self.view.needs_flush
    }
    pub fn has_in_flight(&self) -> bool {
        self.view.pending != 0 || self.view.prefix != 0 || self.view.depth != 0
    }
    pub fn last_sequence(&self) -> Option<u64> {
        self.view.idle.then_some(self.view.retired)
    }
    pub fn retired_sequence(&self) -> u64 {
        self.view.retired
    }

    fn dispatch<I: Io<Scheduled = S>>(&mut self, io: &mut I, cmd: RcsCmd) -> Result<(), Error<I::Error>> {
        let mut callbacks = Callbacks { io, scheduled: None, error: None };
        let r = igpu::rcs(self.key, cmd, &mut callbacks);
        self.view = r;
        if r.pending == 0 && !r.completed {
            self.scheduled = None;
        } else if matches!(cmd.op, igpu::SUBMIT | igpu::EXECUTE | igpu::SEAL) && callbacks.scheduled.is_some()
        {
            self.scheduled = callbacks.scheduled;
        }
        let failure = match r.code {
            0 => return Ok(()),
            igpu::IO => return Err(callbacks.error.map(Error::Io).unwrap_or(Error::Protocol(Failure::Lost))),
            igpu::PENDING => Failure::Pending,
            igpu::IDLE => Failure::Idle,
            igpu::SEQUENCE => Failure::Sequence,
            igpu::COMMAND => Failure::Command(lrc::Error::Address),
            igpu::CLOCK => Failure::Clock,
            igpu::TIMEOUT => Failure::Timeout { fence: r.fence, irqs: r.irqs },
            igpu::IRQ_COUNT => Failure::IrqCount(r.irqs),
            igpu::IDENTITY => Failure::Identity(r.identity),
            _ => Failure::Lost,
        };
        Err(Error::Protocol(failure))
    }

    fn receipt<E>(&mut self) -> Result<Receipt<S>, Error<E>> {
        let scheduled = self.scheduled.take().ok_or(Error::Protocol(Failure::Lost))?;
        Ok(Receipt {
            sequence: self.view.retired,
            tail: self.view.tail,
            identity: self.view.identity,
            scheduled,
        })
    }

    /// The caller retains the batch and mappings through GPU completion.
    pub fn execute<I: Io<Scheduled = S>>(
        &mut self,
        io: &mut I,
        batch: u64,
        status: u64,
        sequence: u64,
    ) -> Result<Receipt<I::Scheduled>, Error<I::Error>> {
        self.dispatch(io, batch_cmd(igpu::EXECUTE, batch, status, sequence))?;
        self.receipt()
    }
    pub fn submit<I: Io<Scheduled = S>>(
        &mut self,
        io: &mut I,
        batch: u64,
        status: u64,
        sequence: u64,
    ) -> Result<(), Error<I::Error>> {
        self.dispatch(io, batch_cmd(igpu::SUBMIT, batch, status, sequence))
    }
    pub fn submit_prefix<I: Io<Scheduled = S>>(
        &mut self,
        io: &mut I,
        batch: u64,
        status: u64,
        sequence: u64,
    ) -> Result<(), Error<I::Error>> {
        self.dispatch(io, batch_cmd(igpu::PREFIX, batch, status, sequence))
    }
    pub fn seal_prefix<I: Io<Scheduled = S>>(
        &mut self,
        io: &mut I,
        status: u64,
    ) -> Result<(), Error<I::Error>> {
        self.dispatch(io, RcsCmd { op: igpu::SEAL, status, ..Default::default() })
    }
    pub fn poll<I: Io<Scheduled = S>>(&mut self, io: &mut I) -> Result<Option<Receipt<S>>, Error<I::Error>> {
        self.dispatch(io, RcsCmd { op: igpu::POLL, ..Default::default() })?;
        self.view.completed.then(|| self.receipt()).transpose()
    }
    pub fn retire<I: Io<Scheduled = S>>(&mut self, io: &mut I) -> Result<Receipt<S>, Error<I::Error>> {
        self.dispatch(io, RcsCmd { op: igpu::RETIRE, ..Default::default() })?;
        self.receipt()
    }
    pub fn submit_stream<I: Io<Scheduled = S>>(
        &mut self,
        io: &mut I,
        batch: u64,
        status: u64,
        sequence: u64,
    ) -> Result<(), Error<I::Error>> {
        self.dispatch(io, batch_cmd(igpu::STREAM, batch, status, sequence))
    }
    pub fn reap_stream_fence<I: Io<Scheduled = S>>(&mut self, io: &mut I) -> Result<u64, Error<I::Error>> {
        self.dispatch(io, RcsCmd { op: igpu::REAP, ..Default::default() })?;
        Ok(self.view.retired)
    }
    pub fn poll_stream<I: Io<Scheduled = S>>(&mut self, io: &mut I) -> Result<u64, Error<I::Error>> {
        self.dispatch(io, RcsCmd { op: igpu::POLL_STREAM, ..Default::default() })?;
        Ok(self.view.retired)
    }
    pub fn retire_stream<I: Io<Scheduled = S>>(
        &mut self,
        io: &mut I,
        target: u64,
    ) -> Result<u64, Error<I::Error>> {
        self.dispatch(io, RcsCmd { op: igpu::RETIRE_STREAM, sequence: target, ..Default::default() })?;
        Ok(self.view.retired)
    }
    pub fn flush_and_drain_stream<I: Io<Scheduled = S>>(
        &mut self,
        io: &mut I,
        flush_status: u64,
        flush_offset: usize,
    ) -> Result<u64, Error<I::Error>> {
        self.dispatch(
            io,
            RcsCmd { op: igpu::FLUSH, status: flush_status, offset: flush_offset, ..Default::default() },
        )?;
        Ok(self.view.retired)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct TestStreamIo {
        fence: u64,
        irqs: u64,
        irq_count_calls: usize,
        try_ack_calls: usize,
        fence_calls: usize,
        advance_on_irq_count: Option<u64>,
        clock: u64,
    }

    impl Io for TestStreamIo {
        type Error = ();
        type Scheduled = alloc::boxed::Box<u64>;
        fn publish(&mut self, _: &Packet) -> Result<(), ()> {
            Ok(())
        }
        fn kick(&mut self) -> Result<Self::Scheduled, ()> {
            Ok(alloc::boxed::Box::new(self.clock))
        }
        fn fence(&mut self) -> Result<u64, ()> {
            self.fence_calls += 1;
            Ok(self.fence)
        }
        fn irq_count(&mut self) -> Result<u64, ()> {
            self.irq_count_calls += 1;
            if let Some(seq) = self.advance_on_irq_count.take() {
                self.fence = seq;
                self.irqs += 1;
            }
            Ok(self.irqs)
        }
        fn acknowledge(&mut self) -> Result<u32, ()> {
            Ok(0x8000_0001)
        }
        fn try_acknowledge(&mut self) -> Result<Option<u32>, ()> {
            self.try_ack_calls += 1;
            if self.irqs > 0 {
                self.irqs -= 1;
                Ok(Some(0x8000_0001))
            } else {
                Ok(None)
            }
        }
        fn now_ns(&mut self) -> u64 {
            self.clock += 1000;
            self.clock
        }
        fn relax(&mut self) {}
    }

    #[test]
    fn terminal_reply_survives_a_following_prefix_and_rejected_submit() {
        let mut io = TestStreamIo::default();
        let mut q = Queue::default();
        q.submit(&mut io, 0x101000, 0x7400000, 7).unwrap();
        q.submit_prefix(&mut io, 0x102000, 0x7400040, 8).unwrap();
        assert_eq!(q.submit(&mut io, 0x103000, 0x7400000, 9), Err(Error::Protocol(Failure::Pending)));
        io.fence = 7;
        io.irqs = 1;
        assert_eq!(*q.retire(&mut io).unwrap().scheduled, 0);
        assert!(q.has_in_flight());
        let sealed = io.clock;
        q.seal_prefix(&mut io, 0x7400000).unwrap();
        io.fence = 8;
        io.irqs = 2;
        assert_eq!(*q.retire(&mut io).unwrap().scheduled, sealed);
        assert!(!q.has_in_flight());
        assert_eq!(q.retired_sequence(), 8);
    }

    #[test]
    fn full_stream_keeps_its_tail_and_quarantines_at_the_deadline() {
        let mut io = TestStreamIo::default();
        let mut q = Queue::default();
        for seq in 1..=MAX_STREAM_DEPTH as u64 {
            q.submit_stream(&mut io, 0x100000, 0x7400000, seq).unwrap();
        }
        assert_eq!(q.stream_tail_sequence(), Some(MAX_STREAM_DEPTH as u64));
        io.clock = TIMEOUT_NS - 1000;
        assert_eq!(q.poll_stream(&mut io), Ok(0));
        assert_eq!(q.poll_stream(&mut io), Err(Error::Protocol(Failure::Timeout { fence: 0, irqs: 0 })));
        assert_eq!(q.stream_depth(), MAX_STREAM_DEPTH);
        assert_eq!(q.reap_stream_fence(&mut io), Err(Error::Protocol(Failure::Lost)));
    }

    #[test]
    fn reap_stream_fence_avoids_irq_mmio_and_retire_stream_fast_returns() {
        let mut q = Queue::default();
        let mut io = TestStreamIo {
            fence: 0,
            irqs: 2,
            irq_count_calls: 0,
            try_ack_calls: 0,
            fence_calls: 0,
            advance_on_irq_count: None,
            clock: 0,
        };
        q.submit_stream(&mut io, 0x10_0000, 0x0740_0000, 1).unwrap();
        q.submit_stream(&mut io, 0x10_0000, 0x0740_0000, 2).unwrap();
        io.fence = 1;
        assert_eq!(q.reap_stream_fence(&mut io).unwrap(), 1);
        assert_eq!(q.stream_depth(), 1);
        assert_eq!(io.irq_count_calls, 0);
        assert_eq!(io.try_ack_calls, 0);
        // Fast-return on already-retired target touches neither fence nor IRQ.
        let prev_fences = io.fence_calls;
        assert_eq!(q.retire_stream(&mut io, 1).unwrap(), 1);
        assert_eq!(io.fence_calls, prev_fences);
        assert_eq!(io.irq_count_calls, 0);
    }

    #[test]
    fn parked_waits_use_their_own_drained_prefix() {
        assert_eq!(client_wait(9, 12, Some(7)), Wait::Invalid);
        assert_eq!(client_wait(7, 3, Some(7)), Wait::Retired(7));
        assert_eq!(client_wait(7, 7, None), Wait::Active);
        assert_eq!(client_wait(8, 7, None), Wait::Invalid);
        assert_eq!(client_wait(0, 7, Some(7)), Wait::Invalid);
    }

    #[test]
    fn only_issued_samples_advance_and_empty_never_covers_future() {
        let mut q = Queue::default();
        let mut io = TestStreamIo {
            fence: 0,
            irqs: 0,
            irq_count_calls: 0,
            try_ack_calls: 0,
            fence_calls: 0,
            advance_on_irq_count: None,
            clock: 0,
        };
        assert_eq!(q.retire_stream(&mut io, 1), Err(Error::Protocol(Failure::Sequence)));
        for seq in [7, 10] {
            q.submit_stream(&mut io, 0x10_0000, 0x0740_0000, seq).unwrap();
        }
        assert_eq!(q.reap_stream_fence(&mut io), Ok(0));
        for sample in [11, u64::MAX, 9] {
            let mut bad = Queue::default();
            for seq in [7, 10] {
                bad.submit_stream(&mut io, 0x10_0000, 0x0740_0000, seq).unwrap();
            }
            io.fence = sample;
            assert_eq!(bad.reap_stream_fence(&mut io), Err(Error::Protocol(Failure::Sequence)));
            assert_eq!(bad.stream_depth(), 2);
            assert_eq!(
                bad.submit_stream(&mut io, 0x10_0000, 0x0740_0000, 11),
                Err(Error::Protocol(Failure::Lost))
            );
        }
        io.fence = 10;
        assert_eq!(q.retire_stream(&mut io, 10), Ok(10));
        assert_eq!(q.retire_stream(&mut io, 11), Err(Error::Protocol(Failure::Sequence)));
    }

    #[test]
    fn poll_stream_rechecks_fence_when_completion_races_with_irq_ack() {
        let mut q = Queue::default();
        let mut io = TestStreamIo {
            fence: 0,
            irqs: 0,
            irq_count_calls: 0,
            try_ack_calls: 0,
            fence_calls: 0,
            // Simulate GPU writing fence=1 and raising IRQ right between the
            // initial fence read and irq_count() acknowledgment.
            advance_on_irq_count: Some(1),
            clock: 0,
        };
        q.submit_stream(&mut io, 0x10_0000, 0x0740_0000, 1).unwrap();
        assert_eq!(q.poll_stream(&mut io).unwrap(), 1);
        assert_eq!(q.stream_depth(), 0);
        assert_eq!(io.irqs, 0);
        assert_eq!(io.fence_calls, 2);
    }
}
