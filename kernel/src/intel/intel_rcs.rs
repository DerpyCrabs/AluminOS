//! One serialized RCS ring with GPU-owned completion and bounded retirement.
//! The owner retains every batch/mapping and serializes CPU writes through
//! execute. A fence retires payload accesses, not the final arbitration words:
//! the next packet never overwrites any byte of the preceding packet.
#![forbid(unsafe_code)]
use super::intel_lrc as lrc;
use alloc::collections::VecDeque;
const PACKET_BYTES:usize=40*4;
pub const MAX_STREAM_DEPTH:usize=16;
pub(crate) const TIMEOUT_NS:u64=10_000_000_000;
const POLLS:usize=10_000_000;
/// Only the active VM can consult the hardware page. A root switch drains
/// the outgoing VM, so its saved render prefix is already final.
#[derive(Debug,PartialEq,Eq)]
pub(crate) enum Wait { Active, Retired(u64), Invalid }
pub(crate) fn client_wait(target:u64, active:u64, parked:Option<u64>)->Wait {
    if target==0 || target>parked.unwrap_or(active) {return Wait::Invalid;}
    parked.map_or(Wait::Active,Wait::Retired)
}

pub struct Packet {
    pub start:usize,
    pub padding:core::ops::Range<usize>,
    pub tail:u32,
    pub words:[u32;40],
}
pub trait Io {
    type Error;
    type Scheduled;
    /// Publish NOOP padding, packet, then LRC tail. The owner has installed the IRQ route.
    fn publish(&mut self,packet:&Packet)->Result<(),Self::Error>;
    fn kick(&mut self)->Result<Self::Scheduled,Self::Error>;
    fn fence(&mut self)->Result<u64,Self::Error>;
    fn fence_slot(&mut self,offset:usize)->Result<u64,Self::Error>{
        let _=offset;self.fence()
    }
    fn irq_count(&mut self)->Result<u64,Self::Error>;
    /// Must acknowledge this RCS user interrupt, not an unrelated GT source.
    fn acknowledge(&mut self)->Result<u32,Self::Error>;
    /// Drain one pending RCS user interrupt if present without failing when none.
    fn try_acknowledge(&mut self)->Result<Option<u32>,Self::Error>{Ok(None)}
    fn now_ns(&mut self)->u64;
    fn relax(&mut self);
    /// Wake on a change to the sampled IRQ count, bounded by the submission
    /// deadline. Bootstrap callers can only poll until the scheduler is ready.
    fn wait_irq(&mut self,_baseline:u64,_deadline:u64){self.relax();}
    fn on_stall(&mut self,_sequence:u64,_elapsed_ns:u64,_fence:u64,_irqs:u64){}

}
#[derive(Debug,PartialEq,Eq)]
pub enum Failure {
    Lost,Pending,Idle,Sequence,Command(lrc::Error),Clock,
    Timeout{fence:u64,irqs:u64},IrqCount(u64),Identity(u32),
}
#[derive(Debug,PartialEq,Eq)]
pub enum Error<E>{Io(E),Protocol(Failure)}
#[derive(Debug)]
pub struct Receipt<S>{pub sequence:u64,pub identity:u32,pub tail:u32,pub scheduled:S}
#[derive(Default)]
pub struct Queue<S>{
    tail:usize,sequence:u64,lost:bool,
    prefix:Option<Prefix>,pending:Option<Pending<S>>,
    stream:VecDeque<StreamSlot>,stream_stall_stage:u8,
    stream_needs_flush:bool,flush_tag:u64,
}
struct Prefix{tail:u32,sequence:u64,status:u64,baseline:u64}
struct Pending<S>{sequence:u64,status:u64,tail:u32,baseline:u64,start_time:u64,previous:u64,polls:usize,irqs:u64,stall_stage:u8,scheduled:S}
struct StreamSlot{sequence:u64,tail:u32,start_time:u64}

impl<S> Queue<S> {
    pub fn pending_sequence(&self)->Option<u64>{self.pending.as_ref().map(|packet|packet.sequence)}
    pub fn stream_depth(&self)->usize{self.stream.len()}
    pub fn stream_tail_sequence(&self)->Option<u64>{self.stream.back().map(|s|s.sequence)}
    pub fn needs_flush(&self)->bool{self.stream_needs_flush}
    pub fn has_in_flight(&self)->bool{self.pending.is_some() || self.prefix.is_some() || !self.stream.is_empty()}
    pub fn last_sequence(&self)->Option<u64>{if self.lost || self.has_in_flight(){None}else{Some(self.sequence)}}
    pub fn retired_sequence(&self)->u64{self.sequence}
    /// `batch` must be a validated, retained PPGTT root command stream. This
    /// queue cannot validate its contents or ownership from a numeric address.
    /// Completion lives in the owner's private GGTT status page.
    pub fn execute<I:Io<Scheduled=S>>(&mut self,io:&mut I,batch:u64,status:u64,sequence:u64)
        ->Result<Receipt<I::Scheduled>,Error<I::Error>> {
        self.submit(io,batch,status,sequence)?;
        self.retire(io)
    }

