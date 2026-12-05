//! Bounded, exclusively owned block cache. Write completion is volatile;
//! FLUSH drains every accepted write and then awaits the real device barrier.
//! No locks, background threads, filesystem format or implicit durable claims.
use alloc::{collections::{BTreeMap,BTreeSet,VecDeque},vec::Vec};
use crate::{BlockDevice,Completion,Error,Geometry,ReadBuffer,SECTOR_BYTES};
pub const MAX_DIRTY_BYTES:usize=1024*1024;
pub const MAX_CLEAN_BYTES:usize=2*1024*1024*1024;
pub const DEFAULT_CLEAN_BYTES:usize=64*1024*1024;
const MAX_CLEAN_RANGES:usize=16384;
pub const MAX_DIRTY_RANGES:usize=64;
pub const MAX_READ_REQUESTS:usize=64;
#[derive(Default,Clone,Copy,Debug,PartialEq,Eq)]
/// Device counters count accepted submissions, not durable completions. Only
/// `flushes` counts completed barriers; bytes include filesystem metadata.
pub struct Stats {pub peak_device_reads:usize,pub cache_shared_bytes:u64,pub cache_assembly_bytes:u64,pub cache_adopted_bytes:u64,pub device_reads:u64,pub device_read_bytes:u64,pub device_write_bytes:u64,pub cache_hit_bytes:u64,pub peak_clean_bytes:usize,pub read_hits:u64,pub coalesced:u64,pub device_writes:u64,pub flushes:u64,pub peak_dirty_bytes:usize,pub peak_device_writes:usize}
struct Write {sector:u64,bytes:Vec<u8>}
enum Request {Write(Write),Read{sector:u64,sectors:u32},Flush}
struct Read {sector:u64,sectors:u32,submitted:bool,ready:Option<ReadBuffer>,io_sector:u64,io_sectors:u32,assembly:Option<Vec<u8>>}
#[derive(Clone,Copy)]
enum Flight {Read{sector:u64,sectors:u32},Flush}
pub struct Cache<D:BlockDevice> {
    device:D,dirty:VecDeque<Write>,bytes:usize,limit:usize,
    reads:VecDeque<Read>,active:Option<Request>,flight:Option<Flight>,writes_in_flight:usize,read:Clean,failure:Option<Error>,stats:Stats,
}
fn copy(bytes:&[u8])->Result<Vec<u8>,Error>{
    let mut output=Vec::new();output.try_reserve_exact(bytes.len()).map_err(|_|Error::Resources)?;
    if output.capacity()>bytes.len(){return Err(Error::Resources)}
    output.extend_from_slice(bytes);Ok(output)
}
struct CleanEntry { bytes:ReadBuffer, used:u64 }
impl CleanEntry {
    fn touch(&mut self,sector:u64,lru:&mut BTreeSet<(u64,u64)>,used:u64) {
        lru.remove(&(self.used,sector));
        self.used=used;
        lru.insert((used,sector));
    }
}
struct Clean { entries:BTreeMap<u64,CleanEntry>, lru:BTreeSet<(u64,u64)>, bytes:usize, limit:usize, slots:usize, clock:u64, shared:u64, assembled:u64, adopted:u64 }
impl Clean {
    fn new(limit:usize)->Result<Self,Error>{
        let slots=(limit/SECTOR_BYTES).clamp(1,MAX_CLEAN_RANGES);
        Ok(Self{entries:BTreeMap::new(),lru:BTreeSet::new(),bytes:0,limit,slots,clock:0,shared:0,assembled:0,adopted:0})
    }
    fn tick(&mut self)->u64 {
        if self.clock==u64::MAX {self.entries.clear();self.lru.clear();self.bytes=0;self.clock=0;}
        self.clock+=1;self.clock
    }
    fn first_key(&self,sector:u64)->Option<u64> {
        self.entries.range(..=sector).next_back().map(|(&k,_)|k)
    }
    fn get(&mut self,sector:u64,sectors:u32)->Result<Option<ReadBuffer>,Error>{
        let used=self.tick();let end=sector+u64::from(sectors);
        let Some(first)=self.first_key(sector) else {return Ok(None)};
        let mut cursor=sector;let mut count=0usize;
        // First establish complete coverage, without allocating on a miss.
        for (&entry_sector,entry) in self.entries.range(first..end) {
            if entry_sector>cursor{return Ok(None)}
            let next=entry_sector+(entry.bytes.len()/SECTOR_BYTES) as u64;
            if next<=cursor{return Ok(None)}
            cursor=next.min(end);count+=1;if cursor==end{break}
        }
        if cursor!=end{return Ok(None)}
        if count==1 {
            let entry=self.entries.get_mut(&first).unwrap();entry.touch(first,&mut self.lru,used);
            let offset=(sector-first) as usize*SECTOR_BYTES;
            let data=entry.bytes.slice(offset..offset+sectors as usize*SECTOR_BYTES)?;
            self.shared=self.shared.saturating_add(data.len() as u64);return Ok(Some(data));
        }
        let mut data=Vec::new();data.try_reserve_exact(sectors as usize*SECTOR_BYTES).map_err(|_|Error::Resources)?;
        if data.capacity()>sectors as usize*SECTOR_BYTES{return Err(Error::Resources)}
        cursor=sector;
        for (&entry_sector,entry) in self.entries.range_mut(first..end).take(count) {
            let offset=(cursor-entry_sector) as usize*SECTOR_BYTES;
            let bytes=(entry.bytes.len()-offset).min((end-cursor) as usize*SECTOR_BYTES);
            data.extend_from_slice(&entry.bytes[offset..offset+bytes]);entry.touch(entry_sector,&mut self.lru,used);cursor+= (bytes/SECTOR_BYTES) as u64;
        }
        self.assembled=self.assembled.saturating_add(data.len() as u64);
        Ok(Some(data.into()))
    }
    // Snapshot cached boundary bytes before admission: eviction by another
    // completion cannot invalidate this request's assembly. Interior holes are
    // bounded by one transport request, preserving the existing DMA bound.
    fn partial(&mut self,sector:u64,sectors:u32)->Result<(u64,u32,Option<Vec<u8>>),Error>{
        let end=sector+u64::from(sectors);
        let range_start=self.first_key(sector).unwrap_or(sector);
        let mut start=sector;
        for (&e_sector,e) in self.entries.range(range_start..end) {
            if e_sector>start {break}
            start=start.max((e_sector+(e.bytes.len()/SECTOR_BYTES) as u64).min(end));
        }
        let mut stop=end;
        for (&e_sector,e) in self.entries.range(range_start..end).rev() {
            let next=e_sector+(e.bytes.len()/SECTOR_BYTES) as u64;
            if next<stop {break}
            if e_sector<stop {stop=e_sector.max(start);}
        }
        if start==sector&&stop==end{return Ok((sector,sectors,None))}
        let mut data=Vec::new();let len=sectors as usize*SECTOR_BYTES;
        data.try_reserve_exact(len).map_err(|_|Error::Resources)?;
        if data.capacity()>len{return Err(Error::Resources)}
        data.resize(len,0);
        for (&e_sector,e) in self.entries.range(range_start..end) {
            let a=e_sector.max(sector);let b=(e_sector+(e.bytes.len()/SECTOR_BYTES) as u64).min(end);
            if a<b {data[(a-sector) as usize*SECTOR_BYTES..(b-sector) as usize*SECTOR_BYTES].copy_from_slice(&e.bytes[(a-e_sector) as usize*SECTOR_BYTES..(b-e_sector) as usize*SECTOR_BYTES]);}
        }
        Ok((start,(stop-start) as u32,Some(data)))
    }
    fn remove_key(&mut self,sector:u64){
        if let Some(entry)=self.entries.remove(&sector) {
            self.bytes-=entry.bytes.capacity();
            self.lru.remove(&(entry.used,sector));
        }
    }
    fn invalidate(&mut self,start:u64,end:u64){
        let first=self.entries.range(..start).next_back()
            .filter(|&(&s,e)|s+(e.bytes.len()/SECTOR_BYTES) as u64>start)
            .map(|(&s,_)|s)
            .unwrap_or(start);
        loop {
            let Some((&k,_))=self.entries.range(first..end).next() else {break};
            self.remove_key(k);
        }
    }
    fn insert(&mut self,sector:u64,data:&mut ReadBuffer) {
        if data.capacity()>self.limit{return}
        // Share immutable completed backing; metadata allocation failure keeps
        // the successful transport completion and the existing cache untouched.
        if let Ok(bytes)=data.share(){self.adopted=self.adopted.saturating_add(bytes.len() as u64);self.insert_range(sector,bytes);}
    }
    fn insert_range(&mut self,sector:u64,bytes:ReadBuffer){
        let used=self.tick();
        self.invalidate(sector,sector+(bytes.len()/SECTOR_BYTES) as u64);
        while self.bytes+bytes.capacity()>self.limit||self.entries.len()==self.slots {
            let (_,victim_sector)=self.lru.first().copied().unwrap();
            self.remove_key(victim_sector);
        }
        self.lru.insert((used,sector));
        self.bytes+=bytes.capacity();
        self.entries.insert(sector,CleanEntry{bytes,used});
    }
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
        let read=match Clean::new(clean_limit){Ok(read)=>read,Err(_)=>return Err(device)};
        Ok(Self{device,dirty,bytes:0,limit,reads:VecDeque::new(),active:None,flight:None,writes_in_flight:0,read,failure:None,stats:Stats::default()})
    }

    pub fn stats(&self)->Stats{Stats{cache_shared_bytes:self.read.shared,cache_assembly_bytes:self.read.assembled,cache_adopted_bytes:self.read.adopted,..self.stats}}
    pub fn dirty_bytes(&self)->usize{self.bytes}
    pub fn clean_bytes(&self)->usize{self.read.bytes}
    pub fn into_inner(self)->Result<D,Self>{
        if !self.reads.is_empty()||self.active.is_some()||self.flight.is_some()||!self.dirty.is_empty()||self.failure.is_some(){Err(self)}else{Ok(self.device)}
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
    fn advance_reads(&mut self)->Result<Option<Completion>,Error>{
        // Publish bounded independent reads before observing completion. One
        // transport poll per owner turn; a cached reply need not wait for I/O.
        for r in &mut self.reads {
            if r.submitted||r.ready.is_some(){continue}
            match self.device.try_read(r.io_sector,r.io_sectors){
                Ok(())=>r.submitted=true,
                Err(Error::Busy)=>break,
                Err(e)=>return Err(e),
            }
            self.stats.device_reads=self.stats.device_reads.saturating_add(1);
            self.stats.device_read_bytes=self.stats.device_read_bytes.saturating_add(u64::from(r.io_sectors)*SECTOR_BYTES as u64);
        }
        let in_flight=self.reads.iter().filter(|r|r.submitted&&r.ready.is_none()).count();
        self.stats.peak_device_reads=self.stats.peak_device_reads.max(in_flight);
        if in_flight!=0 {
            if let Some(done)=self.device.poll()? {
                let Completion::Read{sector,mut data}=done else{return Err(Error::Device)};
                let r=self.reads.iter_mut().find(|r|r.submitted&&r.ready.is_none()&&r.io_sector==sector).ok_or(Error::Device)?;
                if data.len()!=r.io_sectors as usize*SECTOR_BYTES{return Err(Error::Device)}
                self.read.insert(sector,&mut data);
                self.stats.peak_clean_bytes=self.stats.peak_clean_bytes.max(self.read.bytes);
                if let Some(mut assembly)=r.assembly.take(){
                    let offset=(sector-r.sector) as usize*SECTOR_BYTES;
                    assembly[offset..offset+data.len()].copy_from_slice(&data);
                    self.read.assembled=self.read.assembled.saturating_add(assembly.len() as u64);
                    r.ready=Some(assembly.into());
                }else{r.ready=Some(data);}
            }
        }
        let Some(index)=self.reads.iter().position(|r|r.ready.is_some())else{return Ok(None)};
        let r=self.reads.remove(index).ok_or(Error::Device)?;
        Ok(Some(Completion::Read{sector:r.sector,data:r.ready.ok_or(Error::Device)?}))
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
                (Flight::Read{sector,sectors},Completion::Read{sector:s,mut data}) if sector==s&&data.len()==sectors as usize*SECTOR_BYTES=>{
                    // A cache allocation failure must not discard successful I/O.
                    // Keep the completed I/O even if admission or allocation fails.
                    // Allocate before evicting: OOM must retain existing hot metadata.
                    self.read.insert(sector,&mut data);
                    self.stats.peak_clean_bytes=self.stats.peak_clean_bytes.max(self.read.bytes);
                    self.flight=None;self.active=None;return Ok(Some(Completion::Read{sector,data}))
                },
                (Flight::Flush,Completion::Flush)=>{
                    self.flight=None;self.active=None;self.stats.flushes=self.stats.flushes.saturating_add(1);return Ok(Some(Completion::Flush))
                },_=>return Err(Error::Device),
            }
        }
        let Some(request)=self.active.take() else{return Ok(None)};
        match request {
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
    fn read_queue_depth(&self)->usize{self.device.read_queue_depth().clamp(1,MAX_READ_REQUESTS)}
    fn max_transfer_sectors(&self)->u32{self.device.max_transfer_sectors()}
    fn supports_flush(&self)->bool{self.device.supports_flush()}
    fn try_read(&mut self,sector:u64,sectors:u32)->Result<(),Error>{
        self.admit(sector,sectors)?;
        if self.reads.len()>=self.read_queue_depth(){return Err(Error::Busy)}
        let end=sector+u64::from(sectors);
        if self.reads.iter().any(|r|r.sector<end&&sector<r.sector+u64::from(r.sectors)){return Err(Error::Busy)}
        let dirty_overlap=self.dirty.iter().any(|w|w.sector<end&&sector<w.sector+(w.bytes.len()/SECTOR_BYTES) as u64);
        if dirty_overlap {
            // Writeback remains exclusive. A dependent read cannot begin until
            // earlier accepted reads retire, nor can writes overtake readers.
            if !self.reads.is_empty(){return Err(Error::Busy)}
            self.active=Some(Request::Read{sector,sectors});return Ok(())
        }
        self.reads.try_reserve(1).map_err(|_|Error::Resources)?;
        let ready=self.read.get(sector,sectors)?;
        if ready.is_some(){self.stats.read_hits=self.stats.read_hits.saturating_add(1);self.stats.cache_hit_bytes=self.stats.cache_hit_bytes.saturating_add(u64::from(sectors)*SECTOR_BYTES as u64);}
        let (io_sector,io_sectors,assembly)=if ready.is_none(){self.read.partial(sector,sectors)?}else{(sector,sectors,None)};
        self.reads.push_back(Read{sector,sectors,submitted:false,ready,io_sector,io_sectors,assembly});Ok(())
    }
    fn try_write(&mut self,sector:u64,data:&[u8])->Result<(),Error>{
        let sectors=u32::try_from(data.len()/SECTOR_BYTES).map_err(|_|Error::Bounds)?;
        self.admit(sector,sectors)?;
        if !self.reads.is_empty(){return Err(Error::Busy)}
        if self.geometry().read_only{return Err(Error::ReadOnly)}
        if data.len()%SECTOR_BYTES!=0{return Err(Error::Bounds)}
        let bytes=copy(data)?;
        self.read.invalidate(sector,sector+u64::from(sectors));
        self.active=Some(Request::Write(Write{sector,bytes}));Ok(())
    }
    fn try_flush(&mut self)->Result<(),Error>{
        if let Some(e)=self.failure{return Err(e)}
        if self.active.is_some()||!self.reads.is_empty(){return Err(Error::Busy)}
        self.active=Some(Request::Flush);Ok(())
    }
    fn prepare_wait(&mut self)->Result<bool,Error>{
        if let Some(e)=self.failure{return Err(e)}
        // Writes and barriers still use cooperative polling. An unsubmitted
        // read needs another software turn even if transport admission is busy.
        if self.active.is_some() || self.flight.is_some() || !self.dirty.is_empty()
            || self.writes_in_flight!=0 || self.reads.is_empty()
            || self.reads.iter().any(|r|r.ready.is_some() || !r.submitted) {return Ok(true)}
        self.device.prepare_wait()
    }
    fn activate_interrupts(&mut self)->Result<(),Error>{
        if let Some(e)=self.failure{return Err(e)}
        if self.active.is_some() || self.flight.is_some() || !self.dirty.is_empty()
            || self.writes_in_flight!=0 || !self.reads.is_empty() {return Err(Error::Busy)}
        self.device.activate_interrupts()
    }
    fn set_io_class(&mut self,class:crate::IoClass){self.device.set_io_class(class)}
    fn poll(&mut self)->Result<Option<Completion>,Error>{
        if let Some(e)=self.failure{return Err(e)}
        if !self.reads.is_empty(){
            let result=self.advance_reads();if let Err(e)=result{self.failure=Some(e)}return result
        }
        let had_flight=self.flight.is_some();
        let mut result=self.advance();
        // A newly submitted read may already be complete. Observe it once in
        // this poll; an unchanged pending request is never polled in a loop.
        if result.as_ref().is_ok_and(Option::is_none)&&!had_flight&&matches!(self.flight,Some(Flight::Read{..})) {
            result=self.advance();
        }
        if let Err(e)=result{self.failure=Some(e)}result
    }
}

