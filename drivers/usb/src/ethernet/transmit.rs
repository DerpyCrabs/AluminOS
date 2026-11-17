//! One owned Ethernet frame in flight. CDC frame termination belongs to the
//! same operation as its payload: success requires the terminating ZLP too.
use alloc::vec::Vec;
use aluminos_net::FrameRef;
use super::{Interface,Mode,rndis};
use crate::{Error,Result,bot::TransferResult};
pub trait Transport {
    type Token:Copy;
    /// Copies bytes before returning a token; caller storage is never DMA-owned.
    fn submit(&mut self,endpoint:u8,bytes:&[u8])->Result<Self::Token>;
    /// A completed receipt retires the token. Error may retain ownership; cancel
    /// must fence it, or return Bounds only when the token is already retired.
    fn poll(&mut self,token:Self::Token)->Result<Option<TransferResult>>;
    fn cancel(&mut self,token:Self::Token)->Result<()>;
    fn deadline(&self,token:Self::Token)->Result<u64>;
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum Phase {Payload,Terminator,Done,Failed}
pub struct Transmit<K:Copy> {endpoint:u8,bytes:Vec<u8>,zlp:bool,phase:Phase,token:Option<K>}
impl<K:Copy> Transmit<K> {
    pub fn start<T:Transport<Token=K>>(t:&mut T,interface:Interface,frame:FrameRef<'_>)->Result<Self> {
        let packet=usize::from(interface.output.packet);
        if packet==0{return Err(Error::Descriptor);}
        let bytes=match interface.mode {Mode::Cdc{..}=>frame.bytes().to_vec(),Mode::Rndis=>rndis::encode(frame)};
        let zlp=matches!(interface.mode,Mode::Cdc{..}) && bytes.len()%packet==0;
        let token=t.submit(interface.output.address,&bytes)?;
        Ok(Self{endpoint:interface.output.address,bytes,zlp,phase:Phase::Payload,token:Some(token)})
    }
    /// At most one transfer receipt is consumed. True acknowledges the complete
    /// frame once; a failed or completed operation cannot be advanced again.
    pub fn advance<T:Transport<Token=K>>(&mut self,t:&mut T)->Result<bool> {
        if matches!(self.phase,Phase::Done|Phase::Failed){return Err(Error::Bounds);}
        let result=self.advance_inner(t);
        if result.is_err(){self.phase=Phase::Failed;}result
    }
    fn advance_inner<T:Transport<Token=K>>(&mut self,t:&mut T)->Result<bool> {
        let Some(receipt)=t.poll(self.token.unwrap())? else{return Ok(false);};
        self.token=None;
        if receipt.stalled{return Err(Error::Stall);}
        let expected=if self.phase==Phase::Payload{self.bytes.len()}else{0};
        if receipt.bytes!=expected{return Err(Error::Completion);}
        if self.phase==Phase::Payload && self.zlp {
            self.phase=Phase::Terminator;
            self.token=Some(t.submit(self.endpoint,&[])?);
            Ok(false)
        }else{self.phase=Phase::Done;Ok(true)}
    }
    pub fn deadline<T:Transport<Token=K>>(&self,t:&T)->Result<Option<u64>> {
        self.token.map(|token|t.deadline(token)).transpose()
    }
    /// Cancellation never acknowledges delivery or replays bytes. A failed fence
    /// keeps the token, so shutdown/recovery can retry the ownership fence.
    pub fn cancel<T:Transport<Token=K>>(&mut self,t:&mut T)->Result<()> {
        self.phase=Phase::Failed;
        if let Some(token)=self.token {
            match t.cancel(token){Ok(())|Err(Error::Bounds)=>self.token=None,Err(e)=>return Err(e)}
        }
        Ok(())
    }
}
