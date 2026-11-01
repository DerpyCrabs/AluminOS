// Host services only; queue ownership, dispatch and capture retirement are the
// production browser runtime/executor, including the exported ABI wrappers.
use aluminos_browser_runtime::{NativeServices, Runtime};
use std::{sync::{Mutex, MutexGuard, OnceLock, atomic::{AtomicBool, AtomicU64, Ordering}}, thread::{self, ThreadId}};
struct Backend { owner: ThreadId, lock: Mutex<()>, masked: AtomicBool }
struct Mask<'a> { b: &'a Backend, _lock: MutexGuard<'a, ()> }
impl Drop for Mask<'_> { fn drop(&mut self) { self.b.masked.store(false, Ordering::SeqCst); } }
unsafe impl NativeServices for Backend {
    type Mask<'a> = Mask<'a>;
    fn mask(&self) -> Mask<'_> { let lock=self.lock.lock().unwrap(); assert!(!self.masked.swap(true,Ordering::SeqCst)); Mask{b:self,_lock:lock} }
    fn is_current_context(&self)->bool {true}
    fn is_owner_thread(&self)->bool {thread::current().id()==self.owner}
    fn now_ms(&self)->u64 {0}
    fn poll(&self) {assert!(!self.masked.load(Ordering::SeqCst));}
    // A pending parser with no more callbacks is the bounded red outcome.
    // No synthetic readiness/abort is supplied to release it.
    fn wait(&self,_:&AtomicU64,_:u64,_:Option<u64>) {std::process::exit(86)}
    fn notify(&self) {}
    fn fatal(&self)->! {std::process::exit(87)}
}
fn fatal()->! {std::process::exit(88)}
aluminos_browser_runtime::export_browser_runtime!(SLOT, Backend, 32, fatal);
#[unsafe(no_mangle)] pub extern "C" fn parser_fixture_init() {
    static BACKEND: OnceLock<Backend> = OnceLock::new();
    let b=BACKEND.get_or_init(||Backend{owner:thread::current().id(),lock:Mutex::new(()),masked:AtomicBool::new(false)});
    let r=Box::leak(Box::new(Runtime::new(b)));
    SLOT.install(r);
}
