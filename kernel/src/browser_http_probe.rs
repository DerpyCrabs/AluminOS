//! Focused authentic response ABI fixture; not the C++ browser consumer.
use aluminos_browser_services::{Bytes, Callbacks, Header, Request, Services};
use aluminos_executor::{NativeServices, Task};
use crate::{browser_guest, browser_owner::BrowserOwner};
use core::{ffi::c_void, ptr, sync::atomic::{AtomicBool, AtomicU64, Ordering}};
struct State { owner: Option<&'static BrowserOwner>, expected: [u8; 54], received: usize, headers: usize, chunks: usize, finished: bool, nested: bool }
static STATE: spin::Mutex<State> = spin::Mutex::new(State { owner: None, expected: [0;54], received: 0, headers: 0, chunks: 0, finished: false, nested: false });
static ADMISSION_PANIC: AtomicBool = AtomicBool::new(false);
static ADMISSION_FAILED: AtomicBool = AtomicBool::new(false);
pub(crate) fn take_admission_panic() -> bool {
    ADMISSION_PANIC.swap(false, Ordering::AcqRel)
}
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
    // CPU0 may already be parked in the nested owner dispatch. Wake every
    // peer whose dispatcher progress this fixture requires before waiting;
    // the final HTTP notification cannot arrive until this destructor returns.
    for cpu in [0,1,3] { crate::browser_smp::notify_home(cpu); }
    let start = host.now_ns();
    while ![0,1,3].iter().zip(before).all(|(cpu,n)| PROGRESS[*cpu].load(Ordering::Acquire) > n) {
        check(host.now_ns().saturating_sub(start) < 5_000_000_000);
        core::hint::spin_loop();
    }
    DESTROYED.store(true, Ordering::Release);
}
#[track_caller]
fn check(ok: bool) { if !ok {
    browser_guest::smp_log(format_args!("AluminOS: SMP-HTTP-OWNER FAIL callback contract line={}",core::panic::Location::caller().line()));
    browser_guest::smp_fatal();
} }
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
    let owner = owner();
    if crate::browser_diagnostics::BrowserProfile::HttpStress.selected() && id >= 100 { stress_headers(owner, id, status); return; }
    check(matches!(id, 1 | 5 | 6) && status == 200 && len > 0 && len <= 128 && !fields.is_null());
    // SAFETY: authentic native header callback borrows descriptor array retained
    // by the active Capture; nested dispatch cannot destroy this active capture.
    let fields = unsafe { core::slice::from_raw_parts(fields, len) };
    let digest = || fields.iter().fold(0u64, |n, h| n.wrapping_add(fingerprint(h.name)).wrapping_add(fingerprint(h.value)));
    let before = digest();
    if id == 6 {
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
    owner(); check((matches!(id, 1 | 5 | 6) || (crate::browser_diagnostics::BrowserProfile::HttpStress.selected() && id >= 100)) && bytes.size > 0 && bytes.size <= 512 && !bytes.data.is_null());
    // SAFETY: actual retained native body delivery, synchronous borrow only.
    let bytes = unsafe { core::slice::from_raw_parts(bytes.data, bytes.size) };
    if crate::browser_diagnostics::BrowserProfile::HttpStress.selected() && id >= 100 { stress_chunk(id, bytes); return; }
    if id == 6 { check(PANIC.load(Ordering::Acquire) && bytes.iter().all(|b| *b == b'a')); return; }
    let mut s = STATE.lock(); check(s.headers == 1 && !s.finished && s.received + bytes.len() <= s.expected.len());
    check(bytes == &s.expected[s.received..s.received + bytes.len()]);
    s.received += bytes.len(); s.chunks += 1;
}
unsafe extern "C" fn finish(id: u64, error: u32) {
    owner();
    if crate::browser_diagnostics::BrowserProfile::HttpStress.selected() && id >= 100 { stress_finish(id, error); return; }
    if id == 4 {
        check(error == 8 && !ADMISSION_FAILED.swap(true, Ordering::AcqRel));
        return;
    }
    if id == 6 {
        check(error == 8 && DESTROYED.load(Ordering::Acquire) && !FAILED.swap(true, Ordering::AcqRel)); return;
    }
    let mut s = STATE.lock();
    check(matches!(id, 1 | 5) && error == 0 && !s.finished && s.nested && s.received == s.expected.len());
    s.finished = true;
}
unsafe extern "C" fn expired(_: *mut c_void) {
    owner(); browser_guest::smp_log(format_args!("AluminOS: SMP-HTTP-OWNER FAIL completion deadline")); browser_guest::smp_fatal();
}
unsafe extern "C" fn release(_: *mut c_void) { owner(); }
pub(crate) fn callbacks() -> Callbacks { Callbacks { headers, chunk, finish } }
pub(crate) fn exercise(owner: &'static BrowserOwner, readers: crate::ext4_read_diagnostic::Binding) {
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
    if crate::browser_diagnostics::BrowserProfile::HttpStress.selected() {
        // SAFETY: start copies every descriptor synchronously; the closure lends
        // only stack-owned requests, exactly as the initial request above.
        unsafe { stress(owner, readers, |request| owner.start(request)); }
    }
    let s = STATE.lock();
    let nonce = core::str::from_utf8(&s.expected[21..53]).expect("boot nonce");
    browser_guest::smp_log(format_args!("AluminOS: HTTPS verified host=aluminos.test path=/aluminos nonce={nonce}"));
    let home=crate::thread_affinity::Placement::new(crate::browser_smp::homes().cpu_count(),0).unwrap().worker(1);
    browser_guest::smp_log(format_args!("AluminOS: SMP-HTTP-OWNER PASS worker={home} owner=0 headers=1 bytes=54 finish=1 nested=true"));
}

