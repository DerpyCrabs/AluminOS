//! Bounded, exclusively owned block cache. Write completion is volatile;
//! FLUSH drains every accepted write and then awaits the real device barrier.
//! No locks, background threads, filesystem format or implicit durable claims.
use alloc::{collections::VecDeque,vec::Vec};
use crate::{BlockDevice,Completion,Error,Geometry,SECTOR_BYTES};
pub const MAX_DIRTY_BYTES:usize=256*1024;
pub const MAX_CLEAN_BYTES:usize=1024*1024;
pub const MAX_DIRTY_RANGES:usize=64;
#[derive(Default,Clone,Copy,Debug,PartialEq,Eq)]
/// Device counters count accepted submissions, not durable completions. Only
/// `flushes` counts completed barriers; bytes include filesystem metadata.
pub struct Stats {pub device_reads:u64,pub device_read_bytes:u64,pub device_write_bytes:u64,pub cache_hit_bytes:u64,pub peak_clean_bytes:usize,pub read_hits:u64,pub coalesced:u64,pub device_writes:u64,pub flushes:u64,pub peak_dirty_bytes:usize,pub peak_device_writes:usize}
struct Write {sector:u64,bytes:Vec<u8>}
enum Request {Write(Write),Read{sector:u64,sectors:u32},Flush,Ready(Completion)}
#[derive(Clone,Copy)]
enum Flight {Read{sector:u64,sectors:u32},Flush}
pub struct Cache<D:BlockDevice> {
    device:D,dirty:VecDeque<Write>,bytes:usize,limit:usize,clean_limit:usize,
    active:Option<Request>,flight:Option<Flight>,writes_in_flight:usize,read:VecDeque<(u64,Vec<u8>)>,read_bytes:usize,failure:Option<Error>,stats:Stats,
}
fn copy(bytes:&[u8])->Result<Vec<u8>,Error>{
    let mut output=Vec::new();output.try_reserve_exact(bytes.len()).map_err(|_|Error::Resources)?;
    if output.capacity()>bytes.len(){return Err(Error::Resources)}
    output.extend_from_slice(bytes);Ok(output)
}
impl<D:BlockDevice> Cache<D> {
    /// Preserve the historical equal-budget policy for small callers and tests.
    pub fn new(device:D,limit:usize)->Result<Self,D>{Self::with_limits(device,limit,limit)}
    /// The caller transfers exclusive access. Dirty and clean payloads have
    /// independent byte budgets; the active transfer and transport DMA are separate.
    pub fn with_limits(device:D,limit:usize,clean_limit:usize)->Result<Self,D>{
        let Some(transfer)=(device.max_transfer_sectors() as usize).checked_mul(SECTOR_BYTES) else{return Err(device)};
        if transfer==0 || limit<transfer || limit>MAX_DIRTY_BYTES || clean_limit==0 || clean_limit>MAX_CLEAN_BYTES || !device.supports_flush() || device.queue_depth()==0{return Err(device)}
        let mut dirty=VecDeque::new();if dirty.try_reserve_exact(MAX_DIRTY_RANGES).is_err(){return Err(device)}
        let mut read=VecDeque::new();if read.try_reserve_exact(MAX_DIRTY_RANGES).is_err(){return Err(device)}
        Ok(Self{device,dirty,bytes:0,limit,clean_limit,active:None,flight:None,writes_in_flight:0,read,read_bytes:0,failure:None,stats:Stats::default()})
    }
    pub fn stats(&self)->Stats{self.stats}
    pub fn dirty_bytes(&self)->usize{self.bytes}
    pub fn clean_bytes(&self)->usize{self.read_bytes}
    pub fn into_inner(self)->Result<D,Self>{
        if self.active.is_some()||self.flight.is_some()||!self.dirty.is_empty()||self.failure.is_some(){Err(self)}else{Ok(self.device)}
    }
    fn admit(&self,sector:u64,sectors:u32)->Result<(),Error>{
        if let Some(e)=self.failure{return Err(e)}
        if self.active.is_some(){return Err(Error::Busy)}
        if sectors==0 || sectors>self.max_transfer_sectors() || sector.checked_add(u64::from(sectors)).is_none_or(|end|end>self.geometry().sectors){return Err(Error::Bounds)}
        Ok(())
    }
    fn drain(&mut self)->Result<(),Error>{
        if self.writes_in_flight!=0||self.dirty.is_empty(){return Err(Error::Device)}
        // Submit a bounded nonoverlapping prefix. A later overlapping write
        // waits for every earlier member; completion order within a batch is
        // arbitrary. Dirty buffers remain owned until their exact completion.
        for index in 0..self.dirty.len().min(self.device.queue_depth()).min(MAX_DIRTY_RANGES){
            let w=&self.dirty[index];let end=w.sector+(w.bytes.len()/SECTOR_BYTES) as u64;
            if self.dirty.iter().take(index).any(|old|old.sector<end&&w.sector<old.sector+(old.bytes.len()/SECTOR_BYTES) as u64){break}
            match self.device.try_write(w.sector,&w.bytes){
                Ok(())=>{},Err(Error::Busy) if self.writes_in_flight>0=>break,Err(error)=>return Err(error),
            }
            self.writes_in_flight+=1;
            self.stats.device_writes=self.stats.device_writes.saturating_add(1);
            self.stats.device_write_bytes=self.stats.device_write_bytes.saturating_add(w.bytes.len() as u64);
            self.stats.peak_device_writes=self.stats.peak_device_writes.max(self.writes_in_flight);
        }
        Ok(())
    }
    fn advance(&mut self)->Result<Option<Completion>,Error>{
        if self.writes_in_flight>0 {
            let Some(done)=self.device.poll()? else{return Ok(None)};
            let Completion::Write{sector,sectors}=done else{return Err(Error::Device)};
            let index=self.dirty.iter().take(self.writes_in_flight).position(|w|w.sector==sector&&w.bytes.len()/SECTOR_BYTES==sectors as usize).ok_or(Error::Device)?;
            let w=self.dirty.remove(index).ok_or(Error::Device)?;
            self.bytes-=w.bytes.len();self.writes_in_flight-=1;return Ok(None)
        }
        if let Some(flight)=self.flight {
            let Some(done)=self.device.poll()? else{return Ok(None)};
            match (flight,done) {
                (Flight::Read{sector,sectors},Completion::Read{sector:s,data}) if sector==s&&data.len()==sectors as usize*SECTOR_BYTES=>{
                    // A cache allocation failure must not discard successful I/O.
                    // Keep the completed I/O even if admission or allocation fails.
                    // Allocate before evicting: OOM must retain existing hot metadata.
                    if data.len()<=self.clean_limit {
                        if let Ok(bytes)=copy(&data){
                            while self.read_bytes+bytes.len()>self.clean_limit || self.read.len()==MAX_DIRTY_RANGES {
                                let (_,old)=self.read.pop_front().ok_or(Error::Device)?;self.read_bytes-=old.len();
                            }
                            self.read_bytes+=bytes.len();self.stats.peak_clean_bytes=self.stats.peak_clean_bytes.max(self.read_bytes);self.read.push_back((sector,bytes));
                        }
                    }
                    self.flight=None;self.active=None;return Ok(Some(Completion::Read{sector,data}))
                },
                (Flight::Flush,Completion::Flush)=>{
                    self.flight=None;self.active=None;self.stats.flushes=self.stats.flushes.saturating_add(1);return Ok(Some(Completion::Flush))
                },_=>return Err(Error::Device),
            }
        }
        let Some(request)=self.active.take() else{return Ok(None)};
        match request {
            Request::Ready(done)=>Ok(Some(done)),
            Request::Write(w)=>{
                let sector=w.sector;let sectors=(w.bytes.len()/SECTOR_BYTES) as u32;
                // Only coalesce with the newest pending write. An intervening
                // overlapping range must retain its order, even with no barrier.
                if self.dirty.back().is_some_and(|old|old.sector==sector&&old.bytes.len()==w.bytes.len()) {
                    *self.dirty.back_mut().unwrap()=w;self.stats.coalesced=self.stats.coalesced.saturating_add(1);
                }else if self.bytes+w.bytes.len()<=self.limit && self.dirty.len()<MAX_DIRTY_RANGES {
                    self.bytes+=w.bytes.len();self.stats.peak_dirty_bytes=self.stats.peak_dirty_bytes.max(self.bytes);self.dirty.push_back(w);
                }else {self.active=Some(Request::Write(w));self.drain()?;return Ok(None)}
                Ok(Some(Completion::Write{sector,sectors}))
            },
            Request::Read{sector,sectors}=>{
                self.active=Some(Request::Read{sector,sectors});
                // A read only depends on writes to its own range. Unrelated
                // buffered writes stay coalescible until pressure or FLUSH.
                let end=sector+u64::from(sectors);
                let overlap=self.dirty.iter().any(|w|w.sector<end&&sector<w.sector+(w.bytes.len()/SECTOR_BYTES) as u64);
                if overlap {self.drain()?}else{self.device.try_read(sector,sectors)?;self.stats.device_reads=self.stats.device_reads.saturating_add(1);self.stats.device_read_bytes=self.stats.device_read_bytes.saturating_add(u64::from(sectors)*SECTOR_BYTES as u64);self.flight=Some(Flight::Read{sector,sectors});}
                Ok(None)
            },
            Request::Flush=>{
                self.active=Some(Request::Flush);
                if !self.dirty.is_empty(){self.drain()?}else{self.device.try_flush()?;self.flight=Some(Flight::Flush);}
                Ok(None)
            },
        }
    }
}
impl<D:BlockDevice> BlockDevice for Cache<D> {
    fn geometry(&self)->Geometry{self.device.geometry()}
    fn queue_depth(&self)->usize{1}
    fn max_transfer_sectors(&self)->u32{self.device.max_transfer_sectors()}
    fn supports_flush(&self)->bool{self.device.supports_flush()}
    fn try_read(&mut self,sector:u64,sectors:u32)->Result<(),Error>{
        self.admit(sector,sectors)?;
        if let Some(index)=self.read.iter().position(|(start,bytes)|sector>=*start&&sector+u64::from(sectors)<=*start+(bytes.len()/SECTOR_BYTES) as u64) {
            let (start,bytes)=&self.read[index];let offset=(sector-*start) as usize*SECTOR_BYTES;
            let data=copy(&bytes[offset..offset+sectors as usize*SECTOR_BYTES])?;
            let cached=self.read.remove(index).unwrap();self.read.push_back(cached);
            self.active=Some(Request::Ready(Completion::Read{sector,data}));self.stats.read_hits=self.stats.read_hits.saturating_add(1);self.stats.cache_hit_bytes=self.stats.cache_hit_bytes.saturating_add(u64::from(sectors)*SECTOR_BYTES as u64);return Ok(())
        }
        self.active=Some(Request::Read{sector,sectors});Ok(())
    }
    fn try_write(&mut self,sector:u64,data:&[u8])->Result<(),Error>{
        let sectors=u32::try_from(data.len()/SECTOR_BYTES).map_err(|_|Error::Bounds)?;
        self.admit(sector,sectors)?;
        if self.geometry().read_only{return Err(Error::ReadOnly)}
        if data.len()%SECTOR_BYTES!=0{return Err(Error::Bounds)}
        let bytes=copy(data)?;
        for i in (0..self.read.len()).rev(){
            let (start,old)=&self.read[i];
            if sector<*start+(old.len()/SECTOR_BYTES) as u64&&*start<sector+u64::from(sectors){
                let (_,old)=self.read.remove(i).unwrap();self.read_bytes-=old.len();
            }
        }
        self.active=Some(Request::Write(Write{sector,bytes}));Ok(())
    }
    fn try_flush(&mut self)->Result<(),Error>{
        if let Some(e)=self.failure{return Err(e)}
        if self.active.is_some(){return Err(Error::Busy)}
        self.active=Some(Request::Flush);Ok(())
    }
    fn poll(&mut self)->Result<Option<Completion>,Error>{
        if let Some(e)=self.failure{return Err(e)}
        let result=self.advance();if let Err(e)=result{self.failure=Some(e)}result
    }
}
