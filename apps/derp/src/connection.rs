//! Native app-server selection. The old session remains authoritative until
//! every producer has stopped; JavaScript admission is never completion proof.
use alloc::string::String;
use crate::{owned_string,Error};
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
#[repr(u32)]
pub enum Failure { InvalidOrigin=1, UnsupportedTransport, InOsUnavailable, Busy, NotDrained, CloseVeto, Capacity, Stale, Exhausted, Transport }
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct Origin(String);
impl Origin {
    /// Match the production native browser's HTTPS DNS routing capability.
    /// Paths, credentials, IP literals and HTTP are deliberately unsupported.
    pub fn parse(value:&str)->Result<Self,Failure> {
        let parsed=aluminos_http::origin::HttpsOrigin::parse(value).map_err(|error|match error{
            aluminos_http::origin::Error::Unsupported=>Failure::UnsupportedTransport,
            aluminos_http::origin::Error::Capacity=>Failure::Capacity,
            aluminos_http::origin::Error::Invalid=>Failure::InvalidOrigin,
        })?;
        let normalized=parsed.canonical().map_err(|_|Failure::Capacity)?;
        Ok(Self(normalized))
    }
    pub fn try_owned(&self)->Result<Self,Failure>{Ok(Self(owned_string(&self.0).map_err(|_|Failure::Capacity)?))}
    pub fn as_str(&self)->&str{&self.0}
    pub fn app_url(&self)->Result<String,Error>{
        let mut url=owned_string(self.as_str())?;url.try_reserve(8).map_err(|_|Error::Capacity)?;url.push_str("/desktop");Ok(url)
    }
}
#[derive(Clone,Debug,PartialEq,Eq)]
pub enum ServerChoice { InOs, External(Origin) }
impl ServerChoice {pub fn try_owned(&self)->Result<Self,Failure>{Ok(match self{Self::InOs=>Self::InOs,Self::External(origin)=>Self::External(origin.try_owned()?)})}}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct ConnectionGeneration(pub u64);
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum ConnectionState { Disconnected, Connecting, Connected, Failed }
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct Switch { generation:ConnectionGeneration, sequence:u64 }
struct Pending { ticket:Switch, choice:Option<ServerChoice> }
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct Snapshot {pub in_os_available:bool,pub generation:ConnectionGeneration,pub selected:Option<ServerChoice>,pub pending:Option<ServerChoice>,pub state:ConnectionState,pub switching:bool,pub error:Option<Failure>}
pub enum Command {External(Origin),InOs,Disconnect,Retry}
pub struct Connection {in_os_available:bool,revision:u64,generation:ConnectionGeneration,sequence:u64,selected:Option<ServerChoice>,state:ConnectionState,error:Option<Failure>,pending:Option<Pending>}
impl Connection {
    pub fn external(origin:Origin)->Self{Self{in_os_available:false,revision:1,generation:ConnectionGeneration(1),sequence:0,selected:Some(ServerChoice::External(origin)),state:ConnectionState::Connecting,error:None,pending:None}}
    pub fn revision(&self)->u64{self.revision}
    /// Composition calls only after actual frontend + Library route installation.
    pub fn native_installed(&mut self){if !self.in_os_available{self.in_os_available=true;if self.error==Some(Failure::InOsUnavailable){self.error=None;}self.changed();}}
    fn changed(&mut self){self.revision=self.revision.checked_add(1).expect("connection revision exhausted");}
    pub fn snapshot(&self)->Result<Snapshot,Failure>{Ok(Snapshot{in_os_available:self.in_os_available,generation:self.generation,selected:self.selected.as_ref().map(ServerChoice::try_owned).transpose()?,pending:self.pending_choice().map(ServerChoice::try_owned).transpose()?,state:self.state,switching:self.switching(),error:self.error})}
    pub fn generation(&self)->ConnectionGeneration{self.generation}
    pub fn state(&self)->ConnectionState{self.state}
    pub fn selected(&self)->Option<&ServerChoice>{self.selected.as_ref()}
    pub fn pending_choice(&self)->Option<&ServerChoice>{self.pending.as_ref().and_then(|p|p.choice.as_ref())}
    pub fn ticket(&self)->Option<Switch>{self.pending.as_ref().map(|p|p.ticket)}
    pub fn error(&self)->Option<Failure>{self.error}
    pub fn switching(&self)->bool{self.pending.is_some()}
    pub fn can_launch(&self)->bool{!self.switching()&&matches!(self.state,ConnectionState::Connecting|ConnectionState::Connected)}
    pub fn begin(&mut self,choice:Option<ServerChoice>)->Result<Switch,Failure>{
        if self.switching(){return Err(Failure::Busy);}
        if choice==Some(ServerChoice::InOs)&&!self.in_os_available{if self.error!=Some(Failure::InOsUnavailable){self.error=Some(Failure::InOsUnavailable);self.changed();}return Err(Failure::InOsUnavailable);}
        // Reserve both namespaces before any caller begins closing windows.
        self.generation.0.checked_add(1).ok_or(Failure::Exhausted)?;
        let sequence=self.sequence.checked_add(1).ok_or(Failure::Exhausted)?;
        let ticket=Switch{generation:self.generation,sequence};self.sequence=sequence;
        self.pending=Some(Pending{ticket,choice});self.error=None;self.changed();Ok(ticket)
    }
    pub fn cancel(&mut self,ticket:Switch,error:Failure)->bool{
        if self.ticket()!=Some(ticket){return false;}self.pending=None;self.error=Some(error);self.changed();true
    }
    pub fn commit(&mut self,ticket:Switch,drained:bool)->Result<(),Failure>{
        if self.ticket()!=Some(ticket){return Err(Failure::Stale);}
        if !drained{return Err(Failure::NotDrained);}
        let generation=ConnectionGeneration(self.generation.0.checked_add(1).ok_or(Failure::Exhausted)?);
        let pending=self.pending.take().unwrap();
        self.generation=generation;self.error=None;
        if let Some(choice)=pending.choice{self.selected=Some(choice);self.state=ConnectionState::Connecting;}else{self.state=ConnectionState::Disconnected;}
        self.changed();Ok(())
    }
    pub fn connected(&mut self,generation:ConnectionGeneration)->bool{
        if generation!=self.generation||self.state==ConnectionState::Disconnected{return false;}
        if self.state!=ConnectionState::Connected||self.error.is_some(){self.state=ConnectionState::Connected;self.error=None;self.changed();}true
    }
    pub fn failed(&mut self,generation:ConnectionGeneration,error:Failure)->bool{
        if generation!=self.generation||self.state==ConnectionState::Disconnected{return false;}
        if self.state!=ConnectionState::Failed||self.error!=Some(error){self.state=ConnectionState::Failed;self.error=Some(error);self.changed();}true
    }
    pub fn disconnected(&mut self,generation:ConnectionGeneration)->bool{
        if generation!=self.generation||self.state==ConnectionState::Disconnected{return false;}
        if self.state!=ConnectionState::Connecting||self.error!=Some(Failure::Transport){self.state=ConnectionState::Connecting;self.error=Some(Failure::Transport);self.changed();}true
    }
}
