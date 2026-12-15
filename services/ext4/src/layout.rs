extern crate alloc;
use alloc::{vec::Vec,sync::Arc};
use aluminos_block::{BlockDevice,Completion};
use core::ffi::{c_int,c_void};
use crate::{Error,status};
unsafe extern "C" {
    fn aluminos_ext4_layout(s:*const c_void,len:usize,capacity:u64,out:*mut u64)->c_int;
    fn aluminos_ext4_group_zones(s:*const c_void,len:usize,capacity:u64,group:u32,descriptor:*const c_void,out:*mut u64)->c_int;
}
/// Maximum supported ext4 block-group count (65536 * 128 MiB = 8 TiB at 4 KiB blocks).
pub(crate) const MAX_GROUPS: u64 = 65536;

pub(crate) fn group_count_supported(groups: u64) -> bool {
    (1..=MAX_GROUPS).contains(&groups)
}

/// Checked group-system metadata ranges for the supported disk-feature subset.
/// Journal inode extents must be added by mount admission before publishing a
/// volume. This does not replace inode ownership or bitmap allocation checks.
#[derive(Debug)]
pub struct ReservedRanges {
    pub(crate) hooks:crate::ledger::Hooks,
    pub(crate) journal:u32,
    pub(crate) inodes:u32,
    pub(crate) inodes_per_group:u32,
    pub(crate) blocks:u64,
    pub(crate) initial_free_blocks:u64,
    ranges:Arc<Vec<(u64,u64)>>,
    inode_tables:Arc<Vec<(u64,u64)>>,
}
impl ReservedRanges {
    #[cfg(test)]
    pub(crate) fn lookup_fixture()->Self {
        Self{hooks:None,journal:8,inodes:128,inodes_per_group:128,blocks:1024,initial_free_blocks:512,ranges:Arc::new(Vec::new()),inode_tables:Arc::new(Vec::new())}
    }

    pub(crate) fn try_copy(&self)->Result<Self,Error>{
        Ok(Self{
            hooks:self.hooks,
            journal:self.journal,
            inodes:self.inodes,
            inodes_per_group:self.inodes_per_group,
            blocks:self.blocks,
            initial_free_blocks:self.initial_free_blocks,
            ranges:self.ranges.clone(),
            inode_tables:self.inode_tables.clone(),
        })
    }
    /// Return `(group, chunk_idx, start_block, block_count)` for the 32-block
    /// (128 KiB) inode-table window containing `inode`, or `None` if invalid.
    pub(crate) fn inode_table_chunk(&self, inode: u32) -> Option<(u32, u32, u64, u32)> {
        if inode == 0 || inode > self.inodes || self.inodes_per_group == 0 {
            return None;
        }
        let group = (inode - 1) / self.inodes_per_group;
        let index = (inode - 1) % self.inodes_per_group;
        let &(table_start, table_blocks) = self.inode_tables.get(group as usize)?;
        let block_off = u64::from(index / 16);
        if block_off >= table_blocks {
            return None;
        }
        const CHUNK_BLOCKS: u64 = 32;
        let chunk_idx = (block_off / CHUNK_BLOCKS) as u32;
        let chunk_start_off = u64::from(chunk_idx) * CHUNK_BLOCKS;
        let count = (table_blocks - chunk_start_off).min(CHUNK_BLOCKS) as u32;
        let start_block = table_start.checked_add(chunk_start_off)?;
        if start_block.checked_add(u64::from(count)).is_none_or(|end| end > self.blocks) {
            return None;
        }
        Some((group, chunk_idx, start_block, count))
    }
    pub(crate) fn include_journal(mut self,extra:&[(u64,u64)])->Result<Self,Error> {
        if extra.is_empty() {return Err(Error::Corrupt);}
        // Admission builds a new immutable map. Existing read snapshots must
        // never observe in-place additions or lose their protected ranges.
        let mut ranges=match Arc::try_unwrap(self.ranges){
            Ok(ranges)=>ranges,
            Err(shared)=>{let mut ranges=Vec::new();ranges.try_reserve_exact(shared.len()).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;ranges.extend_from_slice(&shared);ranges},
        };
        ranges.try_reserve(extra.len()).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
        ranges.extend_from_slice(extra);ranges.sort_unstable();
        if ranges.windows(2).any(|w|w[0].1>w[1].0) {return Err(Error::Corrupt);}
        self.ranges=Arc::try_new(ranges).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;Ok(self)
    }

