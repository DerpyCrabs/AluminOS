//! Focused authentic response ABI fixture; not the C++ browser consumer.
use aluminos_browser_services::{Bytes, Callbacks, Header, Request, Services};
use aluminos_executor::{NativeServices, Task};
use crate::{browser_guest, browser_owner::BrowserOwner};
use core::{ffi::c_void, ptr, sync::atomic::{AtomicBool, AtomicU64, Ordering}};
struct State { owner: Option<&'static BrowserOwner>, expected: [u8; 54], received: usize, headers: usize, chunks: usize, finished: bool, nested: bool }
static STATE: spin::Mutex<State> = spin::Mutex::new(State { owner: None, expected: [0;54], received: 0, headers: 0, chunks: 0, finished: false, nested: false });
static PANIC: AtomicBool = AtomicBool::new(false);
static DESTROYED: AtomicBool = AtomicBool::new(false);
static FAILED: AtomicBool = AtomicBool::new(false);
static PROGRESS: [AtomicU64;4] = [const { AtomicU64::new(0) };4];
pub(crate) fn progress(cpu: usize) { PROGRESS[cpu].fetch_add(1, Ordering::Release); }
pub(crate) fn panic_requested() -> bool { PANIC.load(Ordering::Acquire) }
pub(crate) fn owner_destroyed(host: &'static crate::acpi_host::BootstrapHost) {
    use aluminos_acpi::host::Host;
    if !panic_requested() || !crate::native_operation::unwinding() { return; }
    check(crate::arch::runtime::current_cpu_index() == Some(2) && crate::arch::runtime::host_mask_depth() == 0);
    let before = [0,1,3].map(|cpu| PROGRESS[cpu].load(Ordering::Acquire));
    crate::browser_smp::notify_home(1); crate::browser_smp::notify_home(3);
    let start = host.now_ns();
    while ![0,1,3].iter().zip(before).all(|(cpu,n)| PROGRESS[*cpu].load(Ordering::Acquire) > n) {
        check(host.now_ns().saturating_sub(start) < 5_000_000_000);
        core::hint::spin_loop();
    }
    DESTROYED.store(true, Ordering::Release);
}
fn check(ok: bool) { if !ok { browser_guest::smp_log(format_args!("AluminOS: SMP-HTTP-OWNER FAIL callback contract")); browser_guest::smp_fatal(); } }
pub(crate) fn configure(nonce: &str) {
    let mut state = STATE.lock();
    check(nonce.len() == 32 && state.owner.is_none());
    let prefix = b"AluminOS HTTPS nonce=";
    state.expected[..prefix.len()].copy_from_slice(prefix);
    state.expected[prefix.len()..53].copy_from_slice(nonce.as_bytes());
    state.expected[53] = b'\n';
}
fn owner() -> &'static BrowserOwner {
    let owner = STATE.lock().owner.expect("HTTP fixture owner");
    owner.assert_owner();
    check(crate::arch::runtime::current_cpu_index() == Some(0) && crate::arch::runtime::host_mask_depth() == 0);
    owner
}
fn fingerprint(bytes: Bytes) -> u64 {
    check(bytes.size <= 8192 && (bytes.size == 0 || !bytes.data.is_null()));
    if bytes.size == 0 { return 0; }
    // SAFETY: only admitted synchronous response callbacks supply these retained
    // descriptor bytes; the native Delivery outlives this read and nested pump.
    unsafe { core::slice::from_raw_parts(bytes.data, bytes.size) }.iter().fold(0, |n, b| n.wrapping_mul(257).wrapping_add(u64::from(*b)))
}
unsafe extern "C" fn headers(id: u64, status: u32, fields: *const Header, len: usize) {
    let owner = owner(); check((id == 1 || id == 2) && status == 200 && len > 0 && len <= 128 && !fields.is_null());
    // SAFETY: authentic native header callback borrows descriptor array retained
    // by the active Capture; nested dispatch cannot destroy this active capture.
    let fields = unsafe { core::slice::from_raw_parts(fields, len) };
    let digest = || fields.iter().fold(0u64, |n, h| n.wrapping_add(fingerprint(h.name)).wrapping_add(fingerprint(h.value)));
    let before = digest();
    if id == 2 {
        check(!PANIC.swap(true, Ordering::AcqRel));
        while !FAILED.load(Ordering::Acquire) { owner.probe_runtime().dispatch_one(); }
        check(digest() == before); return;
    }
    { let mut s = STATE.lock(); check(s.headers == 0 && s.received == 0); s.headers = 1; }
    owner.probe_runtime().dispatch_one();
    check(digest() == before);
    let mut s = STATE.lock(); check(s.chunks > 0); s.nested = true;
}
unsafe extern "C" fn chunk(id: u64, bytes: Bytes) {
    owner(); check((id == 1 || id == 2) && bytes.size > 0 && bytes.size <= 512 && !bytes.data.is_null());
    // SAFETY: actual retained native body delivery, synchronous borrow only.
    let bytes = unsafe { core::slice::from_raw_parts(bytes.data, bytes.size) };
    if id == 2 { check(PANIC.load(Ordering::Acquire) && bytes.iter().all(|b| *b == b'a')); return; }
    let mut s = STATE.lock(); check(s.headers == 1 && !s.finished && s.received + bytes.len() <= s.expected.len());
    check(bytes == &s.expected[s.received..s.received + bytes.len()]);
    s.received += bytes.len(); s.chunks += 1;
}
unsafe extern "C" fn finish(id: u64, error: u32) {
    owner();
    if id == 2 {
        check(error == 8 && DESTROYED.load(Ordering::Acquire) && !FAILED.swap(true, Ordering::AcqRel)); return;
    }
    let mut s = STATE.lock();
    check(id == 1 && error == 0 && !s.finished && s.nested && s.received == s.expected.len());
    s.finished = true;
}
unsafe extern "C" fn expired(_: *mut c_void) {
    owner(); browser_guest::smp_log(format_args!("AluminOS: SMP-HTTP-OWNER FAIL completion deadline")); browser_guest::smp_fatal();
}
unsafe extern "C" fn release(_: *mut c_void) { owner(); }
pub(crate) fn callbacks() -> Callbacks { Callbacks { headers, chunk, finish } }
pub(crate) fn exercise(owner: &'static BrowserOwner) {
    owner.assert_owner(); { let mut s = STATE.lock(); check(s.owner.replace(owner).is_none()); }
    let request = Request { id: 1, method: Bytes::from_slice(b"GET"), url: Bytes::from_slice(b"https://aluminos.test/aluminos"),
        body: Bytes::from_slice(b""), headers: ptr::null(), header_count: 0, cache_mode: 0 };
    // SAFETY: permanent authentic watchdog functions with no payload; request
    // descriptors are valid through synchronous copying admission, never lent.
    let timer = unsafe {
        let timer = owner.probe_runtime().enqueue_after(15_000, Task { capture: ptr::null_mut(), run: Some(expired), destroy: Some(release) });
        check(owner.start(&request) == 0); timer
    };
    while !STATE.lock().finished { owner.probe_runtime().dispatch_one(); }
    owner.probe_runtime().cancel_task(timer);
    let s = STATE.lock();
    let nonce = core::str::from_utf8(&s.expected[21..53]).expect("boot nonce");
    browser_guest::smp_log(format_args!("AluminOS: HTTPS verified host=aluminos.test path=/aluminos nonce={nonce}"));
    let home=crate::thread_affinity::Placement::new(crate::browser_smp::homes().cpu_count(),0).unwrap().worker(1);
    browser_guest::smp_log(format_args!("AluminOS: SMP-HTTP-OWNER PASS worker={home} owner=0 headers=1 bytes=54 finish=1 nested=true"));
}

