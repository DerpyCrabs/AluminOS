//! Policy windows include demand; only their speculative tails own lanes.
extern crate alloc;
use alloc::vec::Vec;
const PAGE:u64=4096;
pub(super) fn maximum(sectors:u32)->usize {
    // Linux blk_apply_bdi_limits scales the policy horizon to two I/Os.
    // Keep that growth horizon separate from our retained lane's byte bound:
    // a speculative ReadHandle still never owns more than MAX_READ_BYTES.
    (u64::from(sectors)*1024).clamp(256*1024,2*crate::MAX_READ_BYTES as u64) as usize/PAGE as usize*PAGE as usize
}
fn initial(bytes:usize,max:usize)->usize {
    let pages=bytes.div_ceil(PAGE as usize).max(1).next_power_of_two();
    let limit=max/PAGE as usize;
    ((if pages<=limit/32{pages*4}else if pages<=limit/4{pages*2}else{limit})*PAGE as usize).min(crate::MAX_READ_BYTES)
}
fn next(span:usize,max:usize)->usize {
    (if span<max/16{span*4}else if span<=max/2{span*2}else{max}).min(crate::MAX_READ_BYTES)
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(super) struct Window {start:u64,total:usize,marker:u64}
impl Window {
    fn end(self)->u64{self.start.saturating_add(self.total as u64)}
    // A large demand can cross several async markers in one RPC. Linux's
    // page-cache walk advances at each such marker; skip already demanded
    // windows here without issuing duplicate speculative reads for them.
    fn after_demand(mut self,demand_end:u64,max:usize)->Self{
        while self.end()<=demand_end {
            self.start=self.end();
            self.total=next(self.total,max).min(max);
        }
        self.marker=self.start.max(demand_end);
        self
    }
    pub fn tail(self,offset:u64,length:usize,size:u64)->Option<(u64,usize)>{
        let demand_end=offset.saturating_add(length as u64).min(size).div_ceil(PAGE)*PAGE;
        let start=self.start.max(demand_end);
        let end=self.end().min(size);
        (start<end).then_some((start,end.saturating_sub(start) as usize))
    }
}
#[derive(Clone,Copy,Default)]
pub(super) struct Sequential {end:Option<u64>}
impl Sequential {
    pub fn admit(&mut self,offset:u64,length:usize,size:u64,max:usize)->Option<Window>{
        if length==0||offset>=size{return None}
        let end=offset.saturating_add(length as u64).min(size);
        let sequential=self.end.is_some_and(|old|offset==old && end.div_ceil(PAGE)>old.div_ceil(PAGE));
        self.end=Some(end);
        if offset!=0&&!sequential{return None}
        let start=offset/PAGE*PAGE;
        let total=initial((end.div_ceil(PAGE)*PAGE-start).min(max as u64) as usize,max);
        Some(Window{start,total,marker:0}.after_demand(end.div_ceil(PAGE)*PAGE,max))
    }
}
/// Inode markers survive close and are removed only after lane admission.
#[derive(Default)]
pub(super) struct History {windows:Vec<(u32,Window)>}
impl History {
    pub fn clear(&mut self){self.windows.clear();}
    pub fn remember(&mut self,inode:u32,window:Window){
        if self.windows.contains(&(inode,window)){return}
        if self.windows.len()==64{self.windows.remove(0);}
        if self.windows.try_reserve(1).is_ok(){self.windows.push((inode,window));}
    }
    fn trigger(&self,inode:u32,offset:u64,length:usize)->Option<usize>{
        self.windows.iter().position(|&(number,w)|number==inode&&offset/PAGE<=w.marker/PAGE
            &&offset.saturating_add(length as u64)>w.marker)
    }
    pub fn consume(&mut self,inode:u32,offset:u64,length:usize){
        if let Some(i)=self.trigger(inode,offset,length){self.windows.remove(i);}
    }
    pub fn admit(&self,inode:u32,offset:u64,length:usize,size:u64,max:usize)->Option<Window>{
        if length==0||offset>=size{return None}
        let (_,old)=self.windows[self.trigger(inode,offset,length)?];
        let start=old.end();
        let total=next(old.total,max).min(max);
        let demand_end=offset.saturating_add(length as u64).min(size).div_ceil(PAGE)*PAGE;
        let window=Window{start,total,marker:0}.after_demand(demand_end,max);
        window.tail(offset,length,size).map(|_|window)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sequential_and_reopened_marker(){
        let max=maximum(0);let mut s=Sequential::default();let mut h=History::default();
        let w=s.admit(0,4096,1<<20,max).unwrap();
        assert_eq!(w.total,16384);assert_eq!(w.tail(0,4096,1<<20),Some((4096,12288)));
        h.remember(1,w);
        let successor=h.admit(1,4096,16384,1<<20,max).unwrap();
        assert_eq!(successor.start,16384);assert_eq!(successor.total,32768);
        assert_eq!(successor.tail(4096,16384,1<<20),Some((20480,28672)));
        // Failed admission leaves the one-shot marker available to another open.
        assert_eq!(h.admit(1,4096,16384,1<<20,max),Some(successor));
        h.consume(1,4096,16384);h.remember(1,successor);
        assert!(h.admit(1,4096,4096,1<<20,max).is_none());
        assert!(h.admit(1,20480,4096,1<<20,max).is_some());
        assert!(s.admit(0,4096,1<<20,max).is_some());
        assert!(s.admit(0,4096,1<<20,max).is_some());
    }
    #[test]
    fn eof_and_bounds(){
        let max=maximum(u32::MAX);assert_eq!(max,2*crate::MAX_READ_BYTES);
        assert_eq!(maximum(0),256*1024);
        let mut s=Sequential::default();let w=s.admit(0,4096,5000,max).unwrap();
        assert_eq!(w.tail(0,4096,5000),Some((4096,904)));
        assert!(w.tail(4096,904,5000).is_none());
        for pages in 1..=256{assert!(initial(pages*4096,max)<=max);assert!(next(pages*4096,max)<=max);}
        assert!(s.admit(5000,4096,5000,max).is_none());
    }
    #[test]
    fn large_demand_crosses_markers_without_duplicate_io(){
        let max=maximum(2048);let size=4*max as u64;let demand=crate::MAX_READ_BYTES;
        let mut s=Sequential::default();let mut h=History::default();
        let first=s.admit(0,4096,size,max).unwrap();h.remember(7,first);
        let w=h.admit(7,4096,demand,size,max).unwrap();
        let (start,len)=w.tail(4096,demand,size).unwrap();
        assert!(start>=4096+demand as u64);assert!(len<=demand);
        assert!(h.admit(8,4096,demand,size,max).is_none());
        h.consume(7,4096,demand);h.remember(7,w);
        assert!(h.admit(7,4096,demand,size,max).is_none());
        let w=s.admit(0,demand,size,max).unwrap();
        assert_eq!(w.tail(0,demand,size),Some((demand as u64,demand)));
    }
    #[test]
    fn history_is_bounded_and_only_marker_page_triggers(){
        let mut s=Sequential::default();let mut h=History::default();let max=maximum(0);
        let w=s.admit(0,4096,1<<20,max).unwrap();
        for i in 0..100 {h.remember(i,w);}
        assert_eq!(h.windows.len(),64);
        assert!(h.admit(0,4096,1,1<<20,max).is_none());
        assert!(h.admit(99,8192,4096,1<<20,max).is_none());
        assert!(h.admit(99,4100,1,1<<20,max).is_some());
        h.clear();assert!(h.admit(99,4096,4096,1<<20,max).is_none());
    }
    #[test]
    fn device_horizon_grows_total_windows_without_growing_lane_budget(){
        let max=maximum(2048);let size=8<<20;let mut s=Sequential::default();
        assert!(s.admit(16*PAGE,4096,size,max).is_none());
        let w=s.admit(17*PAGE,4*4096,size,max).unwrap();
        assert_eq!(w.total,16*4096);
        assert_eq!(w.tail(17*PAGE,4*4096,size),Some((21*PAGE,12*4096)));
        let mut h=History::default();h.remember(1,w);
        let w=h.admit(1,21*PAGE,4096,size,max).unwrap();
        assert_eq!(w.tail(21*PAGE,4096,size),Some((33*PAGE,64*4096)));
        for pages in 1..=512 {
            assert!(initial(pages*4096,max)<=crate::MAX_READ_BYTES);
            assert!(next(pages*4096,max)<=crate::MAX_READ_BYTES);
        }
    }
}
