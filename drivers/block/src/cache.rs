//! Bounded, exclusively owned block cache. Write completion is volatile;
//! FLUSH drains every accepted write and then awaits the real device barrier.
//! Supports concurrent non-overlapping reads & writes, RAW hits from dirty
//! buffers, contiguous same-class write merging, FUA passthrough, and IRQ waits
//! across reads, writes, and flushes. No locks, background threads, or unsafe.
use alloc::{collections::{BTreeMap,BTreeSet,VecDeque},vec::Vec};
use crate::{BlockDevice,Completion,DmaPageSpan,Error,Geometry,IoClass,ReadBuffer,SECTOR_BYTES};
pub const MAX_DIRTY_BYTES:usize=32*1024*1024;
pub const MAX_CLEAN_BYTES:usize=2*1024*1024*1024;
pub const DEFAULT_CLEAN_BYTES:usize=64*1024*1024;
const MAX_CLEAN_RANGES:usize=16384;
pub const MAX_DIRTY_RANGES:usize=256;
pub const MAX_READ_REQUESTS:usize=64;
const MAX_COVERAGE_SECTORS:usize=2048;

#[derive(Default,Clone,Copy,Debug,PartialEq,Eq)]
/// Device counters count accepted submissions, not durable completions. Only
/// `flushes` counts completed barriers; bytes include filesystem metadata.
pub struct Stats {
    pub peak_device_reads:usize,
    pub cache_shared_bytes:u64,
    pub cache_assembly_bytes:u64,
    /// Device read completions retained by the clean cache, excluding write allocation.
    pub cache_adopted_bytes:u64,
    pub device_reads:u64,
    pub device_read_bytes:u64,
    pub device_write_bytes:u64,
    pub cache_hit_bytes:u64,
    pub peak_clean_bytes:usize,
    pub read_hits:u64,
    pub coalesced:u64,
    pub merged_writes:u64,
    pub device_writes:u64,
    pub flushes:u64,
    pub peak_dirty_bytes:usize,
    pub peak_device_writes:usize,
    pub direct_dma_reads:u64,
    pub direct_dma_read_bytes:u64,
    pub direct_dma_writes:u64,
}

struct Write {sector:u64,bytes:ReadBuffer,class:IoClass}
impl Write {
    fn sectors(&self)->u64 {(self.bytes.len()/SECTOR_BYTES) as u64}
    fn end(&self)->u64 {self.sector+self.sectors()}
}
struct InFlightWrite {sector:u64,sectors:u32,bytes:ReadBuffer}
impl InFlightWrite {
    fn end(&self)->u64 {self.sector+u64::from(self.sectors)}
}
struct FuaWrite {sector:u64,bytes:ReadBuffer,class:IoClass,submitted:bool}
impl FuaWrite {
    fn sectors(&self)->u32 {(self.bytes.len()/SECTOR_BYTES) as u32}
    fn end(&self)->u64 {self.sector+u64::from(self.sectors())}
}
struct Read {
    sector:u64,
    sectors:u32,
    class:IoClass,
    wait_dirty:bool,
    submitted:bool,
    ready:Option<ReadBuffer>,
    io_sector:u64,
    io_sectors:u32,
    assembly:Option<Vec<u8>>,
    dma_target:Option<DmaPageSpan>,
}
impl Read {
    fn end(&self)->u64 {self.sector+u64::from(self.sectors)}
}

fn ranges_overlap(a_start:u64,a_end:u64,b_start:u64,b_end:u64)->bool {
    a_start<b_end && b_start<a_end
}

pub struct Cache<D:BlockDevice> {
    device:D,
    dirty:VecDeque<Write>,
    in_flight_writes:Vec<InFlightWrite>,
    pending_writes:VecDeque<Write>,
    fua_write:Option<FuaWrite>,
    flush_pending:bool,
    flush_in_flight:bool,
    bytes:usize,
    limit:usize,
    reads:VecDeque<Read>,
    read:Clean,
    current_class:IoClass,
    direct_alloc:Option<fn(u32)->Option<DmaPageSpan>>,
    failure:Option<Error>,
    stats:Stats,
}

fn copy(bytes:&[u8])->Result<Vec<u8>,Error>{
    let mut output=Vec::new();output.try_reserve_exact(bytes.len()).map_err(|_|Error::Resources)?;
    if output.capacity()>bytes.len(){return Err(Error::Resources)}
    output.extend_from_slice(bytes);Ok(output)
}

const META_ENTRY_MAX_BYTES:usize=4096;

