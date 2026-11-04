//! The production qualification scheduler must wake an otherwise idle owner.
#[path="../../../kernel/src/browser_gpu_stop.rs"]
mod qualification;
use aluminos_executor::{NativeServices,Runtime};
use core::sync::atomic::{AtomicU64,AtomicUsize,Ordering};
struct QuietOwner { now: AtomicU64, phase: AtomicUsize, waits: AtomicUsize }
// SAFETY: one test thread owns dispatch; the clock and observations are atomic,
// and no callbacks or borrowed state escape the immortal owner.
unsafe impl NativeServices for QuietOwner {
    type Mask<'a> = ();
    fn mask(&self) {}
    fn is_current_context(&self)->bool {true}
    fn is_owner_thread(&self)->bool {true}
    fn now_ms(&self)->u64 {self.now_ns()/1_000_000}
    fn now_ns(&self)->u64 {self.now.load(Ordering::Relaxed)}
    fn poll(&self) {
        // Model asynchronous compositor retirement, not a browser/network event.
        if self.phase.load(Ordering::Relaxed)==1 {self.phase.store(2,Ordering::Relaxed);}
    }
    fn wait(&self,_:&AtomicU64,_:u64,_:Option<u64>) {panic!("rounded wait")}
    fn wait_ns(&self,_:&AtomicU64,_:u64,due:Option<u64>) {
        let due=due.expect("quiet owner needs an actual lifecycle timer");
        assert!(due>self.now_ns());
        self.waits.fetch_add(1,Ordering::Relaxed);
        self.now.store(due,Ordering::Relaxed);
    }
    fn notify(&self) {}
    fn fatal(&self)->! {panic!("executor invariant")}
}
impl qualification::Owner for QuietOwner {
    fn request_stop(&self) {assert_eq!(self.phase.swap(1,Ordering::Relaxed),0);}
    fn verify_stop(&self) {assert_eq!(self.phase.swap(3,Ordering::Relaxed),2);}
}
#[test]
fn stop_and_verify_fire_without_page_network_or_input_events() {
    // One test owns this executor and all callbacks; static allocations retain
    // the callback captures until both lifecycle tasks have been destroyed.
    let owner=Box::leak(Box::new(QuietOwner {now:AtomicU64::new(123),phase:AtomicUsize::new(0),waits:AtomicUsize::new(0)}));
    let runtime=Box::leak(Box::new(Runtime::<_,2>::new(owner)));
    qualification::schedule(runtime,owner,60_000_000_000,10_000_000_000);
    runtime.dispatch_one();
    assert_eq!(owner.now_ns(),60_000_000_123);
    assert_eq!(owner.phase.load(Ordering::Relaxed),1);
    runtime.dispatch_one();
    assert_eq!(owner.now_ns(),70_000_000_123);
    assert_eq!(owner.phase.load(Ordering::Relaxed),3);
    assert_eq!(owner.waits.load(Ordering::Relaxed),2);
}
