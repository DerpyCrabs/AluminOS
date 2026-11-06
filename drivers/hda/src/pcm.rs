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
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Position {pub frames:u64,pub observed_ns:u64}

/// Extends LPIB only while observation intervals exclude an entire ring lap.
/// A lost interval poisons the clock: elapsed wall time cannot invent samples.
pub struct LinkClock {bytes:u32,fifo:u32,last:u32,time:u64,total:u64,failed:bool}
impl LinkClock {
    pub fn after_reset(bytes:u32,fifo:u32,now:u64)->Result<Self,Fault>{
        if bytes==0 || bytes%Format::FRAME_BYTES!=0 || fifo>=bytes {return Err(Fault::Address);}
        Ok(Self{bytes,fifo,last:0,time:now,total:0,failed:false})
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
            +u128::from(self.fifo)+u128::from(Format::FRAME_BYTES);
        if possible>=u128::from(self.bytes){return Err(Fault::Timeout(0x84));}
        let current=position%self.bytes;
        let delta=(u64::from(current)+u64::from(self.bytes)-u64::from(self.last))%u64::from(self.bytes);
        if u128::from(delta)>possible{return Err(Fault::Io);}
        self.total=self.total.checked_add(delta).ok_or(Fault::Io)?;
        self.last=current;self.time=now;
        Ok(Position{frames:self.total/u64::from(Format::FRAME_BYTES),observed_ns:now})
    }
}
