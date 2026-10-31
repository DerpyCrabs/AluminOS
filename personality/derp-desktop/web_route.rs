//! Explicitly activated native frontend route, owned by the existing UI owner.
//! Global browser request-ID admission belongs to the caller, before start().
use alloc::vec::Vec;
use aluminos_derp::{connection::ConnectionGeneration,local::{Ledger,Key,Reply,Body,Delivery,Decision,Output},native_backend::Library};
use aluminos_filesystem::AtomicReplace;
use aluminos_http::{Header,client::Request};
use crate::web;
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Error{Unavailable,Stale,NotDrained,Capacity,State}
pub struct Route<F:AtomicReplace>{
    library:Library<F>,assets:&'static[(&'static str,&'static str,&'static[u8])],
    ledger:Ledger,streams:Vec<Key>,generation:Option<ConnectionGeneration>,last:u64,revision:u64,
}
impl<F:AtomicReplace> Route<F>{
    pub fn new(library:Library<F>,assets:&'static[(&'static str,&'static str,&'static[u8])])->Result<Self,Error>{
        if !assets.iter().any(|(path,_,_)|*path=="/index.html"){return Err(Error::Unavailable);}
        let revision=library.revision();Ok(Self{library,assets,ledger:Ledger::memory_backed(),streams:Vec::new(),generation:None,last:0,revision})
    }
    pub fn activate(&mut self,generation:ConnectionGeneration)->Result<(),Error>{
        if self.generation.is_some()||self.ledger.active()!=0{return Err(Error::NotDrained);}
        if generation.0==0||generation.0<=self.last{return Err(Error::Stale);}
        self.generation=Some(generation);self.last=generation.0;Ok(())
    }
    pub fn stop(&mut self,generation:ConnectionGeneration){
        if self.generation==Some(generation){self.generation=None;}
        self.ledger.cancel_generation(generation);
    }
    pub fn library(&mut self)->&mut Library<F>{&mut self.library}
    pub fn active(&self)->usize{self.ledger.active()}
    pub fn generation(&self)->Option<ConnectionGeneration>{self.generation}
    pub fn retired(&self,generation:ConnectionGeneration)->bool{self.ledger.retired(generation)}
    pub fn start(&mut self,generation:ConnectionGeneration,request:&Request)->Result<Key,Error>{
        let active=self.generation.ok_or(Error::Unavailable)?;if active!=generation{return Err(Error::Stale);}
        let path=request.path.split(|byte|*byte==b'?').next().unwrap_or(b"");
        let stream=request.method==b"GET"&&path==b"/api/events/stream";
        if stream{self.streams.try_reserve(1).map_err(|_|Error::Capacity)?;}
        let key=self.ledger.reserve(generation).map_err(|_|Error::Capacity)?;
        // No foreign callback, yield or ownership handoff spans this reservation.
        let response=self.response(path,request);
        match response{
            Ok(reply)if self.generation==Some(generation)=>{
                if self.ledger.commit(key,reply).is_err(){self.ledger.abort(key);return Err(Error::State);}
                if stream{self.streams.push(key);}Ok(key)
            },
            result=>{self.ledger.abort(key);Err(match result{Err(error)=>error,Ok(_)=>Error::Stale})}
        }
    }
    fn response(&mut self,path:&[u8],request:&Request)->Result<Reply,Error>{
        if request.method==b"GET"||request.method==b"HEAD"{
            let lookup=if path==b"/desktop"||path==b"/desktop/"{b"/index.html".as_slice()}else{path};
            if let Some((_,mime,source))=self.assets.iter().find(|(path,_,_)|path.as_bytes()==lookup){
                let mut bytes=Vec::new();if request.method==b"GET"{bytes.try_reserve_exact(source.len()).map_err(|_|Error::Capacity)?;bytes.extend_from_slice(source);}
                let mut name=Vec::new();name.try_reserve_exact(12).map_err(|_|Error::Capacity)?;name.extend_from_slice(b"content-type");let mut value=Vec::new();value.try_reserve_exact(mime.len()).map_err(|_|Error::Capacity)?;value.extend_from_slice(mime.as_bytes());
                let mut headers=Vec::new();headers.try_reserve_exact(1).map_err(|_|Error::Capacity)?;headers.push(Header{name,value});return Ok(Reply{status:200,headers,body:Body::Finite(bytes)});
            }
        }
        if !path.starts_with(b"/api/"){return Ok(Reply{status:404,headers:Vec::new(),body:Body::Finite(Vec::new())});}
        web::dispatch(&mut self.library,request).map_err(|error|match error{web::WebError::Capacity=>Error::Capacity,web::WebError::Invalid=>Error::State})
    }
    pub fn cancel(&mut self,key:Key)->bool{self.ledger.cancel(key)}
    fn publish_revision(&mut self){
        if self.revision==self.library.revision(){return;}self.revision=self.library.revision();
        for key in &self.streams{
            let mut bytes=Vec::new();let message=b"data: {\"type\":\"resync-required\"}\n\n";
            // Failure closes the stream: reconnect re-reads native state. It
            // never silently drops the only mutation invalidation while online.
            if bytes.try_reserve_exact(message.len()).is_err(){self.ledger.cancel(*key);continue;}
            bytes.extend_from_slice(message);if self.ledger.push(*key,bytes).is_err(){self.ledger.cancel(*key);}
        }
    }
    pub fn take(&mut self)->Result<Option<Delivery>,Error>{self.publish_revision();self.ledger.take().map_err(|_|Error::Capacity)}
    pub fn decision(&self,delivery:&Delivery)->Decision{self.ledger.decision(delivery)}
    pub fn complete(&mut self,delivery:Delivery)->Result<(),Delivery>{
        let key=delivery.key();let terminal=matches!(delivery.output(),Output::Finish);self.ledger.complete(delivery)?;
        if terminal{self.streams.retain(|stream|*stream!=key);}Ok(())
    }
    pub fn return_delivery(&mut self,delivery:Delivery)->Result<(),Delivery>{self.ledger.return_delivery(delivery)}
}
