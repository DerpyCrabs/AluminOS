//! Private numeric bookkeeping, not ownership authority. Only an affine mapping
//! owner may retire its exact reservation after verified unmap and invalidation.
#![forbid(unsafe_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Span { start:u64, end:u64 }
impl Span {
    pub(super) fn start(self)->u64 {self.start}
    pub(super) fn end(self)->u64 {self.end}
}
pub(super) struct Arena<const N:usize> {
    start:u64, end:u64, next:u64, free:[Option<Span>;N], count:usize,
}
impl<const N:usize> Arena<N> {
    pub(super) const fn new(start:u64,end:u64)->Self {
        Self{start,end,next:start,free:[None;N],count:0}
    }
    pub(super) fn reserve(&mut self,bytes:u64)->Result<Span,&'static str> {
        if bytes==0 || bytes&4095!=0 || self.start&4095!=0 || self.end&4095!=0 || self.start>=self.end {
            return Err("owned reservation geometry");
        }
        for i in 0..self.count {
            let hole=self.free[i].ok_or("owned free metadata")?;
            if hole.end-hole.start>=bytes {
                let result=Span{start:hole.start,end:hole.start+bytes};
                if result.end==hole.end {self.remove(i);} else {self.free[i]=Some(Span{start:result.end,end:hole.end});}
                return Ok(result);
            }
        }
        let end=self.next.checked_add(bytes).filter(|end|*end<=self.end).ok_or("owned window exhausted")?;
        let result=Span{start:self.next,end};self.next=end;Ok(result)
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
                if self.count==N {return Ok(false);}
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