    pub fn permits_data(&self,first:u64,count:u32)->bool {
        if first==0 || count==0 {return false;}
        let Some(end)=first.checked_add(u64::from(count)) else {return false;};
        if end>self.blocks {return false;}
        let index=self.ranges.partition_point(|&(_,end)| end<=first);
        self.ranges.get(index).is_none_or(|&(start,_)| start>=end)
    }
}
/// Asynchronous descriptor-table inspection. At most one poll and one page of
/// (64) descriptors are processed per call; descriptor pages are not reread for
/// every group. Larger volumes fail explicitly before allocating unbounded RAM.
pub struct InspectLayout<D:BlockDevice> {
    device:D,capacity:u64,superblock:Vec<u8>,blocks:u64,groups:u32,next:u32,journal:u32,
    ranges:Vec<(u64,u64)>,inode_tables:Vec<(u64,u64)>,terminal:bool,recovery:bool,original:Vec<u8>,
}
impl<D:BlockDevice> InspectLayout<D> {
    pub fn start(mut device:D)->Result<Self,Error> {
        if device.max_transfer_sectors()<8 {return Err(Error::Unsupported);}
        let capacity=device.geometry().sectors.checked_mul(512).ok_or(Error::Corrupt)?;
        device.try_read(2,2).map_err(Error::Io)?;
        Ok(Self{device,capacity,superblock:Vec::new(),blocks:0,groups:0,next:0,journal:0,ranges:Vec::new(),inode_tables:Vec::new(),terminal:false,recovery:false,original:Vec::new()})
    }
    pub(crate) fn start_recovery(device:D)->Result<Self,Error> {let mut op=Self::start(device)?;op.recovery=true;Ok(op)}
    /// Each live layout phase owns a submitted superblock or descriptor read.
    pub fn prepare_progress(&mut self)->Result<crate::ProgressState,Error>{
        if self.terminal{return Err(Error::State)}
        crate::prepare_device_progress(&mut self.device)
    }
    pub fn poll(&mut self)->Result<Option<ReservedRanges>,Error> {
        if self.terminal {return Err(Error::State);}
        let result=self.advance();
        if result.is_err() || matches!(result,Ok(Some(_))) {self.terminal=true;}
        result
    }
    pub(crate) fn into_parts(self)->(D,Vec<u8>) { (self.device,if self.recovery {self.original} else {self.superblock}) }
    fn request_page(&mut self)->Result<(),Error> {
        let block=1+u64::from(self.next)/64;
        if block>=self.blocks {return Err(Error::Corrupt);}
        self.device.try_read(block*8,8).map_err(Error::Io)
    }
    fn advance(&mut self)->Result<Option<ReservedRanges>,Error> {
        let Some(done)=self.device.poll().map_err(Error::Io)? else {return Ok(None);};
        let Completion::Read{sector,data}=done else {return Err(Error::Corrupt);};
        if self.superblock.is_empty() {
            let mut data=data.into_vec().map_err(Error::Io)?;
            if sector!=2 || data.len()!=1024 {return Err(Error::Corrupt);}
            if self.recovery {self.original=data;data=crate::recovery::inspection_view(&self.original,self.capacity)?;}
            let mut out=[0;3];
            // SAFETY: exact owned input and exclusive fixed output, no retention.
            status(unsafe {aluminos_ext4_layout(data.as_ptr().cast(),1024,self.capacity,out.as_mut_ptr())})?;
            if !group_count_supported(out[1]) {return Err(Error::Unsupported);}
            self.blocks=out[0];self.groups=out[1] as u32;self.journal=u32::try_from(out[2]).map_err(|_|Error::Corrupt)?;
            self.ranges.try_reserve_exact(self.groups as usize*4).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
            self.inode_tables.try_reserve_exact(self.groups as usize).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
            self.superblock=data;self.request_page()?;return Ok(None);
        }
        if sector!=(1+u64::from(self.next)/64)*8 || data.len()!=4096 {return Err(Error::Corrupt);}
        let stop=(self.next+64).min(self.groups);
        for group in self.next..stop {
            let offset=(group as usize%64)*64;let mut out=[0;8];
            // SAFETY: group descriptor is a complete 64-byte slice; all buffers
            // remain owned and live for the call, and no pointers are retained.
            status(unsafe {aluminos_ext4_group_zones(self.superblock.as_ptr().cast(),1024,self.capacity,group,data[offset..offset+64].as_ptr().cast(),out.as_mut_ptr())})?;
            self.inode_tables.push((out[4],out[5]));
            for pair in out.chunks_exact(2) {if pair[1]!=0 {self.ranges.push((pair[0],pair[0]+pair[1]));}}
        }
        self.next=stop;
        if self.next<self.groups {self.request_page()?;return Ok(None);}
        self.ranges.sort_unstable();
        if self.ranges.windows(2).any(|w|w[0].1>w[1].0) {return Err(Error::Corrupt);}
        let inodes_per_group=u32::from_le_bytes(self.superblock[40..44].try_into().unwrap());
        let free_lo = u32::from_le_bytes(self.superblock[12..16].try_into().unwrap());
        let free_hi = u32::from_le_bytes(self.superblock[344..348].try_into().unwrap());
        let initial_free_blocks = (u64::from(free_lo) | (u64::from(free_hi) << 32)).min(self.blocks);
        Ok(Some(ReservedRanges{
            hooks:None,
            journal:self.journal,
            inodes:u32::from_le_bytes(self.superblock[..4].try_into().unwrap()),
            inodes_per_group,
            blocks:self.blocks,
            initial_free_blocks,
            ranges:Arc::try_new(core::mem::take(&mut self.ranges)).map_err(|_|Error::Io(aluminos_block::Error::Resources))?,
            inode_tables:Arc::try_new(core::mem::take(&mut self.inode_tables)).map_err(|_|Error::Io(aluminos_block::Error::Resources))?,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn read_snapshots_share_protection_map_and_admission_cannot_mutate_them(){
        let original=ReservedRanges{hooks:None,journal:8,inodes:128,inodes_per_group:128,blocks:1024,initial_free_blocks:512,ranges:Arc::new(alloc::vec![(1,10),(100,120)]),inode_tables:Arc::new(alloc::vec![(10,8)])};
        let snapshot=original.try_copy().unwrap();assert!(Arc::ptr_eq(&original.ranges,&snapshot.ranges));
        let extended=original.include_journal(&[(200,220)]).unwrap();
        assert!(snapshot.permits_data(200,20));assert!(!extended.permits_data(200,20));
        assert!(!snapshot.permits_data(5,1));assert!(!extended.permits_data(5,1));
        drop(extended);assert!(!snapshot.permits_data(110,1));
    }
    #[test]
    fn group_count_bound_admits_large_nvme_partitions_up_to_8tib() {
        assert!(!group_count_supported(0));
        assert!(group_count_supported(4096));
        assert!(group_count_supported(5528));
        assert!(group_count_supported(MAX_GROUPS));
        assert!(!group_count_supported(MAX_GROUPS + 1));
    }
}
