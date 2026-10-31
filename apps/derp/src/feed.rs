//! App-owned event sharing. This owns subscriptions, never windows or transports.
//! The adapter validates views through the one Registry and supplies real stop
//! proof. No producer handoff follows from JS unsubscribe or a closed flag.
use alloc::{collections::VecDeque, string::{String,ToString}, sync::Arc, vec::Vec};
use crate::{Error,ViewId};
pub mod requests;

/// Budget for explicitly bounded policy controls, not the production broker.
pub const MAILBOX_CAPACITY:usize=8;

#[derive(Clone,Debug,PartialEq,Eq)]
pub struct Event {kind:String,path:Option<String>,old_path:Option<String>,new_path:Option<String>}
impl Event {
    pub fn new(kind:&str,path:Option<&str>,old_path:Option<&str>,new_path:Option<&str>)->Result<Self,Error> {
        if kind.is_empty(){return Err(Error::Empty);}
        if kind.contains('\0') || [path,old_path,new_path].into_iter().flatten().any(|s|s.contains('\0')){return Err(Error::Path);}
        Ok(Self{kind:kind.to_string(),path:path.map(ToString::to_string),old_path:old_path.map(ToString::to_string),new_path:new_path.map(ToString::to_string)})
    }
    pub fn kind(&self)->&str {&self.kind}
    pub fn path(&self)->Option<&str>{self.path.as_deref()}
    pub fn old_path(&self)->Option<&str>{self.old_path.as_deref()}
    pub fn new_path(&self)->Option<&str>{self.new_path.as_deref()}
    fn connected()->Self {Self::new("connected",None,None,None).expect("bounded literal")}
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)] pub struct ChannelId(pub u64);
#[derive(Clone,Copy,Debug,PartialEq,Eq)] pub struct SubscriptionId(pub u64);
#[derive(Clone,Copy,Debug,PartialEq,Eq)] pub struct LeaseId(pub u64);
#[derive(Clone,Copy,Debug,PartialEq,Eq)] pub struct Subscription {pub channel:ChannelId,pub id:SubscriptionId}
#[derive(Clone,Copy,Debug,PartialEq,Eq)] pub struct Producer {pub view:ViewId,pub channel:ChannelId,pub lease:LeaseId}
/// Only the native adapter may confirm this token after tracked request finish
/// and its owner FIFO fence. JS can request that work, never confirm it.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct StopToken {producer:Producer,start_dispatched:bool}
impl StopToken {pub fn producer(self)->Producer {self.producer} pub fn start_dispatched(self)->bool {self.start_dispatched}}
#[derive(Debug)]
pub enum Message {Start(LeaseId),Stop(StopToken),Data{subscription:SubscriptionId,event:Arc<Event>}}
#[derive(Debug)]
pub struct Delivery {view:ViewId,channel:ChannelId,message:Message}
impl Delivery {
    pub fn view(&self)->ViewId {self.view}
    pub fn channel(&self)->ChannelId {self.channel}
    pub fn message(&self)->&Message {&self.message}
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum Phase {Idle,Running{producer:Producer,dispatched:bool},Stopping{token:StopToken,dispatched:bool},Retiring(Producer)}
struct Port {
    view:ViewId,channel:ChannelId,subscription:Option<SubscriptionId>,quiescing:bool,poisoned:bool,
    control:Option<Message>,data:VecDeque<(SubscriptionId,Arc<Event>)>,
}
pub struct Broker {ports:Vec<Port>,capacity:Option<usize>,next:u64,phase:Phase,online:bool,connected:bool,resync:bool,cursor:usize}
impl Broker {
    pub fn new(capacity:usize)->Result<Self,Error> {
        if capacity==0{return Err(Error::Capacity);}
        Ok(Self{ports:Vec::new(),capacity:Some(capacity),next:1,phase:Phase::Idle,online:true,connected:false,resync:false,cursor:0})
    }
    /// Production channels/mailboxes grow with actual memory. `new` remains
    /// available for explicitly bounded policies and deterministic controls.
    pub fn memory_backed()->Self {Self{ports:Vec::new(),capacity:None,next:1,phase:Phase::Idle,online:true,connected:false,resync:false,cursor:0}}
    fn reserve(&mut self,count:u64)->Result<u64,Error>{let next=self.next.checked_add(count).ok_or(Error::Exhausted)?;let first=self.next;self.next=next;Ok(first)}
    fn index(&self,view:ViewId,channel:ChannelId)->Option<usize>{self.ports.iter().position(|p|p.view==view&&p.channel==channel)}
    fn poisoned(&self)->bool {self.ports.iter().any(|p|p.poisoned)}
    pub fn active_subscribers(&self)->usize {self.ports.iter().filter(|p|p.subscription.is_some()&&!p.quiescing).count()}
    pub fn channel(&self,view:ViewId)->Option<ChannelId>{self.ports.iter().find(|p|p.view==view).map(|p|p.channel)}
    pub fn producer(&self)->Option<Producer>{match self.phase {Phase::Idle=>None,Phase::Running{producer,..}|Phase::Retiring(producer)=>Some(producer),Phase::Stopping{token,..}=>Some(token.producer)}}
    /// One document-lifetime channel per view; local JS refcounts aggregate into
    /// one current data subscription. A resubscribe always gets a fresh ID.
    pub fn subscribe(&mut self,view:ViewId,existing:Option<ChannelId>)->Result<Subscription,Error> {
        if view.0==0{return Err(Error::Unknown);}
        let old=self.ports.iter().position(|p|p.view==view);
        match (old,existing) {
            (Some(i),Some(channel)) if self.ports[i].channel==channel && self.ports[i].subscription.is_none() && !self.ports[i].quiescing=>{},
            (None,None) if self.capacity.is_none_or(|capacity|self.ports.len()<capacity)=>{},
            (None,None)=>return Err(Error::Capacity),
            _=>return Err(Error::State),
        }
        let start=self.phase==Phase::Idle&&self.online;
        if start&&self.poisoned(){return Err(Error::State);}
        let mut initial_data=VecDeque::new();
        if old.is_none(){self.ports.try_reserve(1).map_err(|_|Error::Capacity)?;}
        if old.is_none()&&self.connected{initial_data.try_reserve(1).map_err(|_|Error::Capacity)?;}
        if let Some(i)=old {if self.connected {self.ports[i].data.try_reserve(1).map_err(|_|Error::Capacity)?;}}
        let first=self.reserve(u64::from(old.is_none())+1+u64::from(start))?;
        let (index,subscription)=if let Some(i)=old {(i,Subscription{channel:self.ports[i].channel,id:SubscriptionId(first)})}else{
            self.ports.push(Port{view,channel:ChannelId(first),subscription:None,quiescing:false,poisoned:false,control:None,data:initial_data});
            (self.ports.len()-1,Subscription{channel:ChannelId(first),id:SubscriptionId(first+1)})
        };
        self.ports[index].subscription=Some(subscription.id);
        if start {
            self.grant(index,LeaseId(first+u64::from(old.is_none())+1));
        }else if self.connected {
            self.ports[index].data.push_back((subscription.id,Arc::new(Event::connected())));
        }
        Ok(subscription)
    }
    fn grant(&mut self,index:usize,lease:LeaseId){
        let port=&mut self.ports[index];let producer=Producer{view:port.view,channel:port.channel,lease};
        port.control=Some(Message::Start(lease));self.phase=Phase::Running{producer,dispatched:false};self.connected=false;
    }
    fn ensure_producer(&mut self)->Result<(),Error>{
        if self.phase!=Phase::Idle || !self.online{return Ok(());}
        let Some(index)=self.ports.iter().position(|p|p.subscription.is_some()&&!p.quiescing) else{return Ok(());};
        if self.poisoned(){return Err(Error::State);}
        let lease=LeaseId(self.reserve(1)?);self.grant(index,lease);Ok(())
    }
    fn begin_stop(&mut self){
        if let Phase::Running{producer,dispatched}=self.phase {
            let token=StopToken{producer,start_dispatched:dispatched};self.phase=Phase::Stopping{token,dispatched:false};self.connected=false;
            if let Some(i)=self.index(producer.view,producer.channel){self.ports[i].control=Some(Message::Stop(token));}
        }
    }
    pub fn unsubscribe(&mut self,view:ViewId,subscription:Subscription)->Result<bool,Error>{
        let Some(i)=self.index(view,subscription.channel) else{return Ok(false);};
        if self.ports[i].subscription!=Some(subscription.id){return Ok(false);}
        self.ports[i].subscription=None;self.ports[i].data.clear();
        // Keep a live producer's control channel even when its own data refs are
        // zero. It may still serve other subscribed windows, like SharedWorker.
        if self.active_subscribers()==0 {self.begin_stop();}
        Ok(true)
    }
    pub fn publish(&mut self,view:ViewId,channel:ChannelId,lease:LeaseId,event:Event)->Result<bool,Error>{
        let Some(i)=self.index(view,channel) else{return Ok(false);};
        let Phase::Running{producer,dispatched:true}=self.phase else{return Ok(false);};
        if producer!= (Producer{view,channel,lease}) || self.ports[i].quiescing{return Ok(false);}
        if self.ports[i].poisoned{return Err(Error::Capacity);}
        let connected=event.kind()=="connected";
        let recovery=connected&&self.resync;
        let needed=1+usize::from(recovery);
        if self.capacity.is_some() && self.ports.iter().any(|p|p.subscription.is_some()&&!p.quiescing&&p.data.len().checked_add(needed).is_none_or(|n|n>MAILBOX_CAPACITY)){return Err(Error::Capacity);}
        // Reserve for every recipient before publishing to any recipient.
        // Failure changes no events, leases or connected/resync state.
        for port in &mut self.ports {if port.subscription.is_some()&&!port.quiescing {port.data.try_reserve(needed).map_err(|_|Error::Capacity)?;}}
        // Admission is atomic across every recipient, including connected state.
        let event=Arc::new(event);
        let resync=recovery.then(||Arc::new(Event::new("resync-required",None,None,None).expect("bounded literal")));
        for port in &mut self.ports {
            if let Some(subscription)=port.subscription.filter(|_|!port.quiescing){port.data.push_back((subscription,event.clone()));if let Some(resync)=&resync {port.data.push_back((subscription,resync.clone()));}}
        }
        if connected {self.connected=true;}if recovery{self.resync=false;}Ok(true)
    }
    /// A rejected event is recovered through the server's existing full-cache
    /// invalidation contract. One bounded flag survives drain/reconnect; no
    /// per-window fallback or unbounded rejected-event queue is introduced.
    pub fn request_resync(&mut self,view:ViewId,channel:ChannelId,lease:LeaseId)->bool{
        if !matches!(self.phase,Phase::Running{producer,dispatched:true} if producer==Producer{view,channel,lease}){return false;}
        self.resync=true;self.begin_stop();true
    }
    pub fn disconnected(&mut self,view:ViewId,channel:ChannelId,lease:LeaseId)->bool{
        if matches!(self.phase,Phase::Running{producer,..} if producer==Producer{view,channel,lease}) {self.connected=false;true}else{false}
    }
    pub fn set_online(&mut self,view:ViewId,channel:ChannelId,online:bool)->Result<bool,Error>{
        if self.index(view,channel).is_none(){return Ok(false);}
        self.online=online;
        if !online {self.begin_stop();}else{self.ensure_producer()?;}
        Ok(true)
    }
    /// Actual window stop begins only after successful flush; a close veto must
    /// never call this. Publication stops before C++ destruction can reenter.
    pub fn begin_view_stop(&mut self,view:ViewId){
        if let Some(i)=self.ports.iter().position(|p|p.view==view){
            self.ports[i].quiescing=true;self.ports[i].subscription=None;self.ports[i].data.clear();self.ports[i].control=None;
            if self.producer().is_some_and(|p|p.view==view){let producer=self.producer().unwrap();self.phase=Phase::Retiring(producer);self.connected=false;}
            else if self.active_subscribers()==0 {self.begin_stop();}
        }
    }
    /// A bounded native request observer marks overflow, without foreign work.
    /// Only full stopped-view retirement can clear this quarantine.
    pub fn quarantine(&mut self,view:ViewId){
        if let Some(port)=self.ports.iter_mut().find(|p|p.view==view){port.poisoned=true;}
        if self.producer().is_some_and(|p|p.view==view){self.connected=false;}
    }
    pub fn current_stop(&self,view:ViewId,channel:ChannelId,lease:LeaseId)->Option<StopToken>{
        match self.phase {Phase::Stopping{token,dispatched:true} if token.producer==Producer{view,channel,lease}=>Some(token),_=>None}
    }
    /// Native-only: quiescent means tracked cancellation AND response finish,
    /// empty unpoisoned transport ownership plus its FIFO callback fence.
    pub fn finish_stop(&mut self,token:StopToken,quiescent:bool)->Result<(),Error>{
        if !quiescent || !matches!(self.phase,Phase::Stopping{token:expected,dispatched:true} if expected==token){return Err(Error::State);}
        if self.index(token.producer.view,token.producer.channel).is_none_or(|i|self.ports[i].poisoned){return Err(Error::State);}
        self.phase=Phase::Idle;self.connected=false;self.ensure_producer()
    }
    /// Cleanup happens after real full-view stopped proof, even if a subsequent
    /// lease allocation fails. It never removes a native Registry/window entry.
    pub fn retire_view(&mut self,view:ViewId,quiescent:bool)->Result<bool,Error>{
        if !quiescent{return Err(Error::State);}
        let Some(i)=self.ports.iter().position(|p|p.view==view)else{return Ok(false);};
        if self.producer().is_some_and(|p|p.view==view){self.phase=Phase::Idle;self.connected=false;}
        self.ports.remove(i);self.ensure_producer()?;Ok(true)
    }
    pub fn is_current(&self,delivery:&Delivery)->bool{
        let Some(i)=self.index(delivery.view,delivery.channel) else{return false;};let port=&self.ports[i];
        if port.quiescing{return false;}
        match delivery.message {
            Message::Start(lease)=>!self.poisoned()&&matches!(self.phase,Phase::Running{producer,dispatched:true} if producer==Producer{view:delivery.view,channel:delivery.channel,lease}),
            Message::Stop(token)=>matches!(self.phase,Phase::Stopping{token:current,dispatched:true} if current==token),
            Message::Data{subscription,..}=>port.subscription==Some(subscription),
        }
    }
    pub fn take_delivery(&mut self)->Option<Delivery>{
        for i in 0..self.ports.len(){
            // Keep a quarantined start pending; retiring the poisoned view may
            // make it safe again. Do not spin an owner task on blocked starts.
            if matches!(self.ports[i].control,Some(Message::Start(_)))&&self.poisoned(){continue;}
            if let Some(message)=self.ports[i].control.take(){
                match message {
                    Message::Start(lease)=>if let Phase::Running{producer,dispatched:false}=self.phase {if producer.channel==self.ports[i].channel&&producer.lease==lease {self.phase=Phase::Running{producer,dispatched:true};}},
                    Message::Stop(token)=>if matches!(self.phase,Phase::Stopping{token:current,..} if current==token){self.phase=Phase::Stopping{token,dispatched:true};},
                    Message::Data{..}=>unreachable!(),
                }
                let delivery=Delivery{view:self.ports[i].view,channel:self.ports[i].channel,message};
                if self.is_current(&delivery){return Some(delivery);}
            }
        }
        let len=self.ports.len();let start=self.cursor;
        for step in 0..len {let i=(start+step)%len;
            if let Some((subscription,event))=self.ports[i].data.pop_front(){
                self.cursor=(i+1)%len;
                let delivery=Delivery{view:self.ports[i].view,channel:self.ports[i].channel,message:Message::Data{subscription,event}};
                if self.is_current(&delivery){return Some(delivery);}
            }
        }
        None
    }
    pub fn has_delivery(&self)->bool{
        self.ports.iter().any(|p|!p.quiescing&&(!p.data.is_empty()||p.control.as_ref().is_some_and(|m|!matches!(m,Message::Start(_))||!self.poisoned())))
    }
}