    pub fn submit<I:Io<Scheduled=S>>(&mut self,io:&mut I,batch:u64,status:u64,sequence:u64)
        ->Result<(),Error<I::Error>> {
        if self.pending.is_some(){return Err(Error::Protocol(Failure::Pending));}
        if self.lost{return Err(Error::Protocol(Failure::Lost));}
        let (previous_tail,previous_sequence,baseline)=match &self.prefix {
            Some(prefix) if prefix.status==status=>return Err(Error::Protocol(Failure::Sequence)),
            Some(prefix)=>(prefix.tail as usize,prefix.sequence,prefix.baseline),
            None=>(self.tail,self.sequence,io.irq_count().map_err(Error::Io)?),
        };
        if sequence<=previous_sequence{return Err(Error::Protocol(Failure::Sequence));}
        let words=lrc::batch_commands(batch,status,sequence)
            .map_err(|e|Error::Protocol(Failure::Command(e)))?;
        let packet=Self::packet(previous_tail,words);
        let tail=packet.tail;
        // Any error after publication may have reached hardware. Keep admission
        // closed until this exact sequence AND interrupt have been observed.
        self.lost=true;
        io.publish(&packet).map_err(Error::Io)?;
        let scheduled=io.kick().map_err(Error::Io)?;
        let start_time=io.now_ns();
        self.prefix=None;
        self.pending=Some(Pending{sequence,status,tail,baseline,start_time,previous:start_time,polls:0,irqs:0,stall_stage:0,scheduled});
        self.lost=false;
        Ok(())
    }

    fn packet(previous_tail:usize,words:[u32;40])->Packet {
        let start=if previous_tail+PACKET_BYTES>lrc::RING_BYTES{0}else{previous_tail};
        let padding=if start==0 && previous_tail!=0{previous_tail..lrc::RING_BYTES}else{0..0};
        let tail=((start+PACKET_BYTES)%lrc::RING_BYTES) as u32;
        Packet{start,padding,tail,words}
    }

    /// Start a two-packet group. Both mappings must remain live until a
    /// subsequent submit on a distinct status slot and its interrupt retire.
    pub fn submit_prefix<I:Io<Scheduled=S>>(&mut self,io:&mut I,batch:u64,status:u64,sequence:u64)
        ->Result<(),Error<I::Error>> {
        if self.lost{return Err(Error::Protocol(Failure::Lost));}
        if self.prefix.is_some(){return Err(Error::Protocol(Failure::Pending));}
        let (tail,previous,baseline)=if let Some(p)=&self.pending {
            if p.status==status{return Err(Error::Protocol(Failure::Sequence));}
            // Only the preceding terminal can interrupt. Its acknowledgement
            // will advance this prefix's baseline before it can be sealed.
            (p.tail as usize,p.sequence,p.baseline)
        }else{(self.tail,self.sequence,io.irq_count().map_err(Error::Io)?)};
        if sequence<=previous{return Err(Error::Protocol(Failure::Sequence));}
        let mut words=lrc::batch_commands(batch,status,sequence)
            .map_err(|e|Error::Protocol(Failure::Command(e)))?;
        words[36]=0; // MI_NOOP in place of the intermediate MI_USER_INTERRUPT.
        let packet=Self::packet(tail,words);
        self.lost=true;
        io.publish(&packet).map_err(Error::Io)?;
        io.kick().map_err(Error::Io)?;
        self.prefix=Some(Prefix{tail:packet.tail,sequence,status,baseline});
        self.lost=false;
        Ok(())
    }

    pub fn prefix_sequence(&self)->Option<u64>{self.prefix.as_ref().map(|p|p.sequence)}

