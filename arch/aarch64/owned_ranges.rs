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
    pub(super) fn start(self)->u64 {self.start}
    pub(super) fn end(self)->u64 {self.end}
}
pub(super) struct Arena<const N:usize> {
    start:u64, end:u64, next:u64, free:Holes<N>, count:usize,
}
impl<const N:usize> Arena<N> {
    pub(super) const fn new(start:u64,end:u64)->Self {
        Self{start,end,next:start,free:Holes::Fixed([None;N]),count:0}
    }
    /// Called after heap initialization; copy only vacant numeric intervals.
    /// Allocation failure preserves the fixed arena and every live reservation.
    pub(super) fn enable_memory_backed(&mut self)->Result<(),&'static str> {
        if matches!(self.free,Holes::Memory(_)) {return Ok(());}
        let mut free=Vec::new();free.try_reserve_exact(self.count).map_err(|_|"owned free metadata allocation")?;
        free.extend_from_slice(&self.free[..self.count]);self.free=Holes::Memory(free);Ok(())
    }
    pub(super) fn reserve_holes(&mut self, additional: usize) -> Result<(), &'static str> {
        let Holes::Memory(free) = &mut self.free else { return Err("owned ranges not promoted"); };
        free.try_reserve_exact(additional).map_err(|_|"owned range capacity")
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
        for i in 0..self.count {
            let hole=self.free[i].ok_or("owned free metadata")?;
            let Some(start)=aligned(hole.start) else {continue;};
            let Some(end)=start.checked_add(bytes).filter(|end|*end<=hole.end) else {continue;};
            if self.carve(i, hole, start, end) { return Ok(Span { start, end }); }
        }
        let start=aligned(self.next).ok_or("owned window exhausted")?;
        let end=start.checked_add(bytes).filter(|end|*end<=self.end).ok_or("owned window exhausted")?;
        self.advance(start, end)
    }
    pub(super) fn reserve_exact(&mut self, address: u64, bytes: u64) -> Result<Span, &'static str> {
        if bytes == 0 || (address | bytes | self.start | self.end) & 4095 != 0
            || self.start >= self.end || address < self.start {
            return Err("owned exact reservation geometry");
        }
        let end = address.checked_add(bytes).filter(|&end| end <= self.end)
            .ok_or("owned window exhausted")?;
        if address >= self.next {
            return self.advance(address, end);
        }
        for i in 0..self.count {
            let hole = self.free[i].ok_or("owned free metadata")?;
            if hole.start > address { break; }
            if end <= hole.end {
                if !self.carve(i, hole, address, end) {
                    return Err("owned exact metadata allocation");
                }
                return Ok(Span { start: address, end });
            }
        }
        Err("owned exact range unavailable")
    }
    fn carve(&mut self, i: usize, hole: Span, start: u64, end: u64) -> bool {
        match (start != hole.start, end != hole.end) {
            (false, false) => self.remove(i),
            (true, false) => self.free[i] = Some(Span { start: hole.start, end: start }),
            (false, true) => self.free[i] = Some(Span { start: end, end: hole.end }),
            (true, true) => {
                if !self.prepare_slot() { return false; }
                self.free.copy_within(i + 1..self.count, i + 2);
                self.free[i] = Some(Span { start: hole.start, end: start });
                self.free[i + 1] = Some(Span { start: end, end: hole.end });
                self.count += 1;
            }
        }
        true
    }
    fn advance(&mut self, start: u64, end: u64) -> Result<Span, &'static str> {
        if start!=self.next {
            if !self.prepare_slot() {return Err("owned alignment metadata allocation");}
            self.free[self.count]=Some(Span{start:self.next,end:start});
            self.count+=1;
        }
        self.next=end;
        Ok(Span{start,end})
    }
    /// Caller proves the entire span is vacant, all prior users quiescent, and
    /// this is its sole retirement. False means bounded metadata was full: the
    /// retired virtual hole is forgotten, never confused with live storage.
    pub(super) fn release(&mut self,span:Span)->Result<bool,&'static str> {
        if span.start<self.start || span.end>self.next || span.start>=span.end || (span.start|span.end)&4095!=0 {
            return Err("owned retirement geometry");
        }
        let mut at=0;
        while at<self.count {
            let hole=self.free[at].ok_or("owned free metadata")?;
            if hole.end>span.start {break;} at+=1;
        }
        if at<self.count && self.free[at].ok_or("owned free metadata")?.start<span.end {
            return Err("owned retirement overlap");
        }
        if span.end==self.next {
            self.next=span.start;
            while self.count!=0 {
                let tail=self.free[self.count-1].ok_or("owned free metadata")?;
                if tail.end!=self.next {break;}
                self.next=tail.start;self.remove(self.count-1);
            }
            return Ok(true);
        }
        let left=at.checked_sub(1).and_then(|i|self.free[i]).filter(|h|h.end==span.start);
        let right=self.free.get(at).copied().flatten().filter(|h|h.start==span.end);
        match (left,right) {
            (Some(l),Some(r))=>{self.free[at-1]=Some(Span{start:l.start,end:r.end});self.remove(at);}
            (Some(l),None)=>self.free[at-1]=Some(Span{start:l.start,end:span.end}),
            (None,Some(r))=>self.free[at]=Some(Span{start:span.start,end:r.end}),
            (None,None)=>{
                if !self.prepare_slot() {return Ok(false);}
                for i in (at..self.count).rev(){self.free[i+1]=self.free[i];}
                self.free[at]=Some(span);self.count+=1;
            }
        }
        Ok(true)
    }
    fn remove(&mut self,at:usize) {
        for i in at+1..self.count {self.free[i-1]=self.free[i];}
        self.count-=1;self.free[self.count]=None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const PAGE: u64 = 4096;

    #[test]
    fn exact_tail_hole_split_and_coalescing() {
        let mut arena = Arena::<2>::new(PAGE, 10 * PAGE);
        let tail = arena.reserve_exact(8 * PAGE, 2 * PAGE).unwrap();
        let mid = arena.reserve_exact(3 * PAGE, 2 * PAGE).unwrap();
        assert_eq!((mid.start(), mid.end()), (3 * PAGE, 5 * PAGE));
        let right = arena.reserve_exact(5 * PAGE, 3 * PAGE).unwrap();
        let left = arena.reserve(2 * PAGE).unwrap();
        assert_eq!(left.start(), PAGE);
        for span in [left, right, mid] { assert!(arena.release(span).unwrap()); }
        let whole = arena.reserve_exact(PAGE, 7 * PAGE).unwrap();
        assert!(arena.release(whole).unwrap());
        assert!(arena.release(tail).unwrap());
        assert_eq!(arena.next, PAGE);
        assert_eq!(arena.count, 0);
    }

    #[test]
    fn exact_errors_preserve_holes_and_tail() {
        let mut arena = Arena::<1>::new(PAGE, 10 * PAGE);
        let live = arena.reserve_exact(5 * PAGE, 2 * PAGE).unwrap();
        for (start, bytes) in [
            (0, PAGE), (PAGE + 1, PAGE), (PAGE, 0), (PAGE, PAGE + 1),
            (10 * PAGE, PAGE), (u64::MAX - PAGE + 1, PAGE),
            (5 * PAGE, PAGE), (4 * PAGE, 2 * PAGE), (6 * PAGE, 3 * PAGE),
            (2 * PAGE, PAGE), (8 * PAGE, PAGE),
        ] {
            assert!(arena.reserve_exact(start, bytes).is_err());
            assert_eq!(arena.next, live.end());
            assert_eq!(&arena.free[..], &[Some(Span { start: PAGE, end: live.start() })]);
        }
        let first = arena.reserve_exact(PAGE, PAGE).unwrap();
        let last = arena.reserve_exact(4 * PAGE, PAGE).unwrap();
        assert!(arena.release(first).unwrap());
        assert!(arena.release(last).unwrap());
        assert!(arena.release(live).unwrap());
        assert_eq!(arena.reserve_exact(PAGE, 9 * PAGE).unwrap().end(), 10 * PAGE);
    }
}
