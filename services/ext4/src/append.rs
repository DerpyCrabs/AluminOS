//! Single-owner, bounded journaled file write across initialized and sparse
//! ranges. Small writes (up to 8 data blocks) keep full-data journaling for
//! minimal barrier overhead; larger writes up to `MAX_WRITE_BYTES` use
//! `data=ordered` (coalesced multi-block data writes + flush barrier before
//! metadata-only JBD2 commit). Fragmented writes fall back cleanly down to
//! single-block extents, metadata allocation scans across all block groups,
//! and extent trees support out-of-order inserts and full splits across
//! depths 0..=5.
extern crate alloc;
use alloc::{collections::BTreeMap, vec::Vec};
use aluminos_block::{BlockDevice,Completion};
use core::ffi::{c_int,c_void};
use super::{ReadHandle,valid,aluminos_ext4_extent_step,aluminos_ext4_extent_limit};
use crate::{Error,Inode,ReservedRanges,OpenJournal,Commit,Committed,status};
use crate::journal::JournalBlock;
use crate::ledger::{Claim, Claims, validate_leaf};
use crate::owner::WriteBytes;
const SMALL_JOURNAL_DATA_BLOCKS:usize=8;
unsafe extern "C" {
    fn aluminos_ext4_extent_branch(root:*mut c_void,size:usize,old_leaf:*const c_void,old_length:usize,old_block:u64,leaf:*mut c_void,length:usize,new_block:u64,seed:u32,parent_key:u32,logical:u32,physical:u64,count:u32,valid:extern "C" fn(*mut c_void,u64,u32)->c_int,owner:*mut c_void)->c_int;
    fn aluminos_ext4_extent_grow_root(root:*mut c_void,size:usize,leaf:*mut c_void,length:usize,physical:u64,seed:u32,valid:extern "C" fn(*mut c_void,u64,u32)->c_int,owner:*mut c_void)->c_int;
    fn aluminos_ext4_extent_insert_any(bytes:*mut c_void,len:usize,parent:u32,limit:u64,seed:u32,logical:u32,physical:u64,count:u32,unwritten:c_int,valid:extern "C" fn(*mut c_void,u64,u32)->c_int,owner:*mut c_void,new_first_key:*mut u32,first_changed:*mut c_int)->c_int;
    fn aluminos_ext4_extent_rekey_index(bytes:*mut c_void,size:usize,depth:u32,parent_key:u32,limit:u64,seed:u32,child_block:u64,old_key:u32,new_key:u32,valid:extern "C" fn(*mut c_void,u64,u32)->c_int,owner:*mut c_void,first_changed:*mut c_int)->c_int;
    fn aluminos_ext4_extent_split_leaf(old_leaf:*mut c_void,old_size:usize,new_leaf:*mut c_void,new_size:usize,parent_key:u32,limit:u64,seed:u32,logical:u32,physical:u64,count:u32,unwritten:c_int,valid:extern "C" fn(*mut c_void,u64,u32)->c_int,owner:*mut c_void,right_first_key:*mut u32,left_first_key:*mut u32,left_first_changed:*mut c_int)->c_int;
    fn aluminos_ext4_extent_insert_index(bytes:*mut c_void,size:usize,depth:u32,parent_key:u32,limit:u64,seed:u32,key:u32,child_block:u64,valid:extern "C" fn(*mut c_void,u64,u32)->c_int,owner:*mut c_void,first_changed:*mut c_int)->c_int;
    fn aluminos_ext4_extent_split_index(old_idx:*mut c_void,old_size:usize,new_idx:*mut c_void,new_size:usize,depth:u32,parent_key:u32,limit:u64,seed:u32,key:u32,child_block:u64,valid:extern "C" fn(*mut c_void,u64,u32)->c_int,owner:*mut c_void,right_first_key:*mut u32,left_first_key:*mut u32,left_first_changed:*mut c_int)->c_int;
    fn aluminos_ext4_layout(s:*const c_void,len:usize,capacity:u64,out:*mut u64)->c_int;
    fn aluminos_ext4_group_zones(s:*const c_void,len:usize,capacity:u64,group:u32,descriptor:*const c_void,out:*mut u64)->c_int;
    fn aluminos_ext4_bitmap_find(s:*const c_void,len:usize,capacity:u64,group:u32,descriptor:*const c_void,data:*const c_void,count:u32,valid:extern "C" fn(*mut c_void,u64,u32)->c_int,owner:*mut c_void,out:*mut u64)->c_int;
    fn aluminos_ext4_bitmap_init_uninit(s:*const c_void,len:usize,capacity:u64,group:u32,descriptor:*mut c_void,dlen:usize,data:*mut c_void,length:usize,valid:extern "C" fn(*mut c_void,u64,u32)->c_int,owner:*mut c_void)->c_int;
    fn aluminos_ext4_bitmap_change(s:*mut c_void,len:usize,capacity:u64,group:u32,descriptor:*mut c_void,dlen:usize,data:*mut c_void,length:usize,first:u32,count:u32,allocate:c_int,valid:extern "C" fn(*mut c_void,u64,u32)->c_int,owner:*mut c_void)->c_int;
    fn aluminos_ext4_inode_grow_many(s:*const c_void,len:usize,capacity:u64,number:u32,data:*mut c_void,length:usize,root:*const c_void,size:u64,allocated:u32,seconds:u64,ns:u32,valid:extern "C" fn(*mut c_void,u64,u32)->c_int,owner:*mut c_void)->c_int;
    fn aluminos_ext4_orphan_grow_many(s:*const c_void,len:usize,capacity:u64,number:u32,data:*mut c_void,length:usize,root:*const c_void,size:u64,allocated:u32,seconds:u64,ns:u32,valid:extern "C" fn(*mut c_void,u64,u32)->c_int,owner:*mut c_void)->c_int;
    fn aluminos_ext4_recovery_update(actual:*const c_void,staged:*const c_void,capacity:u64,out:*mut c_void)->c_int;
}
struct PathNode {
    block: Option<u64>,
    depth: u32,
    parent: u32,
    limit: u64,
    bytes: Vec<u8>,
}
struct DataRun {start_block:u64,bytes:WriteBytes}
impl DataRun {
    fn as_owned_mut(&mut self) -> Result<&mut Vec<u8>, Error> {
        if !matches!(self.bytes, WriteBytes::Owned(_)) {
            let owned = core::mem::take(&mut self.bytes).try_into_vec()?;
            self.bytes = WriteBytes::Owned(owned);
        }
        match &mut self.bytes {
            WriteBytes::Owned(v) => Ok(v),
            _ => unreachable!(),
        }
    }
}
fn overlaps_data(runs:&[DataRun],block:u64,count:u32)->bool {
    let Some(end)=block.checked_add(u64::from(count)) else {return true;};
    runs.iter().any(|run|{
        let run_end=run.start_block+(run.bytes.len()/4096) as u64;
        run.start_block<end&&block<run_end
    })
}
struct AllocationView<'a> {
    ranges:&'a ReservedRanges,
    nodes:&'a [u64],
    tail:Option<u64>,
    data_runs:&'a [DataRun],
    metadata:&'a [JournalBlock],
    meta_blocks:&'a [u64],
    pending_data:Option<(u64,u32)>,
}
extern "C" fn alloc_valid(owner:*mut c_void,block:u64,count:u32)->c_int {
    // SAFETY: the synchronous C calls below borrow this live context only.
    let view=unsafe{&*owner.cast::<AllocationView<'_>>()};
    let Some(end)=block.checked_add(u64::from(count)) else {return 0;};
    let pending_ok=view.pending_data.is_none_or(|(p,c)|{
        let Some(pe)=p.checked_add(u64::from(c)) else {return false;};
        end<=p||block>=pe
    });
    i32::from(
        view.ranges.permits_data(block,count)
        &&pending_ok
        &&view.tail.is_none_or(|n|n<block||n>=end)
        &&view.nodes.iter().all(|&n|n<block||n>=end)
        &&view.meta_blocks.iter().all(|&n|n<block||n>=end)
        &&!overlaps_data(view.data_runs,block,count)
        &&view.metadata.iter().all(|b|b.block<block||b.block>=end)
    )
}
pub(crate) struct BatchItem {
    pub(crate) inode: Inode,
    pub(crate) root_depth: u32,
    pub(crate) orphan: bool,
    pub(crate) runs: Vec<(u64, WriteBytes)>,
    pub(crate) target_size: u64,
}
const MAX_COALESCED_RUN_BYTES: usize = 1024 * 1024;

fn normalize_runs(runs: Vec<(u64, WriteBytes)>) -> Result<Vec<(u64, WriteBytes)>, Error> {
    if runs.len() <= 1 {
        return Ok(runs);
    }
    let sorted_non_overlapping = runs.windows(2).all(|w| {
        w[0].0
            .checked_add(w[0].1.len() as u64)
            .is_some_and(|end| end <= w[1].0)
    });
    if sorted_non_overlapping {
        return Ok(runs);
    }
    let mut map: BTreeMap<u64, WriteBytes> = BTreeMap::new();
    for (offset, data) in runs {
        let end = offset
            .checked_add(data.len() as u64)
            .ok_or(Error::Unsupported)?;
        let mut keys = Vec::new();
        let mut tentative_start = offset;
        let mut tentative_end = end;
        if let Some((&prev_start, prev_buf)) = map.range(..=offset).next_back() {
            let prev_end = prev_start.saturating_add(prev_buf.len() as u64);
            if prev_end > offset
                || (prev_end == offset
                    && tentative_end.saturating_sub(prev_start) <= MAX_COALESCED_RUN_BYTES as u64)
            {
                keys.push(prev_start);
                tentative_start = tentative_start.min(prev_start);
                tentative_end = tentative_end.max(prev_end);
            }
        }
        for (&k, next_buf) in map.range((offset.saturating_add(1))..=end) {
            let next_end = k.saturating_add(next_buf.len() as u64);
            if k < end
                || next_end.saturating_sub(tentative_start) <= MAX_COALESCED_RUN_BYTES as u64
            {
                keys.push(k);
                tentative_end = tentative_end.max(next_end);
            }
        }
        if keys.is_empty() {
            map.insert(offset, data);
            continue;
        }
        let mut merged_start = offset;
        let mut merged_end = end;
        let mut removed = Vec::new();
        removed
            .try_reserve_exact(keys.len())
            .map_err(|_| Error::Io(aluminos_block::Error::Resources))?;
        for k in keys {
            if let Some(buf) = map.remove(&k) {
                merged_start = merged_start.min(k);
                merged_end = merged_end.max(k.saturating_add(buf.len() as u64));
                removed.push((k, buf));
            }
        }
        let merged_len = usize::try_from(merged_end - merged_start).map_err(|_| Error::Unsupported)?;
        if merged_len > crate::MAX_WRITE_BYTES {
            return Err(Error::Unsupported);
        }
        let mut merged = Vec::new();
        merged
            .try_reserve_exact(merged_len)
            .map_err(|_| Error::Io(aluminos_block::Error::Resources))?;
        merged.resize(merged_len, 0);
        for (k, buf) in removed {
            let rel = (k - merged_start) as usize;
            merged[rel..rel + buf.len()].copy_from_slice(&buf);
        }
        let rel = (offset - merged_start) as usize;
        merged[rel..rel + data.len()].copy_from_slice(&data);
        map.insert(merged_start, WriteBytes::Owned(merged));
    }
    let mut out = Vec::new();
    out.try_reserve_exact(map.len())
        .map_err(|_| Error::Io(aluminos_block::Error::Resources))?;
    for pair in map {
        out.push(pair);
    }
    Ok(out)
}
pub struct Append<D:BlockDevice> {
    device:Option<D>,inode:Inode,ranges:ReservedRanges,input:WriteBytes,seconds:u64,ns:u32,
    stage:u8,expected:u64,capacity:u64,logical:u32,start:u64,gap:bool,target_size:u64,effective_size:u64,consumed:usize,tail:Option<u64>,root_depth:u32,depth:u32,parent:u32,limit:u64,
    nodes:Vec<u64>,path:Vec<PathNode>,leaf:Vec<u8>,leaf_block:Option<u64>,superpage:Vec<u8>,descriptor:Vec<u8>,prepared:Option<Vec<u8>>,metadata:Vec<JournalBlock>,allocation_count:u32,
    group:u32,group_hint:u32,groups_scanned:u32,last_allocated_group:Option<u32>,groups:u32,descriptor_block:Option<u64>,bitmap_block:u64,physical:u64,allocated:u32,total_allocated:u32,fragmented:bool,
    meta_needed:usize,meta_blocks:Vec<u64>,meta_group:u32,meta_groups_scanned:u32,meta_desc_block:Option<u64>,meta_desc:Vec<u8>,meta_bitmap_block:u64,
    current_orphan:bool,extra_runs:Vec<(u64,WriteBytes)>,extra_run_idx:usize,batch_extra_end:usize,remaining_items:Vec<BatchItem>,item_idx:usize,max_data_blocks:usize,
    journal:Option<(super::JournalLease,bool)>,durable_commit:bool,blocks:Vec<JournalBlock>,open:Option<OpenJournal<D>>,commit:Option<Commit<D>>,
    data_runs:Vec<DataRun>,data_block_count:usize,data_pending:Vec<(u64,u32)>,data_run_index:usize,data_run_offset:usize,data_depth:usize,data_max_blocks:usize,
}
fn owned(bytes:&[u8])->Result<Vec<u8>,Error> {
    let mut result=Vec::new();result.try_reserve_exact(bytes.len()).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;result.extend_from_slice(bytes);Ok(result)
}
impl<D:BlockDevice> ReadHandle<D> {
    /// Append at EOF, preserving an existing partial block. Small writes journal
    /// data and metadata together; larger writes up to `MAX_WRITE_BYTES` flush
    /// coalesced data runs before committing metadata. Unsupported layouts fail
    /// before issuing writes, never by leaking a separately committed allocation.
    pub fn append(self,input:&[u8],seconds:u64,ns:u32)->Result<Append<D>,Error> {
        let offset=self.len();self.grow_at(offset,input,seconds,ns)
    }
    /// Write that extends EOF, preserving crash consistency via journaled or
    /// ordered-data barriers.
    pub fn grow_at(self,offset:u64,input:&[u8],seconds:u64,ns:u32)->Result<Append<D>,Error> {
        if offset.checked_add(input.len() as u64).is_none_or(|end|end<=self.len()){return Err(Error::Unsupported)}
        self.write_allocating_at(offset,input,seconds,ns)
    }
    /// Existing initialized blocks and hole allocations commit together. Writes within EOF retain the existing size and untouched bytes.
    pub fn write_allocating_at(self,offset:u64,input:&[u8],seconds:u64,ns:u32)->Result<Append<D>,Error> {
        if self.failed||self.request.is_some()||self.reader.pending.is_some(){return Err(Error::State);}
        if input.is_empty()||input.len()>crate::MAX_WRITE_BYTES||seconds>0x7fffffff||ns>=1_000_000_000{return Err(Error::Unsupported);}
        let target_size=offset.checked_add(input.len() as u64).ok_or(Error::Unsupported)?.max(self.len());
        if target_size>u64::from(u32::MAX)*4096{return Err(Error::Unsupported);}
        let gap=offset>self.len();
        let logical=u32::try_from(if gap{self.len()/4096}else{offset/4096}).map_err(|_|Error::Unsupported)?;
        let r=self.reader;
        if r.device.geometry().read_only||!r.device.supports_flush(){return Err(Error::Unsupported);}
        let capacity=r.device.geometry().sectors.checked_mul(512).ok_or(Error::Corrupt)?;
        let mut nodes=Vec::new();nodes.try_reserve_exact(5).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
        let mut path=Vec::new();path.try_reserve_exact(5).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
        let mut meta_blocks=Vec::new();meta_blocks.try_reserve_exact(6).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
        let effective_size=r.inode.size;
        Ok(Append{device:Some(r.device),inode:r.inode,ranges:r.ranges,input:WriteBytes::Owned(owned(input)?),seconds,ns,stage:0,expected:0,capacity,logical,start:offset,gap,target_size,effective_size,consumed:0,tail:None,
            root_depth:r.root_depth,depth:r.root_depth,parent:0,limit:1u64<<32,nodes,path,leaf:Vec::new(),leaf_block:None,
            superpage:Vec::new(),descriptor:Vec::new(),prepared:None,metadata:Vec::new(),allocation_count:0,group:0,group_hint:0,groups_scanned:0,last_allocated_group:None,groups:0,descriptor_block:None,bitmap_block:0,physical:0,allocated:0,total_allocated:0,
            fragmented:false,meta_needed:0,meta_blocks,meta_group:0,meta_groups_scanned:0,meta_desc_block:None,meta_desc:Vec::new(),meta_bitmap_block:0,
            current_orphan:false,extra_runs:Vec::new(),extra_run_idx:0,batch_extra_end:0,remaining_items:Vec::new(),item_idx:0,max_data_blocks:crate::MAX_WRITE_BYTES/4096+2,
            journal:None,durable_commit:false,blocks:Vec::new(),open:None,commit:None,
            data_runs:Vec::new(),data_block_count:0,data_pending:Vec::new(),data_run_index:0,data_run_offset:0,data_depth:0,data_max_blocks:0})
    }
}
impl<D:BlockDevice> Append<D> {
    fn needs_gap(inode:&Inode,first_start:u64,first_len:usize,has_more_runs:bool,target_size:u64)->bool {
        first_start>inode.size
            ||(target_size>inode.size
                &&(has_more_runs||target_size>first_start.saturating_add(first_len as u64)))
    }
    /// Stage multi-run writes across one or more distinct regular inodes into
    /// a single JBD2 transaction (`1 FLUSH + 1 FUA` on NVMe, `2 FLUSH` non-FUA).
    pub(crate) fn write_group(
        device: D,
        ranges: ReservedRanges,
        mut items: Vec<BatchItem>,
        seconds: u64,
        ns: u32,
    ) -> Result<Self, Error> {
        if device.geometry().read_only || !device.supports_flush() {
            return Err(Error::Unsupported);
        }
        if items.is_empty() || items.len() > crate::MAX_GROUP_INODES || seconds > 0x7fffffff || ns >= 1_000_000_000 {
            return Err(Error::Unsupported);
        }
        let max_file_size = u64::from(u32::MAX) * 4096;
        let mut total_bytes = 0usize;
        let mut total_runs = 0usize;
        for i in 0..items.len() {
            for j in 0..i {
                if items[i].inode.number == items[j].inode.number {
                    return Err(Error::State);
                }
            }
            let item = &mut items[i];
            if item.runs.is_empty()
                || item.target_size > max_file_size
                || item.target_size < item.inode.size
                || item.inode.mode & 0xf000 != 0x8000
            {
                return Err(Error::Unsupported);
            }
            let mut max_end = item.inode.size;
            for (off, bytes) in &item.runs {
                if bytes.is_empty() {
                    return Err(Error::Unsupported);
                }
                let end = off.checked_add(bytes.len() as u64).ok_or(Error::Unsupported)?;
                if end > max_file_size {
                    return Err(Error::Unsupported);
                }
                max_end = max_end.max(end);
                total_bytes = total_bytes.checked_add(bytes.len()).ok_or(Error::Unsupported)?;
                if total_bytes > crate::MAX_WRITE_BYTES {
                    return Err(Error::Unsupported);
                }
            }
            item.target_size = item.target_size.max(max_end);
            let raw_runs = core::mem::take(&mut item.runs);
            item.runs = normalize_runs(raw_runs)?;
            total_runs = total_runs.saturating_add(item.runs.len());
        }
        if total_bytes == 0 {
            return Err(Error::Unsupported);
        }
        let capacity = device.geometry().sectors.checked_mul(512).ok_or(Error::Corrupt)?;
        let mut nodes = Vec::new();
        nodes.try_reserve_exact(5).map_err(|_| Error::Io(aluminos_block::Error::Resources))?;
        let mut path = Vec::new();
        path.try_reserve_exact(5).map_err(|_| Error::Io(aluminos_block::Error::Resources))?;
        let mut meta_blocks = Vec::new();
        meta_blocks.try_reserve_exact(6).map_err(|_| Error::Io(aluminos_block::Error::Resources))?;
        let mut first = items.remove(0);
        let (start, input) = first.runs.remove(0);
        let extra_runs = first.runs;
        let gap = Self::needs_gap(&first.inode, start, input.len(), !extra_runs.is_empty(), first.target_size);
        let logical = u32::try_from(if gap { first.inode.size / 4096 } else { start / 4096 })
            .map_err(|_| Error::Unsupported)?;
        let effective_size = first.inode.size;
        let max_data_blocks = (crate::MAX_WRITE_BYTES / 4096)
            .saturating_add((total_runs.saturating_mul(2).saturating_add(items.len()).saturating_add(2)).min(128));
        Ok(Append {
            device: Some(device),
            inode: first.inode,
            ranges,
            input,
            seconds,
            ns,
            stage: 0,
            expected: 0,
            capacity,
            logical,
            start,
            gap,
            target_size: first.target_size,
            effective_size,
            consumed: 0,
            tail: None,
            root_depth: first.root_depth,
            depth: first.root_depth,
            parent: 0,
            limit: 1u64 << 32,
            nodes,
            path,
            leaf: Vec::new(),
            leaf_block: None,
            superpage: Vec::new(),
            descriptor: Vec::new(),
            prepared: None,
            metadata: Vec::new(),
            allocation_count: 0,
            group: 0,
            group_hint: 0,
            groups_scanned: 0,
            last_allocated_group: None,
            groups: 0,
            descriptor_block: None,
            bitmap_block: 0,
            physical: 0,
            allocated: 0,
            total_allocated: 0,
            fragmented: false,
            meta_needed: 0,
            meta_blocks,
            meta_group: 0,
            meta_groups_scanned: 0,
            meta_desc_block: None,
            meta_desc: Vec::new(),
            meta_bitmap_block: 0,
            current_orphan: first.orphan,
            extra_runs,
            extra_run_idx: 0,
            batch_extra_end: 0,
            remaining_items: items,
            item_idx: 0,
            max_data_blocks,
            journal: None,
            durable_commit: true,
            blocks: Vec::new(),
            open: None,
            commit: None,
            data_runs: Vec::new(),
            data_block_count: 0,
            data_pending: Vec::new(),
            data_run_index: 0,
            data_run_offset: 0,
            data_depth: 0,
            data_max_blocks: 0,
        })
    }
    pub(crate) fn with_group_hint(mut self,hint:u32)->Self{self.group_hint=hint;self}
    pub(crate) fn allocated_group(&self)->Option<u32>{self.last_allocated_group}
    pub(crate) fn with_journal(mut self,journal:super::JournalLease,orphan:bool)->Self{self.current_orphan=orphan;self.journal=Some((journal,orphan));self}
    pub(crate) fn with_group_journal(mut self,journal:super::JournalLease)->Self{self.journal=Some((journal,self.current_orphan));self}
    pub(crate) fn take_journal(&mut self)->Option<super::JournalLease>{self.journal.take().map(|(j,_)|j)}
    fn staged_block_mut(data_runs:&mut [DataRun],block:u64)->Result<Option<&mut [u8]>,Error> {
        for run in data_runs {
            let blocks=(run.bytes.len()/4096) as u64;
            if block>=run.start_block&&block<run.start_block+blocks {
                let idx=(block-run.start_block) as usize;
                let vec=run.as_owned_mut()?;
                return Ok(Some(&mut vec[idx*4096..(idx+1)*4096]));
            }
        }
        Ok(None)
    }
    fn load_next_item(&mut self)->Result<(),Error> {
        let mut item=core::mem::replace(
            &mut self.remaining_items[self.item_idx],
            BatchItem{inode:self.inode.clone(),root_depth:0,orphan:false,runs:Vec::new(),target_size:0},
        );
        self.item_idx+=1;
        let (start,input)=item.runs.remove(0);
        let extra_runs=item.runs;
        let gap=Self::needs_gap(&item.inode,start,input.len(),!extra_runs.is_empty(),item.target_size);
        let logical=u32::try_from(if gap{item.inode.size/4096}else{start/4096}).map_err(|_|Error::Unsupported)?;
        self.inode=item.inode;
        self.current_orphan=item.orphan;
        self.effective_size=self.inode.size;
        self.target_size=item.target_size;
        self.start=start;
        self.input=input;
        self.extra_runs=extra_runs;
        self.extra_run_idx=0;
        self.batch_extra_end=0;
        self.consumed=0;
        self.gap=gap;
        self.logical=logical;
        self.tail=None;
        self.root_depth=item.root_depth;
        self.depth=item.root_depth;
        self.parent=0;
        self.limit=1u64<<32;
        self.nodes.clear();
        self.path.clear();
        self.leaf.clear();
        self.leaf_block=None;
        self.descriptor.clear();
        self.descriptor_block=None;
        self.meta_needed=0;
        self.meta_blocks.clear();
        self.meta_desc.clear();
        self.meta_desc_block=None;
        self.allocated=0;
        self.allocation_count=0;
        self.groups_scanned=0;
        self.fragmented=false;
        self.map(owned(&self.inode.root)?)
    }
    fn submit(&mut self,block:u64,stage:u8)->Result<(),Error> {
        if let Some(staged)=self.metadata.iter().find(|b|b.block==block){
            self.prepared=Some(owned(&staged.bytes)?);
        }else{self.device.as_mut().ok_or(Error::State)?.try_read(block*8,8).map_err(Error::Io)?;}
        self.expected=block*8;self.stage=stage;Ok(())
    }
    fn read(&mut self)->Result<Option<Vec<u8>>,Error> {
        if let Some(data)=self.prepared.take(){return Ok(Some(data))}
        let Some(done)=self.device.as_mut().ok_or(Error::State)?.poll().map_err(Error::Io)? else{return Ok(None);};
        let Completion::Read{sector,data}=done else{return Err(Error::Corrupt);};
        if sector!=self.expected||data.len()!=4096{return Err(Error::Corrupt);}
        Ok(Some(data.into_vec().map_err(Error::Io)?))
    }
    fn map(&mut self,data:Vec<u8>)->Result<(),Error> {
        let mut output=[0;3];let logical=self.logical;
        // SAFETY for all native calls in this owner: exact owned buffers,
        // disjoint mutable slices and live borrowed callback contexts; no C
        // routine retains pointers or issues I/O.
        let (kind, limit_rc, gap_limit_rc) = unsafe {
            let k = aluminos_ext4_extent_step(data.as_ptr().cast(),data.len(),self.root_depth,self.depth,self.parent,logical,self.inode.seed,valid,(&self.ranges as *const ReservedRanges).cast_mut().cast(),output.as_mut_ptr());
            let l = if k >= 0 { aluminos_ext4_extent_limit(data.as_ptr().cast(),data.len(),self.limit) } else { 0 };
            let g = if k >= 0 && l == 0 && self.gap {
                aluminos_ext4_extent_limit(data.as_ptr().cast(),data.len(),self.inode.size.div_ceil(4096).max(1).min(self.limit))
            } else { 0 };
            (k, l, g)
        };
        if kind<0{return status(kind);}
        status(limit_rc)?;
        // During a gap write, walk the old right edge first. Existing
        // preallocation beyond EOF needs conversion and must not be exposed.
        if self.gap&&gap_limit_rc!=0{return Err(Error::Unsupported)}
        if self.gap&&kind!=2{
            if kind==1&&self.inode.size%4096!=0{
                self.leaf=data;self.leaf_block=self.nodes.last().copied();self.tail=Some(output[0]);return self.submit(output[0],11)
            }
            if kind!=0{return Err(Error::Unsupported)}
            self.gap=false;self.logical=u32::try_from(self.start/4096).map_err(|_|Error::Unsupported)?;
            self.depth=self.root_depth;self.parent=0;self.limit=1u64<<32;self.nodes.clear();self.path.clear();
            return self.map(owned(&self.inode.root)?);
        }
        match kind {
            2=>{
                if self.depth==0||self.nodes.contains(&output[0]){return Err(Error::Corrupt);}
                let cur_block=if self.depth==self.root_depth{None}else{self.nodes.last().copied()};
                self.path.push(PathNode{block:cur_block,depth:self.depth,parent:self.parent,limit:self.limit,bytes:data});
                self.nodes.push(output[0]);self.depth-=1;self.parent=output[1] as u32;self.limit=self.limit.min(output[2]);
                self.submit(output[0],2)
            },
            0=>{
                let first_count=((self.start+self.consumed as u64)%4096+(self.input.len()-self.consumed) as u64).div_ceil(4096);
                let bound=output[2].min(self.limit);
                let avail=bound.checked_sub(u64::from(self.logical)).ok_or(Error::Corrupt)?;
                let mut count=first_count.min(avail);
                self.batch_extra_end=self.extra_run_idx;
                if self.consumed==0 && self.start%4096==0 && self.input.len()%4096==0 && first_count<=avail {
                    let mut cur_end=self.start.saturating_add(self.input.len() as u64);
                    let mut idx=self.extra_run_idx;
                    let batch_cap=avail.min(8192);
                    while idx<self.extra_runs.len() {
                        let (next_start,ref next_bytes)=self.extra_runs[idx];
                        if next_start!=cur_end || next_bytes.len()%4096!=0 {break;}
                        let next_blks=(next_bytes.len()/4096) as u64;
                        if count.saturating_add(next_blks)>batch_cap
                            || self.data_block_count.saturating_add((count+next_blks) as usize)>self.max_data_blocks
                        {
                            break;
                        }
                        count+=next_blks;
                        cur_end=cur_end.saturating_add(next_bytes.len() as u64);
                        idx+=1;
                    }
                    self.batch_extra_end=idx;
                }
                self.allocation_count=u32::try_from(count).map_err(|_|Error::Unsupported)?;
                if self.allocation_count==0{return Err(Error::Corrupt)}
                self.leaf=data;self.leaf_block=self.nodes.last().copied();
                self.group=if self.groups>0{self.group_hint%self.groups}else{0};self.groups_scanned=0;self.fragmented=false;
                self.stage=3;Ok(())
            },
            1=>{
                self.leaf=data;self.leaf_block=self.nodes.last().copied();
                let file_blocks=self.effective_size.div_ceil(4096);
                if u64::from(self.logical)>=file_blocks{return Err(Error::Unsupported)}
                let byte_off=((self.start+self.consumed as u64)%4096) as usize;
                let rem=self.input.len()-self.consumed;
                if byte_off==0&&rem>=4096 {
                    // Whole-block overwrite of an already validated extent needs no
                    // read-modify-write and consumes the contiguous run in one step.
                    let extent_end=output[1].checked_add(output[2]).ok_or(Error::Corrupt)?;
                    let extent_rem=extent_end.checked_sub(u64::from(self.logical)).ok_or(Error::Corrupt)?;
                    let remaining_file_blocks=file_blocks-u64::from(self.logical);
                    let full_blocks=(rem/4096) as u64;
                    let take=extent_rem.min(remaining_file_blocks).min(full_blocks);
                    let count=u32::try_from(take).map_err(|_|Error::Unsupported)?;
                    if count==0{return Err(Error::Corrupt);}
                    if !overlaps_data(&self.data_runs,output[0],count) {
                        self.push_data_run(output[0],count,0,count as usize*4096)?;
                    } else if let Some(dst)=Self::staged_block_mut(&mut self.data_runs,output[0])? {
                        dst.copy_from_slice(&self.input[self.consumed..self.consumed+4096]);
                        self.consumed+=4096;
                    } else {
                        self.push_data_run(output[0],1,0,4096)?;
                    }
                    self.stage=14;
                    Ok(())
                }else if let Some(dst)=Self::staged_block_mut(&mut self.data_runs,output[0])? {
                    let count=(4096-byte_off).min(rem);
                    dst[byte_off..byte_off+count].copy_from_slice(&self.input[self.consumed..self.consumed+count]);
                    self.consumed+=count;
                    self.stage=14;
                    Ok(())
                }else{
                    self.submit(output[0],10)
                }
            },
            3=>Err(Error::Unsupported), // unwritten allocation needs conversion
            _=>Err(Error::Corrupt),
        }
    }
    fn bitmap_read(&mut self)->Result<(),Error> {
        let Some(desc_page) = self.descriptor_block else { self.stage = 3; return Ok(()); };
        while self.groups_scanned < self.groups && 1 + u64::from(self.group) / 64 == desc_page {
            let offset = (self.group as usize % 64) * 64;
            let desc = &self.descriptor[offset..offset + 64];
            let mut zones = [0u64; 8];
            status(unsafe{aluminos_ext4_group_zones(self.superpage[1024..2048].as_ptr().cast(),1024,self.capacity,self.group,desc.as_ptr().cast(),zones.as_mut_ptr())})?;
            let free_blocks = u32::from(u16::from_le_bytes(desc[12..14].try_into().unwrap()))
                | (u32::from(u16::from_le_bytes(desc[44..46].try_into().unwrap())) << 16);
            if free_blocks < self.allocation_count {
                if free_blocks > 0 {
                    self.fragmented = true;
                }
                self.groups_scanned += 1;
                self.group = if self.group + 1 < self.groups { self.group + 1 } else { 0 };
                continue;
            }
            self.bitmap_block = zones[0];
            return self.submit(self.bitmap_block, 5);
        }
        self.stage = 3;
        Ok(())
    }
    fn push_data_block(&mut self,block:u64,bytes:&[u8])->Result<(),Error> {
        const MAX_DATA_RUN_BYTES: usize = 1024 * 1024;
        if bytes.len()!=4096||overlaps_data(&self.data_runs,block,1)||self.metadata.iter().any(|b|b.block==block){return Err(Error::Corrupt);}
        if self.data_block_count>=self.max_data_blocks{return Err(Error::Unsupported);}
        if let Some(last)=self.data_runs.last_mut().filter(|r|matches!(r.bytes,WriteBytes::Owned(_)) && r.start_block+(r.bytes.len()/4096) as u64==block && r.bytes.len()+4096<=MAX_DATA_RUN_BYTES) {
            let v=last.as_owned_mut()?;
            v.try_reserve(4096).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
            v.extend_from_slice(bytes);
        }else{
            let buf=owned(bytes)?;
            self.data_runs.try_reserve(1).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
            self.data_runs.push(DataRun{start_block:block,bytes:WriteBytes::Owned(buf)});
        }
        self.data_block_count+=1;
        Ok(())
    }
    fn push_data_run(&mut self,start_block:u64,count:u32,byte_offset:usize,input_len:usize)->Result<(),Error> {
        const MAX_DATA_RUN_BLOCKS: usize = 256; // 1 MiB cap avoids multi-MiB heap fragmentation
        if count==0{return Err(Error::Corrupt);}
        let blocks=count as usize;
        let total_bytes=blocks.checked_mul(4096).ok_or(Error::Unsupported)?;
        if byte_offset>total_bytes||input_len>total_bytes-byte_offset||input_len>self.input.len()-self.consumed{return Err(Error::Corrupt);}
        let end_block=start_block.checked_add(u64::from(count)).ok_or(Error::Corrupt)?;
        if overlaps_data(&self.data_runs,start_block,count)||self.metadata.iter().any(|b|b.block>=start_block&&b.block<end_block){return Err(Error::Corrupt);}
        if self.data_block_count.saturating_add(blocks)>self.max_data_blocks{return Err(Error::Unsupported);}
        let src_start = self.consumed;
        let mut blk_done = 0usize;
        while blk_done < blocks {
            let chunk_blks = (blocks - blk_done).min(MAX_DATA_RUN_BLOCKS);
            let chunk_bytes = chunk_blks * 4096;
            let chunk_start_byte = blk_done * 4096;
            let chunk_end_byte = chunk_start_byte + chunk_bytes;
            let cur_block = start_block + blk_done as u64;
            let copy_a = byte_offset.max(chunk_start_byte);
            let copy_b = (byte_offset + input_len).min(chunk_end_byte);
            if let Some(last) = self.data_runs.last_mut().filter(|r| {
                matches!(r.bytes, WriteBytes::Owned(_))
                    && r.start_block + (r.bytes.len() / 4096) as u64 == cur_block
                    && r.bytes.len() + chunk_bytes <= MAX_DATA_RUN_BLOCKS * 4096
            }) {
                let v = last.as_owned_mut()?;
                let base = v.len();
                v.try_reserve(chunk_bytes).map_err(|_| Error::Io(aluminos_block::Error::Resources))?;
                v.resize(base + chunk_bytes, 0);
                if copy_a < copy_b {
                    let s0 = src_start + (copy_a - byte_offset);
                    let s1 = src_start + (copy_b - byte_offset);
                    let d0 = base + (copy_a - chunk_start_byte);
                    v[d0..d0 + (copy_b - copy_a)].copy_from_slice(&self.input[s0..s1]);
                }
            } else if blk_done == 0
                && chunk_blks == blocks
                && byte_offset == 0
                && input_len == chunk_bytes
                && self.consumed == 0
                && self.input.len() == chunk_bytes
            {
                // Zero-copy fast path for exact block-aligned runs (e.g. 1 MiB writeback plans):
                // move `self.input` directly into `data_runs` without reallocating or copying.
                let bytes = core::mem::take(&mut self.input);
                self.data_runs.try_reserve(1).map_err(|_| Error::Io(aluminos_block::Error::Resources))?;
                self.data_runs.push(DataRun { start_block: cur_block, bytes });
                self.effective_size = self.effective_size.max(self.start.saturating_add(chunk_bytes as u64));
                self.consumed = 0;
                self.data_block_count += blocks;
                return Ok(());
            } else {
                let mut bytes = Vec::new();
                bytes.try_reserve_exact(chunk_bytes).map_err(|_| Error::Io(aluminos_block::Error::Resources))?;
                bytes.resize(chunk_bytes, 0);
                if copy_a < copy_b {
                    let s0 = src_start + (copy_a - byte_offset);
                    let s1 = src_start + (copy_b - byte_offset);
                    let d0 = copy_a - chunk_start_byte;
                    bytes[d0..d0 + (copy_b - copy_a)].copy_from_slice(&self.input[s0..s1]);
                }
                self.data_runs.try_reserve(1).map_err(|_| Error::Io(aluminos_block::Error::Resources))?;
                self.data_runs.push(DataRun { start_block: cur_block, bytes: WriteBytes::Owned(bytes) });
            }
            blk_done += chunk_blks;
        }
        self.consumed+=input_len;
        self.data_block_count+=blocks;
        Ok(())
    }
    // Only metadata may replace a prior staged image. Data aliases remain
    // corruption; no staged image reaches the device before journal commit.
    fn metadata_block(&mut self,block:u64,bytes:&[u8])->Result<(),Error>{
        if bytes.len()!=4096||overlaps_data(&self.data_runs,block,1){return Err(Error::Corrupt)}
        if let Some(staged)=self.metadata.iter_mut().find(|b|b.block==block){staged.bytes.copy_from_slice(bytes);return Ok(())}
        if self.metadata.len()>=240{return Err(Error::Unsupported)}
        self.metadata.try_reserve(1).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
        self.metadata.push(JournalBlock{block,bytes:bytes.try_into().unwrap()});Ok(())
    }
    fn final_metadata_block(&mut self,block:u64,bytes:&[u8])->Result<(),Error>{
        if self.metadata.iter().any(|b|b.block==block){return Err(Error::Corrupt)}
        self.metadata_block(block,bytes)
    }
    fn coalesce_data_runs(&mut self)->Result<(),Error> {
        self.data_runs.sort_unstable_by_key(|r|r.start_block);
        let mut write=0usize;
        for read in 0..self.data_runs.len() {
            if write>0 {
                let prev_end=self.data_runs[write-1].start_block+(self.data_runs[write-1].bytes.len()/4096) as u64;
                let cur_start=self.data_runs[read].start_block;
                if cur_start<prev_end{return Err(Error::Corrupt);}
                if cur_start==prev_end {
                    let extra=self.data_runs[read].bytes.len();
                    if matches!(self.data_runs[write-1].bytes, WriteBytes::Owned(_))
                        && self.data_runs[write-1].bytes.len().saturating_add(extra) <= MAX_COALESCED_RUN_BYTES
                    {
                        let tail=core::mem::take(&mut self.data_runs[read].bytes);
                        if let Ok(prev)=self.data_runs[write-1].as_owned_mut() {
                            if prev.try_reserve(extra).is_ok() {
                                prev.extend_from_slice(&tail);
                                continue;
                            }
                        }
                        self.data_runs[read].bytes=tail;
                    }
                }
            }
            if write!=read{self.data_runs.swap(write,read);}
            write+=1;
        }
        self.data_runs.truncate(write);
        Ok(())
    }
    fn start_journal_commit(&mut self)->Result<(),Error> {
        if let Some((journal,_))=self.journal.take(){
            let dirty=journal.bind(self.device.take().ok_or(Error::State)?);
            let commit=if self.durable_commit {
                dirty.commit_durable(&self.blocks,self.seconds,self.ns)?
            }else{
                dirty.commit(&self.blocks,self.seconds,self.ns)?
            };
            self.commit=Some(commit);
            self.blocks=Vec::new();self.stage=8;
        }else{
            self.open=Some(OpenJournal::for_mount(self.device.take().ok_or(Error::State)?,self.ranges.hooks)?);
            self.stage=7;
        }
        Ok(())
    }
    fn rekey_ancestors(&mut self,start_idx:usize,child_block:u64,old_key:u32,new_key:u32)->Result<(),Error> {
        let mut idx=start_idx;
        let mut cur_child=child_block;
        let mut cur_old=old_key;
        loop {
            let (node_block,depth,parent_key,limit)={
                let node=&self.path[idx];
                (node.block,node.depth,node.parent,node.limit)
            };
            let mut first_changed:c_int=0;
            let rc=unsafe{
                aluminos_ext4_extent_rekey_index(
                    self.path[idx].bytes.as_mut_ptr().cast(),
                    self.path[idx].bytes.len(),
                    depth,parent_key,limit,self.inode.seed,cur_child,cur_old,new_key,
                    valid,(&self.ranges as *const ReservedRanges).cast_mut().cast(),&mut first_changed,
                )
            };
            status(rc)?;
            if let Some(blk)=node_block {
                if first_changed!=0 { self.path[idx].parent=new_key; }
                let staged=owned(&self.path[idx].bytes)?;
                self.metadata_block(blk,&staged)?;
                if first_changed==0||idx==0 { break; }
                cur_child=blk;
                cur_old=parent_key;
                idx-=1;
            }else{
                self.inode.root.copy_from_slice(&self.path[idx].bytes);
                break;
            }
        }
        Ok(())
    }
    fn count_meta_blocks_needed(&self)->Result<usize,Error> {
        if self.root_depth==0 { return Ok(1); }
        let mut needed=1usize;
        for idx in (0..self.path.len()).rev() {
            let entries=u16::from_le_bytes(self.path[idx].bytes[2..4].try_into().unwrap());
            let max=u16::from_le_bytes(self.path[idx].bytes[4..6].try_into().unwrap());
            if entries<max { return Ok(needed); }
            if idx==0 {
                if self.root_depth>=5 { return Err(Error::Unsupported); }
                needed+=1;
                return Ok(needed);
            }
            needed+=1;
        }
        Ok(needed)
    }
    fn apply_tree_split(&mut self)->Result<(),Error> {
        let count=self.allocation_count;
        let seed=self.inode.seed;
        let meta_count=self.meta_blocks.len();
        if meta_count!=self.meta_needed||meta_count==0 { return Err(Error::State); }
        let mut to_stage:Vec<(u64,Vec<u8>)>=Vec::new();
        to_stage.try_reserve_exact(meta_count*2+2).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
        let mut need_rekey:Option<(usize,u64,u32,u32)>=None;
        let ranges_ptr=(&self.ranges as *const ReservedRanges).cast_mut().cast();
        if self.root_depth==0 {
            let blk=self.meta_blocks[0];
            let mut new_leaf=owned(&[0u8;4096])?;
            let mut new_first:u32=0;
            let mut first_changed:c_int=0;
            let rc=unsafe{
                let r1=aluminos_ext4_extent_grow_root(self.leaf.as_mut_ptr().cast(),60,new_leaf.as_mut_ptr().cast(),4096,blk,seed,valid,ranges_ptr);
                if r1!=0 { r1 } else {
                    self.inode.root.copy_from_slice(&self.leaf);
                    let leaf_parent=u32::from_le_bytes(new_leaf[12..16].try_into().unwrap());
                    let r2=aluminos_ext4_extent_insert_any(new_leaf.as_mut_ptr().cast(),4096,leaf_parent,self.limit,seed,self.logical,self.physical,count,0,valid,ranges_ptr,&mut new_first,&mut first_changed);
                    if r2!=0 { r2 } else if first_changed!=0 {
                        let mut dummy:c_int=0;
                        aluminos_ext4_extent_rekey_index(self.inode.root.as_mut_ptr().cast(),60,1,0,1u64<<32,seed,blk,leaf_parent,new_first,valid,ranges_ptr,&mut dummy)
                    } else { 0 }
                }
            };
            status(rc)?;
            to_stage.push((blk,new_leaf));
            self.root_depth=1;
        } else {
            let leaf_blk=self.leaf_block.ok_or(Error::State)?;
            let leaf_entries=u16::from_le_bytes(self.leaf[2..4].try_into().unwrap()) as usize;
            let last_end=if leaf_entries>0 {
                let at=12+(leaf_entries-1)*12;
                let st=u32::from_le_bytes(self.leaf[at..at+4].try_into().unwrap());
                let enc=u16::from_le_bytes(self.leaf[at+4..at+6].try_into().unwrap());
                let len=if enc>32768{enc-32768}else{enc};
                u64::from(st)+u64::from(len)
            } else { u64::MAX };
            let parent_idx=self.path.len().checked_sub(1).ok_or(Error::State)?;
            let parent_entries=u16::from_le_bytes(self.path[parent_idx].bytes[2..4].try_into().unwrap());
            let parent_max=u16::from_le_bytes(self.path[parent_idx].bytes[4..6].try_into().unwrap());
            let parent_has_room=parent_entries<parent_max;
            let right_edge_fast=self.limit==(1u64<<32)&&u64::from(self.logical)>=last_end&&(parent_has_room||self.path.len()==1);
            let mut new_leaf=owned(&[0u8;4096])?;
            let new_leaf_blk=self.meta_blocks[0];
            if right_edge_fast {
                if !parent_has_room {
                    let grown_blk=self.meta_blocks[1];
                    let mut grown=owned(&[0u8;4096])?;
                    let rc=unsafe{
                        let r1=aluminos_ext4_extent_grow_root(self.path[0].bytes.as_mut_ptr().cast(),60,grown.as_mut_ptr().cast(),4096,grown_blk,seed,valid,ranges_ptr);
                        if r1!=0 { r1 } else {
                            let key=u32::from_le_bytes(grown[12..16].try_into().unwrap());
                            aluminos_ext4_extent_branch(grown.as_mut_ptr().cast(),4096,self.leaf.as_ptr().cast(),4096,leaf_blk,new_leaf.as_mut_ptr().cast(),4096,new_leaf_blk,seed,key,self.logical,self.physical,count,valid,ranges_ptr)
                        }
                    };
                    status(rc)?;
                    self.inode.root.copy_from_slice(&self.path[0].bytes);
                    to_stage.push((grown_blk,grown));
                    to_stage.push((new_leaf_blk,new_leaf));
                    self.root_depth+=1;
                } else {
                    let p_parent=self.path[parent_idx].parent;
                    let p_blk=self.path[parent_idx].block;
                    let rc=unsafe{
                        aluminos_ext4_extent_branch(self.path[parent_idx].bytes.as_mut_ptr().cast(),self.path[parent_idx].bytes.len(),self.leaf.as_ptr().cast(),4096,leaf_blk,new_leaf.as_mut_ptr().cast(),4096,new_leaf_blk,seed,p_parent,self.logical,self.physical,count,valid,ranges_ptr)
                    };
                    status(rc)?;
                    if let Some(blk)=p_blk { to_stage.push((blk,owned(&self.path[parent_idx].bytes)?)); }
                    else { self.inode.root.copy_from_slice(&self.path[parent_idx].bytes); }
                    to_stage.push((new_leaf_blk,new_leaf));
                }
            } else {
                let mut right_key:u32=0;
                let mut left_first:u32=0;
                let mut left_changed:c_int=0;
                let rc=unsafe{
                    aluminos_ext4_extent_split_leaf(
                        self.leaf.as_mut_ptr().cast(),4096,new_leaf.as_mut_ptr().cast(),4096,
                        self.parent,self.limit,seed,self.logical,self.physical,count,0,
                        valid,ranges_ptr,&mut right_key,&mut left_first,&mut left_changed,
                    )
                };
                status(rc)?;
                let old_leaf=core::mem::take(&mut self.leaf);
                to_stage.push((leaf_blk,old_leaf));
                to_stage.push((new_leaf_blk,new_leaf));
                if left_changed!=0 {
                    need_rekey=Some((parent_idx,leaf_blk,self.parent,left_first));
                }
                if let Some((start_idx,cblk,old_k,new_k))=need_rekey.take() {
                    self.rekey_ancestors(start_idx,cblk,old_k,new_k)?;
                }
                let mut promote_key=right_key;
                let mut promote_blk=new_leaf_blk;
                let mut next_meta=1usize;
                for idx in (0..self.path.len()).rev() {
                    let entries=u16::from_le_bytes(self.path[idx].bytes[2..4].try_into().unwrap());
                    let max=u16::from_le_bytes(self.path[idx].bytes[4..6].try_into().unwrap());
                    let depth=self.path[idx].depth;
                    let parent_key=self.path[idx].parent;
                    let limit=self.path[idx].limit;
                    let node_blk=self.path[idx].block;
                    let ranges_ptr=(&self.ranges as *const ReservedRanges).cast_mut().cast();
                    if entries<max {
                        let mut fc:c_int=0;
                        let rc=unsafe{
                            aluminos_ext4_extent_insert_index(
                                self.path[idx].bytes.as_mut_ptr().cast(),self.path[idx].bytes.len(),
                                depth,parent_key,limit,seed,promote_key,promote_blk,
                                valid,ranges_ptr,&mut fc,
                            )
                        };
                        status(rc)?;
                        if let Some(blk)=node_blk { to_stage.push((blk,owned(&self.path[idx].bytes)?)); }
                        else { self.inode.root.copy_from_slice(&self.path[idx].bytes); }
                        break;
                    } else if idx>0 {
                        let new_idx_blk=self.meta_blocks[next_meta];
                        next_meta+=1;
                        let mut new_idx=owned(&[0u8;4096])?;
                        let mut next_right_key:u32=0;
                        let mut lfk:u32=0;
                        let mut lfc:c_int=0;
                        let rc=unsafe{
                            aluminos_ext4_extent_split_index(
                                self.path[idx].bytes.as_mut_ptr().cast(),4096,
                                new_idx.as_mut_ptr().cast(),4096,
                                depth,parent_key,limit,seed,promote_key,promote_blk,
                                valid,ranges_ptr,&mut next_right_key,&mut lfk,&mut lfc,
                            )
                        };
                        status(rc)?;
                        let old_idx_blk=node_blk.ok_or(Error::State)?;
                        to_stage.push((old_idx_blk,owned(&self.path[idx].bytes)?));
                        to_stage.push((new_idx_blk,new_idx));
                        promote_key=next_right_key;
                        promote_blk=new_idx_blk;
                    } else {
                        let grown_blk=self.meta_blocks[next_meta];
                        let mut grown=owned(&[0u8;4096])?;
                        let mut fc:c_int=0;
                        let rc=unsafe{
                            let r1=aluminos_ext4_extent_grow_root(self.path[0].bytes.as_mut_ptr().cast(),60,grown.as_mut_ptr().cast(),4096,grown_blk,seed,valid,ranges_ptr);
                            if r1!=0 { r1 } else {
                                let grown_parent=u32::from_le_bytes(grown[12..16].try_into().unwrap());
                                aluminos_ext4_extent_insert_index(grown.as_mut_ptr().cast(),4096,self.root_depth,grown_parent,1u64<<32,seed,promote_key,promote_blk,valid,ranges_ptr,&mut fc)
                            }
                        };
                        status(rc)?;
                        self.inode.root.copy_from_slice(&self.path[0].bytes);
                        to_stage.push((grown_blk,grown));
                        self.root_depth+=1;
                        break;
                    }
                }
            }
        }
        for (blk,bytes) in to_stage {
            if bytes[6..8]==[0,0] { validate_leaf(self.ranges.hooks,&bytes)?; }
            self.metadata_block(blk,&bytes)?;
        }
        self.allocated=self.allocated.checked_add(meta_count as u32).ok_or(Error::Unsupported)?;
        self.meta_blocks.clear();
        self.meta_needed=0;
        Ok(())
    }
    fn finish_allocated_data_run(&mut self,count:u32)->Result<(),Error> {
        let batch_end=self.batch_extra_end;
        self.batch_extra_end=0;
        if batch_end>self.extra_run_idx
            && self.consumed==0
            && self.start%4096==0
            && self.input.len()%4096==0
            && (count as usize)*4096>self.input.len()
        {
            let first_blks=(self.input.len()/4096) as u32;
            self.push_data_run(self.physical,first_blks,0,self.input.len())?;
            let mut cur_phys=self.physical+u64::from(first_blks);
            let mut rem_blks=count-first_blks;
            while rem_blks>0 && self.extra_run_idx<batch_end {
                let (next_start,next_bytes)=core::mem::take(&mut self.extra_runs[self.extra_run_idx]);
                self.extra_run_idx+=1;
                self.start=next_start;
                self.input=next_bytes;
                self.consumed=0;
                let run_blks=u32::try_from(self.input.len()/4096).map_err(|_|Error::Unsupported)?;
                let take_blks=rem_blks.min(run_blks);
                self.push_data_run(cur_phys,take_blks,0,(take_blks as usize)*4096)?;
                cur_phys+=u64::from(take_blks);
                rem_blks-=take_blks;
            }
            if rem_blks!=0{return Err(Error::Corrupt);}
        }else{
            let byte_off=((self.start+self.consumed as u64)%4096) as usize;
            let total_bytes=(count as usize).checked_mul(4096).ok_or(Error::Unsupported)?;
            let input_len=(total_bytes-byte_off).min(self.input.len()-self.consumed);
            self.push_data_run(self.physical,count,byte_off,input_len)?;
        }
        self.stage=14;
        Ok(())
    }
    fn meta_bitmap_read(&mut self)->Result<(),Error> {
        let Some(desc_page)=self.meta_desc_block else { self.stage=15; return Ok(()); };
        while self.meta_groups_scanned<self.groups && 1+u64::from(self.meta_group)/64==desc_page {
            let offset=(self.meta_group as usize%64)*64;
            let desc=&self.meta_desc[offset..offset+64];
            let mut zones=[0u64;8];
            status(unsafe{aluminos_ext4_group_zones(self.superpage[1024..2048].as_ptr().cast(),1024,self.capacity,self.meta_group,desc.as_ptr().cast(),zones.as_mut_ptr())})?;
            let free_blocks=u32::from(u16::from_le_bytes(desc[12..14].try_into().unwrap()))
                |(u32::from(u16::from_le_bytes(desc[44..46].try_into().unwrap()))<<16);
            if free_blocks==0 {
                self.meta_groups_scanned+=1;
                self.meta_group=if self.meta_group+1<self.groups{self.meta_group+1}else{0};
                continue;
            }
            self.meta_bitmap_block=zones[0];
            return self.submit(self.meta_bitmap_block,17);
        }
        self.stage=15;
        Ok(())
    }
    fn advance(&mut self)->Result<(),Error>{
        if self.consumed>0 {
            self.effective_size=self.effective_size.max(self.start.saturating_add(self.consumed as u64));
        }
        if self.consumed==self.input.len(){
            if self.extra_run_idx<self.extra_runs.len() {
                let (next_start,next_bytes)=core::mem::take(&mut self.extra_runs[self.extra_run_idx]);
                self.extra_run_idx+=1;
                self.start=next_start;
                self.input=next_bytes;
                self.consumed=0;
            }else{
                return self.submit(self.inode.disk_block,6);
            }
        }
        self.logical=u32::try_from((self.start+self.consumed as u64)/4096).map_err(|_|Error::Unsupported)?;
        self.root_depth=u32::from(u16::from_le_bytes(self.inode.root[6..8].try_into().unwrap()));
        self.depth=self.root_depth;self.parent=0;self.limit=1u64<<32;self.nodes.clear();self.path.clear();
        self.map(owned(&self.inode.root)?)
    }
    pub fn poll(&mut self)->Result<Option<Committed<D>>,Error> {
        let result=self.step();
        if result.is_err() && self.commit.is_none() && self.stage<254 {
            Claims::rollback(self.ranges.hooks,self.journal.as_mut().map(|(j,_)|j))?;
        }
        if matches!(self.stage,0..=6|10|11|14..=17)&&matches!(result,Err(Error::NoSpace|Error::Unsupported)) {
            // All preparation reads have completed and no write was submitted.
            // Keep only the exclusive transport/ranges recoverable; staged inode,
            // bitmap and extent changes must never escape as admitted metadata.
            self.stage=254;
        }else if result.is_err()||matches!(result,Ok(Some(_))){self.stage=255;self.device.take();self.open.take();self.commit.take();}
        result
    }
    pub(crate) fn into_unmodified(mut self)->Result<(D,ReservedRanges),Self> {
        if self.stage!=254{return Err(self);}
        let Some(device)=self.device.take() else{return Err(self);};
        Ok((device,self.ranges))
    }
    fn step(&mut self)->Result<Option<Committed<D>>,Error> {
        match self.stage {
            0=>self.submit(0,1)?,
            1=>if let Some(mut data)=self.read()? {
                if let Some((journal,_))=&self.journal{
                    if data[1024..2048]!=journal.superblock{return Err(Error::Corrupt)}
                    let view=crate::recovery::inspection_view(&journal.superblock,self.capacity)?;data[1024..2048].copy_from_slice(&view);
                }
                let mut layout=[0;3];status(unsafe{aluminos_ext4_layout(data[1024..2048].as_ptr().cast(),1024,self.capacity,layout.as_mut_ptr())})?;
                self.groups=u32::try_from(layout[1]).map_err(|_|Error::Corrupt)?;self.superpage=data;
                self.map(owned(&self.inode.root)?)?;
            },
            2=>if let Some(data)=self.read()?{self.map(data)?;},
            3=>{
                if self.groups_scanned>=self.groups{
                    if self.fragmented&&self.allocation_count>1 {
                        // Fall back to smaller contiguous extents down to 1 block on
                        // fragmented volumes rather than failing writes when free blocks exist.
                        self.allocation_count=(self.allocation_count/2).max(1);
                        self.groups_scanned=0;self.fragmented=false;
                        self.group=if self.groups>0{self.group_hint%self.groups}else{0};
                    }else{
                        return Err(if self.fragmented{Error::Unsupported}else{Error::NoSpace});
                    }
                }
                let page=1+u64::from(self.group)/64;
                if self.descriptor_block==Some(page){self.bitmap_read()?;}else{self.submit(page,4)?;}
            },
            4=>if let Some(data)=self.read()?{self.descriptor=data;self.descriptor_block=Some(self.expected/8);self.bitmap_read()?;},
            5=>if let Some(mut data)=self.read()? {
                let offset=(self.group as usize%64)*64;let count=self.allocation_count;
                let bg_flags=u16::from_le_bytes(self.descriptor[offset+18..offset+20].try_into().unwrap());
                let view=AllocationView{ranges:&self.ranges,nodes:&self.nodes,tail:self.tail,data_runs:&self.data_runs,metadata:&self.metadata,meta_blocks:&[],pending_data:None};let owner=(&view as *const AllocationView<'_>).cast_mut().cast();
                let mut desc_tmp=[0u8;64];
                let mut bmp_tmp=Vec::new();
                let (result, initialized) = unsafe {
                    if (bg_flags & 2) != 0 {
                        desc_tmp.copy_from_slice(&self.descriptor[offset..offset+64]);
                        bmp_tmp.try_reserve_exact(4096).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
                        bmp_tmp.resize(4096, 0);
                        let ranges_owner=(&self.ranges as *const ReservedRanges).cast_mut().cast();
                        let init_rc=aluminos_ext4_bitmap_init_uninit(self.superpage[1024..2048].as_ptr().cast(),1024,self.capacity,self.group,desc_tmp.as_mut_ptr().cast(),64,bmp_tmp.as_mut_ptr().cast(),4096,valid,ranges_owner);
                        if init_rc != 0 {
                            (init_rc, false)
                        } else {
                            (aluminos_ext4_bitmap_find(self.superpage[1024..2048].as_ptr().cast(),1024,self.capacity,self.group,desc_tmp.as_ptr().cast(),bmp_tmp.as_ptr().cast(),count,alloc_valid,owner,&mut self.physical), true)
                        }
                    } else {
                        (aluminos_ext4_bitmap_find(self.superpage[1024..2048].as_ptr().cast(),1024,self.capacity,self.group,self.descriptor[offset..offset+64].as_ptr().cast(),data.as_ptr().cast(),count,alloc_valid,owner,&mut self.physical), false)
                    }
                };
                if result==-28||result==-95 {
                    self.fragmented|=result==-95;
                    self.groups_scanned+=1;
                    self.group=if self.group+1<self.groups{self.group+1}else{0};
                    self.stage=3;
                    return Ok(None);
                }
                status(result)?;
                if initialized {
                    self.descriptor[offset..offset+64].copy_from_slice(&desc_tmp);
                    data = bmp_tmp;
                }
                self.last_allocated_group=Some(self.group);
                self.group_hint=self.group;
                let per_group=u32::from_le_bytes(self.superpage[1024+32..1024+36].try_into().unwrap());
                let first=u32::try_from(self.physical-u64::from(self.group)*u64::from(per_group)).map_err(|_|Error::Corrupt)?;
                let mut new_first:u32=0;
                let mut first_changed:c_int=0;
                let (chg_rc,inserted)=unsafe{
                    let rc=aluminos_ext4_bitmap_change(self.superpage[1024..2048].as_mut_ptr().cast(),1024,self.capacity,self.group,self.descriptor[offset..offset+64].as_mut_ptr().cast(),64,data.as_mut_ptr().cast(),4096,first,count,1,alloc_valid,owner);
                    if rc!=0 { (rc,0) } else {
                        (0,aluminos_ext4_extent_insert_any(self.leaf.as_mut_ptr().cast(),self.leaf.len(),self.parent,self.limit,self.inode.seed,self.logical,self.physical,count,0,valid,(&self.ranges as *const ReservedRanges).cast_mut().cast(),&mut new_first,&mut first_changed))
                    }
                };
                status(chg_rc)?;
                Claim::Blocks(self.group,first,count).admit(self.ranges.hooks,self.journal.as_mut().map(|(j,_)|j))?;
                self.allocated+=count;
                if inserted==-95 {
                    let needed=self.count_meta_blocks_needed()?;
                    self.meta_needed=needed;
                    self.meta_blocks.clear();
                    while self.meta_blocks.len()<needed {
                        let mview=AllocationView{ranges:&self.ranges,nodes:&self.nodes,tail:self.tail,data_runs:&self.data_runs,metadata:&self.metadata,meta_blocks:&self.meta_blocks,pending_data:Some((self.physical,count))};
                        let mowner=(&mview as *const AllocationView<'_>).cast_mut().cast();
                        let mut blk=0u64;
                        let r=unsafe{
                            let f=aluminos_ext4_bitmap_find(self.superpage[1024..2048].as_ptr().cast(),1024,self.capacity,self.group,self.descriptor[offset..offset+64].as_ptr().cast(),data.as_ptr().cast(),1,alloc_valid,mowner,&mut blk);
                            if f!=0 { f } else {
                                match blk.checked_sub(u64::from(self.group)*u64::from(per_group)).and_then(|d|u32::try_from(d).ok()) {
                                    Some(bit)=>aluminos_ext4_bitmap_change(self.superpage[1024..2048].as_mut_ptr().cast(),1024,self.capacity,self.group,self.descriptor[offset..offset+64].as_mut_ptr().cast(),64,data.as_mut_ptr().cast(),4096,bit,1,1,alloc_valid,mowner),
                                    None=>-22,
                                }
                            }
                        };
                        if r==-28 { break; }
                        status(r)?;
                        let bit=(blk-u64::from(self.group)*u64::from(per_group)) as u32;
                        Claim::Blocks(self.group,bit,1).admit(self.ranges.hooks,self.journal.as_mut().map(|(j,_)|j))?;
                        self.meta_blocks.push(blk);
                    }
                    let descriptor=core::mem::take(&mut self.descriptor);
                    self.metadata_block(self.descriptor_block.ok_or(Error::State)?,&descriptor)?;self.descriptor=descriptor;
                    self.metadata_block(self.bitmap_block,&data)?;
                    if self.meta_blocks.len()==needed {
                        self.apply_tree_split()?;
                        self.finish_allocated_data_run(count)?;
                    } else {
                        self.meta_groups_scanned=1;
                        self.meta_group=if self.group+1<self.groups{self.group+1}else{0};
                        self.meta_desc_block=None;
                        self.meta_desc.clear();
                        self.stage=15;
                    }
                } else {
                    status(inserted)?;
                    validate_leaf(self.ranges.hooks,&self.leaf)?;
                    if let Some(block)=self.leaf_block {
                        let leaf=core::mem::take(&mut self.leaf);
                        self.metadata_block(block,&leaf)?;
                        if first_changed!=0 {
                            let parent_idx=self.path.len().checked_sub(1).ok_or(Error::State)?;
                            self.rekey_ancestors(parent_idx,block,self.parent,new_first)?;
                        }
                    } else {
                        self.inode.root.copy_from_slice(&self.leaf);
                    }
                    let descriptor=core::mem::take(&mut self.descriptor);
                    self.metadata_block(self.descriptor_block.ok_or(Error::State)?,&descriptor)?;self.descriptor=descriptor;
                    self.metadata_block(self.bitmap_block,&data)?;
                    self.finish_allocated_data_run(count)?;
                }
            },
            6=>if let Some(mut data)=self.read()? {
                let offset=self.inode.disk_offset;if data[offset..offset+256]!=self.inode.raw{return Err(Error::Corrupt);}
                let root=&self.inode.root[..];
                let mut dirty=[0u8;1024];
                let has_more_items=self.item_idx<self.remaining_items.len();
                let orphan=self.journal.is_some()&&self.current_orphan;
                let resize=if orphan{aluminos_ext4_orphan_grow_many}else{aluminos_ext4_inode_grow_many};
                let mut remaining_allocated=self.allocated;
                let rc=unsafe{
                    let mut err=0;
                    if let Some((journal,_))=&self.journal {
                        if self.current_orphan||!has_more_items {
                            err=aluminos_ext4_recovery_update(journal.superblock.as_ptr().cast(),self.superpage[1024..2048].as_ptr().cast(),self.capacity,dirty.as_mut_ptr().cast());
                        }
                    }
                    if err==0 {
                        let superblock=if orphan{&dirty[..]}else{&self.superpage[1024..2048]};
                        loop {
                            let step=remaining_allocated.min(32768);
                            err=resize(superblock.as_ptr().cast(),1024,self.capacity,self.inode.number,data[offset..offset+256].as_mut_ptr().cast(),256,root.as_ptr().cast(),self.target_size,step,self.seconds,self.ns,valid,(&self.ranges as *const ReservedRanges).cast_mut().cast());
                            if err!=0 { break; }
                            remaining_allocated-=step;
                            if remaining_allocated==0 { break; }
                        }
                    }
                    err
                };
                status(rc)?;
                self.total_allocated=self.total_allocated.checked_add(self.allocated).ok_or(Error::Unsupported)?;
                self.metadata_block(self.inode.disk_block,&data)?;
                if has_more_items {
                    self.load_next_item()?;
                    return Ok(None);
                }
                if self.journal.is_some(){self.superpage[1024..2048].copy_from_slice(&dirty);}

                if self.total_allocated!=0 {
                    let superpage=core::mem::take(&mut self.superpage);self.final_metadata_block(0,&superpage)?;
                }
                let device=self.device.as_ref().ok_or(Error::State)?;
                let depth=device.queue_depth().min(64);
                let max_blocks=(device.max_transfer_sectors()/8) as usize;
                if depth==0||max_blocks==0{return Err(Error::Unsupported);}
                let use_ordered=self.data_block_count>SMALL_JOURNAL_DATA_BLOCKS
                    ||self.data_block_count+self.metadata.len()>240;
                self.extra_runs=Vec::new();
                self.remaining_items=Vec::new();
                if use_ordered {
                    self.coalesce_data_runs()?;
                    self.data_pending.try_reserve_exact(depth).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
                    self.blocks=core::mem::take(&mut self.metadata);
                    // Any block previously journaled in the still-active ring MUST
                    // also be journaled here rather than written unjournaled via
                    // data=ordered, so JBD2 replay cannot clobber newer data with
                    // an older journaled copy from the same active ring.
                    if let Some((journal,_))=&self.journal {
                        if !journal.journaled_blocks.is_empty() {
                            // Fast O(R log M) overlap check: sort a copy of `journaled_blocks`
                            // once and skip copying any `DataRun` whose physical range has
                            // zero overlap with previously journaled blocks (99.99% of writes).
                            let mut jblocks=Vec::new();
                            jblocks.try_reserve_exact(journal.journaled_blocks.len()).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
                            jblocks.extend_from_slice(&journal.journaled_blocks);
                            jblocks.sort_unstable();
                            let any_overlap=self.data_runs.iter().any(|run|{
                                let end=run.start_block+(run.bytes.len()/4096) as u64;
                                let idx=jblocks.partition_point(|&b|b<run.start_block);
                                idx<jblocks.len() && jblocks[idx]<end
                            });
                            if any_overlap {
                                let mut remaining=Vec::new();
                                for run in core::mem::take(&mut self.data_runs) {
                                    let end=run.start_block+(run.bytes.len()/4096) as u64;
                                    let idx=jblocks.partition_point(|&b|b<run.start_block);
                                    if idx>=jblocks.len() || jblocks[idx]>=end {
                                        remaining.try_reserve(1).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
                                        remaining.push(run);
                                        continue;
                                    }
                                    let mut cur_start:Option<u64>=None;
                                    let mut cur_bytes=Vec::new();
                                    for (i,chunk) in run.bytes.chunks_exact(4096).enumerate() {
                                        let blk=run.start_block+i as u64;
                                        if jblocks.binary_search(&blk).is_ok() {
                                            if let Some(s)=cur_start.take() {
                                                remaining.try_reserve(1).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
                                                remaining.push(DataRun{start_block:s,bytes:WriteBytes::Owned(core::mem::take(&mut cur_bytes))});
                                            }
                                            if self.blocks.len()>=240 {return Err(Error::Unsupported);}
                                            self.blocks.try_reserve(1).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
                                            self.blocks.push(JournalBlock{block:blk,bytes:chunk.try_into().unwrap()});
                                        } else {
                                            if cur_start.is_none(){cur_start=Some(blk);}
                                            cur_bytes.try_reserve(4096).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
                                            cur_bytes.extend_from_slice(chunk);
                                        }
                                    }
                                    if let Some(s)=cur_start {
                                        remaining.try_reserve(1).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
                                        remaining.push(DataRun{start_block:s,bytes:WriteBytes::Owned(cur_bytes)});
                                    }
                                }
                                self.data_runs=remaining;
                            }
                        }
                    }
                    self.input=WriteBytes::default();
                    self.data_depth=depth;self.data_max_blocks=max_blocks;
                    self.data_run_index=0;self.data_run_offset=0;
                    self.stage=12;
                }else{
                    self.blocks.try_reserve_exact(self.data_block_count+self.metadata.len()).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
                    for run in core::mem::take(&mut self.data_runs) {
                        for (i,chunk) in run.bytes.chunks_exact(4096).enumerate() {
                            self.blocks.push(JournalBlock{block:run.start_block+i as u64,bytes:chunk.try_into().unwrap()});
                        }
                    }
                    self.blocks.append(&mut self.metadata);
                    self.input=WriteBytes::default();
                    self.start_journal_commit()?;
                }
            },
            7=>if let Some(writer)=self.open.as_mut().ok_or(Error::State)?.poll()? {
                self.commit=Some(writer.commit(&self.blocks,self.seconds,self.ns)?);self.open=None;self.blocks=Vec::new();self.stage=8;
            },
            8=>return self.commit.as_mut().ok_or(Error::State)?.poll(),
            10=>if let Some(mut data)=self.read()? {
                let offset=((self.start+self.consumed as u64)%4096) as usize;
                let count=(4096-offset).min(self.input.len()-self.consumed);
                if self.target_size>self.inode.size&&u64::from(self.logical)==self.inode.size/4096{
                    data[(self.inode.size%4096) as usize..].fill(0);
                }
                data[offset..offset+count].copy_from_slice(&self.input[self.consumed..self.consumed+count]);
                self.push_data_block(self.expected/8,&data)?;self.consumed+=count;
                self.stage=14;
            },
            11=>if let Some(mut data)=self.read()?{
                data[(self.inode.size%4096) as usize..].fill(0);
                if self.start/4096==u64::from(self.logical){
                    let offset=(self.start%4096) as usize;let count=self.input.len().min(4096-offset);
                    data[offset..offset+count].copy_from_slice(&self.input[..count]);self.consumed=count;
                }
                self.push_data_block(self.tail.ok_or(Error::State)?,&data)?;self.gap=false;
                self.stage=14;
            },
            12=>{
                let device=self.device.as_mut().ok_or(Error::State)?;
                if !self.data_pending.is_empty() {
                    let Some(done)=device.poll().map_err(Error::Io)? else {return Ok(None);};
                    let Completion::Write{sector,sectors}=done else {return Err(Error::Corrupt);};
                    let Some(index)=self.data_pending.iter().position(|&(s,n)|s==sector&&n==sectors) else {return Err(Error::Corrupt);};
                    self.data_pending.swap_remove(index);
                }
                while self.data_run_index<self.data_runs.len()&&self.data_pending.len()<self.data_depth {
                    let run=&self.data_runs[self.data_run_index];
                    let total_blocks=run.bytes.len()/4096;
                    let take_blocks=(total_blocks-self.data_run_offset).min(self.data_max_blocks);
                    let sector=(run.start_block+self.data_run_offset as u64).checked_mul(8).ok_or(Error::Corrupt)?;
                    let byte_start=self.data_run_offset*4096;
                    let byte_end=byte_start+take_blocks*4096;
                    let sectors=u32::try_from(take_blocks*8).map_err(|_|Error::Corrupt)?;
                    device.set_io_class(aluminos_block::IoClass::Sync);
                    let submit = match run.bytes.shared_slice(byte_start..byte_end)? {
                        Some(buf) => device.try_write_buffer(sector, buf),
                        None => device.try_write(sector, &run.bytes[byte_start..byte_end]),
                    };
                    match submit {
                        Ok(())=>{},
                        Err(aluminos_block::Error::Busy) if !self.data_pending.is_empty()=>break,
                        Err(error)=>return Err(Error::Io(error)),
                    }
                    self.data_pending.push((sector,sectors));
                    self.data_run_offset+=take_blocks;
                    if self.data_run_offset==total_blocks{self.data_run_index+=1;self.data_run_offset=0;}
                }
                if self.data_run_index==self.data_runs.len()&&self.data_pending.is_empty() {
                    // C2 (data=ordered): all data writes have completed and are
                    // covered by Commit's single pre-commit FLUSH barrier.
                    self.data_runs=Vec::new();self.data_pending=Vec::new();
                    self.start_journal_commit()?;
                }
            },
            14=>self.advance()?,
            15=>{
                if self.meta_blocks.len()==self.meta_needed {
                    self.apply_tree_split()?;
                    self.finish_allocated_data_run(self.allocation_count)?;
                } else if self.meta_groups_scanned>=self.groups {
                    return Err(Error::NoSpace);
                } else {
                    let page=1+u64::from(self.meta_group)/64;
                    if self.meta_desc_block==Some(page) { self.meta_bitmap_read()?; }
                    else { self.submit(page,16)?; }
                }
            },
            16=>if let Some(data)=self.read()? {
                self.meta_desc=data;
                self.meta_desc_block=Some(self.expected/8);
                self.meta_bitmap_read()?;
            },
            17=>if let Some(mut data)=self.read()? {
                let offset=(self.meta_group as usize%64)*64;
                let bg_flags=u16::from_le_bytes(self.meta_desc[offset+18..offset+20].try_into().unwrap());
                let per_group=u32::from_le_bytes(self.superpage[1024+32..1024+36].try_into().unwrap());
                let mut desc_tmp=[0u8;64];
                let mut bmp_tmp=Vec::new();
                let mut uninit_ready=false;
                let mut allocated_any=false;
                if (bg_flags&2)!=0 {
                    desc_tmp.copy_from_slice(&self.meta_desc[offset..offset+64]);
                    bmp_tmp.try_reserve_exact(4096).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
                    bmp_tmp.resize(4096,0);
                    uninit_ready=true;
                }
                let rc=unsafe{
                    let mut err:c_int=0;
                    if uninit_ready {
                        let ranges_owner=(&self.ranges as *const ReservedRanges).cast_mut().cast();
                        err=aluminos_ext4_bitmap_init_uninit(
                            self.superpage[1024..2048].as_ptr().cast(),1024,self.capacity,
                            self.meta_group,desc_tmp.as_mut_ptr().cast(),64,bmp_tmp.as_mut_ptr().cast(),4096,
                            valid,ranges_owner,
                        );
                    }
                    while err==0 && self.meta_blocks.len()<self.meta_needed {
                        let mview=AllocationView{ranges:&self.ranges,nodes:&self.nodes,tail:self.tail,data_runs:&self.data_runs,metadata:&self.metadata,meta_blocks:&self.meta_blocks,pending_data:Some((self.physical,self.allocation_count))};
                        let mowner=(&mview as *const AllocationView<'_>).cast_mut().cast();
                        let mut blk=0u64;
                        let find_rc=if uninit_ready {
                            aluminos_ext4_bitmap_find(self.superpage[1024..2048].as_ptr().cast(),1024,self.capacity,self.meta_group,desc_tmp.as_ptr().cast(),bmp_tmp.as_ptr().cast(),1,alloc_valid,mowner,&mut blk)
                        } else {
                            aluminos_ext4_bitmap_find(self.superpage[1024..2048].as_ptr().cast(),1024,self.capacity,self.meta_group,self.meta_desc[offset..offset+64].as_ptr().cast(),data.as_ptr().cast(),1,alloc_valid,mowner,&mut blk)
                        };
                        if find_rc==-28 { break; }
                        if find_rc!=0 { err=find_rc; break; }
                        if uninit_ready {
                            self.meta_desc[offset..offset+64].copy_from_slice(&desc_tmp);
                            data=core::mem::take(&mut bmp_tmp);
                            uninit_ready=false;
                        }
                        let Some(bit)=blk.checked_sub(u64::from(self.meta_group)*u64::from(per_group)).and_then(|d|u32::try_from(d).ok()) else { err=-22; break; };
                        let chg_rc=aluminos_ext4_bitmap_change(self.superpage[1024..2048].as_mut_ptr().cast(),1024,self.capacity,self.meta_group,self.meta_desc[offset..offset+64].as_mut_ptr().cast(),64,data.as_mut_ptr().cast(),4096,bit,1,1,alloc_valid,mowner);
                        if chg_rc!=0 { err=chg_rc; break; }
                        Claim::Blocks(self.meta_group,bit,1).admit(self.ranges.hooks,self.journal.as_mut().map(|(j,_)|j))?;
                        self.meta_blocks.push(blk);
                        allocated_any=true;
                    }
                    err
                };
                status(rc)?;
                if allocated_any {
                    let mdesc=core::mem::take(&mut self.meta_desc);
                    self.metadata_block(self.meta_desc_block.ok_or(Error::State)?,&mdesc)?;
                    self.meta_desc=mdesc;
                    self.metadata_block(self.meta_bitmap_block,&data)?;
                    self.descriptor_block=None;
                    self.descriptor.clear();
                }
                if self.meta_blocks.len()<self.meta_needed {
                    self.meta_groups_scanned+=1;
                    self.meta_group=if self.meta_group+1<self.groups{self.meta_group+1}else{0};
                }
                self.stage=15;
            },
            _=>return Err(Error::State),
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::{MAX_COALESCED_RUN_BYTES, normalize_runs};
    use super::alloc::vec;

    #[test]
    fn normalize_runs_keeps_touching_one_mib_runs_bounded_and_merges_overlaps() {
        let mib = MAX_COALESCED_RUN_BYTES;
        let runs = vec![
            (0u64, vec![1u8; mib].into()),
            (mib as u64, vec![2u8; mib].into()),
            ((2 * mib) as u64, vec![3u8; mib].into()),
            ((3 * mib) as u64, vec![4u8; mib].into()),
        ];
        let normalized = normalize_runs(runs).expect("sorted touching 1 MiB runs");
        assert_eq!(normalized.len(), 4);
        assert!(normalized.iter().all(|(_, b)| b.len() == mib));

        // Unsorted touching 1 MiB runs also stay split at <= 1 MiB.
        let unsorted = vec![
            (mib as u64, vec![2u8; mib].into()),
            (0u64, vec![1u8; mib].into()),
        ];
        let normalized = normalize_runs(unsorted).expect("unsorted touching 1 MiB runs");
        assert_eq!(normalized.len(), 2);
        assert_eq!(normalized[0].0, 0);
        assert_eq!(normalized[1].0, mib as u64);

        // Unsorted small touching runs coalesce up to 1 MiB, and true overlaps always merge.
        let overlapping = vec![
            (4096u64, vec![2u8; 4096].into()),
            (0u64, vec![1u8; 6144].into()),
        ];
        let merged = normalize_runs(overlapping).expect("overlapping runs");
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].0, 0);
        assert_eq!(merged[0].1.len(), 8192);
        assert_eq!(&merged[0].1[..6144], &vec![1u8; 6144][..]);
        assert_eq!(&merged[0].1[6144..], &vec![2u8; 2048][..]);
    }
}
