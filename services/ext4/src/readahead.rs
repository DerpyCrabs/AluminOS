//! Bounded page-based read-ahead hints. Data authority stays in the normal
//! extent reader and block cache; hints never satisfy a read themselves.
extern crate alloc;
use alloc::vec::Vec;
const PAGE:u64=4096;
const MAX:usize=128*1024;
fn end(offset:u64,length:usize,size:u64)->u64 {
    offset.saturating_add(length as u64).min(size).div_ceil(PAGE).saturating_mul(PAGE)
}
fn initial(bytes:usize)->usize {
    // Linux mm/readahead.c get_init_ra_size: round the demand to a power of
    // two, then grow within the admitted maximum (32 pages here).
    let pages=bytes.div_ceil(PAGE as usize).clamp(1,MAX/PAGE as usize).next_power_of_two();
    let max=MAX/PAGE as usize;
    (if pages<=max/32{pages*4}else if pages<=max/4{pages*2}else{max})*PAGE as usize
}
fn tail(start:u64,bytes:usize,size:u64)->Option<(u64,usize)> {
    let length=size.saturating_sub(start).min(bytes as u64) as usize;
    (length!=0).then_some((start,length))
}
#[derive(Clone,Copy,Default)]
pub(super) struct Sequential {end:Option<u64>,window:usize}
impl Sequential {
    pub fn admit(&mut self,offset:u64,length:usize,size:u64)->Option<(u64,usize)>{
        if length==0||offset>=size{return None}
        let next=end(offset,length,size);
        let page=offset/PAGE;
        // Reads in the same or following page continue a stream. Stdio can
        // consume an unaligned prefix separately from its following bulk read.
        let sequential=self.end.is_some_and(|old|page>=old.saturating_sub(1)/PAGE && page<=old/PAGE);
        let demand=(next-offset/PAGE*PAGE).min(MAX as u64) as usize;
        self.window=if sequential {
            initial(demand).max(self.window.saturating_mul(2)).min(MAX)
        }else if offset==0{initial(demand)}else{0};
        self.end=Some(offset.saturating_add(length as u64).min(size));
        tail(next,self.window,size)
    }
}

/// Retained speculative windows survive descriptor close. Like inode page
/// cache context in Linux, this lets a reopened stream continue read-ahead.
/// Eviction can make a hint stale, but it can only cause bounded extra I/O:
/// every demand and speculative read still goes through the authoritative cache.
#[derive(Default)]
pub(super) struct History {windows:Vec<(u32,u64,usize)>}
impl History {
    pub fn clear(&mut self){self.windows.clear();}
    pub fn remember(&mut self,inode:u32,start:u64,length:usize){
        if length==0||length>MAX{return}
        if self.windows.contains(&(inode,start,length)){return}
        if self.windows.len()==64{self.windows.remove(0);}
        if self.windows.try_reserve(1).is_ok(){self.windows.push((inode,start,length));}
    }
    /// Commit consumption only after the successor owns a retained lane.
    pub fn consume(&mut self,inode:u32,offset:u64,length:usize,size:u64){
        let demand_end=end(offset,length,size);
        if let Some(index)=self.windows.iter().position(|&(number,start,len)|number==inode
            && offset<start.saturating_add(len as u64)&&demand_end>start){self.windows.remove(index);}
    }
    pub fn admit(&mut self,inode:u32,offset:u64,length:usize,size:u64)->Option<(u64,usize)>{
        if length==0||offset>=size{return None}
        let demand_end=end(offset,length,size);
        let index=self.windows.iter().position(|&(number,start,len)|number==inode
            && offset<start.saturating_add(len as u64)&&demand_end>start)?;
        let (_,start,len)=self.windows[index];
        let next=start.saturating_add(len as u64).div_ceil(PAGE).saturating_mul(PAGE).max(demand_end);
        tail(next,len.saturating_mul(2).min(MAX),size)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn aligns_speculation_and_recognizes_stdio_page_continuation(){
        let mut s=Sequential::default();
        assert_eq!(s.admit(0,12,1<<20),Some((4096,16384)));
        assert_eq!(s.admit(100000,100,1<<20),None);
        assert!(s.admit(100100,20000,1<<20).is_some());
        let (start,len)=s.admit(120100,8192,1<<20).unwrap();
        assert_eq!(start%PAGE,0);assert!(start>=128292);assert!(len<=MAX);
        assert_eq!(s.admit(7,100,1<<20),None);
    }
    #[test]
    fn clamps_eof_and_ignores_empty(){
        let mut s=Sequential::default();
        assert_eq!(s.admit(0,4096,5000),Some((4096,904)));
        assert_eq!(s.admit(4096,904,5000),None);
        assert_eq!(s.admit(0,0,5000),None);
        assert_eq!(s.admit(u64::MAX,10,5000),None);
    }
    #[test]
    fn reopened_stream_consumes_only_its_inode_hint_once(){
        let mut h=History::default();h.remember(7,4096,16384);
        assert_eq!(h.admit(8,4096,4096,1<<20),None);
        assert_eq!(h.admit(7,4096,4096,1<<20),Some((20480,32768)));
        h.consume(7,4096,4096,1<<20);
        assert_eq!(h.admit(7,4096,4096,1<<20),None);
        h.remember(7,4096,16384);h.clear();
        assert_eq!(h.admit(7,4096,4096,1<<20),None);
    }
    #[test]
    fn rejected_successor_preserves_pending_trigger_and_completion_cannot_rearm_it(){
        let mut h=History::default();
        h.remember(7,4096,16384);
        let successor=h.admit(7,4096,4096,1<<20);
        // No commit: a full waiting slot or failed snapshot retains the marker.
        assert_eq!(h.admit(7,4096,4096,1<<20),successor);
        h.consume(7,4096,4096,1<<20);
        let (start,len)=successor.unwrap();h.remember(7,start,len);
        assert_eq!(h.admit(7,4096,4096,1<<20),None);
        assert_eq!(h.admit(7,start,4096,1<<20),Some((53248,65536)));
    }
    #[test]
    fn duplicate_retention_does_not_evict_other_inode_triggers(){
        let mut h=History::default();h.remember(8,4096,4096);
        for _ in 0..100{h.remember(7,4096,16384);}
        assert_eq!(h.windows.len(),2);
        assert_eq!(h.admit(8,4096,4096,1<<20),Some((8192,8192)));
    }
    #[test]
    fn bounds_history_and_handles_demand_past_window(){
        let mut h=History::default();
        for i in 0..100{h.remember(i,4096,MAX);}
        assert_eq!(h.windows.len(),64);
        assert_eq!(h.admit(0,4096,4096,1<<20),None);
        assert_eq!(h.admit(99,4096,200000,210000),Some((204800,5200)));
    }
}