struct CleanEntry { bytes:ReadBuffer, used:u64, is_meta:bool }
impl CleanEntry {
    fn touch(&mut self,sector:u64,meta_lru:&mut BTreeSet<(u64,u64)>,data_lru:&mut BTreeSet<(u64,u64)>,used:u64) {
        let lru = if self.is_meta { meta_lru } else { data_lru };
        lru.remove(&(self.used,sector));
        self.used=used;
        lru.insert((used,sector));
    }
}
struct Clean { entries:BTreeMap<u64,CleanEntry>, meta_lru:BTreeSet<(u64,u64)>, data_lru:BTreeSet<(u64,u64)>, bytes:usize, meta_bytes:usize, limit:usize, slots:usize, clock:u64, shared:u64, assembled:u64 }
impl Clean {
    fn new(limit:usize)->Result<Self,Error>{
        let slots=(limit/SECTOR_BYTES).clamp(1,MAX_CLEAN_RANGES);
        Ok(Self{entries:BTreeMap::new(),meta_lru:BTreeSet::new(),data_lru:BTreeSet::new(),bytes:0,meta_bytes:0,limit,slots,clock:0,shared:0,assembled:0})
    }
    fn tick(&mut self)->u64 {
        if self.clock==u64::MAX {self.entries.clear();self.meta_lru.clear();self.data_lru.clear();self.bytes=0;self.meta_bytes=0;self.clock=0;}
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
            let entry=self.entries.get_mut(&first).unwrap();entry.touch(first,&mut self.meta_lru,&mut self.data_lru,used);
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
            data.extend_from_slice(&entry.bytes[offset..offset+bytes]);entry.touch(entry_sector,&mut self.meta_lru,&mut self.data_lru,used);cursor+= (bytes/SECTOR_BYTES) as u64;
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
            let cap = entry.bytes.capacity();
            self.bytes-=cap;
            if entry.is_meta {
                self.meta_bytes-=cap;
                self.meta_lru.remove(&(entry.used,sector));
            } else {
                self.data_lru.remove(&(entry.used,sector));
            }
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
    fn insert(&mut self,sector:u64,data:&mut ReadBuffer) -> u64 {
        if data.capacity()>self.limit{return 0}
        // Share immutable completed backing; metadata allocation failure keeps
        // the successful transport completion and the existing cache untouched.
        let Ok(bytes) = data.share() else { return 0 };
        let len = bytes.len() as u64;
        self.insert_range(sector, bytes);
        len
    }
    fn insert_range(&mut self,sector:u64,bytes:ReadBuffer){
        let used=self.tick();
        self.invalidate(sector,sector+(bytes.len()/SECTOR_BYTES) as u64);
        let is_meta = bytes.len() <= META_ENTRY_MAX_BYTES;
        let meta_budget = self.limit / 4;
        while self.bytes+bytes.capacity()>self.limit||self.entries.len()==self.slots {
            // Prefer evicting streaming data (> 4 KiB) before hot 4 KiB
            // filesystem metadata (superblocks, descriptors, bitmaps, inodes,
            // directories) so bulk sequential file reads never thrash metadata.
            let victim_sector = if !self.data_lru.is_empty() && (!is_meta || self.meta_bytes <= meta_budget) {
                self.data_lru.first().copied().unwrap().1
            } else if let Some(&(_, s)) = self.meta_lru.first() {
                s
            } else {
                self.data_lru.first().copied().unwrap().1
            };
            self.remove_key(victim_sector);
        }
        let cap = bytes.capacity();
        if is_meta {
            self.meta_lru.insert((used,sector));
            self.meta_bytes+=cap;
        } else {
            self.data_lru.insert((used,sector));
        }
        self.bytes+=cap;
        self.entries.insert(sector,CleanEntry{bytes,used,is_meta});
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
        Ok(Self{
            device,
            dirty,
            in_flight_writes:Vec::new(),
            pending_writes:VecDeque::new(),
            fua_write:None,
            flush_pending:false,
            flush_in_flight:false,
            bytes:0,
            limit,
            reads:VecDeque::new(),
            read,
            current_class:IoClass::Demand,
            direct_alloc:None,
            failure:None,
            stats:Stats::default(),
        })
    }

    /// Attach an optional direct-DMA page-span allocator (e.g. kernel
    /// `folio_pool::try_alloc_dma_span`) so page-aligned reads automatically
    /// use `BlockDevice::try_read_into` when the transport supports direct DMA.
    pub fn with_direct_allocator(mut self, alloc: fn(u32) -> Option<DmaPageSpan>) -> Self {
        self.direct_alloc = Some(alloc);
        self
    }

    pub fn stats(&self)->Stats{Stats{cache_shared_bytes:self.read.shared,cache_assembly_bytes:self.read.assembled,..self.stats}}
    pub fn dirty_bytes(&self)->usize{self.bytes}
    pub fn clean_bytes(&self)->usize{self.read.bytes}
    pub fn into_inner(self)->Result<D,Self>{
        if !self.reads.is_empty()
            || !self.dirty.is_empty()
            || !self.in_flight_writes.is_empty()
            || !self.pending_writes.is_empty()
            || self.fua_write.is_some()
            || self.flush_pending
            || self.flush_in_flight
            || self.failure.is_some()
        {
            Err(self)
        } else {
            Ok(self.device)
        }
    }

    fn check_bounds(&self,sector:u64,sectors:u32)->Result<(),Error>{
        if let Some(e)=self.failure{return Err(e)}
        if sectors==0 || sectors>self.max_transfer_sectors() || sector.checked_add(u64::from(sectors)).is_none_or(|end|end>self.geometry().sectors){return Err(Error::Bounds)}
        Ok(())
    }

    fn has_write_op_active(&self)->bool {
        !self.pending_writes.is_empty() || self.fua_write.is_some() || self.flush_pending
    }

    fn write_overlap(&self,start:u64,end:u64)->bool {
        self.in_flight_writes.iter().any(|w| ranges_overlap(start,end,w.sector,w.end()))
            || self.dirty.iter().any(|w| ranges_overlap(start,end,w.sector,w.end()))
            || self.pending_writes.iter().any(|w| ranges_overlap(start,end,w.sector,w.end()))
            || self.fua_write.as_ref().is_some_and(|w| ranges_overlap(start,end,w.sector,w.end()))
    }

    fn active_read_overlap(&self,start:u64,end:u64)->bool {
        self.reads.iter().any(|r| r.ready.is_none() && !r.wait_dirty && ranges_overlap(start,end,r.sector,r.end()))
    }

    /// If `[sector..sector+sectors)` is completely covered by buffered or
    /// in-flight writes, serve the newest bytes directly without touching the
    /// device (RAW hit). When a single newest write buffer covers the entire
    /// range, slice its `ReadBuffer` zero-copy without allocating or copying.
    fn try_read_from_dirty(&mut self,sector:u64,sectors:u32)->Result<Option<ReadBuffer>,Error> {
        let count = sectors as usize;
        if count == 0 {
            return Ok(None);
        }
        let end = sector + u64::from(sectors);
        let req_len = count * SECTOR_BYTES;

        // Fast path: scan newest -> oldest for a single covering write buffer
        // with no newer overlapping write shadowing any part of [sector..end).
        let mut partial_newer = false;
        if let Some(w) = &mut self.fua_write {
            if ranges_overlap(sector, end, w.sector, w.end()) {
                if w.sector <= sector && w.end() >= end {
                    let off = (sector - w.sector) as usize * SECTOR_BYTES;
                    let data = w.bytes.slice(off..off + req_len)?;
                    self.read.shared = self.read.shared.saturating_add(data.len() as u64);
                    return Ok(Some(data));
                }
                partial_newer = true;
            }
        }
        if !partial_newer {
            for w in self.pending_writes.iter_mut().rev() {
                if ranges_overlap(sector, end, w.sector, w.end()) {
                    if w.sector <= sector && w.end() >= end {
                        let off = (sector - w.sector) as usize * SECTOR_BYTES;
                        let data = w.bytes.slice(off..off + req_len)?;
                        self.read.shared = self.read.shared.saturating_add(data.len() as u64);
                        return Ok(Some(data));
                    }
                    partial_newer = true;
                    break;
                }
            }
        }
        if !partial_newer {
            for w in self.dirty.iter_mut().rev() {
                if ranges_overlap(sector, end, w.sector, w.end()) {
                    if w.sector <= sector && w.end() >= end {
                        let off = (sector - w.sector) as usize * SECTOR_BYTES;
                        let data = w.bytes.slice(off..off + req_len)?;
                        self.read.shared = self.read.shared.saturating_add(data.len() as u64);
                        return Ok(Some(data));
                    }
                    partial_newer = true;
                    break;
                }
            }
        }
        if !partial_newer {
            // In-flight writes are pairwise non-overlapping.
            for w in &mut self.in_flight_writes {
                if ranges_overlap(sector, end, w.sector, w.end()) {
                    if w.sector <= sector && w.end() >= end {
                        let off = (sector - w.sector) as usize * SECTOR_BYTES;
                        let data = w.bytes.slice(off..off + req_len)?;
                        self.read.shared = self.read.shared.saturating_add(data.len() as u64);
                        return Ok(Some(data));
                    }
                    break;
                }
            }
        }

        if count > MAX_COVERAGE_SECTORS {
            return Ok(None);
        }
        let mut covered = [0u64; MAX_COVERAGE_SECTORS / 64];
        let mut mark = |w_start: u64, w_end: u64| {
            let a = w_start.max(sector);
            let b = w_end.min(end);
            for s in a..b {
                let idx = (s - sector) as usize;
                covered[idx / 64] |= 1u64 << (idx % 64);
            }
        };
        for w in &self.in_flight_writes { mark(w.sector, w.end()); }
        for w in &self.dirty { mark(w.sector, w.end()); }
        for w in &self.pending_writes { mark(w.sector, w.end()); }
        if let Some(w) = &self.fua_write { mark(w.sector, w.end()); }

        let full_words = count / 64;
        let rem_bits = count % 64;
        for &word in &covered[..full_words] {
            if word != u64::MAX { return Ok(None); }
        }
        if rem_bits != 0 && covered[full_words] != (1u64 << rem_bits) - 1 {
            return Ok(None);
        }

        let mut out = Vec::new();
        out.try_reserve_exact(req_len).map_err(|_| Error::Resources)?;
        if out.capacity() > req_len { return Err(Error::Resources); }
        out.resize(req_len, 0);

        let overlay = |out: &mut [u8], w_start: u64, w_bytes: &[u8]| {
            let w_end = w_start + (w_bytes.len() / SECTOR_BYTES) as u64;
            let a = w_start.max(sector);
            let b = w_end.min(end);
            if a < b {
                let dst_off = (a - sector) as usize * SECTOR_BYTES;
                let src_off = (a - w_start) as usize * SECTOR_BYTES;
                let n = (b - a) as usize * SECTOR_BYTES;
                out[dst_off..dst_off + n].copy_from_slice(&w_bytes[src_off..src_off + n]);
            }
        };
        for w in &self.in_flight_writes { overlay(&mut out, w.sector, &w.bytes); }
        for w in &self.dirty { overlay(&mut out, w.sector, &w.bytes); }
        for w in &self.pending_writes { overlay(&mut out, w.sector, &w.bytes); }
        if let Some(w) = &self.fua_write { overlay(&mut out, w.sector, &w.bytes); }
        Ok(Some(out.into()))
    }

    fn can_accept_pending_write(&self)->bool {
        let Some(w) = self.pending_writes.front() else { return false };
        if self.dirty.back().is_some_and(|old| old.sector == w.sector && old.bytes.len() == w.bytes.len() && old.class == w.class) {
            return true;
        }
        self.bytes + w.bytes.len() <= self.limit && self.dirty.len() < MAX_DIRTY_RANGES
    }

    fn try_accept_pending_write(&mut self)->Option<Completion> {
        if !self.can_accept_pending_write() {
            return None;
        }
        let w = self.pending_writes.pop_front().unwrap();
        let sector = w.sector;
        let sectors = (w.bytes.len() / SECTOR_BYTES) as u32;
        if self.dirty.back().is_some_and(|old| old.sector == sector && old.bytes.len() == w.bytes.len() && old.class == w.class) {
            *self.dirty.back_mut().unwrap() = w;
            self.stats.coalesced = self.stats.coalesced.saturating_add(1);
        } else {
            self.bytes += w.bytes.len();
            self.stats.peak_dirty_bytes = self.stats.peak_dirty_bytes.max(self.bytes);
            self.dirty.push_back(w);
        }
        Some(Completion::Write { sector, sectors })
    }

    fn needs_drain(&self)->bool {
        !self.dirty.is_empty() && (
            self.flush_pending
            || (!self.pending_writes.is_empty() && !self.can_accept_pending_write())
            || self.bytes >= 1024 * 1024
            || self.fua_write.as_ref().is_some_and(|f| !f.submitted)
            || self.reads.iter().any(|r| r.wait_dirty)
        )
    }

    /// Submit contiguous same-class dirty runs (merged up to `max_transfer_sectors`)
    /// to the underlying device while respecting WAR and WAW hazards.
    fn drain(&mut self)->Result<usize,Error>{
        let mut submitted = 0usize;
        let max_bytes = self.device.max_transfer_sectors() as usize * SECTOR_BYTES;
        let depth_cap = self.device.queue_depth().min(MAX_DIRTY_RANGES);
        while !self.dirty.is_empty() && self.in_flight_writes.len() < depth_cap {
            if self.flush_in_flight { break; }
            let first = &self.dirty[0];
            if self.in_flight_writes.iter().any(|f| ranges_overlap(first.sector, first.end(), f.sector, f.end()))
                || self.active_read_overlap(first.sector, first.end())
            {
                break;
            }
            let base_sector = first.sector;
            let class = first.class;
            let first_direct = first.bytes.is_page_backed() && first.bytes.len() >= 64 * 1024;
            let mut merged_end = first.end();
            let mut merged_bytes = first.bytes.len();
            let mut run_len = 1usize;
            if !first_direct {
                while run_len < self.dirty.len() {
                    let next = &self.dirty[run_len];
                    if next.class != class
                        || next.sector != merged_end
                        || merged_bytes + next.bytes.len() > max_bytes
                        || (next.bytes.is_page_backed() && next.bytes.len() >= 64 * 1024)
                    {
                        break;
                    }
                    if self.in_flight_writes.iter().any(|f| ranges_overlap(next.sector, next.end(), f.sector, f.end()))
                        || self.active_read_overlap(next.sector, next.end())
                    {
                        break;
                    }
                    merged_end = next.end();
                    merged_bytes += next.bytes.len();
                    run_len += 1;
                }
            }

            let merged_rb: Option<ReadBuffer> = if run_len == 1 {
                None
            } else {
                let mut buf = Vec::new();
                if buf.try_reserve_exact(merged_bytes).is_err() || buf.capacity() > merged_bytes {
                    // Fall back to submitting the first entry unmerged on OOM.
                    run_len = 1;
                    merged_bytes = self.dirty[0].bytes.len();
                    None
                } else {
                    for w in self.dirty.iter().take(run_len) {
                        buf.extend_from_slice(&w.bytes);
                    }
                    Some(buf.into())
                }
            };

            let send_rb = match &merged_rb {
                Some(rb) => rb.clone(),
                None => self.dirty[0].bytes.clone(),
            };
            let is_direct_write = send_rb.is_page_backed();
            self.device.set_io_class(class);
            match self.device.try_write_buffer(base_sector, send_rb) {
                Ok(()) => {}
                Err(Error::Busy) => break,
                Err(err) => return Err(err),
            }
            if is_direct_write {
                self.stats.direct_dma_writes = self.stats.direct_dma_writes.saturating_add(1);
            }
            let flight_bytes: ReadBuffer = if let Some(rb) = merged_rb {
                for _ in 0..run_len {
                    let _ = self.dirty.pop_front();
                }
                rb
            } else {
                self.dirty.pop_front().unwrap().bytes
            };
            self.in_flight_writes.push(InFlightWrite {
                sector: base_sector,
                sectors: (merged_bytes / SECTOR_BYTES) as u32,
                bytes: flight_bytes,
            });
            self.stats.device_writes = self.stats.device_writes.saturating_add(1);
            self.stats.device_write_bytes = self.stats.device_write_bytes.saturating_add(merged_bytes as u64);
            self.stats.merged_writes = self.stats.merged_writes.saturating_add((run_len - 1) as u64);
            self.stats.peak_device_writes = self.stats.peak_device_writes.max(self.in_flight_writes.len());
            submitted += 1;
        }
        Ok(submitted)
    }

    fn submit_fua_if_ready(&mut self)->Result<bool,Error> {
        let Some(fua) = self.fua_write.as_ref() else { return Ok(false); };
        if fua.submitted || self.flush_in_flight {
            return Ok(false);
        }
        let (start, end) = (fua.sector, fua.end());
        let overlap_dirty = self.dirty.iter().any(|w| ranges_overlap(start, end, w.sector, w.end()))
            || self.in_flight_writes.iter().any(|w| ranges_overlap(start, end, w.sector, w.end()))
            || self.active_read_overlap(start, end);
        if overlap_dirty {
            return Ok(false);
        }
        let class = fua.class;
        self.device.set_io_class(class);
        let fua = self.fua_write.as_mut().unwrap();
        match self.device.try_write_fua(fua.sector, &fua.bytes) {
            Ok(()) => {
                fua.submitted = true;
                self.stats.device_writes = self.stats.device_writes.saturating_add(1);
                self.stats.device_write_bytes = self.stats.device_write_bytes.saturating_add(fua.bytes.len() as u64);
                Ok(true)
            }
            Err(Error::Busy) => Ok(false),
            Err(err) => Err(err),
        }
    }

    fn submit_flush_if_ready(&mut self)->Result<bool,Error> {
        if !self.flush_pending || self.flush_in_flight
            || !self.dirty.is_empty()
            || !self.in_flight_writes.is_empty()
            || self.fua_write.is_some()
        {
            return Ok(false);
        }
        self.device.set_io_class(IoClass::Sync);
        match self.device.try_flush() {
            Ok(()) => {
                self.flush_in_flight = true;
                Ok(true)
            }
            Err(Error::Busy) => Ok(false),
            Err(err) => Err(err),
        }
    }

    fn submit_reads(&mut self)->Result<usize,Error> {
        let mut submitted = 0usize;
        let mut in_flight = self.reads.iter().filter(|r| r.submitted && r.ready.is_none()).count();
        let dev_depth = self.device.read_queue_depth().max(1);
        for i in 0..self.reads.len() {
            if self.reads[i].submitted || self.reads[i].ready.is_some() {
                continue;
            }
            if self.reads[i].wait_dirty {
                let (s, e) = (self.reads[i].sector, self.reads[i].end());
                if self.write_overlap(s, e) {
                    continue;
                }
                let sectors = self.reads[i].sectors;
                if let Some(hit) = self.read.get(s, sectors)? {
                    let r = &mut self.reads[i];
                    r.wait_dirty = false;
                    r.ready = Some(hit);
                    continue;
                }
                let (io_sector, io_sectors, assembly) = self.read.partial(s, sectors)?;
                let r = &mut self.reads[i];
                if io_sectors == 0 {
                    r.wait_dirty = false;
                    r.ready = assembly.map(Into::into);
                    continue;
                }
                r.io_sector = io_sector;
                r.io_sectors = io_sectors;
                if assembly.is_some() {
                    r.dma_target = None;
                }
                r.assembly = assembly;
                r.wait_dirty = false;
            }
            if in_flight >= dev_depth {
                break;
            }
            let class = self.reads[i].class;
            let io_sector = self.reads[i].io_sector;
            let io_sectors = self.reads[i].io_sectors;
            self.device.set_io_class(class);
            if self.reads[i].dma_target.is_none()
                && self.reads[i].assembly.is_none()
                && io_sectors % 8 == 0
                && self.device.supports_direct_read()
            {
                if let Some(alloc) = self.direct_alloc {
                    self.reads[i].dma_target = alloc(io_sectors);
                }
            }
            if let Some(dst) = self.reads[i].dma_target.take() {
                match self.device.try_read_into(io_sector, dst) {
                    Ok(()) => {
                        let bytes = u64::from(io_sectors) * SECTOR_BYTES as u64;
                        self.reads[i].submitted = true;
                        self.stats.device_reads = self.stats.device_reads.saturating_add(1);
                        self.stats.device_read_bytes = self.stats.device_read_bytes.saturating_add(bytes);
                        self.stats.direct_dma_reads = self.stats.direct_dma_reads.saturating_add(1);
                        self.stats.direct_dma_read_bytes = self.stats.direct_dma_read_bytes.saturating_add(bytes);
                        submitted += 1;
                        in_flight += 1;
                        continue;
                    }
                    Err(Error::Busy) => break,
                    Err(Error::Unsupported) => {
                        // Fall through to standard transport read below.
                    }
                    Err(e) => return Err(e),
                }
            }
            match self.device.try_read(io_sector, io_sectors) {
                Ok(()) => {
                    self.reads[i].submitted = true;
                    self.stats.device_reads = self.stats.device_reads.saturating_add(1);
                    self.stats.device_read_bytes = self.stats.device_read_bytes.saturating_add(u64::from(io_sectors) * SECTOR_BYTES as u64);
                    submitted += 1;
                    in_flight += 1;
                }
                Err(Error::Busy) => break,
                Err(e) => return Err(e),
            }
        }
        self.stats.peak_device_reads = self.stats.peak_device_reads.max(in_flight);
        Ok(submitted)
    }

    fn device_has_in_flight(&self)->bool {
        self.flush_in_flight
            || !self.in_flight_writes.is_empty()
            || self.fua_write.as_ref().is_some_and(|f| f.submitted)
            || self.reads.iter().any(|r| r.submitted && r.ready.is_none())
    }

    fn has_runnable_software_work(&self)->bool {
        if self.can_accept_pending_write()
            || self.reads.iter().any(|r| r.ready.is_some())
        {
            return true;
        }
        if self.reads.iter().any(|r| {
            !r.submitted && r.ready.is_none()
                && (!r.wait_dirty || !self.write_overlap(r.sector, r.end()))
        }) {
            return true;
        }
        if self.needs_drain()
            && !self.flush_in_flight
            && self.in_flight_writes.len() < self.device.queue_depth().min(MAX_DIRTY_RANGES)
        {
            let first = &self.dirty[0];
            if !self.in_flight_writes.iter().any(|f| ranges_overlap(first.sector, first.end(), f.sector, f.end()))
                && !self.active_read_overlap(first.sector, first.end())
            {
                return true;
            }
        }
        if let Some(fua) = &self.fua_write {
            if !fua.submitted
                && !self.flush_in_flight
                && !self.dirty.iter().any(|w| ranges_overlap(fua.sector, fua.end(), w.sector, w.end()))
                && !self.in_flight_writes.iter().any(|w| ranges_overlap(fua.sector, fua.end(), w.sector, w.end()))
                && !self.active_read_overlap(fua.sector, fua.end())
            {
                return true;
            }
        }
        if self.flush_pending
            && !self.flush_in_flight
            && self.dirty.is_empty()
            && self.in_flight_writes.is_empty()
            && self.fua_write.is_none()
        {
            return true;
        }
        false
    }

    fn poll_inner(&mut self)->Result<Option<Completion>,Error> {
        // 1. Accept pending write immediately if dirty budget allows. Keep
        //    pending reads progressing concurrently and only trigger `drain()`
        //    once `needs_drain()` is met (flush, 1 MiB threshold, or dirty full),
        //    so batched contiguous writes merge into larger device commands.
        if let Some(done) = self.try_accept_pending_write() {
            let _ = self.submit_reads()?;
            if self.needs_drain() {
                let _ = self.drain()?;
            }
            return Ok(Some(done));
        }
        // 2. Drive submissions concurrently: reads, dirty drains, FUA, flush.
        let _ = self.submit_reads()?;
        if self.needs_drain() {
            let _ = self.drain()?;
        }
        let _ = self.submit_fua_if_ready()?;
        let _ = self.submit_flush_if_ready()?;

        // 3. Return any already-ready read completion immediately.
        if let Some(index) = self.reads.iter().position(|r| r.ready.is_some()) {
            let r = self.reads.remove(index).ok_or(Error::Device)?;
            return Ok(Some(Completion::Read {
                sector: r.sector,
                data: r.ready.ok_or(Error::Device)?,
            }));
        }

        // 4. Poll the underlying device once when hardware work is in flight.
        if !self.device_has_in_flight() {
            return Ok(None);
        }
        let Some(done) = self.device.poll()? else {
            return Ok(None);
        };
        match done {
            Completion::Read { sector, mut data } => {
                let index = self
                    .reads
                    .iter()
                    .position(|r| r.submitted && r.ready.is_none() && r.io_sector == sector)
                    .ok_or(Error::Device)?;
                if data.len() != self.reads[index].io_sectors as usize * SECTOR_BYTES {
                    return Err(Error::Device);
                }
                let io_end = sector + u64::from(self.reads[index].io_sectors);
                // Keep small/metadata reads (<= 128 KiB) and all Speculative
                // readahead chunks (consumed by the next Demand read) in Clean;
                // large cold Demand reads (> 128 KiB) already land in the upper
                // page cache (`file_cache`) and would otherwise evict metadata.
                const CLEAN_MAX_STREAM_BYTES: usize = 128 * 1024;
                let keep_clean = self.reads[index].class == IoClass::Speculative
                    || data.len() <= CLEAN_MAX_STREAM_BYTES;
                if keep_clean && !self.write_overlap(sector, io_end) {
                    let adopted = self.read.insert(sector, &mut data);
                    self.stats.cache_adopted_bytes = self.stats.cache_adopted_bytes.saturating_add(adopted);
                    self.stats.peak_clean_bytes = self.stats.peak_clean_bytes.max(self.read.bytes);
                }
                let mut r = self.reads.remove(index).ok_or(Error::Device)?;
                let out = if let Some(mut assembly) = r.assembly.take() {
                    let offset = (sector - r.sector) as usize * SECTOR_BYTES;
                    assembly[offset..offset + data.len()].copy_from_slice(&data);
                    self.read.assembled = self.read.assembled.saturating_add(assembly.len() as u64);
                    assembly.into()
                } else {
                    data
                };
                Ok(Some(Completion::Read { sector: r.sector, data: out }))
            }
            Completion::Write { sector, sectors } => {
                if self.fua_write.as_ref().is_some_and(|f| f.submitted && f.sector == sector && f.sectors() == sectors) {
                    self.fua_write = None;
                    return Ok(Some(Completion::Write { sector, sectors }));
                }
                let index = self
                    .in_flight_writes
                    .iter()
                    .position(|w| w.sector == sector && w.sectors == sectors)
                    .ok_or(Error::Device)?;
                let mut w = self.in_flight_writes.swap_remove(index);
                self.bytes -= w.bytes.len();
                // Write-allocate: retain small/metadata completed writes (<= 64 KiB)
                // in the clean block cache so post-checkpoint metadata reads hit RAM
                // instead of issuing cold NVMe reads.
                if w.bytes.len() <= 64 * 1024 && !self.write_overlap(w.sector, w.end()) {
                    self.read.insert(w.sector, &mut w.bytes);
                    self.stats.peak_clean_bytes = self.stats.peak_clean_bytes.max(self.read.bytes);
                }
                // Progress dependent software work immediately on write completion.
                if let Some(accepted) = self.try_accept_pending_write() {
                    let _ = self.submit_reads()?;
                    if self.needs_drain() {
                        let _ = self.drain()?;
                    }
                    let _ = self.submit_fua_if_ready()?;
                    let _ = self.submit_flush_if_ready()?;
                    return Ok(Some(accepted));
                }
                let _ = self.submit_reads()?;
                if self.needs_drain() {
                    let _ = self.drain()?;
                }
                let _ = self.submit_fua_if_ready()?;
                let _ = self.submit_flush_if_ready()?;
                Ok(None)
            }
            Completion::Flush => {
                if !self.flush_in_flight {
                    return Err(Error::Device);
                }
                self.flush_in_flight = false;
                self.flush_pending = false;
                self.stats.flushes = self.stats.flushes.saturating_add(1);
                Ok(Some(Completion::Flush))
            }
        }
    }
    fn enqueue_read(&mut self,sector:u64,sectors:u32,dma_target:Option<DmaPageSpan>)->Result<(),Error>{
        self.check_bounds(sector,sectors)?;
        if self.reads.len()>=self.read_queue_depth(){return Err(Error::Busy)}
        let end=sector+u64::from(sectors);
        if self.reads.iter().any(|r| ranges_overlap(sector,end,r.sector,r.end())){return Err(Error::Busy)}
        // A pending/FUA write range remains busy until its completion is acquired.
        if self.pending_writes.iter().any(|w| ranges_overlap(sector,end,w.sector,w.end()))
            || self.fua_write.as_ref().is_some_and(|f| ranges_overlap(sector,end,f.sector,f.end()))
        {
            return Err(Error::Busy);
        }
        self.reads.try_reserve(1).map_err(|_|Error::Resources)?;
        let class = self.current_class;
        if self.write_overlap(sector, end) {
            // Serve directly from covering dirty/in-flight buffers when possible (RAW hit).
            if let Some(dirty_hit) = self.try_read_from_dirty(sector, sectors)? {
                self.stats.read_hits = self.stats.read_hits.saturating_add(1);
                self.stats.cache_hit_bytes = self.stats.cache_hit_bytes.saturating_add(u64::from(sectors) * SECTOR_BYTES as u64);
                self.reads.push_back(Read {
                    sector, sectors, class, wait_dirty: false, submitted: false,
                    ready: Some(dirty_hit), io_sector: sector, io_sectors: sectors, assembly: None,
                    dma_target: None,
                });
                return Ok(());
            }
            // Partial overlap with dirty/in-flight write: wait only for those
            // writes to complete without blocking unrelated concurrent reads.
            self.reads.push_back(Read {
                sector, sectors, class, wait_dirty: true, submitted: false,
                ready: None, io_sector: sector, io_sectors: sectors, assembly: None,
                dma_target,
            });
            return Ok(());
        }
        let ready=self.read.get(sector,sectors)?;
        if ready.is_some(){
            self.stats.read_hits=self.stats.read_hits.saturating_add(1);
            self.stats.cache_hit_bytes=self.stats.cache_hit_bytes.saturating_add(u64::from(sectors)*SECTOR_BYTES as u64);
        }
        let (io_sector,io_sectors,assembly)=if ready.is_none(){self.read.partial(sector,sectors)?}else{(sector,sectors,None)};
        let dma_target = if ready.is_none() && assembly.is_none() { dma_target } else { None };
        self.reads.push_back(Read{
            sector,sectors,class,wait_dirty:false,submitted:false,ready,io_sector,io_sectors,assembly,
            dma_target,
        });
        Ok(())
    }
}

impl<D:BlockDevice> BlockDevice for Cache<D> {
    fn geometry(&self)->Geometry{self.device.geometry()}
    fn queue_depth(&self)->usize{self.device.queue_depth().clamp(1,128)}
    fn read_queue_depth(&self)->usize{self.device.read_queue_depth().clamp(1,MAX_READ_REQUESTS)}
    fn max_transfer_sectors(&self)->u32{self.device.max_transfer_sectors()}
    fn supports_flush(&self)->bool{self.device.supports_flush()}
    fn supports_fua(&self)->bool{self.device.supports_fua()}
    fn supports_direct_read(&self)->bool{self.device.supports_direct_read()}
    fn set_io_class(&mut self,class:IoClass){
        self.current_class=class;
        self.device.set_io_class(class);
    }
    fn begin_submit_batch(&mut self){
        self.device.begin_submit_batch();
    }
    fn commit_submissions(&mut self)->Result<(),Error>{
        if let Some(e)=self.failure{return Err(e)}
        if let Err(e)=self.device.commit_submissions(){self.failure=Some(e);return Err(e)}
        Ok(())
    }