#[cfg(test)]
mod clean_index_tests {
    use super::*;

    #[test]
    fn partial_snapshots_only_the_requested_boundary_bytes() {
        let mut clean=Clean::new(12*SECTOR_BYTES).unwrap();
        for sector in [2,6,10,14] {
            clean.insert_range(sector,alloc::vec![sector as u8;2*SECTOR_BYTES].into());
        }
        let (start,length,data)=clean.partial(3,8).unwrap();
        assert_eq!((start,length),(4,6));
        let data=data.unwrap();
        assert_eq!(data[0],2);
        assert_eq!(data[7*SECTOR_BYTES],10);
        for (start,length) in [(0,2),(4,2),(16,1)] {
            assert_eq!(clean.partial(start,length).unwrap(),(start,length,None));
        }
    }

    #[test]
    fn eviction_tracks_shared_recency_and_clock_reset() {
        let mut clean=Clean::new(3*SECTOR_BYTES).unwrap();
        for sector in 0..3 {
            clean.insert_range(sector,alloc::vec![0;SECTOR_BYTES].into());
        }
        assert!(clean.get(0,2).unwrap().is_some());
        clean.insert_range(3,alloc::vec![0;SECTOR_BYTES].into());
        assert!(clean.get(2,1).unwrap().is_none());
        assert!(clean.get(0,1).unwrap().is_some());
        clean.insert_range(4,alloc::vec![0;SECTOR_BYTES].into());
        assert!(clean.get(1,1).unwrap().is_none());
        clean.clock=u64::MAX;
        assert!(clean.get(0,1).unwrap().is_none());
        assert!(clean.lru.is_empty());
    }
}
