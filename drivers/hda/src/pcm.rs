//! PCM stream geometry and link-position accounting (HDA 1.0a §§3.3, 3.6).
//! DMA completion is a prefetch notification, never a playback timestamp.
use crate::controller::{Fault, Transport};

/// Initial transport format; the mixer converts sources to signed LE stereo PCM.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Format;
impl Format {
    pub const RATE:u32=48_000;
    pub const FRAME_BYTES:u32=4;
    pub const WIRE:u16=0x11;
}

#[derive(Clone, Copy, Debug)]
pub struct Layout {pub bdl:u64,pub samples:u64,pub period_bytes:u32,pub periods:u16}
impl Layout {
    pub fn bytes(self)->Result<u32,Fault>{
        self.period_bytes.checked_mul(u32::from(self.periods)).ok_or(Fault::Address)
    }
    pub fn validate(self,address64:bool)->Result<(),Fault>{
        if !(2..=256).contains(&self.periods) || self.period_bytes==0 || self.period_bytes&127!=0 {
            return Err(Fault::Address);
        }
        let bytes=self.bytes()?;
        let bdl_end=self.bdl.checked_add(u64::from(self.periods)*16).ok_or(Fault::Address)?;
        let samples_end=self.samples.checked_add(u64::from(bytes)).ok_or(Fault::Address)?;
        if self.bdl==0 || self.samples==0 || (self.bdl|self.samples)&127!=0
            || (self.bdl<samples_end && self.samples<bdl_end)
            || (!address64 && bdl_end.max(samples_end)>1u64<<32) {return Err(Fault::Address);}
        Ok(())
    }
    pub fn descriptor(self,index:u16)->Result<[u8;16],Fault>{
        if index>=self.periods{return Err(Fault::Address);}
        let address=self.samples.checked_add(u64::from(index)*u64::from(self.period_bytes)).ok_or(Fault::Address)?;
        let mut bytes=[0;16];bytes[..8].copy_from_slice(&address.to_le_bytes());
        bytes[8..12].copy_from_slice(&self.period_bytes.to_le_bytes());
        bytes[12]=1; // IOC permits period service; it does not measure link progress.
        Ok(bytes)
    }
}