    fn try_read(&mut self,sector:u64,sectors:u32)->Result<(),Error>{
        self.enqueue_read(sector,sectors,None)
    }

    fn try_read_into(&mut self,sector:u64,dst:DmaPageSpan)->Result<(),Error>{
        if let Some(e)=self.failure{return Err(e)}
        if !self.device.supports_direct_read(){return Err(Error::Unsupported)}
        let sectors=dst.sectors();
        self.enqueue_read(sector,sectors,Some(dst))
    }

    fn try_write(&mut self,sector:u64,data:&[u8])->Result<(),Error>{
        if data.is_empty() || data.len()%SECTOR_BYTES!=0{return Err(Error::Bounds)}
        let sectors=u32::try_from(data.len()/SECTOR_BYTES).map_err(|_|Error::Bounds)?;
        self.check_bounds(sector,sectors)?;
        if self.geometry().read_only{return Err(Error::ReadOnly)}
        if self.fua_write.is_some() || self.flush_pending || self.pending_writes.len() >= self.queue_depth() {
            return Err(Error::Busy);
        }
        let end=sector+u64::from(sectors);
        // WAW/WAR: hold off a write overlapping a pending write or active read.
        if self.pending_writes.iter().any(|w| ranges_overlap(sector,end,w.sector,w.end()))
            || self.active_read_overlap(sector,end)
        {
            return Err(Error::Busy);
        }
        self.pending_writes.try_reserve(1).map_err(|_|Error::Resources)?;
        let bytes=copy(data)?.into();
        self.read.invalidate(sector,end);
        self.pending_writes.push_back(Write{sector,bytes,class:self.current_class});
        Ok(())
    }

