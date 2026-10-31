//! Actual feed exports, owned typed input and owner/Registry admission on ARM.
use aluminos_derp_desktop::{*,feed::{Command,Reply,EventInput}};
use aluminos_derp::{Windows,Target,Kind,ViewId,Error,feed::{Broker,Event}};
use aluminos_desktop::{Desktop,shell::Registry};
use std::cell::{RefCell,Cell};
thread_local!{
 static OWNER:Cell<bool>=const{Cell::new(true)};
 static MASK:Cell<bool>=const{Cell::new(false)};
 static STATE:RefCell<Option<(Windows,Desktop,Registry,Broker)>>=const{RefCell::new(None)};
 static EVENTS:RefCell<Vec<Event>>=const{RefCell::new(Vec::new())};
}
struct Backend;struct Mask;
impl Drop for Mask{fn drop(&mut self){MASK.with(|m|assert!(m.replace(false)));}}
// SAFETY: one test thread owns the real composition, no callback/pump in borrow.
unsafe impl NativeServices for Backend{
 type Mask=Mask;
 fn is_owner(&self)->bool{OWNER.with(Cell::get)}
 fn enter_native(&self)->Mask{MASK.with(|m|assert!(!m.replace(true)));Mask}
 fn with_windows<R>(&self,f:impl FnOnce(&mut Windows,&mut Desktop,&mut Registry)->R)->R{
  assert!(MASK.with(Cell::get));STATE.with(|s|{let mut s=s.borrow_mut();let(w,d,r,_)=s.as_mut().unwrap();f(w,d,r)})
 }
 fn request_open(&self,_:ViewId,_:String,_:bool)->Result<(),Error>{Err(Error::State)}
 fn request_open_resolved(&self,_:ViewId,_:Target)->Result<(),Error>{Err(Error::State)}
 fn request_close(&self,_:ViewId,_:u64)->Result<(),Error>{Err(Error::State)}
 fn producer_stopped(&self,_:ViewId)->bool{false}
 fn feed(&self,view:ViewId,command:Command)->Result<Reply,Error>{
  assert!(MASK.with(Cell::get));assert!(!RUNTIME.live(view.0)); // reentry gate
  STATE.with(|s|{let mut s=s.borrow_mut();let b=&mut s.as_mut().unwrap().3;
   Ok(match command{
    Command::Subscribe(channel)=>Reply::Subscription(b.subscribe(view,channel)?),
    Command::Publish(c,l,event)=>{EVENTS.with(|e|e.borrow_mut().push(event.clone()));Reply::Accepted(b.publish(view,c,l,event)?)},
    Command::Unsubscribe(s)=>Reply::Accepted(b.unsubscribe(view,s)?),
    Command::Online(c,v)=>Reply::Accepted(b.set_online(view,c,v)?),
    Command::Disconnected(c,l)=>Reply::Accepted(b.disconnected(view,c,l)),
    Command::Resync(c,l)=>Reply::Accepted(b.request_resync(view,c,l)),
    Command::Drain(_,_)=>return Err(Error::State),
   })
  })
 }
}
static BACKEND:Backend=Backend;static RUNTIME:Runtime<Backend>=Runtime::new(&BACKEND);
aluminos_derp_desktop::export_derp!(RUNTIME);
fn bytes(s:&str)->Bytes{Bytes{data:s.as_ptr(),size:s.len()}}
#[test]
fn actual_feed_exports_copy_bounded_typed_fields_and_reject_stale_or_nonowner_admission(){
 assert_eq!(size_of::<EventInput>(),72);assert_eq!(size_of::<feed::ResultValue>(),24);
 let mut desktop=Desktop::new(1024,768).unwrap();let mut registry=Registry::new(3);let mut windows=Windows::new(16,"host").unwrap();
 let app=windows.open(&mut desktop,&mut registry,Target::new("",Kind::Directory,false).unwrap(),aluminos_scene::Rect{x:32,y:40,width:700,height:500}).unwrap();
 let view=registry.view(app).unwrap().0;STATE.with(|s|*s.borrow_mut()=Some((windows,desktop,registry,Broker::new(16).unwrap())));
 OWNER.with(|o|o.set(false));assert_ne!(aluminos_derp_v1_feed_subscribe(view,0).status,0);OWNER.with(|o|o.set(true));
 assert_ne!(aluminos_derp_v1_feed_subscribe(1,0).status,0);
 let subscription=aluminos_derp_v1_feed_subscribe(view,0);assert_eq!(subscription.status,0);assert_eq!(subscription.accepted,1);
 let producer=STATE.with(|s|{let mut s=s.borrow_mut();let b=&mut s.as_mut().unwrap().3;b.take_delivery().unwrap();b.producer().unwrap()});
 let path=String::from("Source/文.txt");let empty=Bytes{data:core::ptr::null(),size:0};
 let mut input=EventInput{kind:bytes("file-renamed"),path:bytes(""),old_path:bytes(&path),new_path:bytes("Target/文.txt"),present:7};
 // SAFETY: each range names immutable retained strings until this call returns.
 assert_eq!(unsafe{aluminos_derp_v1_feed_publish(view,producer.channel.0,producer.lease.0,input)}.accepted,1);
 drop(path);EVENTS.with(|e|{let e=e.borrow();assert_eq!(e[0].path(),Some(""));assert_eq!(e[0].old_path(),Some("Source/文.txt"));});
 input.old_path=empty;input.path=empty;input.new_path=empty;input.present=8;
 // SAFETY: malformed flags are checked before any range access.
 assert_ne!(unsafe{aluminos_derp_v1_feed_publish(view,producer.channel.0,producer.lease.0,input)}.status,0);
 input.present=0;input.path=bytes("must not be silently accepted");input.new_path=empty;
 // SAFETY: immutable literal ranges; absent nonempty fields must be rejected.
 assert_ne!(unsafe{aluminos_derp_v1_feed_publish(view,producer.channel.0,producer.lease.0,input)}.status,0);
 input.path=empty;input.kind=Bytes{data:core::ptr::null(),size:129};
 // SAFETY: over-bound type size is rejected before reading its invalid pointer.
 assert_ne!(unsafe{aluminos_derp_v1_feed_publish(view,producer.channel.0,producer.lease.0,input)}.status,0);
 input.kind=bytes("files-changed");input.path=bytes("A\0B");input.present=1;
 // SAFETY: valid literal, semantic embedded-NUL rejection is the test.
 assert_ne!(unsafe{aluminos_derp_v1_feed_publish(view,producer.channel.0,producer.lease.0,input)}.status,0);
 let invalid=[255];input.path=Bytes{data:invalid.as_ptr(),size:1};
 // SAFETY: retained one-byte input is valid memory but invalid UTF-8.
 assert_ne!(unsafe{aluminos_derp_v1_feed_publish(view,producer.channel.0,producer.lease.0,input)}.status,0);
 assert_eq!(EVENTS.with(|e|e.borrow().len()),1);
 assert_ne!(aluminos_derp_v1_feed_online(view,producer.channel.0,2).status,0);
 assert_eq!(aluminos_derp_v1_feed_unsubscribe(view,subscription.channel,subscription.epoch+1).accepted,0);
 assert_eq!(aluminos_derp_v1_feed_unsubscribe(view,subscription.channel,subscription.epoch).accepted,1);
 assert_eq!(aluminos_derp_v1_feed_resync(view,producer.channel.0,producer.lease.0).accepted,0);
 assert!(!MASK.with(Cell::get));
}
