//! Immutable completed I/O, either uniquely owned or shared with a cache.
//! There is deliberately no mutable slice: writers must obtain a private Vec.
use alloc::{sync::Arc,vec::Vec};
use core::{ops::{Deref,Range}};
use crate::Error;

#[derive(Clone,Debug)]
enum Backing {Owned(Vec<u8>),Shared(Arc<Vec<u8>>)}
#[derive(Clone,Debug)]
pub struct ReadBuffer {backing:Backing,start:usize,end:usize}
impl From<Vec<u8>> for ReadBuffer {
    fn from(bytes:Vec<u8>)->Self {let end=bytes.len();Self{backing:Backing::Owned(bytes),start:0,end}}
}
impl Deref for ReadBuffer {
    type Target=[u8];
    fn deref(&self)->&[u8] {
        let bytes=match &self.backing {Backing::Owned(v)=>v.as_slice(),Backing::Shared(v)=>v.as_slice()};
        &bytes[self.start..self.end]
    }
}
impl AsRef<[u8]> for ReadBuffer {fn as_ref(&self)->&[u8]{self}}
impl<T:AsRef<[u8]>+?Sized> PartialEq<T> for ReadBuffer {fn eq(&self,other:&T)->bool{self.as_ref()==other.as_ref()}}
impl Eq for ReadBuffer {}
impl<const N:usize> TryFrom<ReadBuffer> for [u8;N] {
    type Error=core::array::TryFromSliceError;
    fn try_from(bytes:ReadBuffer)->Result<Self,Self::Error>{bytes.as_ref().try_into()}
}
impl ReadBuffer {
    /// Charge the complete retained allocation, even for a small view.
    pub fn capacity(&self)->usize {match &self.backing{Backing::Owned(v)=>v.capacity(),Backing::Shared(v)=>v.capacity()}}
    pub fn truncate(&mut self,length:usize){self.end=self.start+length.min(self.len());}
    /// Transfer an immutable subview without allocating another owner record.
    pub fn view(mut self,range:Range<usize>)->Result<Self,Error>{
        if range.start>range.end || range.end>self.len(){return Err(Error::Bounds);}
        self.end=self.start+range.end;self.start+=range.start;Ok(self)
    }
    /// Allocation failure leaves the original owned transfer intact.
    pub fn share(&mut self)->Result<Self,Error>{self.slice(0..self.len())}
    pub fn slice(&mut self,range:Range<usize>)->Result<Self,Error>{
        if range.start>range.end || range.end>self.len(){return Err(Error::Bounds);}
        if let Backing::Owned(bytes)=&mut self.backing {
            let mut owner=Arc::try_new(Vec::new()).map_err(|_|Error::Resources)?;
            *Arc::get_mut(&mut owner).expect("fresh read owner")=core::mem::take(bytes);
            self.backing=Backing::Shared(owner);
        }
        let Backing::Shared(owner)=&self.backing else{unreachable!()};
        Ok(Self{backing:Backing::Shared(owner.clone()),start:self.start+range.start,end:self.start+range.end})
    }
    /// Reuse exclusive backing; copy only when another reader still retains it.
    pub fn into_vec(self)->Result<Vec<u8>,Error>{
        let mut bytes=match self.backing {
            Backing::Owned(v)=>v,
            Backing::Shared(owner)=>match Arc::try_unwrap(owner){
                Ok(v)=>v,
                Err(owner)=>return copy(&owner[self.start..self.end]),
            },
        };
        if self.start!=0{bytes.copy_within(self.start..self.end,0);}
        bytes.truncate(self.end-self.start);Ok(bytes)
    }
}
fn copy(bytes:&[u8])->Result<Vec<u8>,Error>{
    let mut result=Vec::new();result.try_reserve_exact(bytes.len()).map_err(|_|Error::Resources)?;
    result.extend_from_slice(bytes);Ok(result)
}