pub(crate) fn failure(owner: &'static BrowserOwner) {
    let request = Request { id: 2, method: Bytes::from_slice(b"GET"), url: Bytes::from_slice(b"https://aluminos.test/smp-panic"),
        body: Bytes::from_slice(b""), headers: ptr::null(), header_count: 0, cache_mode: 0 };
    // SAFETY: same authentic owner, copied request and static no-payload timer
    // contracts as the successful exchange. No pointer leaves this call.
    unsafe {
        let timer = owner.probe_runtime().enqueue_after(15_000, Task { capture: ptr::null_mut(), run: Some(expired), destroy: Some(release) });
        check(owner.start(&request) == 0);
        while !FAILED.load(Ordering::Acquire) { owner.probe_runtime().dispatch_one(); }
        owner.probe_runtime().cancel_task(timer);
        let rejected = Request { id: 3, ..request };
        check(owner.start(&rejected) != 0);
    }
    browser_guest::smp_log(format_args!("AluminOS: SMP-HTTP-OWNER-PANIC PASS worker=2 owner=0 unwind=true destroyed=true peers=0,1,3 terminal=8 rejected=true"));
}

/// Observe the actual final-notification boundary, before notifying the owner.
pub(crate) fn terminal_publication(published: bool) {
    browser_guest::smp_log(format_args!("AluminOS: SMP-HTTP-TERMINAL {} published-before-notify={published}", if published {"PASS"} else {"FAIL"}));
    check(published);
}
