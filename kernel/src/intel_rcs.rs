//! One serialized RCS ring with GPU-owned completion and bounded retirement.
//! The owner retains every batch/mapping and serializes CPU writes through
//! execute. A fence retires payload accesses, not the final arbitration words:
//! the next packet never overwrites any byte of the preceding packet.
#![forbid(unsafe_code)]
use super::intel_lrc as lrc;
const PACKET_BYTES:usize=34*4;
const TIMEOUT_NS:u64=1_000_000_000;
const POLLS:usize=10_000_000;
pub struct Packet {
    pub start:usize,
    pub padding:core::ops::Range<usize>,
    pub tail:u32,
    pub words:[u32;34],
}
pub trait Io {
    type Error;
    type Scheduled;
    /// Publish NOOP padding, packet, then LRC tail; arm the source before kick.
    fn publish(&mut self,packet:&Packet)->Result<(),Self::Error>;
    fn kick(&mut self)->Result<Self::Scheduled,Self::Error>;
    fn fence(&mut self)->Result<u64,Self::Error>;
    fn irq_count(&mut self)->u64;
    /// Must acknowledge this RCS user interrupt, not an unrelated GT source.
    fn acknowledge(&mut self)->Result<u32,Self::Error>;
    fn now_ns(&mut self)->u64;
    fn relax(&mut self);
    /// Wake on a change to the sampled IRQ count, bounded by the submission
    /// deadline. Bootstrap callers can only poll until the scheduler is ready.
    fn wait_irq(&mut self,_baseline:u64,_deadline:u64){self.relax();}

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
pub struct Queue<S>{tail:usize,sequence:u64,lost:bool,pending:Option<Pending<S>>}
struct Pending<S>{sequence:u64,tail:u32,baseline:u64,start_time:u64,scheduled:S}

impl<S> Queue<S> {
    pub fn last_sequence(&self)->Option<u64>{if self.lost || self.pending.is_some(){None}else{Some(self.sequence)}}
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
        if sequence==0 || sequence<=self.sequence{return Err(Error::Protocol(Failure::Sequence));}
        let words=lrc::batch_commands(batch,status,sequence)
            .map_err(|e|Error::Protocol(Failure::Command(e)))?;
        let start=if self.tail+PACKET_BYTES>lrc::RING_BYTES{0}else{self.tail};
        let padding=if start==0 && self.tail!=0{self.tail..lrc::RING_BYTES}else{0..0};
        let tail=((start+PACKET_BYTES)%lrc::RING_BYTES) as u32;
        let packet=Packet{start,padding,tail,words};
        let baseline=io.irq_count();
        // Any error after publication may have reached hardware. Keep admission
        // closed until this exact sequence AND interrupt have been observed.
        self.lost=true;
        io.publish(&packet).map_err(Error::Io)?;
        let scheduled=io.kick().map_err(Error::Io)?;
        self.pending=Some(Pending{sequence,tail,baseline,start_time:io.now_ns(),scheduled});
        self.lost=false;
        Ok(())
    }

    pub fn retire<I:Io<Scheduled=S>>(&mut self,io:&mut I)->Result<Receipt<S>,Error<I::Error>> {
        if self.lost{return Err(Error::Protocol(Failure::Lost));}
        let Pending{sequence,tail,baseline,start_time,scheduled}=self.pending.take()
            .ok_or(Error::Protocol(Failure::Idle))?;
        self.lost=true;
        let mut previous=start_time;
        let mut fence=0;let mut irqs=0;
        for _ in 0..POLLS {
            let now=io.now_ns();
            if now<previous{return Err(Error::Protocol(Failure::Clock));}
            previous=now;
            if now-start_time>=TIMEOUT_NS{break;}
            fence=io.fence().map_err(Error::Io)?;
            irqs=io.irq_count().checked_sub(baseline)
                .ok_or(Error::Protocol(Failure::IrqCount(u64::MAX)))?;
            if irqs>1{return Err(Error::Protocol(Failure::IrqCount(irqs)));}
            if fence==sequence && irqs==1 {
                let identity=io.acknowledge().map_err(Error::Io)?;
                if identity!=0x80000001{return Err(Error::Protocol(Failure::Identity(identity)));}
                self.tail=tail as usize;self.sequence=sequence;self.lost=false;
                return Ok(Receipt{sequence,identity,tail,scheduled});
            }
            if irqs==0 {io.wait_irq(baseline,start_time.saturating_add(TIMEOUT_NS));}
            else {io.relax();}
        }
        Err(Error::Protocol(Failure::Timeout{fence,irqs}))
    }
}
