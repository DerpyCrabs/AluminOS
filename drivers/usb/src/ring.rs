//! xHCI 1.2 §4.9/6.4: software producer and event consumer cycle state.
//! Callers publish the parameter/status before the cycle bit, and acquire DMA
//! after observing an event cycle. Numeric addresses alone grant no DMA access.
use crate::{Error, Result};
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Trb {pub parameter:u64,pub status:u32,pub control:u32}
impl Trb {
    pub fn new(kind:u8,parameter:u64,status:u32,flags:u32)->Self {
        Self {parameter,status,control:(u32::from(kind)<<10)|flags}
    }
    pub fn kind(self)->u8 {((self.control>>10)&63) as u8}
    pub fn completion(self)->u8 {(self.status>>24) as u8}
    pub fn slot(self)->u8 {(self.control>>24) as u8}
    pub fn endpoint(self)->u8 {((self.control>>16)&31) as u8}
}
#[derive(Debug)]
pub struct Producer {base:u64,entries:usize,next:usize,cycle:bool,pending:usize}
#[derive(Debug)]
pub struct Submission {pub offset:usize,pub trb:Trb,pub link:Option<(usize,Trb)>}
impl Producer {
    pub fn new(base:u64,entries:usize)->Result<Self> {
        if base%64!=0 || !(16..=4096).contains(&entries) || base.checked_add((entries*16) as u64).is_none() {return Err(Error::Bounds);}
        Ok(Self {base,entries,next:0,cycle:true,pending:0})
    }
    pub fn submit(&mut self,mut trb:Trb)->Result<Submission> {
        if self.pending>=self.entries-2 {return Err(Error::Busy);}
        let offset=self.next*16;
        trb.control=(trb.control&!1)|u32::from(self.cycle);
        self.next+=1;self.pending+=1;
        let link=if self.next==self.entries-1 {
            let link=Trb::new(6,self.base,0,2|u32::from(self.cycle));
            self.next=0;self.cycle=!self.cycle;
            Some(((self.entries-1)*16,link))
        } else {None};
        Ok(Submission {offset,trb,link})
    }
    /// Next producer position and cycle, for Set TR Dequeue after DMA quiescence.
    pub fn dequeue(&self)->u64 {self.base+self.next as u64*16 | u64::from(self.cycle)}
    pub fn available(&self)->usize {self.entries-2-self.pending}
    pub fn complete(&mut self,count:usize)->Result<()> {
        if count==0 || count>self.pending {return Err(Error::Completion);}
        self.pending-=count;Ok(())
    }
}
pub struct Consumer {entries:usize,next:usize,cycle:bool}
impl Consumer {
    pub fn new(entries:usize)->Result<Self> {
        if !(16..=4096).contains(&entries) {return Err(Error::Bounds);}
        Ok(Self {entries,next:0,cycle:true})
    }
    pub fn offset(&self)->usize {self.next*16}
    pub fn ready(&self,control:u32)->bool {control&1==u32::from(self.cycle)}
    pub fn advance(&mut self) {
        self.next+=1;
        if self.next==self.entries {self.next=0;self.cycle=!self.cycle;}
    }
}