/// The adapter retains both allocations until Controller::stop succeeds. No
/// descriptor or sample storage may be replaced while the stream is configured.
/// Samples must be initialized before start; descriptor writes are only made
/// with RUN clear. publish() covers these allocations as well as command DMA.
pub trait PlaybackTransport:Transport {
    fn playback_layout(&self)->Layout;
    fn write_descriptor(&mut self,index:u16,bytes:[u8;16])->Result<(),Fault>;
    /// Copy exactly one retired period. Controller checks the prefetch margin
    /// before and after, publishing only a complete copy that met its deadline.
    fn write_period(&mut self,_index:u16,_samples:&[i16])->Result<(),Fault>{Err(Fault::Unsupported)}
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Position {pub frames:u64,pub observed_ns:u64}

/// Extends LPIB only while observation intervals exclude an entire ring lap.
/// A lost interval poisons the clock: elapsed wall time cannot invent samples.
pub struct LinkClock {bytes:u32,fifo:u32,last:u32,time:u64,credit:u64,burst:u64,total:u64,failed:bool}
impl LinkClock {
    pub fn after_reset(bytes:u32,fifo:u32,now:u64)->Result<Self,Fault>{
        Self::with_granularity(bytes, fifo, now, 0)
    }
    pub fn with_granularity(bytes:u32,fifo:u32,now:u64,granularity:u32)->Result<Self,Fault>{
        if granularity >= bytes { return Err(Fault::Address); }
        let burst = u64::from(fifo.max(granularity)) + u64::from(Format::FRAME_BYTES);
        if bytes==0 || bytes%Format::FRAME_BYTES!=0 || fifo>=bytes {return Err(Fault::Address);}
        Ok(Self{bytes,fifo,last:0,time:now,credit:burst*1_000_000_000,burst,total:0,failed:false})
    }
    pub fn observe(&mut self,position:u32,now:u64)->Result<Position,Fault>{
        if self.failed{return Err(Fault::Failed);}
        let result=self.advance(position,now);
        if result.is_err(){self.failed=true;}result
    }
    fn advance(&mut self,position:u32,now:u64)->Result<Position,Fault>{
        // CBL itself is a legal LPIB value at the wrap boundary.
        if position>self.bytes || now<self.time{return Err(Fault::Io);}
        let elapsed=now-self.time;
        let possible=(u128::from(elapsed)*u128::from(Format::RATE)*u128::from(Format::FRAME_BYTES)).div_ceil(1_000_000_000)
            +u128::from(self.burst);
        if possible>=u128::from(self.bytes){return Err(Fault::Timeout(0x84));}
        let current=position%self.bytes;
        let delta=(u64::from(current)+u64::from(self.bytes)-u64::from(self.last))%u64::from(self.bytes);
        // A controller can report a completed block in one register update.
        // Bound both the burst and sustained rate without rounding each poll.
        let earned = u128::from(elapsed) * u128::from(Format::RATE) * u128::from(Format::FRAME_BYTES);
        let available = u128::from(self.credit) + earned;
        let consumed = u128::from(delta) * 1_000_000_000;
        if consumed > available {
            return Err(Fault::PositionJump { bytes:delta, elapsed_ns:elapsed, fifo:self.fifo });
        }
        self.credit = (available - consumed).min(u128::from(self.burst) * 1_000_000_000) as u64;
        self.total=self.total.checked_add(delta).ok_or(Fault::Io)?;
        self.last=current;self.time=now;
        Ok(Position{frames:self.total/u64::from(Format::FRAME_BYTES),observed_ns:now})
    }
}

/// Producer frontier for an immutable cyclic BDL. Initially the entire ring is
/// initialized (possibly silence). Recycling is allowed only after a complete
/// period has left the link, with a separate guard for the DMA prefetch FIFO.
pub struct Refill {period:u64,capacity:u64,prefetch:u64,next:u64}
impl Refill {
    pub fn new(period_bytes:u32,periods:u16,fifo_bytes:u32)->Result<Self,Fault>{
        if period_bytes==0 || period_bytes%Format::FRAME_BYTES!=0 || periods<3{return Err(Fault::Address);}
        let period=u64::from(period_bytes/Format::FRAME_BYTES);
        let capacity=period.checked_mul(u64::from(periods)).ok_or(Fault::Address)?;
        let prefetch=u64::from(fifo_bytes).div_ceil(u64::from(Format::FRAME_BYTES));
        if prefetch+period>=capacity{return Err(Fault::Address);}
        Ok(Self{period,capacity,prefetch,next:capacity})
    }
    pub fn next_frame(&self)->u64 {self.next}
    pub fn check(&self,played:u64)->Result<(),Fault>{
        if played.checked_add(self.prefetch).is_none_or(|v|v>=self.next){return Err(Fault::Io);}
        Ok(())
    }
    pub fn available(&self,played:u64)->Result<Option<u16>,Fault>{
        self.check(played)?;
        let released=self.next-self.capacity+self.period;
        if played<released{return Ok(None);}
        // Keep one period in addition to the FIFO ahead of the copy. A post-copy
        // check rejects publication that lost this margin through descheduling.
        if played.checked_add(self.prefetch+self.period).is_none_or(|v|v>=self.next){return Err(Fault::Io);}
        Ok(Some(((self.next%self.capacity)/self.period) as u16))
    }
    pub fn publish(&mut self,played:u64)->Result<(),Fault>{
        if self.available(played)?.is_none(){return Err(Fault::Io);}
        self.next=self.next.checked_add(self.period).ok_or(Fault::Io)?;Ok(())
    }
}
