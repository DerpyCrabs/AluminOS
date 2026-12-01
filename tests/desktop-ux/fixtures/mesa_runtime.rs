extern crate alloc;
extern crate self as aluminos_scheduler;
extern crate self as unwinding;
extern crate self as spin;

pub struct Mutex<T>(std::sync::Mutex<T>);
impl<T> Mutex<T> {
    pub const fn new(value:T)->Self {Self(std::sync::Mutex::new(value))}
    pub fn lock(&self)->std::sync::MutexGuard<'_,T> {self.0.lock().unwrap()}
}
pub mod context {
    pub fn stack_pointer()->usize {let marker=0u8; &marker as *const u8 as usize}
}
pub mod panic {
    pub fn catch_unwind<F:FnOnce()>(f:F)->std::thread::Result<()> {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(f))
    }
    // The unwinder can return a reason code if raising the exception fails.
    pub fn begin_panic(value:Box<dyn std::any::Any+Send>)->i32 {std::panic::resume_unwind(value)}
}
mod arch {
    pub mod interrupt {pub fn is_foreground_context()->bool {super::runtime::current_cpu_index()==Some(0)}}
    pub mod runtime {
        pub fn host_mask_depth()->usize {0}
        pub fn current_cpu_index()->Option<usize>{std::env::var("TEST_CPU").unwrap().parse().ok()}
        pub fn with_local_interrupts_masked<T>(f:impl FnOnce()->T)->T {f()}
    }
}
mod smp_runtime {pub fn admitted()->bool {true}}
mod component_runtime {pub fn fatal(reason:&str)->! {panic!("{reason}")}}
mod application_runtime {pub fn output(_: &[u8]) {}}
mod thread_runtime {pub mod preemption {
    pub fn compiler_unwind_finished() {
        assert!(!crate::production::panicking());std::thread::yield_now();
    }
}}
#[path="production.rs"] mod production;
use std::{ffi::c_void,sync::{Arc,Barrier,atomic::{AtomicBool,Ordering}}};
struct Work {entered:Arc<Barrier>,finished:Arc<Barrier>,failed:Arc<AtomicBool>,panic:bool}
unsafe extern "C-unwind" fn compile(raw:*mut c_void) {
    let work=unsafe{&*(raw as *const Work)};
    assert!(!production::panicking());
    work.entered.wait();
    if work.panic {production::panic_if_active();unreachable!();}
    // Another task has unwound its compiler while this scope remains active.
    while !work.failed.load(Ordering::Acquire) {std::thread::yield_now();}
    assert!(!production::panicking());
    work.finished.wait();
}
unsafe extern "C-unwind" fn succeeds(_: *mut c_void) {assert!(!production::panicking());}
#[unsafe(no_mangle)]
unsafe extern "C" fn aluminos_libc_v1_GetCurrentStackInfo(base:*mut *mut c_void,bytes:*mut usize)->i32 {
    let sp=context::stack_pointer();
    unsafe {*base=(sp-65536) as *mut c_void;*bytes=131072;}
    0
}
#[test]
fn parallel_compilers_isolate_unwind_and_reuse_admission() {
    let entered=Arc::new(Barrier::new(3));
    let finished=Arc::new(Barrier::new(2));
    let failed=Arc::new(AtomicBool::new(false));
    let threads:Vec<_>=[false,true].into_iter().map(|panics| {
        let mut work=Work{entered:entered.clone(),finished:finished.clone(),failed:failed.clone(),panic:panics};
        std::thread::spawn(move|| {
            let sp=context::stack_pointer();
            production::install_stack(sp-65536,sp+65536);
            let result=unsafe {production::aluminos_mesa_compile_guard(compile,&mut work as *mut _ as *mut c_void)};
            assert_eq!(result,!panics);
            assert!(!production::panicking());
            if panics {work.failed.store(true,Ordering::Release);}
            production::clear_stack();
            // A completed panic cannot poison a later compilation on this task.
            assert!(unsafe{production::aluminos_mesa_compile_guard(succeeds,std::ptr::null_mut())});
            // The automatically admitted worker stack was released on return.
            // Explicit admission would reject overlap if the guard leaked it.
            production::install_stack(sp-65536,sp+65536);
            production::clear_stack();
        })
    }).collect();
    entered.wait();
    // An unregistered task must not inherit another task's active panic guard.
    assert!(!production::panicking());
    production::panic_if_active();
    finished.wait();
    for thread in threads {thread.join().unwrap();}
}
