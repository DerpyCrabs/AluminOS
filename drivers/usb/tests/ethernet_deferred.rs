use std::sync::{Arc,atomic::{AtomicUsize,Ordering}};
use aluminos_usb::ethernet::{channel::{self,Notify},deferred::Deferred};
use aluminos_net::{MacAddress,NetworkDevice,FrameRef};
#[derive(Default)]struct Target{requests:AtomicUsize,completions:AtomicUsize}
impl Notify for Target{
    fn request(&self){self.requests.fetch_add(1,Ordering::SeqCst);}
    fn completion(&self){self.completions.fetch_add(1,Ordering::SeqCst);}
}
#[test]fn owned_transmit_and_client_drop_do_not_schedule_until_boundary_exit(){
    let deferred=Arc::new(Deferred::default());let target=Target::default();
    let (owner,mut client)=channel::pair(MacAddress([2,0,0,0,0,1]),deferred.clone());
    client.transmit(FrameRef::new(&[0;64]).unwrap()).unwrap();
    assert!(owner.has_request());assert_eq!(target.requests.load(Ordering::SeqCst),0);
    deferred.flush(&target);assert_eq!(target.requests.load(Ordering::SeqCst),1);
    drop(client);assert!(owner.closed());assert_eq!(target.completions.load(Ordering::SeqCst),0);
    deferred.flush(&target);assert_eq!(target.requests.load(Ordering::SeqCst),2);assert_eq!(target.completions.load(Ordering::SeqCst),1);
    deferred.flush(&target);assert_eq!(target.requests.load(Ordering::SeqCst),2);
}
#[test]fn delivery_race_is_retained_for_next_flush(){
    struct Racing<'a>(&'a Deferred,AtomicUsize);
    impl Notify for Racing<'_>{fn request(&self){self.1.fetch_add(1,Ordering::SeqCst);self.0.completion();}fn completion(&self){self.1.fetch_add(10,Ordering::SeqCst);}}
    let deferred=Deferred::default();let target=Racing(&deferred,AtomicUsize::new(0));
    deferred.request();deferred.request();deferred.flush(&target);assert_eq!(target.1.load(Ordering::SeqCst),1);
    deferred.flush(&target);assert_eq!(target.1.load(Ordering::SeqCst),11);
    deferred.flush(&target);assert_eq!(target.1.load(Ordering::SeqCst),11);
}
#[test]fn unwind_cleanup_retains_close_notifications(){
    let deferred=Arc::new(Deferred::default());let target=Target::default();
    let (owner,client)=channel::pair(MacAddress([2,0,0,0,0,1]),deferred.clone());
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(move||{let _client=client;panic!("owned operation failure");})).is_err());
    assert!(owner.closed());assert_eq!(target.requests.load(Ordering::SeqCst),0);
    deferred.flush(&target);assert_eq!(target.requests.load(Ordering::SeqCst),1);assert_eq!(target.completions.load(Ordering::SeqCst),1);
}
