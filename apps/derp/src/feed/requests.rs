//! Scalar observer bookkeeping. Callbacks never borrow Registry or stage work.
//! Overflow poisons ownership until actual full-view stopped proof; an empty
//! partial set cannot then authorize handoff.
use alloc::vec::Vec;
use crate::{Error,ViewId};
use super::{ChannelId,LeaseId,Producer};

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Observation {Ignored,Tracked,Stale,Quarantined}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
struct Owner {view:ViewId,channel:ChannelId,expected:Option<LeaseId>,last_lease:u64,highwater:u64,poisoned:bool}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
struct Request {view:ViewId,channel:ChannelId,lease:Option<LeaseId>,id:u64}
#[derive(Default)]
pub struct Requests {owners:Vec<Owner>,requests:Vec<Request>,limits:Option<(usize,usize)>}
impl Requests {
    /// Explicit bounded policy for controls; default production storage grows.
    pub fn with_limits(owners:usize,requests:usize)->Self {Self{owners:Vec::new(),requests:Vec::new(),limits:Some((owners,requests))}}
    /// Registered by the native service, never an engine observer callback.
    pub fn register(&mut self,view:ViewId,channel:ChannelId)->Result<(),Error>{
        if view.0==0||channel.0==0{return Err(Error::State);}
        if let Some(owner)=self.owners.iter().find(|o|o.view==view){return if owner.channel==channel {Ok(())}else{Err(Error::State)};}
        if self.limits.is_some_and(|(owners,_)|self.owners.len()>=owners){return Err(Error::Capacity);}
        self.owners.try_reserve(1).map_err(|_|Error::Capacity)?;
        self.owners.push(Owner{view,channel,expected:None,last_lease:0,highwater:0,poisoned:false});Ok(())
    }
    /// Called before invoking a queued start, outside the observer. Fresh leases
    /// cannot replace a producer which has not been natively drained.
    pub fn expect(&mut self,producer:Producer)->Result<(),Error>{
        let owner=self.owners.iter_mut().find(|o|o.view==producer.view&&o.channel==producer.channel).ok_or(Error::Unknown)?;
        if owner.poisoned||producer.lease.0==0||producer.lease.0<=owner.last_lease{return Err(Error::State);}
        if owner.expected.is_some()||self.requests.iter().any(|r|r.view==producer.view){owner.poisoned=true;return Err(Error::State);}
        owner.expected=Some(producer.lease);owner.last_lease=producer.lease.0;Ok(())
    }
    /// Engine request IDs are monotonic in the pinned RequestClient. A late
    /// start cannot adopt a newer lease; live duplicate IDs never change owner.
    pub fn started(&mut self,view:ViewId,id:u64)->Observation{
        let Some(index)=self.owners.iter().position(|o|o.view==view)else{return Observation::Ignored;};
        if let Some(request)=self.requests.iter().find(|r|r.id==id){
            if request.view==view&&request.channel==self.owners[index].channel&&request.lease==self.owners[index].expected{return Observation::Tracked;}
            self.owners[index].poisoned=true;
            if let Some(other)=self.owners.iter_mut().find(|o|o.view==request.view){other.poisoned=true;}
            return Observation::Quarantined;
        }
        if id!=0&&id<=self.owners[index].highwater{return Observation::Stale;}
        self.owners[index].highwater=self.owners[index].highwater.max(id);
        if id==0||self.limits.is_some_and(|(_,requests)|self.requests.len()>=requests)||self.requests.try_reserve(1).is_err() {
            self.owners[index].poisoned=true;return Observation::Quarantined;
        }
        let owner=&mut self.owners[index];
        self.requests.push(Request{view,channel:owner.channel,lease:owner.expected,id});
        if owner.expected.is_none(){owner.poisoned=true;Observation::Quarantined}else{Observation::Tracked}
    }
    /// Cleanup remains valid after close; no Registry lookup or new authority.
    pub fn finished(&mut self,view:ViewId,id:u64)->bool{
        let Some(i)=self.requests.iter().position(|r|r.view==view&&r.id==id)else{return false;};
        self.requests.remove(i);true
    }
    pub fn poisoned(&self,view:ViewId)->bool{self.owners.iter().any(|o|o.view==view&&o.poisoned)}
    pub fn any_poisoned(&self)->bool{self.owners.iter().any(|o|o.poisoned)}
    pub fn poisoned_views(&self)->Vec<ViewId>{self.owners.iter().filter(|o|o.poisoned).map(|o|o.view).collect()}
    /// Snapshot under the native mask; revalidate each ID again immediately
    /// before cancellation outside all borrows. Never cancel another view.
    pub fn snapshot(&self,producer:Producer)->Result<Vec<u64>,Error>{
        let owner=self.owners.iter().find(|o|o.view==producer.view&&o.channel==producer.channel).ok_or(Error::Unknown)?;
        if owner.poisoned||owner.expected!=Some(producer.lease){return Err(Error::State);}
        Ok(self.requests.iter().filter(|r|r.view==producer.view&&r.channel==producer.channel&&r.lease==Some(producer.lease)).map(|r|r.id).collect())
    }
    pub fn owns(&self,producer:Producer,id:u64)->bool{
        self.requests.iter().any(|r|r.id==id&&r.view==producer.view&&r.channel==producer.channel&&r.lease==Some(producer.lease))
    }
    /// `fenced` is native-only proof that cancellation/completion callbacks ran.
    /// A JS finalizer/closed flag is not sufficient. NeverStarted is admitted
    /// only from a native stop token whose start was never dispatched.
    pub fn finish_drain(&mut self,producer:Producer,start_dispatched:bool,fenced:bool)->bool{
        let Some(owner)=self.owners.iter_mut().find(|o|o.view==producer.view&&o.channel==producer.channel)else{return false;};
        if !fenced||owner.poisoned||self.requests.iter().any(|r|r.view==producer.view){return false;}
        if start_dispatched {
            if owner.expected!=Some(producer.lease){return false;}
            owner.expected=None;true
        }else if owner.expected.is_none()&&producer.lease.0>owner.last_lease {owner.last_lease=producer.lease.0;true}else{false}
    }
    /// Only full producer-stopped proof can discard quarantined/untracked IDs.
    pub fn retire_view(&mut self,view:ViewId,stopped:bool)->Result<(),Error>{
        if !stopped{return Err(Error::State);}
        self.requests.retain(|r|r.view!=view);self.owners.retain(|o|o.view!=view);Ok(())
    }
}
