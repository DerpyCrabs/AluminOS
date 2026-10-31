//! Actual public interaction exports for the extracted frontend regression.
use aluminos_browser_interaction::*;
use aluminos_interaction::Interaction;
use std::cell::RefCell;
use std::sync::OnceLock;
use std::thread::ThreadId;
thread_local! {static SERVICE:RefCell<Interaction>=RefCell::new(Interaction::new());}
static OWNER:OnceLock<ThreadId>=OnceLock::new();
struct Backend;
// SAFETY: one synchronous C++ driver owns this thread-local service; hooks do
// not dispatch, yield, or retain the mutable Interaction borrow.
unsafe impl NativeServices for Backend {
    type Mask=();
    fn is_owner(&self)->bool {OWNER.get()==Some(&std::thread::current().id())}
    fn enter_native(&self) {}
    fn with_interaction<R>(&self,f:impl FnOnce(&mut Interaction)->R)->R {SERVICE.with(|s|f(&mut s.borrow_mut()))}
    fn fatal(&self)->! {std::process::abort()}
}
fn fatal()->! {std::process::abort()}
export_browser_interaction!(SLOT, Backend, fatal);
static BACKEND:Backend=Backend;
static RUNTIME:Runtime<Backend>=Runtime::new(&BACKEND);
#[unsafe(no_mangle)] pub extern "C" fn test_interaction_initialize(){OWNER.set(std::thread::current().id()).unwrap_or_else(|_|fatal());SLOT.install(&RUNTIME);}
#[unsafe(no_mangle)] pub extern "C" fn aluminos_browser_v1_assert_owner_thread(){if !BACKEND.is_owner(){fatal();}}
