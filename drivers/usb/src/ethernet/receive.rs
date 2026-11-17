//! Bounded CPU-owned receive storage. Validate an entire USB completion before
//! exposing any frame; a full consumer never consumes the pending DMA receipt.
use alloc::{collections::VecDeque,vec::Vec};
use aluminos_net::{Frame,FrameRef,FrameSink};
use super::{Interface,Mode,rndis};
use crate::{Error,Result,bot::TransferResult};
pub const CAPACITY:usize=4096;
pub trait Transport {
    type Token:Copy;
    /// Persistent IN: idle NAKs must not become disk-style transfer timeouts.
    fn receive(&mut self,endpoint:u8,length:usize)->Result<Self::Token>;
    fn poll(&mut self,token:Self::Token,bytes:&mut[u8])->Result<Option<TransferResult>>;
    fn cancel(&mut self,token:Self::Token)->Result<()>;
}
pub struct Receive<K:Copy>{interface:Interface,token:Option<K>,bytes:Vec<u8>,frames:VecDeque<Frame>,failed:bool}
impl<K:Copy> Receive<K>{
    pub fn new(interface:Interface)->Self{Self{interface,token:None,bytes:alloc::vec![0;CAPACITY],frames:VecDeque::new(),failed:false}}
    /// One frame delivery (or empty completion) at most. False includes initial
    /// arming, idle reception and consumer backpressure. No transport call occurs
    /// when the sink cannot retain another frame.
    pub fn advance<T:Transport<Token=K>>(&mut self,t:&mut T,sink:&mut dyn FrameSink)->Result<bool>{
        if self.failed{return Err(Error::Bounds);}
        let result=self.advance_inner(t,sink);if result.is_err(){self.failed=true;}result
    }
    fn advance_inner<T:Transport<Token=K>>(&mut self,t:&mut T,sink:&mut dyn FrameSink)->Result<bool>{
        if !sink.can_receive(){return Ok(false);}
        if let Some(frame)=self.frames.pop_front(){sink.receive(frame.as_ref());return Ok(true);}
        let Some(token)=self.token else{self.token=Some(t.receive(self.interface.input.address,CAPACITY)?);return Ok(false);};
        let Some(receipt)=t.poll(token,&mut self.bytes)? else{return Ok(false);};
        self.token=None;
        if receipt.stalled{return Err(Error::Stall);}
        if receipt.bytes>CAPACITY{return Err(Error::Completion);}
        let bytes=&self.bytes[..receipt.bytes];
        // CDC may leave a terminating zero packet after an exact-MPS frame.
        if bytes.is_empty(){return Ok(true);}
        let mut frames=VecDeque::new();
        match self.interface.mode {
            Mode::Cdc{..}=>frames.push_back(Frame::copy_from(FrameRef::new(bytes).map_err(|_|Error::Bounds)?)),
            Mode::Rndis=>{
                let mut offset=0;
                while offset<bytes.len(){
                    let (frame,consumed)=rndis::decode(&bytes[offset..])?;
                    frames.push_back(Frame::copy_from(frame));offset+=consumed;
                }
            },
        }
        // No prefix delivery if a later message in the same completion failed.
        self.frames=frames;
        if let Some(frame)=self.frames.pop_front(){sink.receive(frame.as_ref());}
        Ok(true)
    }
    pub fn ready(&self)->bool{!self.failed && (self.token.is_none() || !self.frames.is_empty())}
    pub fn buffered(&self)->usize{self.frames.len()}
    /// Failed fences retain the token. Retired tokens may report Bounds, but
    /// no other error proves that device-visible storage can be reused.
    pub fn cancel<T:Transport<Token=K>>(&mut self,t:&mut T)->Result<()>{
        self.failed=true;self.frames.clear();
        if let Some(token)=self.token{match t.cancel(token){Ok(())|Err(Error::Bounds)=>self.token=None,Err(e)=>return Err(e)}}Ok(())
    }
}
