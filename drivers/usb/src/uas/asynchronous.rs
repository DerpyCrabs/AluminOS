//! Owned UAS commands. Normal polling acquires at most one transfer receipt.
use alloc::vec::Vec;
mod recovery;
use super::{Interface,Mode,Receipt,Status,command};
use crate::{Error,Result,bot::{OwnedData,TransferResult}};
/// submit_out copies its input; poll never borrows caller memory for DMA.
/// A failed fence retains ownership. cancel Bounds means the token has already
/// retired; all other cancellation failures must keep the token retryable.
pub trait Transport {
    type Token:Copy;
    fn submit_in(&mut self,endpoint:u8,stream:u16,length:usize)->Result<Self::Token>;
    fn submit_out(&mut self,endpoint:u8,stream:u16,bytes:&[u8])->Result<Self::Token>;
    fn poll(&mut self,token:Self::Token,bytes:&mut[u8])->Result<Option<TransferResult>>;
    fn cancel(&mut self,token:Self::Token)->Result<()>;
    fn deadline(&self,token:Self::Token)->Result<u64>;
    fn clear_halt(&mut self,endpoint:u8)->Result<()>;
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct Ticket {owner:u64,sequence:u64,tag:u16}
impl Ticket {pub fn tag(self)->u16{self.tag}}
#[derive(Debug,PartialEq,Eq)]
pub struct Reply {pub ticket:Ticket,pub status:u8,pub qualifier:u16,pub sense:Vec<u8>,pub processed:usize,pub data:OwnedData}
struct Request<K> {
    ticket:Ticket,lun:u8,data:OwnedData,command:Option<K>,status:Option<K>,transfer:Option<K>,
    status_bytes:[u8;268],terminal:Option<(u16,u8,Vec<u8>)>,processed:Option<usize>,ready:bool,turn:bool,
}
pub struct Device<K:Copy> {owner:u64,sequence:u64,interface:Interface,requests:Vec<Option<Request<K>>>,failed:bool,luns:[bool;256],used_tags:Vec<bool>,recovery_token:Option<K>,recovery_broken:bool}
impl<K:Copy> Device<K> {
    pub fn new(interface:Interface)->Result<Self>{
        static NEXT:core::sync::atomic::AtomicU64=core::sync::atomic::AtomicU64::new(1);
        let owner=NEXT.fetch_update(core::sync::atomic::Ordering::Relaxed,core::sync::atomic::Ordering::Relaxed,|n|n.checked_add(1)).map_err(|_|Error::Bounds)?;
        let count=match interface.mode{Mode::HighSpeed=>1,Mode::SuperSpeed{streams}=>usize::from(streams.min(16).saturating_sub(1))};
        if count==0{return Err(Error::Bounds);}
        Ok(Self{owner,sequence:0,interface,requests:(0..count).map(|_|None).collect(),failed:false,luns:[false;256],used_tags:alloc::vec![false;count],recovery_token:None,recovery_broken:false})
    }
    /// One SS stream tag is reserved for task-management IUs.
    pub fn recovery_tag(&self)->u16{match self.interface.mode{Mode::HighSpeed=>u16::MAX,Mode::SuperSpeed{streams}=>streams.min(16)}}
    pub fn needs_recovery(&self)->bool{self.failed}
    pub fn active(&self)->usize{self.requests.iter().filter(|r|r.is_some()).count()+usize::from(self.recovery_token.is_some())}
    fn index(&self,ticket:Ticket)->Result<usize>{
        let index=usize::from(ticket.tag.checked_sub(1).ok_or(Error::Bounds)?);
        self.requests.get(index).and_then(Option::as_ref).filter(|r|r.ticket==ticket).map(|_|index).ok_or(Error::Bounds)
    }
    fn stream(&self,tag:u16)->u16{if matches!(self.interface.mode,Mode::SuperSpeed{..}){tag}else{0}}
    pub fn start<T:Transport<Token=K>>(&mut self,t:&mut T,lun:u8,cdb:&[u8],data:OwnedData)->Result<Ticket>{
        if self.failed{return Err(Error::Controller);}
        if self.requests.iter().flatten().any(|r|r.command.is_some()){return Err(Error::Busy);}
        let index=self.requests.iter().position(Option::is_none).ok_or(Error::Busy)?;
        let length=match &data{OwnedData::None=>0,OwnedData::In(b)|OwnedData::Out(b)=>b.len()};
        if length>4096 || (length==0 && !matches!(data,OwnedData::None)){return Err(Error::Bounds);}
        let tag=index as u16+1;let bytes=command(tag,lun,cdb)?;
        self.sequence=self.sequence.checked_add(1).ok_or(Error::Bounds)?;
        let ticket=Ticket{owner:self.owner,sequence:self.sequence,tag};
        self.luns[usize::from(lun)]=true;self.used_tags[index]=true;
        let token=match t.submit_out(self.interface.command.address,0,&bytes){Ok(k)=>k,Err(e)=>{self.failed=true;return Err(e);}};
        self.requests[index]=Some(Request{ticket,lun,data,command:Some(token),status:None,transfer:None,status_bytes:[0;268],terminal:None,processed:if length==0{Some(0)}else{None},ready:false,turn:false});
        Ok(ticket)
    }
    pub fn deadline<T:Transport<Token=K>>(&self,t:&T,ticket:Ticket)->Result<Option<u64>>{
        let r=self.requests[self.index(ticket)?].as_ref().unwrap();let mut deadline=None;
        for token in [r.command,r.status,r.transfer].into_iter().flatten(){let d=t.deadline(token)?;deadline=Some(deadline.map_or(d,|old:u64|old.min(d)));}Ok(deadline)
    }
    pub fn poll<T:Transport<Token=K>>(&mut self,t:&mut T,ticket:Ticket)->Result<Option<Reply>>{
        let index=self.index(ticket)?;if self.failed{return Err(Error::Controller);}
        let stream=self.stream(ticket.tag);let i=self.interface;let r=self.requests[index].as_mut().unwrap();
        let result=(||{
            if let Some(token)=r.command {
                let Some(receipt)=t.poll(token,&mut[])? else{return Ok(false);};r.command=None;
                if receipt.stalled || receipt.bytes!=32{return Err(Error::Completion);}
                r.status=Some(t.submit_in(i.status.address,stream,r.status_bytes.len())?);
                if stream!=0 && r.processed.is_none(){submit_data(t,i,stream,r)?;}
                return Ok(false);
            }
            // Alternate the data/status lanes so a pending data packet cannot
            // hide CHECK CONDITION or status-before-data completion ordering.
            r.turn=!r.turn;
            if r.transfer.is_some() && (r.turn || r.status.is_none()) {
                let token=r.transfer.unwrap();
                let receipt=match &mut r.data{OwnedData::In(b)=>t.poll(token,b)?,OwnedData::Out(_)=>t.poll(token,&mut[])?,OwnedData::None=>return Err(Error::Completion)};
                let Some(receipt)=receipt else{return Ok(false);};r.transfer=None;
                let length=match &r.data{OwnedData::In(b)|OwnedData::Out(b)=>b.len(),OwnedData::None=>0};
                if receipt.stalled || receipt.bytes>length || (matches!(r.data,OwnedData::Out(_)) && receipt.bytes!=length){return Err(Error::Completion);}
                r.processed=Some(receipt.bytes);
            }else if let Some(token)=r.status {
                let Some(receipt)=t.poll(token,&mut r.status_bytes)? else{return Ok(false);};r.status=None;
                if receipt.stalled || receipt.bytes>r.status_bytes.len(){return Err(Error::Completion);}
                let receipt=Receipt::for_tag(&r.status_bytes[..receipt.bytes],ticket.tag)?;
                match receipt.status {
                    Status::ReadReady|Status::WriteReady=>{
                        let incoming=matches!(r.data,OwnedData::In(_));
                        if stream!=0 || r.ready || r.processed.is_some() || incoming!=matches!(receipt.status,Status::ReadReady){return Err(Error::Completion);}
                        r.ready=true;submit_data(t,i,stream,r)?;
                        r.status=Some(t.submit_in(i.status.address,stream,r.status_bytes.len())?);
                    },
                    Status::Sense{qualifier,status,sense}=>{
                        if r.terminal.is_some(){return Err(Error::Completion);}
                        r.terminal=Some((qualifier,status,sense.to_vec()));
                        if status!=0 && r.processed.is_none(){
                            // Failure before data: no stale buffer is returned.
                            // Fencing one streamed endpoint may cancel peers;
                            // prohibit new admission until class-level recovery.
                            if let Some(token)=r.transfer{t.cancel(token)?;r.transfer=None;self.failed=true;}
                            r.processed=Some(0);
                        }else if stream==0 && r.processed.is_none() && !r.ready{return Err(Error::Completion);}
                    },
                    Status::Response{..}=>return Err(Error::Completion),
                }
            }
            Ok(r.terminal.is_some() && r.processed.is_some() && r.transfer.is_none())
        })();
        match result {
            Ok(true)=>{
                let r=self.requests[index].take().unwrap();let (qualifier,status,sense)=r.terminal.unwrap();
                if !self.failed {
                    self.used_tags[index]=false;
                    if !self.requests.iter().flatten().any(|other|other.lun==r.lun){self.luns[usize::from(r.lun)]=false;}
                }
                Ok(Some(Reply{ticket,status,qualifier,sense,processed:r.processed.unwrap(),data:r.data}))
            },
            Ok(false)=>Ok(None),
            Err(e)=>{self.failed=true;Err(e)},
        }
    }
    /// This fences transport ownership, not SCSI task state. Device remains
    /// failed until a later class reset/disconnect workflow establishes reuse.
    pub fn cancel_all<T:Transport<Token=K>>(&mut self,t:&mut T)->Result<()> {
        self.failed=true;
        if let Some(token)=self.recovery_token{match t.cancel(token){Ok(())|Err(Error::Bounds)=>self.recovery_token=None,Err(e)=>return Err(e)}}
        for request in &mut self.requests {
            if let Some(r)=request {
                for token in [&mut r.command,&mut r.status,&mut r.transfer] {
                    if let Some(k)=*token{match t.cancel(k){Ok(())|Err(Error::Bounds)=>*token=None,Err(e)=>return Err(e)}}
                }
            }
            *request=None;
        }Ok(())
    }
}
fn submit_data<T:Transport>(t:&mut T,i:Interface,stream:u16,r:&mut Request<T::Token>)->Result<()> {
    r.transfer=Some(match &r.data{
        OwnedData::In(b)=>t.submit_in(i.input.address,stream,b.len())?,
        OwnedData::Out(b)=>t.submit_out(i.output.address,stream,b)?,
        OwnedData::None=>return Err(Error::Completion),
    });Ok(())
}
