//! Private numeric bookkeeping, not ownership authority. Only an affine mapping
//! owner may retire its exact reservation after verified unmap and invalidation.
#![forbid(unsafe_code)]
extern crate alloc;
use alloc::vec::Vec;
use core::ops::{Deref,DerefMut};
enum Holes<const N:usize> { Fixed([Option<Span>;N]), Memory(Vec<Option<Span>>) }
impl<const N:usize> Deref for Holes<N> {
    type Target=[Option<Span>];
    fn deref(&self)->&Self::Target {match self {Self::Fixed(entries)=>entries,Self::Memory(entries)=>entries}}
}
impl<const N:usize> DerefMut for Holes<N> {
    fn deref_mut(&mut self)->&mut Self::Target {match self {Self::Fixed(entries)=>entries,Self::Memory(entries)=>entries}}
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Span { start:u64, end:u64 }
impl Span {
    pub(super) const fn new(start:u64,end:u64)->Self { Self { start, end } }
    pub(super) fn start(self)->u64 {self.start}
    pub(super) fn end(self)->u64 {self.end}
}
pub(super) struct Arena<const N:usize> {
    start:u64, end:u64, next:u64, free:Holes<N>, count:usize, holes_only:bool, max_hole:u64,
}
impl<const N:usize> Arena<N> {
    pub(super) const fn new(start:u64,end:u64)->Self {
        Self{start,end,next:start,free:Holes::Fixed([None;N]),count:0,holes_only:false,max_hole:0}
    }
    pub(super) const fn new_holes_only(start:u64,end:u64)->Self {
        Self{start,end,next:end,free:Holes::Fixed([None;N]),count:0,holes_only:true,max_hole:0}
    }
    /// Called after heap initialization; copy only vacant numeric intervals.
    /// Allocation failure preserves the fixed arena and every live reservation.
    pub(super) fn enable_memory_backed(&mut self)->Result<(),&'static str> {
        if matches!(self.free,Holes::Memory(_)) {return Ok(());}
        let mut free=Vec::new();free.try_reserve_exact(self.count).map_err(|_|"owned free metadata allocation")?;
        free.extend_from_slice(&self.free[..self.count]);self.free=Holes::Memory(free);Ok(())
    }
    fn prepare_slot(&mut self)->bool {
        if self.count<self.free.len() {return true;}
        let Holes::Memory(free)=&mut self.free else{return false;};
        if free.try_reserve(1).is_err() {return false;}
        free.push(None);true
    }
    #[cfg(test)]
    pub(super) fn reserve(&mut self,bytes:u64)->Result<Span,&'static str> {
        self.reserve_aligned(bytes,4096)
    }
    /// Exact numeric reservation; alignment padding remains reusable free VA.
    /// Capacity/geometry failures never consume a hole or advance the tail.
    pub(super) fn reserve_aligned(&mut self,bytes:u64,alignment:u64)->Result<Span,&'static str> {
        if bytes==0 || bytes&4095!=0 || self.start&4095!=0 || self.end&4095!=0 || self.start>=self.end
            || alignment<4096 || !alignment.is_power_of_two() {
            return Err("owned reservation geometry");
        }
        let aligned = |start:u64| {
            let remainder=start&(alignment-1);
            start.checked_add(if remainder==0 {0} else {alignment-remainder})
        };
        if self.count > 0 && bytes <= self.max_hole {
            let can_bump = !self.holes_only
                && aligned(self.next)
                    .and_then(|s| s.checked_add(bytes))
                    .is_some_and(|e| e <= self.end);
            // Bound hot-path scan to the newest 64 holes when bump headroom remains
            // (or in holes-only tainted pools where caller falls back to owned_ranges),
            // falling back to a full scan only if the tail bump is exhausted.
            let start_idx = if (self.holes_only || (can_bump && alignment >= 2 * 1024 * 1024))
                && self.count > 64
            {
                self.count - 64
            } else if can_bump && self.count > 1024 {
                self.count - 64
            } else {
                0
            };
            let mut best_hole = 0u64;
            for i in start_idx..self.count {
                let hole=self.free[i].ok_or("owned free metadata")?;
                let hlen = hole.end - hole.start;
                if hlen > best_hole { best_hole = hlen; }
                let Some(start)=aligned(hole.start) else {continue;};
                let Some(end)=start.checked_add(bytes).filter(|end|*end<=hole.end) else {continue;};
                let prefix=start!=hole.start;
                let suffix=end!=hole.end;
                if prefix && suffix && !self.prepare_slot() {continue;}
                match (prefix,suffix) {
                    (false,false)=>self.remove(i),
                    (true,false)=>self.free[i]=Some(Span{start:hole.start,end:start}),
                    (false,true)=>self.free[i]=Some(Span{start:end,end:hole.end}),
                    (true,true)=>{
                        self.free.copy_within(i+1..self.count, i+2);
                        self.free[i]=Some(Span{start:hole.start,end:start});
                        self.free[i+1]=Some(Span{start:end,end:hole.end});
                        self.count+=1;
                    }
                }
                if self.count == 0 { self.max_hole = 0; }
                return Ok(Span{start,end});
            }
            if start_idx == 0 {
                self.max_hole = best_hole;
            }
        }
        if self.holes_only {
            return Err("owned holes-only window empty");
        }
        let start=aligned(self.next).ok_or("owned window exhausted")?;
        let end=start.checked_add(bytes).filter(|end|*end<=self.end).ok_or("owned window exhausted")?;
        if start!=self.next {
            if !self.prepare_slot() {return Err("owned alignment metadata allocation");}
            let pad = start - self.next;
            self.free[self.count]=Some(Span{start:self.next,end:start});
            self.count+=1;
            if pad > self.max_hole { self.max_hole = pad; }
        }
        self.next=end;
        Ok(Span{start,end})
    }
    pub(super) fn reserve_exact(&mut self,start:u64,bytes:u64)->Result<Span,&'static str> {
        if bytes==0 || (bytes|start)&4095!=0 || self.start&4095!=0 || self.end&4095!=0
            || self.start>=self.end || start<self.start {
            return Err("owned exact reservation geometry");
        }
        let end=start.checked_add(bytes).filter(|end|*end<=self.end).ok_or("owned window exhausted")?;
        for i in 0..self.count {
            let hole=self.free[i].ok_or("owned free metadata")?;
            if start<hole.start || end>hole.end {continue;}
            let prefix=start!=hole.start;
            let suffix=end!=hole.end;
            if prefix && suffix && !self.prepare_slot() {return Err("owned exact metadata allocation");}
            match (prefix,suffix) {
                (false,false)=>self.remove(i),
                (true,false)=>self.free[i]=Some(Span{start:hole.start,end:start}),
                (false,true)=>self.free[i]=Some(Span{start:end,end:hole.end}),
                (true,true)=>{
                    for at in (i+1..self.count).rev(){self.free[at+1]=self.free[at];}
                    self.free[i]=Some(Span{start:hole.start,end:start});
                    self.free[i+1]=Some(Span{start:end,end:hole.end});
                    self.count+=1;
                }
            }
            return Ok(Span{start,end});
        }
        if !self.holes_only && start>=self.next {
            if start!=self.next {
                if !self.prepare_slot() {return Err("owned exact metadata allocation");}
                let pad = start - self.next;
                self.free[self.count]=Some(Span{start:self.next,end:start});
                self.count+=1;
                if pad > self.max_hole { self.max_hole = pad; }
            }
            self.next=end;
            return Ok(Span{start,end});
        }
        Err("owned exact range unavailable")
    }
    /// Caller proves the entire span is vacant, all prior users quiescent, and
    /// this is its sole retirement. False means bounded metadata was full: the
    /// retired virtual hole is forgotten, never confused with live storage.
    pub(super) fn release(&mut self,span:Span)->Result<bool,&'static str> {
        if span.start<self.start || span.end>self.next || span.start>=span.end || (span.start|span.end)&4095!=0 {
            return Err("owned retirement geometry");
        }
        let mut lo = 0usize;
        let mut hi = self.count;
        while lo < hi {
            let mid = lo + ((hi - lo) >> 1);
            let hole = self.free[mid].ok_or("owned free metadata")?;
            if hole.end <= span.start {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        let at = lo;
        if at<self.count && self.free[at].ok_or("owned free metadata")?.start<span.end {
            return Err("owned retirement overlap");
        }
        if !self.holes_only && span.end==self.next {
            self.next=span.start;
            while self.count!=0 {
                let tail=self.free[self.count-1].ok_or("owned free metadata")?;
                if tail.end!=self.next {break;}
                self.next=tail.start;self.remove(self.count-1);
            }
            if self.count == 0 { self.max_hole = 0; }
            return Ok(true);
        }
        let left=at.checked_sub(1).and_then(|i|self.free[i]).filter(|h|h.end==span.start);
        let right=self.free.get(at).copied().flatten().filter(|h|h.start==span.end);
        let new_len = match (left,right) {
            (Some(l),Some(r))=>{self.free[at-1]=Some(Span{start:l.start,end:r.end});self.remove(at); r.end - l.start}
            (Some(l),None)=>{self.free[at-1]=Some(Span{start:l.start,end:span.end}); span.end - l.start}
            (None,Some(r))=>{self.free[at]=Some(Span{start:span.start,end:r.end}); r.end - span.start}
            (None,None)=>{
                if !self.prepare_slot() {return Ok(false);}
                self.free.copy_within(at..self.count, at+1);
                self.free[at]=Some(span);self.count+=1;
                span.end - span.start
            }
        };
        if new_len > self.max_hole { self.max_hole = new_len; }
        Ok(true)
    }
    fn remove(&mut self,at:usize) {
        self.free.copy_within(at+1..self.count, at);
        self.count-=1;self.free[self.count]=None;
    }
}