    /// Seal a lone prefix when a consumer waits before another batch arrives.
    /// The prefix already flushed its caches. Publish the terminal receipt and interrupt.
    pub fn seal_prefix<I:Io<Scheduled=S>>(&mut self,io:&mut I,status:u64)->Result<(),Error<I::Error>> {
        if self.pending.is_some(){return Err(Error::Protocol(Failure::Pending));}
        let prefix=self.prefix.as_ref().ok_or(Error::Protocol(Failure::Idle))?;
        if self.lost{return Err(Error::Protocol(Failure::Lost));}
        if status==prefix.status{return Err(Error::Protocol(Failure::Sequence));}
        let sequence=prefix.sequence;
        let baseline=prefix.baseline;
        let words=lrc::retirement_packet(status,sequence).map_err(|e|Error::Protocol(Failure::Command(e)))?;
        let packet=Self::packet(prefix.tail as usize,words);
        self.lost=true;
        io.publish(&packet).map_err(Error::Io)?;
        let scheduled=io.kick().map_err(Error::Io)?;
        let start_time=io.now_ns();
        self.pending=Some(Pending{sequence,status,tail:packet.tail,baseline,start_time,previous:start_time,polls:0,irqs:0,stall_stage:0,scheduled});
        self.prefix=None;
        self.lost=false;
        Ok(())
    }

    /// Observe the submitted packet once. An incomplete observation retains the
    /// slot, its interrupt baseline and the original submission deadline.
    pub fn poll<I:Io<Scheduled=S>>(&mut self,io:&mut I)->Result<Option<Receipt<S>>,Error<I::Error>> {
        if self.lost{return Err(Error::Protocol(Failure::Lost));}
        let mut p=self.pending.take().ok_or(Error::Protocol(Failure::Idle))?;
        self.lost=true;
        let now=io.now_ns();
        if now<p.previous{return Err(Error::Protocol(Failure::Clock));}
        p.previous=now;
        let fence=io.fence().map_err(Error::Io)?;
        p.irqs=io.irq_count().map_err(Error::Io)?.checked_sub(p.baseline)
            .ok_or(Error::Protocol(Failure::IrqCount(u64::MAX)))?;
        if p.irqs>1{return Err(Error::Protocol(Failure::IrqCount(p.irqs)));}
        if fence==p.sequence && p.irqs==1 {
            let identity=io.acknowledge().map_err(Error::Io)?;
            if identity!=0x80000001{return Err(Error::Protocol(Failure::Identity(identity)));}
            if let Some(prefix)=&mut self.prefix{prefix.baseline=p.baseline+p.irqs;}
            self.tail=p.tail as usize;
            self.sequence=p.sequence;
            self.lost=false;
            return Ok(Some(Receipt{sequence:p.sequence,identity,tail:p.tail,scheduled:p.scheduled}));
        }
        p.polls+=1;
        let elapsed = now - p.start_time;
        if elapsed >= TIMEOUT_NS || p.polls >= POLLS {
            io.on_stall(p.sequence, elapsed, fence, p.irqs);
            return Err(Error::Protocol(Failure::Timeout{fence,irqs:p.irqs}));
        }
        if (elapsed >= 2_000_000_000 && p.stall_stage == 0)
            || (elapsed >= 6_000_000_000 && p.stall_stage == 1)
        {
            p.stall_stage += 1;
            io.on_stall(p.sequence, elapsed, fence, p.irqs);
        }
        self.pending=Some(p);
        self.lost=false;
        Ok(None)
    }

    pub fn retire<I:Io<Scheduled=S>>(&mut self,io:&mut I)->Result<Receipt<S>,Error<I::Error>> {
        loop {
            if let Some(receipt)=self.poll(io)? {return Ok(receipt);}
            let p=self.pending.as_ref().expect("incomplete RCS packet");
            if p.irqs==0 {
                let deadline = p.start_time.saturating_add(TIMEOUT_NS);
                let slice = io.now_ns().saturating_add(2_000_000_000).min(deadline);
                io.wait_irq(p.baseline, slice);
            } else {io.relax();}
        }
    }

