//! Composition on the USB controller's owning home. Only the returned client
//! crosses to the network worker; no controller borrow survives an advance.
use alloc::sync::Arc;
use aluminos_net::FrameSink;
use super::{Interface,setup::Ready,channel::{self,Client,Owner,Notify},receive::{self,Receive},transmit::{self,Transmit}};
use crate::{Error,Result};
pub struct Session<K:Copy>{interface:Interface,owner:Owner,rx:Receive<K>,tx:Option<Transmit<K>>,closing:bool,closed:bool}
impl<K:Copy> Session<K>{
    pub fn new(ready:Ready,notify:Arc<dyn Notify>)->(Self,Client){
        let (owner,client)=channel::pair(ready.mac,notify);
        (Self{interface:ready.interface,owner,rx:Receive::new(ready.interface),tx:None,closing:false,closed:false},client)
    }
    /// Ready CPU work, not a periodic poll requirement. Pending transfer events
    /// come from the controller IRQ; only TX contributes a timeout deadline.
    pub fn ready(&self)->bool{
        !self.closed && (self.closing || self.owner.has_request() || (self.owner.can_receive() && self.rx.ready()))
    }
    pub fn closed(&self)->bool{self.closed}
    pub fn deadline<T:transmit::Transport<Token=K>>(&self,t:&T)->Result<Option<u64>>{
        match &self.tx{Some(tx)=>tx.deadline(t),None=>Ok(None)}
    }
    /// At most one TX receipt and one RX frame/empty receipt per advance.
    /// TX progresses independently of RX backpressure. Errors revoke the client
    /// before cancellation; retain this session until close succeeds or the
    /// controller itself has been stopped and its DMA ownership fenced.
    pub fn advance<T>(&mut self,t:&mut T)->Result<usize>
    where T:transmit::Transport<Token=K>+receive::Transport<Token=K>{
        if self.closed{return Ok(0);}
        if self.closing || self.owner.closed(){self.close(t)?;return Ok(0);}
        match self.advance_inner(t){Ok(n)=>Ok(n),Err(e)=>{self.close(t)?;Err(e)}}
    }
    fn advance_inner<T>(&mut self,t:&mut T)->Result<usize>
    where T:transmit::Transport<Token=K>+receive::Transport<Token=K>{
        let mut completed=0;
        if let Some(tx)=&mut self.tx{
            if tx.advance(t)?{self.tx=None;self.owner.transmitted().map_err(|_|Error::Disconnected)?;completed+=1;}
        }else if let Some(frame)=self.owner.take_transmit(){
            self.tx=Some(Transmit::start(t,self.interface,frame.as_ref())?);
        }
        if self.rx.advance(t,&mut self.owner)?{completed+=1;}
        Ok(completed)
    }
    /// Try both fences even if one fails. The failed token remains retained for
    /// a later close attempt; success cannot be inferred from client revocation.
    pub fn close<T>(&mut self,t:&mut T)->Result<()>
    where T:transmit::Transport<Token=K>+receive::Transport<Token=K>{
        if self.closed{return Ok(());}self.closing=true;self.owner.close();
        let tx=match &mut self.tx{Some(tx)=>tx.cancel(t),None=>Ok(())};
        if tx.is_ok(){self.tx=None;}
        let rx=self.rx.cancel(t);
        tx?;rx?;self.closed=true;Ok(())
    }
}
