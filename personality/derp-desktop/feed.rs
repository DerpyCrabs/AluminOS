//! Typed app feed conversion at the synchronous owner-only language boundary.
use crate::{Bytes,NativeServices,Runtime};
use aluminos_derp::{Error,ViewId,feed::{ChannelId,LeaseId,Subscription,Event}};
#[derive(Debug)]
pub enum Command {
    Subscribe(Option<ChannelId>),Unsubscribe(Subscription),Online(ChannelId,bool),
    Disconnected(ChannelId,LeaseId),Resync(ChannelId,LeaseId),Drain(ChannelId,LeaseId),Publish(ChannelId,LeaseId,Event),
}
#[derive(Debug)]
pub enum Reply {Subscription(Subscription),Accepted(bool)}
#[repr(C)]
#[derive(Clone,Copy,Debug,Default,PartialEq,Eq)]
pub struct ResultValue {pub status:u32,pub accepted:u32,pub channel:u64,pub epoch:u64}
impl ResultValue {
    pub fn from_result(value:Result<Reply,Error>)->Self {match value {
        Ok(Reply::Subscription(s))=>Self{status:0,accepted:1,channel:s.channel.0,epoch:s.id.0},
        Ok(Reply::Accepted(value))=>Self{status:0,accepted:u32::from(value),channel:0,epoch:0},
        Err(error)=>Self{status:if error==Error::Capacity{2}else{1},..Self::default()},
    }}
}
#[repr(C)]
#[derive(Clone,Copy)]
pub struct EventInput {pub kind:Bytes,pub path:Bytes,pub old_path:Bytes,pub new_path:Bytes,pub present:u32}
impl<B:NativeServices> Runtime<B> {
    pub fn feed(&self,view:u64,command:Command)->Result<Reply,Error>{
        let _enter=self.enter()?;
        self.backend.with_windows(|apps,_,registry|apps.app_for_view(registry,ViewId(view)))?;
        self.backend.feed(ViewId(view),command)
    }
    /// # Safety
    /// Each provided UTF-8 range is immutable/readable until return. No range
    /// escapes: all four fields are bounded and copied before typed admission.
    pub unsafe fn feed_publish(&self,view:u64,channel:u64,lease:u64,input:EventInput)->Result<Reply,Error>{
        let _enter=self.enter()?;
        self.backend.with_windows(|apps,_,registry|apps.app_for_view(registry,ViewId(view)))?;
        if input.present&!7!=0||input.kind.size>128{return Err(Error::Path);}
        let kind=unsafe{crate::text(input.kind)}?;
        let mut paths=[None,None,None];
        for (i,bytes) in [input.path,input.old_path,input.new_path].into_iter().enumerate(){
            if input.present&(1<<i)!=0{paths[i]=Some(unsafe{crate::text(bytes)}?);}
            else if bytes.size!=0{return Err(Error::Path);}
        }
        let event=Event::new(&kind,paths[0].as_deref(),paths[1].as_deref(),paths[2].as_deref())?;
        self.backend.feed(ViewId(view),Command::Publish(ChannelId(channel),LeaseId(lease),event))
    }
}
#[macro_export]
macro_rules! export_derp_feed {
    ($runtime:ident)=>{
        #[unsafe(no_mangle)] pub extern "C" fn aluminos_derp_v1_feed_subscribe(view:u64,channel:u64)->$crate::feed::ResultValue {
            $crate::feed::ResultValue::from_result($runtime.feed(view,$crate::feed::Command::Subscribe((channel!=0).then_some(aluminos_derp::feed::ChannelId(channel)))))
        }
        #[unsafe(no_mangle)] pub extern "C" fn aluminos_derp_v1_feed_unsubscribe(view:u64,channel:u64,subscription:u64)->$crate::feed::ResultValue {
            $crate::feed::ResultValue::from_result($runtime.feed(view,$crate::feed::Command::Unsubscribe(aluminos_derp::feed::Subscription{channel:aluminos_derp::feed::ChannelId(channel),id:aluminos_derp::feed::SubscriptionId(subscription)})))
        }
        #[unsafe(no_mangle)] pub extern "C" fn aluminos_derp_v1_feed_online(view:u64,channel:u64,online:u32)->$crate::feed::ResultValue {
            if online>1{return $crate::feed::ResultValue{status:1,..Default::default()};}
            $crate::feed::ResultValue::from_result($runtime.feed(view,$crate::feed::Command::Online(aluminos_derp::feed::ChannelId(channel),online!=0)))
        }
        #[unsafe(no_mangle)] pub extern "C" fn aluminos_derp_v1_feed_disconnected(view:u64,channel:u64,lease:u64)->$crate::feed::ResultValue {
            $crate::feed::ResultValue::from_result($runtime.feed(view,$crate::feed::Command::Disconnected(aluminos_derp::feed::ChannelId(channel),aluminos_derp::feed::LeaseId(lease))))
        }
        #[unsafe(no_mangle)] pub extern "C" fn aluminos_derp_v1_feed_resync(view:u64,channel:u64,lease:u64)->$crate::feed::ResultValue {
            $crate::feed::ResultValue::from_result($runtime.feed(view,$crate::feed::Command::Resync(aluminos_derp::feed::ChannelId(channel),aluminos_derp::feed::LeaseId(lease))))
        }
        #[unsafe(no_mangle)] pub extern "C" fn aluminos_derp_v1_feed_drain(view:u64,channel:u64,lease:u64)->$crate::feed::ResultValue {
            $crate::feed::ResultValue::from_result($runtime.feed(view,$crate::feed::Command::Drain(aluminos_derp::feed::ChannelId(channel),aluminos_derp::feed::LeaseId(lease))))
        }
        #[unsafe(no_mangle)] pub unsafe extern "C" fn aluminos_derp_v1_feed_publish(view:u64,channel:u64,lease:u64,event:$crate::feed::EventInput)->$crate::feed::ResultValue {
            $crate::feed::ResultValue::from_result(unsafe{$runtime.feed_publish(view,channel,lease,event)})
        }
    }
}