    /// Enqueue a pipelined intra-client batch up to `MAX_STREAM_DEPTH` deep.
    /// Uses a monotonic 64-bit fence slot (`status`, offset 0) and omits
    /// redundant per-batch full cache flushes (ANV emits Vulkan barriers).
    pub fn submit_stream<I:Io<Scheduled=S>>(&mut self,io:&mut I,batch:u64,status:u64,sequence:u64)
        ->Result<(),Error<I::Error>> {
        if self.lost{return Err(Error::Protocol(Failure::Lost));}
        if self.pending.is_some() || self.prefix.is_some() || self.stream.len()>=MAX_STREAM_DEPTH {
            return Err(Error::Protocol(Failure::Pending));
        }
        let (prev_tail,prev_seq)=match self.stream.back() {
            Some(last)=>(last.tail as usize,last.sequence),
            None=>(self.tail,self.sequence),
        };
        if sequence<=prev_seq{return Err(Error::Protocol(Failure::Sequence));}
        let words=lrc::pipelined_batch_commands(batch,status,sequence)
            .map_err(|e|Error::Protocol(Failure::Command(e)))?;
        let packet=Self::packet(prev_tail,words);
        let tail=packet.tail;
        self.lost=true;
        io.publish(&packet).map_err(Error::Io)?;
        let _=io.kick().map_err(Error::Io)?;
        let start_time=io.now_ns();
        self.stream.push_back(StreamSlot{sequence,tail,start_time});
        self.stream_needs_flush=true;
        self.lost=false;
        Ok(())
    }

    fn advance_stream(&mut self, fence: u64) -> Result<(),Failure> {
        if fence<=self.sequence {return Ok(());}
        // Never allow an impossible high sample to become valid merely
        // because a later submission caught up with it.
        if !self.stream.iter().any(|slot|slot.sequence==fence) {
            self.lost=true;
            return Err(Failure::Sequence);
        }
        while let Some(front)=self.stream.front() {
            if fence>=front.sequence {
                let done=self.stream.pop_front().unwrap();
                self.tail=done.tail as usize;
                self.sequence=done.sequence;
                self.stream_stall_stage=0;
            } else {
                break;
            }
        }
        Ok(())
    }

    /// Reclaim completed stream slots using only the coherent HWSP fence,
    /// avoiding BAR0 interrupt register reads on the submission hot path.
    pub fn reap_stream_fence<I:Io<Scheduled=S>>(&mut self,io:&mut I)->Result<u64,Error<I::Error>> {
        if self.lost{return Err(Error::Protocol(Failure::Lost));}
        let fence=io.fence().map_err(Error::Io)?;
        self.advance_stream(fence).map_err(Error::Protocol)?;
        Ok(self.sequence)
    }

    /// Observe progress of the pipelined stream without blocking. Checks the
    /// coherent HWSP fence first, services pending interrupts to keep IRQ
    /// delivery unmasked, and re-checks the fence if an interrupt was
    /// acknowledged so `retire_stream` never misses a wakeup before `wait_irq`.
    pub fn poll_stream<I:Io<Scheduled=S>>(&mut self,io:&mut I)->Result<u64,Error<I::Error>> {
        if self.lost{return Err(Error::Protocol(Failure::Lost));}
        let mut fence=io.fence().map_err(Error::Io)?;
        self.advance_stream(fence).map_err(Error::Protocol)?;
        let _=io.irq_count().map_err(Error::Io)?;
        let mut acked=false;
        while io.try_acknowledge().map_err(Error::Io)?.is_some() {
            acked=true;
        }
        if acked && !self.stream.is_empty() {
            fence=io.fence().map_err(Error::Io)?;
            self.advance_stream(fence).map_err(Error::Protocol)?;
        }
        if let Some(front)=self.stream.front() {
            let now=io.now_ns();
            let elapsed=now.saturating_sub(front.start_time);
            if elapsed>=TIMEOUT_NS {
                io.on_stall(front.sequence,elapsed,fence,0);
                self.lost=true;
                return Err(Error::Protocol(Failure::Timeout{fence,irqs:0}));
            }
            if (elapsed>=2_000_000_000 && self.stream_stall_stage==0)
                || (elapsed>=6_000_000_000 && self.stream_stall_stage==1)
            {
                self.stream_stall_stage+=1;
                io.on_stall(front.sequence,elapsed,fence,0);
            }
        }
        Ok(self.sequence)
    }

    /// An empty stream cannot complete a future target.
    pub fn retire_stream<I:Io<Scheduled=S>>(&mut self,io:&mut I,target:u64)->Result<u64,Error<I::Error>> {
        if self.lost{return Err(Error::Protocol(Failure::Lost));}
        if self.sequence>=target {return Ok(self.sequence);}
        if self.stream_tail_sequence().is_none_or(|last|last<target){return Err(Error::Protocol(Failure::Sequence));}
        loop {
            let retired=self.poll_stream(io)?;
            if retired>=target {return Ok(retired);}
            if self.stream.is_empty(){return Err(Error::Protocol(Failure::Sequence));}
            let front=self.stream.front().expect("non-empty stream");
            let deadline=front.start_time.saturating_add(TIMEOUT_NS);
            let slice=io.now_ns().saturating_add(2_000_000_000).min(deadline);
            io.wait_irq(0,slice);
        }
    }

