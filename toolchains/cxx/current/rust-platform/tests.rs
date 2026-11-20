// SPDX-License-Identifier: MIT
pub use std::{sync,time,ptr,io};
#[path="futex.rs"] mod futex;
use std::sync::atomic::{AtomicI32, AtomicU32, Ordering};
static STATUS:AtomicI32=AtomicI32::new(0);
static EXPECTED:AtomicI32=AtomicI32::new(0);
static TIMEOUT:std::sync::Mutex<Option<(i64,i64)>>=std::sync::Mutex::new(None);
#[repr(C)] struct Timespec { seconds:i64,nanos:i64 }
#[unsafe(no_mangle)] unsafe extern "C" fn aluminos_libc_v1_FutexWait(pointer:*mut i32, expected:i32, timeout:*const Timespec)->i32 {
    assert!(!pointer.is_null()); EXPECTED.store(expected,Ordering::SeqCst);
    *TIMEOUT.lock().unwrap()=if timeout.is_null() { None } else { Some(unsafe { ((*timeout).seconds,(*timeout).nanos) }) };
    STATUS.load(Ordering::SeqCst)
}
#[unsafe(no_mangle)] extern "C" fn aluminos_libc_v1_FutexWake(_pointer:*mut i32, all:bool)->i32 {
    EXPECTED.store(i32::from(all),Ordering::SeqCst); STATUS.load(Ordering::SeqCst)
}
#[unsafe(no_mangle)] extern "C" fn aluminos_libc_v1_FutexWakeCount(pointer:*mut i32, all:bool)->i32 {
    aluminos_libc_v1_FutexWake(pointer,all)
}
#[test] fn native_futex_status_timeout_and_wake_contract() {
    let word=AtomicU32::new(u32::MAX);
    for code in [0,4,11,110] {
        STATUS.store(code,Ordering::SeqCst);
        assert_eq!(futex::futex_wait(&word,u32::MAX,Some(time::Duration::new(2,37))),code!=110);
        assert_eq!(EXPECTED.load(Ordering::SeqCst),-1);
        assert_eq!(*TIMEOUT.lock().unwrap(),Some((2,37)));
    }
    STATUS.store(0,Ordering::SeqCst);
    assert!(futex::futex_wait(&word,0,None));
    assert_eq!(*TIMEOUT.lock().unwrap(),None);
    assert!(futex::futex_wait(&word,0,Some(time::Duration::MAX)));
    assert_eq!(*TIMEOUT.lock().unwrap(),None);
    assert!(!futex::futex_wake(&word));
    STATUS.store(1,Ordering::SeqCst);
    assert!(futex::futex_wake(&word));
    STATUS.store(0,Ordering::SeqCst);
    assert_eq!(EXPECTED.load(Ordering::SeqCst),0);
    futex::futex_wake_all(&word);
    assert_eq!(EXPECTED.load(Ordering::SeqCst),1);
    STATUS.store(22,Ordering::SeqCst);
    assert!(std::panic::catch_unwind(|| futex::futex_wait(&word,0,None)).is_err());
    assert!(std::panic::catch_unwind(|| futex::futex_wake(&word)).is_err());
}

#[path="time.rs"] mod native_time;
static SECONDS:std::sync::atomic::AtomicI64=std::sync::atomic::AtomicI64::new(0);
#[unsafe(no_mangle)] unsafe extern "C" fn aluminos_libc_v1_ClockGet(clock:i32, seconds:*mut i64,nanos:*mut i64)->i32 {
    unsafe { *seconds=if clock==0 { SECONDS.load(Ordering::SeqCst) } else { 10 }; *nanos=123; }
    0
}
#[test] fn signed_wall_clock_and_checked_ranges() {
    use native_time::{SystemTime,Instant,UNIX_EPOCH};
    SECONDS.store(-1,Ordering::SeqCst);
    let before=SystemTime::now();
    assert_eq!(before.sub_time(&UNIX_EPOCH),Err(time::Duration::new(0,999_999_877)));
    assert_eq!(before.checked_add_duration(&time::Duration::new(0,999_999_877)),Some(UNIX_EPOCH));
    assert!(SystemTime::MAX.checked_add_duration(&time::Duration::from_nanos(1)).is_none());
    assert!(SystemTime::MIN.checked_sub_duration(&time::Duration::from_nanos(1)).is_none());
    let instant=Instant::now();
    assert_eq!(instant.checked_add_duration(&time::Duration::from_secs(1)).unwrap().checked_sub_instant(&instant),Some(time::Duration::from_secs(1)));
}

#[path="stdio.rs"] mod native_stdio;
static IO_STATUS: AtomicI32 = AtomicI32::new(0);
static IO_DONE: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);
static IO_FD: AtomicI32 = AtomicI32::new(-1);
#[unsafe(no_mangle)] unsafe extern "C" fn aluminos_libc_v1_Read(fd:i32, buffer:*mut u8, count:usize, done:*mut isize)->i32 {
    IO_FD.store(fd, Ordering::SeqCst);
    unsafe { if count != 0 { *buffer=42; } *done=IO_DONE.load(Ordering::SeqCst); }
    IO_STATUS.load(Ordering::SeqCst)
}
#[unsafe(no_mangle)] unsafe extern "C" fn aluminos_libc_v1_Write(fd:i32, _buffer:*const u8, _count:usize, done:*mut isize)->i32 {
    IO_FD.store(fd, Ordering::SeqCst);
    unsafe { *done=IO_DONE.load(Ordering::SeqCst); }
    IO_STATUS.load(Ordering::SeqCst)
}
#[test] fn stdio_preserves_short_io_errors_and_descriptor_identity() {
    use std::io::{Read, Write};
    IO_DONE.store(1, Ordering::SeqCst);
    let mut bytes=[0;8];
    assert_eq!(native_stdio::Stdin::new().read(&mut bytes).unwrap(),1);
    assert_eq!((IO_FD.load(Ordering::SeqCst),bytes[0]),(0,42));
    assert_eq!(native_stdio::Stdout::new().write(&bytes).unwrap(),1);
    assert_eq!(IO_FD.load(Ordering::SeqCst),1);
    assert_eq!(native_stdio::panic_output().unwrap().write(&bytes).unwrap(),1);
    assert_eq!(IO_FD.load(Ordering::SeqCst),2);
    IO_STATUS.store(9,Ordering::SeqCst);
    assert!(native_stdio::is_ebadf(&native_stdio::Stdin::new().read(&mut bytes).unwrap_err()));
    IO_STATUS.store(0,Ordering::SeqCst);
    for done in [-1,9] { IO_DONE.store(done,Ordering::SeqCst); assert!(native_stdio::Stdout::new().write(&bytes).is_err()); }
    IO_DONE.store(0,Ordering::SeqCst);
    assert_eq!(native_stdio::Stdout::new().write_all(&bytes).unwrap_err().kind(),io::ErrorKind::WriteZero);
}