    fn try_write_buffer(&mut self,sector:u64,data:ReadBuffer)->Result<(),Error>{
        if data.is_empty() || data.len()%SECTOR_BYTES!=0{return Err(Error::Bounds)}
        let sectors=u32::try_from(data.len()/SECTOR_BYTES).map_err(|_|Error::Bounds)?;
        self.check_bounds(sector,sectors)?;
        if self.geometry().read_only{return Err(Error::ReadOnly)}
        if self.fua_write.is_some() || self.flush_pending || self.pending_writes.len() >= self.queue_depth() {
            return Err(Error::Busy);
        }
        let end=sector+u64::from(sectors);
        if self.pending_writes.iter().any(|w| ranges_overlap(sector,end,w.sector,w.end()))
            || self.active_read_overlap(sector,end)
        {
            return Err(Error::Busy);
        }
        self.pending_writes.try_reserve(1).map_err(|_|Error::Resources)?;
        self.read.invalidate(sector,end);
        self.pending_writes.push_back(Write{sector,bytes:data,class:self.current_class});
        Ok(())
    }

    fn try_write_fua(&mut self,sector:u64,data:&[u8])->Result<(),Error>{
        if let Some(e)=self.failure{return Err(e)}
        if !self.device.supports_fua(){return Err(Error::Unsupported)}
        if data.is_empty() || data.len()%SECTOR_BYTES!=0{return Err(Error::Bounds)}
        let sectors=u32::try_from(data.len()/SECTOR_BYTES).map_err(|_|Error::Bounds)?;
        self.check_bounds(sector,sectors)?;
        if self.geometry().read_only{return Err(Error::ReadOnly)}
        if self.has_write_op_active(){return Err(Error::Busy)}
        let end=sector+u64::from(sectors);
        if self.active_read_overlap(sector,end){return Err(Error::Busy)}
        let bytes=copy(data)?.into();
        self.read.invalidate(sector,end);
        self.fua_write=Some(FuaWrite{sector,bytes,class:self.current_class,submitted:false});
        Ok(())
    }

