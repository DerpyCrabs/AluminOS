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
struct Pending<S>{sequence:u64,tail:u32,baseline:u64,start_time:u64,previous:u64,polls:usize,irqs:u64,scheduled:S}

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
        let packet=Self::packet(self.tail,words);
        let tail=packet.tail;
        let baseline=io.irq_count();
        // Any error after publication may have reached hardware. Keep admission
        // closed until this exact sequence AND interrupt have been observed.
        self.lost=true;
        io.publish(&packet).map_err(Error::Io)?;
        let scheduled=io.kick().map_err(Error::Io)?;
        let start_time=io.now_ns();
        self.pending=Some(Pending{sequence,tail,baseline,start_time,previous:start_time,polls:0,irqs:0,scheduled});
        self.lost=false;
        Ok(())
    }

    fn packet(previous_tail:usize,words:[u32;34])->Packet {
        let start=if previous_tail+PACKET_BYTES>lrc::RING_BYTES{0}else{previous_tail};
        let padding=if start==0 && previous_tail!=0{previous_tail..lrc::RING_BYTES}else{0..0};
        let tail=((start+PACKET_BYTES)%lrc::RING_BYTES) as u32;
        Packet{start,padding,tail,words}
    }

    /// Both immutable batches and their distinct status locations stay mapped
    /// through the final interrupt. The first packet writes its own fence.
    pub fn execute_pair<I:Io<Scheduled=S>>(&mut self,io:&mut I,
        first:(u64,u64,u64),last:(u64,u64,u64))->Result<Receipt<S>,Error<I::Error>> {
        if self.lost{return Err(Error::Protocol(Failure::Lost));}
        if self.pending.is_some(){return Err(Error::Protocol(Failure::Pending));}
        if first.2<=self.sequence || last.2<=first.2 || first.1==last.1 {
            return Err(Error::Protocol(Failure::Sequence));
        }
        let encode=|(batch,status,seq)|lrc::batch_commands(batch,status,seq)
            .map_err(|e|Error::Protocol(Failure::Command(e)));
        let mut words=encode(first)?;
        words[30]=0; // MI_NOOP in place of the intermediate MI_USER_INTERRUPT.
        let head=Self::packet(self.tail,words);
        let end=Self::packet(head.tail as usize,encode(last)?);
        let baseline=io.irq_count();
        self.lost=true;
        io.publish(&head).map_err(Error::Io)?;
        io.kick().map_err(Error::Io)?;
        io.publish(&end).map_err(Error::Io)?;
        let scheduled=io.kick().map_err(Error::Io)?;
        let start_time=io.now_ns();
        self.pending=Some(Pending{sequence:last.2,tail:end.tail,baseline,start_time,previous:start_time,polls:0,irqs:0,scheduled});
        self.lost=false;
        self.retire(io)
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
        p.irqs=io.irq_count().checked_sub(p.baseline)
            .ok_or(Error::Protocol(Failure::IrqCount(u64::MAX)))?;
        if p.irqs>1{return Err(Error::Protocol(Failure::IrqCount(p.irqs)));}
        if fence==p.sequence && p.irqs==1 {
            let identity=io.acknowledge().map_err(Error::Io)?;
            if identity!=0x80000001{return Err(Error::Protocol(Failure::Identity(identity)));}
            self.tail=p.tail as usize;
            self.sequence=p.sequence;
            self.lost=false;
            return Ok(Some(Receipt{sequence:p.sequence,identity,tail:p.tail,scheduled:p.scheduled}));
        }
        p.polls+=1;
        if now-p.start_time>=TIMEOUT_NS || p.polls>=POLLS {
            return Err(Error::Protocol(Failure::Timeout{fence,irqs:p.irqs}));
        }
        self.pending=Some(p);
        self.lost=false;
        Ok(None)
    }

    pub fn retire<I:Io<Scheduled=S>>(&mut self,io:&mut I)->Result<Receipt<S>,Error<I::Error>> {
        loop {
            if let Some(receipt)=self.poll(io)? {return Ok(receipt);}
            let p=self.pending.as_ref().expect("incomplete RCS packet");
            if p.irqs==0 {io.wait_irq(p.baseline,p.start_time.saturating_add(TIMEOUT_NS));}
            else {io.relax();}
        }
    }
}
