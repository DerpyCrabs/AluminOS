//! Owned-buffer BOT requests; every poll processes at most one bulk receipt.
use alloc::vec::Vec;
use super::{*,command::{Command,Payload,Step}};
/// Terminal poll errors retain/quiesce transport DMA; caller buffers contain
/// only CPU bytes. clear_halt/recovery may still perform bounded control I/O.
pub trait AsyncTransport:Transport {
    type Token:Copy;
    fn submit_in(&mut self,endpoint:u8,length:usize)->Result<Self::Token>;
    fn submit_out(&mut self,endpoint:u8,bytes:&[u8])->Result<Self::Token>;
    fn poll_transfer(&mut self,token:Self::Token,bytes:&mut[u8])->Result<Option<TransferResult>>;
    fn deadline(&self,token:Self::Token)->Result<u64>;
    fn cancel(&mut self,token:Self::Token)->Result<()>;
}
#[derive(Debug,PartialEq,Eq)]
pub enum OwnedData {None,In(Vec<u8>),Out(Vec<u8>)}
impl Payload for OwnedData {
    fn length(&self)->usize{match self{Self::None=>0,Self::In(b)|Self::Out(b)=>b.len()}}
    fn incoming(&self)->bool{matches!(self,Self::In(_))}
    fn present(&self)->bool{!matches!(self,Self::None)}
    fn transfer(&mut self)->Data<'_>{match self{Self::None=>Data::None,Self::In(b)=>Data::In(b),Self::Out(b)=>Data::Out(b)}}
}
#[derive(Debug,PartialEq,Eq)]
pub struct Reply {pub completion:Completion,pub data:OwnedData}
struct Pending<K>{command:Command<OwnedData>,token:K}
pub struct AsyncDevice<K:Copy>{device:Device,pending:Option<Pending<K>>}
impl<K:Copy> AsyncDevice<K> {
    pub fn new(device:Device)->Self{Self{device,pending:None}}
    pub fn into_device(self)->core::result::Result<Device,Self>{if self.pending.is_some(){Err(self)}else{Ok(self.device)}}
    pub fn max_lun(&self)->u8{self.device.max_lun()}
    pub fn needs_recovery(&self)->bool{self.device.needs_recovery()}
    pub fn active(&self)->bool{self.pending.is_some()}
    pub fn deadline<T:AsyncTransport<Token=K>>(&self,t:&T)->Result<Option<u64>>{
        self.pending.as_ref().map(|p|t.deadline(p.token)).transpose()
    }
    pub fn start<T:AsyncTransport<Token=K>>(&mut self,t:&mut T,lun:u8,cdb:&[u8],data:OwnedData)->Result<()> {
        if self.pending.is_some(){return Err(Error::Busy);}
        let mut command=self.device.begin(lun,cdb,data)?;
        let token=submit(t,&mut command)?;
        self.pending=Some(Pending{command,token});Ok(())
    }
    pub fn poll<T:AsyncTransport<Token=K>>(&mut self,t:&mut T)->Result<Option<Reply>> {
        let pending=self.pending.as_mut().ok_or(Error::Bounds)?;
        let result=(||{
            let (_,data)=pending.command.transfer()?;
            let receipt=match data {
                Data::In(bytes)=>t.poll_transfer(pending.token,bytes)?,
                Data::Out(_)=>t.poll_transfer(pending.token,&mut[])?,
                Data::None=>return Err(Error::Bounds),
            };
            let Some(receipt)=receipt else{return Ok(None);};
            match pending.command.accept(receipt)? {
                Step::Next{clear}=>{
                    if let Some(endpoint)=clear {t.clear_halt(endpoint)?;}
                    pending.token=submit(t,&mut pending.command)?;Ok(None)
                },
                Step::Done(completion)=>Ok(Some(completion)),
            }
        })();
        match result {
            Ok(Some(completion))=>{
                let pending=self.pending.take().unwrap();self.device.recovery=false;
                Ok(Some(Reply{completion,data:pending.command.data}))
            },
            Ok(None)=>Ok(None),
            Err(error)=>{self.pending=None;Err(error)},
        }
    }
    /// Cancellation never turns uncertain writes into successful/replayed I/O.
    /// A failed fence keeps the request retained and forbids reset/admission.
    pub fn cancel<T:AsyncTransport<Token=K>>(&mut self,t:&mut T)->Result<()> {
        let pending=self.pending.as_ref().ok_or(Error::Bounds)?;
        t.cancel(pending.token)?;self.pending=None;Ok(())
    }
    pub fn recover<T:Transport>(&mut self,t:&mut T)->Result<()> {
        if self.pending.is_some(){return Err(Error::Busy);}self.device.recover(t)
    }
}
fn submit<T:AsyncTransport>(t:&mut T,c:&mut Command<OwnedData>)->Result<T::Token>{
    let (endpoint,data)=c.transfer()?;
    match data {Data::In(b)=>t.submit_in(endpoint,b.len()),Data::Out(b)=>t.submit_out(endpoint,b),Data::None=>Err(Error::Bounds)}
}