pub(crate) fn failure(owner: &'static BrowserOwner) {
    {
        let mut state = STATE.lock();
        state.headers = 0;
        state.received = 0;
        state.chunks = 0;
        state.finished = false;
        state.nested = false;
    }
    let request = |id, url: &'static [u8]| {
        let request = Request { id, method: Bytes::from_slice(b"GET"), url: Bytes::from_slice(url),
            body: Bytes::from_slice(b""), headers: ptr::null(), header_count: 0, cache_mode: 0 };
        // SAFETY: descriptors refer exclusively to static bytes and are copied synchronously.
        unsafe { owner.start(&request) }
    };
    ADMISSION_PANIC.store(true, Ordering::Release);
    // SAFETY: both watchdog callbacks are static and take no payload.
    let timer = unsafe { owner.probe_runtime().enqueue_after(30_000, Task {
        capture: ptr::null_mut(), run: Some(expired), destroy: Some(release) }) };
    check(request(4, b"https://aluminos.test/aluminos") == 0);
    while !ADMISSION_FAILED.load(Ordering::Acquire) { owner.probe_runtime().dispatch_one(); }
    check(request(5, b"https://aluminos.test/aluminos") == 0);
    while !STATE.lock().finished { owner.probe_runtime().dispatch_one(); }
    browser_guest::smp_log(format_args!("AluminOS: SMP-HTTP-RECOVERY PASS failed=4 replacement=5 bytes=54"));
    check(request(6, b"https://aluminos.test/smp-panic") == 0);
    while !FAILED.load(Ordering::Acquire) { owner.probe_runtime().dispatch_one(); }
    owner.probe_runtime().cancel_task(timer);
    check(request(7, b"https://aluminos.test/smp-panic") != 0);
    browser_guest::smp_log(format_args!("AluminOS: SMP-HTTP-OWNER-PANIC PASS worker=2 owner=0 unwind=true destroyed=true peers=0,1,3 terminal=8 rejected=true"));
}

/// Observe the actual final-notification boundary, before notifying the owner.
pub(crate) fn terminal_publication(published: bool) {
    browser_guest::smp_log(format_args!("AluminOS: SMP-HTTP-TERMINAL {} published-before-notify={published}", if published {"PASS"} else {"FAIL"}));
    check(published);
}


// Dedicated large-run fixture: CPU0 alone consumes real owner-executor callbacks.
#[derive(Clone, Copy)]
struct StressSlot { id: u64, headers: bool, bytes: usize, done: bool }
struct Stress { slots: [StressSlot;32], shutdown: bool, terminals: [bool; 32] }
static STRESS: spin::Mutex<Stress> = spin::Mutex::new(Stress {
    slots: [StressSlot { id:0, headers:false, bytes:0, done:true };32], shutdown:false, terminals:[false;32] });