    fn try_flush(&mut self)->Result<(),Error>{
        if let Some(e)=self.failure{return Err(e)}
        if self.has_write_op_active(){return Err(Error::Busy)}
        self.flush_pending=true;
        Ok(())
    }

    fn prepare_wait(&mut self)->Result<bool,Error>{
        if let Some(e)=self.failure{return Err(e)}
        if self.has_runnable_software_work() || !self.device_has_in_flight() {
            return Ok(true);
        }
        self.device.prepare_wait()
    }

    fn activate_interrupts(&mut self)->Result<(),Error>{
        if let Some(e)=self.failure{return Err(e)}
        if !self.reads.is_empty()
            || !self.dirty.is_empty()
            || !self.in_flight_writes.is_empty()
            || !self.pending_writes.is_empty()
            || self.fua_write.is_some()
            || self.flush_pending
            || self.flush_in_flight
        {
            return Err(Error::Busy);
        }
        self.device.activate_interrupts()
    }

    fn poll(&mut self)->Result<Option<Completion>,Error>{
        if let Some(e)=self.failure{return Err(e)}
        let result = self.poll_inner();
        if let Err(e) = result {
            if e != Error::Resources {
                self.failure = Some(e);
            }
        }
        result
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
    fn large_write_starts_draining_before_dirty_limit_or_flush() {
        #[derive(Debug)]
        struct MockDev {
            submitted_writes: usize,
        }
        impl BlockDevice for MockDev {
            fn geometry(&self) -> Geometry {
                Geometry { sectors: 65536, read_only: false }
            }
            fn queue_depth(&self) -> usize { 16 }
            fn max_transfer_sectors(&self) -> u32 { 2048 }
            fn supports_flush(&self) -> bool { true }
            fn try_read(&mut self, _s: u64, _n: u32) -> Result<(), Error> { Ok(()) }
            fn try_write(&mut self, _s: u64, _d: &[u8]) -> Result<(), Error> {
                self.submitted_writes += 1;
                Ok(())
            }
            fn try_flush(&mut self) -> Result<(), Error> { Ok(()) }
            fn poll(&mut self) -> Result<Option<Completion>, Error> { Ok(None) }
        }
        let mut cache = Cache::with_limits(MockDev { submitted_writes: 0 }, 8 * 1024 * 1024, 1024 * 1024).unwrap();
        let one_mib = alloc::vec![0x5au8; 1024 * 1024];
        cache.try_write(0, &one_mib).unwrap();
        let done = cache.poll().unwrap();
        assert_eq!(done, Some(Completion::Write { sector: 0, sectors: 2048 }));
        // Even though dirty budget is 8 MiB and no flush was requested, the 1 MiB
        // write must already be submitted to the underlying device to pipeline I/O.
        assert_eq!(cache.device.submitted_writes, 1);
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
        assert!(clean.meta_lru.is_empty() && clean.data_lru.is_empty());
    }
}
