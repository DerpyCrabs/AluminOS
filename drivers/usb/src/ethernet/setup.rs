//! Incremental class admission. Each advance issues at most one bounded control
//! transfer. No NIC is published until MAC and packet filter are acknowledged.
use super::{Interface,Mode,mac,mac_string,rndis};
use crate::{Error,Result};
use aluminos_net::MacAddress;

pub trait Control {
    fn control(&mut self,setup:[u8;8],data:&mut[u8])->Result<usize>;
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct Ready {pub interface:Interface,pub mac:MacAddress,pub connected:Option<bool>}
#[derive(Clone,Copy)]
enum Step {Languages,Mac(u16),CdcFilter,Send(u32),Receive(u32),Done,Failed}
pub struct Setup {interface:Interface,step:Step,mac:Option<MacAddress>,connected:Option<bool>,empty:u8}
impl Setup {
    pub fn new(interface:Interface)->Self {
        Self{interface,step:match interface.mode{Mode::Cdc{..}=>Step::Languages,Mode::Rndis=>Step::Send(1)},mac:None,connected:None,empty:0}
    }
    /// A pending result permits the owner to yield between control transactions.
    /// Failure is sticky: re-enumeration must establish a fresh device session.
    pub fn advance<T:Control>(&mut self,t:&mut T)->Result<Option<Ready>> {
        if matches!(self.step,Step::Done|Step::Failed){return Err(Error::Bounds);}
        let result=self.advance_inner(t);
        if result.is_err(){self.step=Step::Failed;}result
    }
    fn advance_inner<T:Control>(&mut self,t:&mut T)->Result<Option<Ready>> {
        match self.step {
            Step::Languages=>{
                let mut bytes=[0;255];let n=t.control([0x80,6,0,3,0,0,255,0],&mut bytes)?;
                if !(4..=255).contains(&n) || n%2!=0 || usize::from(bytes[0])!=n || bytes[1]!=3{return Err(Error::Descriptor);}
                let language=u16::from_le_bytes([bytes[2],bytes[3]]);
                if language==0{return Err(Error::Descriptor);}
                self.step=Step::Mac(language);
            },
            Step::Mac(language)=>{
                let Mode::Cdc{mac_string:index,..}=self.interface.mode else{return Err(Error::Unsupported);};
                let mut bytes=[0;26];let [low,high]=language.to_le_bytes();
                if t.control([0x80,6,index,3,low,high,26,0],&mut bytes)?!=26{return Err(Error::Descriptor);}
                self.mac=Some(mac_string(&bytes)?);self.step=Step::CdcFilter;
            },
            Step::CdcFilter=>{
                // Directed and broadcast. No promiscuous admission by default.
                if t.control(self.interface.packet_filter(0x0c)?,&mut[])?!=0{return Err(Error::Completion);}
                return self.finish();
            },
            Step::Send(id)=>{
                let mut command=match id {1=>rndis::initialize(id)?,2=>rndis::query(id,rndis::CURRENT_ADDRESS)?,3=>rndis::query(id,rndis::MEDIA_CONNECT_STATUS)?,4=>rndis::filter(id,0x09)?,_=>return Err(Error::Bounds)};
                let [low,high]=(command.len() as u16).to_le_bytes();
                if t.control([0x21,0,0,0,self.interface.control,0,low,high],&mut command)?!=command.len(){return Err(Error::Completion);}
                self.empty=0;self.step=Step::Receive(id);
            },
            Step::Receive(id)=>{
                let mut bytes=[0;1024];
                let n=t.control([0xa1,1,0,0,self.interface.control,0,0,4],&mut bytes)?;
                if n>bytes.len(){return Err(Error::Completion);}
                // QEMU returns a single zero when the response queue is empty.
                // Never resend a command merely because its response is delayed.
                if n==0 || (n==1 && bytes[0]==0) {
                    self.empty+=1;if self.empty>=32{return Err(Error::Timeout);}return Ok(None);
                }
                let bytes=&bytes[..n];
                match id {
                    1=>{rndis::initialized(bytes,id)?;},
                    2=>{self.mac=Some(mac(rndis::queried(bytes,id)?)?);},
                    3=>{self.connected=Some(match rndis::queried(bytes,id)? {[0,0,0,0]=>true,[1,0,0,0]=>false,_=>return Err(Error::Completion)});},
                    4=>{rndis::filtered(bytes,id)?;return self.finish();},
                    _=>return Err(Error::Bounds),
                }
                self.step=Step::Send(id+1);
            },
            Step::Done|Step::Failed=>return Err(Error::Bounds),
        }
        Ok(None)
    }
    fn finish(&mut self)->Result<Option<Ready>> {
        let ready=Ready{interface:self.interface,mac:self.mac.ok_or(Error::Completion)?,connected:self.connected};
        self.step=Step::Done;Ok(Some(ready))
    }
}
