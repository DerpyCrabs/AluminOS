//! A logical NIC retains its MAC across physical USB generations. Lost frames
//! are never replayed here; transport protocols own retransmission and timeouts.
use aluminos_net::{Error,FrameRef,FrameSink,MacAddress,NetworkDevice};
use super::{channel::Client,directory::{Directory,Key}};
pub struct Connection{key:Key,mac:MacAddress,client:Option<Client>}
impl Connection{
    pub fn claim(directory:&Directory,key:Key)->Result<Self,Error>{
        let client=directory.claim(key)?;let mac=client.mac_address();Ok(Self{key,mac,client:Some(client)})
    }
    /// No MMIO or scheduling. Directory and channel locks are never nested.
    /// A closed generation stays retired even if its discovery entry lingers.
    pub fn refresh(&mut self,directory:&Directory)->Result<bool,Error>{
        if self.client.as_ref().is_some_and(|c|c.prepare_wait().is_ok()){return Ok(false);}
        self.client=None;
        let candidates:alloc::vec::Vec<_>=directory.list().into_iter().filter(|d|d.available && d.key.owner==self.key.owner && d.key!=self.key && d.mac==self.mac).collect();
        if candidates.len()>1{return Err(Error::Device);}
        let Some(next)=candidates.first() else{return Ok(false);};
        match directory.claim(next.key){
            Ok(client)=>{self.client=Some(client);self.key=next.key;Ok(true)},
            Err(Error::Busy|Error::Device)=>Ok(false),Err(e)=>Err(e),
        }
    }
    pub fn prepare_wait(&self)->Result<bool,Error>{
        match &self.client{Some(c)=>match c.prepare_wait(){Err(Error::Device)=>Ok(false),r=>r},None=>Ok(false)}
    }
    pub fn key(&self)->Key{self.key}
}
impl NetworkDevice for Connection{
    fn mac_address(&self)->MacAddress{self.mac}
    fn transmit(&mut self,frame:FrameRef<'_>)->Result<(),Error>{
        match &mut self.client{Some(c)=>match c.transmit(frame){Err(Error::Device)=>Err(Error::Busy),r=>r},None=>Err(Error::Busy)}
    }
    fn poll(&mut self,budget:usize,sink:&mut dyn FrameSink)->Result<usize,Error>{
        match &mut self.client{Some(c)=>match c.poll(budget,sink){Err(Error::Device)=>Ok(0),r=>r},None=>Ok(0)}
    }
}