static HEAP_PEAK: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);
fn stress_headers(owner: &BrowserOwner, id: u64, status: u32) {
    let mut state = STRESS.lock();
    check(!state.shutdown);
    let s = &mut state.slots[(id as usize - 100) % 32];
    check(id == s.id && !s.headers && !s.done && status == 200);
    s.headers = true;
    let cancel = (id - 100) % 10 == 0;
    drop(state);
    // Sample one warmed batch and the final batch outside the callback lock.
    if (132..164).contains(&id) || (10036..10068).contains(&id) {
        HEAP_PEAK.fetch_max(crate::HEAP.used_bytes(), Ordering::Relaxed);
    }
    if cancel { owner.cancel(id); }
}
fn stress_chunk(id: u64, bytes: &[u8]) {
    let mut state = STRESS.lock();
    check(!state.shutdown);
    let s = &mut state.slots[(id as usize - 100) % 32];
    check(id == s.id && s.headers && !s.done);
    if (id - 100) % 10 == 0 { check(bytes.iter().all(|b| *b == b'a')); }
    else {
        let expected = STATE.lock().expected;
        check(s.bytes + bytes.len() <= expected.len());
        check(bytes == &expected[s.bytes..s.bytes + bytes.len()]);
    }
    s.bytes += bytes.len();
}
fn stress_finish(id: u64, error: u32) {
    let mut state = STRESS.lock();
    if state.shutdown {
        check((10068..10100).contains(&id) && error == 6);
        let index = (id - 10068) as usize;
        check(!state.terminals[index]); state.terminals[index] = true;
    } else {
        let s = &mut state.slots[(id as usize - 100) % 32];
        check(id == s.id && s.headers && !s.done);
        check(if (id - 100) % 10 == 0 { error == 6 } else { error == 0 && s.bytes == 54 });
        s.done = true;
    }
}
fn stress(owner: &BrowserOwner, readers: crate::ext4_read_diagnostic::Binding, mut start: impl FnMut(&Request) -> u32) {
    let began = owner.now_ms();
    let mut warm = 0;
    for batch in (0..9968u64).step_by(32) {
        for index in batch..(batch + 32).min(9968) {
            let id = index + 100;
            STRESS.lock().slots[index as usize % 32] = StressSlot { id, headers:false, bytes:0, done:false };
            let url: &[u8] = if index % 10 == 0 { b"https://aluminos.test/stress-cancel" } else { b"https://aluminos.test/stress" };
            let request = Request { id, method: Bytes::from_slice(b"GET"), url: Bytes::from_slice(url),
                body: Bytes::from_slice(b""), headers: ptr::null(), header_count: 0, cache_mode: 0 };
            check(start(&request) == 0);
        }
        let dispatch = || {
            let began_batch = owner.now_ms();
            while !STRESS.lock().slots.iter().all(|s| s.done) {
                check(owner.now_ms().saturating_sub(began_batch) < 30_000);
                owner.probe_runtime().dispatch_one();
            }
        };
        if batch == 0 {
            check(crate::ext4_read_diagnostic::run_during(readers, dispatch));
            browser_guest::smp_log(format_args!("AluminOS: SMP-HTTP-EXT4 PASS batch=0 readers=2 joined=2"));
        } else {
            dispatch();
        }
        // A cancellation callback can precede worker acknowledgment. All
        // callbacks have returned here, but a full next batch needs retirement,
        // not just the terminal notification. Do not release capacity early.
        let before = owner.probe_http_retirement();
        if !before.3 {
            let began_retirement = owner.now_ms();
            browser_guest::smp_log(format_args!("AluminOS: SMP-HTTP-STRESS retirement batch={} active={} pending={} cancellation={}", batch, before.0, before.1, before.2));
            // Focused four-CPU test only: CPU2 can acknowledge independently.
            // No foreign callback, new admission or Supervisor lock is held.
            while !owner.probe_http_retirement().3 {
                check(owner.now_ms().saturating_sub(began_retirement) < 1_000);
                core::hint::spin_loop();
            }
            browser_guest::smp_log(format_args!("AluminOS: SMP-HTTP-STRESS retired batch={} elapsed-ms={}", batch, owner.now_ms()-began_retirement));
        }
        if batch == 0 { warm = crate::HEAP.used_bytes(); }
        if batch % 1024 == 0 { browser_guest::smp_log(format_args!("AluminOS: SMP-HTTP-STRESS progress={} elapsed-ms={}", (batch+32).min(9968), owner.now_ms()-began)); }
    }
    let retired = crate::HEAP.used_bytes();
    let peak = HEAP_PEAK.load(Ordering::Relaxed);
    browser_guest::smp_log(format_args!("AluminOS: SMP-HTTP-HEAP warm={warm} peak={peak} retired={retired}"));
    check(peak > warm && peak > retired);
    STRESS.lock().shutdown = true;
    // No dispatch between admissions and shutdown: all32 accepted IDs are
    // pending owner delivery, whether queued or already admitted remotely.
    for id in 10068..10100 {
        let request = Request { id, method: Bytes::from_slice(b"GET"), url: Bytes::from_slice(b"https://aluminos.test/stress-pending"),
            body: Bytes::from_slice(b""), headers: ptr::null(), header_count: 0, cache_mode: 0 };
        check(start(&request) == 0);
    }
    owner.shutdown();
    let shutdown_start = owner.now_ms();
    while !STRESS.lock().terminals.iter().all(|done| *done) {
        check(owner.now_ms().saturating_sub(shutdown_start) < 15_000);
        owner.probe_runtime().dispatch_one();
    }
    browser_guest::smp_log(format_args!("AluminOS: SMP-HTTP-STRESS PASS requests=10000 complete=8971 cancelled=997 shutdown=32 terminals=10000 owner=0"));
}