    /// Drain all in-flight streamed batches and, if any ran without a trailing
    /// cache drain, emit one standalone `0x101010a1` flush packet to `flush_status`
    /// (GGTT offset `flush_offset` in the fence page) before client switch/unbind.
    pub fn flush_and_drain_stream<I:Io<Scheduled=S>>(
        &mut self,io:&mut I,flush_status:u64,flush_offset:usize,
    )->Result<u64,Error<I::Error>> {
        if let Some(last)=self.stream.back().map(|s|s.sequence) {
            self.retire_stream(io,last)?;
        }
        if !self.stream_needs_flush {return Ok(self.sequence);}
        if self.lost{return Err(Error::Protocol(Failure::Lost));}
        let tag=self.flush_tag.wrapping_add(1).max(1);
        let words=lrc::cache_flush_packet(flush_status,tag)
            .map_err(|e|Error::Protocol(Failure::Command(e)))?;
        let packet=Self::packet(self.tail,words);
        let tail=packet.tail;
        self.lost=true;
        io.publish(&packet).map_err(Error::Io)?;
        let _=io.kick().map_err(Error::Io)?;
        let start=io.now_ns();
        let mut stage=0u8;
        loop {
            let _=io.irq_count().map_err(Error::Io)?;
            while io.try_acknowledge().map_err(Error::Io)?.is_some() {}
            let observed=io.fence_slot(flush_offset).map_err(Error::Io)?;
            if observed==tag {
                self.tail=tail as usize;
                self.flush_tag=tag;
                self.stream_needs_flush=false;
                self.lost=false;
                return Ok(self.sequence);
            }
            let now=io.now_ns();
            let elapsed=now.saturating_sub(start);
            if elapsed>=TIMEOUT_NS {
                io.on_stall(self.sequence,elapsed,observed,0);
                return Err(Error::Protocol(Failure::Timeout{fence:observed,irqs:0}));
            }
            if (elapsed>=2_000_000_000 && stage==0) || (elapsed>=6_000_000_000 && stage==1) {
                stage+=1;
                io.on_stall(self.sequence,elapsed,observed,0);
            }
            let deadline=start.saturating_add(TIMEOUT_NS);
            let slice=now.saturating_add(2_000_000_000).min(deadline);
            io.wait_irq(0,slice);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        type Scheduled = ();
        fn publish(&mut self, _: &Packet) -> Result<(), ()> { Ok(()) }
        fn kick(&mut self) -> Result<(), ()> { Ok(()) }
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
        fn acknowledge(&mut self) -> Result<u32, ()> { Ok(0x8000_0001) }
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
        assert_eq!(client_wait(9,12,Some(7)),Wait::Invalid);
        assert_eq!(client_wait(7,3,Some(7)),Wait::Retired(7));
        assert_eq!(client_wait(7,7,None),Wait::Active);
        assert_eq!(client_wait(8,7,None),Wait::Invalid);
        assert_eq!(client_wait(0,7,Some(7)),Wait::Invalid);
    }

    #[test]
    fn only_issued_samples_advance_and_empty_never_covers_future() {
        let mut q=Queue::default();
        let mut io=TestStreamIo{fence:0,irqs:0,irq_count_calls:0,try_ack_calls:0,
            fence_calls:0,advance_on_irq_count:None,clock:0};
        assert_eq!(q.retire_stream(&mut io,1),Err(Error::Protocol(Failure::Sequence)));
        for seq in [7,10]{q.submit_stream(&mut io,0x10_0000,0x0740_0000,seq).unwrap();}
        assert_eq!(q.reap_stream_fence(&mut io),Ok(0));
        for sample in [11,u64::MAX,9] {
            let mut bad=Queue::default();
            for seq in [7,10]{bad.submit_stream(&mut io,0x10_0000,0x0740_0000,seq).unwrap();}
            io.fence=sample;
            assert_eq!(bad.reap_stream_fence(&mut io),Err(Error::Protocol(Failure::Sequence)));
            assert_eq!(bad.stream_depth(),2);
            assert_eq!(bad.submit_stream(&mut io,0x10_0000,0x0740_0000,11),Err(Error::Protocol(Failure::Lost)));
        }
        io.fence=10;
        assert_eq!(q.retire_stream(&mut io,10),Ok(10));
        assert_eq!(q.retire_stream(&mut io,11),Err(Error::Protocol(Failure::Sequence)));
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
