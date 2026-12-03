//! One serialized RCS ring with GPU-owned completion and bounded retirement.
//! The owner retains every batch/mapping and serializes CPU writes through
//! execute. A fence retires payload accesses, not the final arbitration words:
//! the next packet never overwrites any byte of the preceding packet.
#![forbid(unsafe_code)]
use super::intel_lrc as lrc;
const PACKET_BYTES:usize=40*4;
pub(crate) const TIMEOUT_NS:u64=10_000_000_000;
const POLLS:usize=10_000_000;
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
    fn irq_count(&mut self)->Result<u64,Self::Error>;
    /// Must acknowledge this RCS user interrupt, not an unrelated GT source.
    fn acknowledge(&mut self)->Result<u32,Self::Error>;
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
pub struct Queue<S>{tail:usize,sequence:u64,lost:bool,prefix:Option<Prefix>,pending:Option<Pending<S>>}
struct Prefix{tail:u32,sequence:u64,status:u64,baseline:u64}
struct Pending<S>{sequence:u64,status:u64,tail:u32,baseline:u64,start_time:u64,previous:u64,polls:usize,irqs:u64,stall_stage:u8,scheduled:S}

impl<S> Queue<S> {
    pub fn pending_sequence(&self)->Option<u64>{self.pending.as_ref().map(|packet|packet.sequence)}
    pub fn last_sequence(&self)->Option<u64>{if self.lost || self.prefix.is_some() || self.pending.is_some(){None}else{Some(self.sequence)}}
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
}
