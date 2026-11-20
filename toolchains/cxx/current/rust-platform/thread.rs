// SPDX-License-Identifier: MIT
use crate::{ffi::{CStr,c_void}, io, mem::ManuallyDrop, num::NonZero, ptr, thread::ThreadInit, time::Duration};
pub const DEFAULT_MIN_STACK_SIZE: usize = 2 * 1024 * 1024;
unsafe extern "C" {
    fn aluminos_libc_thread_create(stack: usize, entry: extern "C" fn(*mut c_void)->*mut c_void, arg: *mut c_void, out: *mut *mut c_void) -> i32;
    fn pthread_join(thread: *mut c_void, result: *mut *mut c_void) -> i32;
    fn pthread_detach(thread: *mut c_void) -> i32;
    fn pthread_self() -> *mut c_void;
    fn pthread_setname_np(thread: *mut c_void, name: *const core::ffi::c_char) -> i32;
    fn aluminos_libc_v1_Sysconf(key:i32, out:*mut i64) -> i32;
    fn sched_yield() -> i32;
    fn nanosleep(request: *const Timespec, remainder: *mut Timespec) -> i32;
}
#[repr(C)] struct Timespec { seconds: i64, nanos: i64 }
pub struct Thread { id: *mut c_void }
unsafe impl Send for Thread {}
unsafe impl Sync for Thread {}
impl Thread {
    pub unsafe fn new(stack: usize, init: Box<ThreadInit>) -> io::Result<Self> {
        let data=Box::into_raw(init); let mut id=ptr::null_mut();
        let status=unsafe { aluminos_libc_thread_create(stack, start, data.cast(), &mut id) };
        if status == 0 { Ok(Self { id }) }
        else { drop(unsafe { Box::from_raw(data) }); Err(io::Error::from_raw_os_error(status)) }
    }
    pub fn join(self) {
        let thread=ManuallyDrop::new(self);
        assert_eq!(unsafe { pthread_join(thread.id,ptr::null_mut()) }, 0, "AluminOS thread join failed");
    }
}
extern "C" fn start(data: *mut c_void) -> *mut c_void {
    let init=unsafe { Box::from_raw(data.cast::<ThreadInit>()) };
    let entry=unsafe { init.init() }; entry(); ptr::null_mut()
}
impl Drop for Thread {
    fn drop(&mut self) { assert_eq!(unsafe { pthread_detach(self.id) }, 0, "AluminOS thread detach failed"); }
}
pub fn current_os_id() -> Option<u64> { Some(unsafe { pthread_self() } as u64) }
pub fn available_parallelism() -> io::Result<NonZero<usize>> {
    const SC_NPROCESSORS_ONLN: i32 = 84;
    let mut count = 0;
    let status = unsafe { aluminos_libc_v1_Sysconf(SC_NPROCESSORS_ONLN, &mut count) };
    if status != 0 { return Err(io::Error::from_raw_os_error(status)); }
    usize::try_from(count).ok().and_then(NonZero::new).ok_or(io::Error::UNKNOWN_THREAD_COUNT)
}
pub fn yield_now() { assert_eq!(unsafe { sched_yield() }, 0); }
pub fn set_name(name: &CStr) { unsafe { pthread_setname_np(pthread_self(), name.as_ptr()); } }
pub fn sleep(duration: Duration) {
    let mut request=Timespec { seconds: duration.as_secs().try_into().expect("sleep duration exceeds personality range"), nanos: duration.subsec_nanos().into() };
    loop {
        let mut remainder=Timespec { seconds:0,nanos:0 };
        if unsafe { nanosleep(&request,&mut remainder) } == 0 { return; }
        assert!(crate::sys::io::is_interrupted(crate::sys::io::errno()), "AluminOS sleep failed");
        request=remainder;
    }
}
