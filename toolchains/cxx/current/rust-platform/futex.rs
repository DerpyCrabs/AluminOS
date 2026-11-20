// SPDX-License-Identifier: MIT
use crate::sync::atomic::AtomicU32;
use crate::time::Duration;
pub type Primitive = u32;
pub type Futex = AtomicU32;
pub type SmallPrimitive = u32;
pub type SmallFutex = AtomicU32;
#[repr(C)]
struct Timespec { seconds: i64, nanos: i64 }
unsafe extern "C" {
    fn aluminos_libc_v1_FutexWait(pointer: *mut i32, expected: i32, timeout: *const Timespec) -> i32;
    fn aluminos_libc_v1_FutexWakeCount(pointer: *mut i32, all: bool) -> i32;
    fn aluminos_libc_v1_FutexWake(pointer: *mut i32, all: bool) -> i32;
}
pub fn futex_wait(futex: &Futex, expected: u32, timeout: Option<Duration>) -> bool {
    let timeout = timeout.and_then(|t| Some(Timespec { seconds: t.as_secs().try_into().ok()?, nanos: t.subsec_nanos().into() }));
    let status = unsafe { aluminos_libc_v1_FutexWait(futex.as_ptr().cast(), expected as i32, timeout.as_ref().map_or(crate::ptr::null(), |t| t)) };
    assert!(matches!(status, 0 | 4 | 11 | 110), "AluminOS futex wait failed: {status}");
    status != 110
}
pub fn futex_wake(futex: &Futex) -> bool {
    match unsafe { aluminos_libc_v1_FutexWakeCount(futex.as_ptr().cast(), false) } {
        0 => false,
        1 => true,
        count => panic!("invalid AluminOS wake-one result: {count}"),
    }
}
pub fn futex_wake_all(futex: &Futex) {
    let status = unsafe { aluminos_libc_v1_FutexWake(futex.as_ptr().cast(), true) };
    assert_eq!(status, 0, "AluminOS futex wake failed");
}
