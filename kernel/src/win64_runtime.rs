//! Milestone M0+M1 Win64 PE32+ runtime inside AluminOS's single address space.
#![allow(unused_unsafe)]
use alloc::{boxed::Box, collections::BTreeMap, string::String, sync::Arc, vec, vec::Vec};
use aluminos_acpi::host::Host;
use aluminos_native_services::{
    Access as FileAccess, CreationPermissions, NativeServices as _, OpenOptions,
    Permissions as NativePermissions,
};
use aluminos_scheduler::{Exit, JoinHandle, Scheduler, Task, Thread as _, WaitToken};
use aluminos_win64::{
    abi::{VehRegistry, Win32Api},
    loader::LoadedImagePlan,
    pe::{ImportSymbol, PeImage, SectionAccess},
    seh::{
        EXCEPTION_CONTINUE_EXECUTION, ExceptionRecord, STATUS_ACCESS_VIOLATION,
        STATUS_GUARD_PAGE_VIOLATION, Win64Context,
    },
    sync::{INFINITE, NtSyncEngine, WAIT_FAILED, WAIT_TIMEOUT, WaitPoll},
    teb::{Peb, Teb},
};
use core::{
    alloc::Layout as AllocLayout,
    ptr,
    sync::atomic::{AtomicPtr, AtomicU64, AtomicUsize, Ordering},
};

use crate::{
    acpi_host::BootstrapHost,
    arch::{
        memory::owned::{OwnedReservation, ReservationAccess},
        win64::{
            Win64TrapFrame, call_win64_callback, call_win64_with_exit, clear_pf_handler,
            exit_win64_thread, install_pf_handler, is_supported, win64_fn, with_kernel_gs,
        },
    },
    frame_owner::Frames,
    personality_backend::Backend,
    thread_runtime::{ClockIrq, PageStack, ProbeTls},
};

const PAGE_BYTES: u64 = 4096;
const HUGEPAGE_BYTES: u64 = 2 * 1024 * 1024;
const HUGEPAGE_PAGES: u64 = HUGEPAGE_BYTES / PAGE_BYTES;

const PAGE_NOACCESS: u32 = 0x01;
const PAGE_READONLY: u32 = 0x02;
const PAGE_READWRITE: u32 = 0x04;
const PAGE_EXECUTE: u32 = 0x10;
const PAGE_EXECUTE_READ: u32 = 0x20;
const PAGE_EXECUTE_READWRITE: u32 = 0x40;
const PAGE_GUARD: u32 = 0x100;

const MEM_COMMIT: u32 = 0x1000;
const MEM_RESERVE: u32 = 0x2000;
const MEM_DECOMMIT: u32 = 0x4000;
const MEM_RELEASE: u32 = 0x8000;

const STD_INPUT_HANDLE: u32 = (-10i32) as u32;
const STD_OUTPUT_HANDLE: u32 = (-11i32) as u32;
const STD_ERROR_HANDLE: u32 = (-12i32) as u32;
const CONSOLE_STDOUT_HANDLE: u64 = 0x1001;
const CONSOLE_STDERR_HANDLE: u64 = 0x1002;
const CONSOLE_STDIN_HANDLE: u64 = 0x1000;
const INVALID_HANDLE_VALUE: u64 = u64::MAX;
const PROCESS_HEAP_HANDLE: u64 = 0x0000_0000_1000_0001;
const STATUS_ARITHMETIC_RFLAGS: u64 = 0x0000_0DD5;
const ADAPTIVE_SPIN_NS: u64 = 250_000;

struct HostEnv {
    host: &'static BootstrapHost,
    frames: &'static Frames,
}

static HOST_ENV: spin::Once<HostEnv> = spin::Once::new();
static BACKEND_PTR: AtomicPtr<Backend> = AtomicPtr::new(ptr::null_mut());
static ACTIVE: spin::Mutex<Option<Win64Process>> = spin::Mutex::new(None);
static SYNC_ENGINE: spin::Mutex<Option<NtSyncEngine>> = spin::Mutex::new(None);
static SYNC_EPOCH: AtomicU64 = AtomicU64::new(1);
static TLS_ALLOCATED: AtomicU64 = AtomicU64::new(0);
static NEXT_PID: AtomicU64 = AtomicU64::new(100);
static NEXT_TID: AtomicU64 = AtomicU64::new(1000);
static NEXT_WORKER_CPU: AtomicUsize = AtomicUsize::new(0);
static LIVE_WORKERS: AtomicUsize = AtomicUsize::new(0);

struct PendingWorker {
    home: usize,
    pid: u64,
    tid: u64,
    entry: u64,
    param: u64,
    peb_va: u64,
    load_base: u64,
    tls_template: Vec<u8>,
    tls_zero_fill: usize,
    tls_callbacks: Vec<u64>,
}

static PENDING_WORKERS: spin::Mutex<Vec<PendingWorker>> = spin::Mutex::new(Vec::new());
static WORKER_HANDLES: spin::Mutex<Vec<(usize, JoinHandle)>> = spin::Mutex::new(Vec::new());
static TID_TOKENS: spin::Mutex<BTreeMap<u64, Arc<WaitToken>>> = spin::Mutex::new(BTreeMap::new());

struct VirtualRegion {
    reservation: OwnedReservation,
    huge: bool,
    page_committed: Vec<bool>,
    page_access: Vec<ReservationAccess>,
    page_guard: Vec<bool>,
}

impl VirtualRegion {
    fn base(&self) -> u64 {
        self.reservation.address()
    }
    fn len(&self) -> u64 {
        self.reservation.bytes()
    }
    fn contains(&self, addr: u64) -> bool {
        addr >= self.base() && addr < self.base().saturating_add(self.len())
    }
}

struct HeapBlock {
    ptr: u64,
    size: usize,
    align: usize,
}

struct Win64Process {
    image_base: u64,
    image_end: u64,
    pid: u64,
    peb_va: u64,
    tls_template: Vec<u8>,
    tls_zero_fill: usize,
    tls_callbacks: Vec<u64>,
    veh: VehRegistry,
    regions: Vec<VirtualRegion>,
    heap_blocks: BTreeMap<u64, HeapBlock>,
    stdout_buf: Vec<u8>,
    cmd_line_a: Vec<u8>,
    cmd_line_w: Vec<u16>,
    _peb: Box<Peb>,
    _teb: Box<Teb>,
    _tls_pointers: Vec<u64>,
    _tls_data: Vec<u8>,
}

impl Win64Process {
    fn flush_stdout_lines(&mut self, force: bool) {
        while let Some(pos) = self.stdout_buf.iter().position(|&b| b == b'\n') {
            let line = core::str::from_utf8(&self.stdout_buf[..pos])
                .unwrap_or("<non-utf8>")
                .trim_end_matches('\r');
            crate::application_runtime::log_line(format_args!("AluminOS: win64-stdout {line}"));
            self.stdout_buf.drain(..=pos);
        }
        if force && !self.stdout_buf.is_empty() {
            let line = core::str::from_utf8(&self.stdout_buf)
                .unwrap_or("<non-utf8>")
                .trim_end_matches('\r');
            crate::application_runtime::log_line(format_args!("AluminOS: win64-stdout {line}"));
            self.stdout_buf.clear();
        }
    }

    fn retire_all(mut self, host: &BootstrapHost) {
        self.flush_stdout_lines(true);
        for region in self.regions.drain(..) {
            if let Ok(retired) = host.retire_reserved(region.reservation) {
                retired.release();
            }
        }
        for (_, block) in core::mem::take(&mut self.heap_blocks) {
            if let Ok(layout) = AllocLayout::from_size_align(block.size.max(1), block.align) {
                // SAFETY: pointer was allocated with this exact AllocLayout in win32_heap_alloc.
                unsafe { alloc::alloc::dealloc(block.ptr as *mut u8, layout) };
            }
        }
    }
}

pub(crate) fn install(
    host: &'static BootstrapHost,
    frames: &'static Frames,
    backend: &'static Backend,
) {
    let _ = BACKEND_PTR.compare_exchange(
        ptr::null_mut(),
        (backend as *const Backend).cast_mut(),
        Ordering::Release,
        Ordering::Relaxed,
    );
    HOST_ENV.call_once(|| HostEnv { host, frames });
}

fn tid_wait_token(tid: u64) -> Option<Arc<WaitToken>> {
    let mut map = TID_TOKENS.lock();
    if let Some(tok) = map.get(&tid) {
        return Some(tok.clone());
    }
    let tok = Arc::new(WaitToken::new().ok()?);
    map.insert(tid, tok.clone());
    Some(tok)
}

fn wake_tids(woken: &[u64]) {
    SYNC_EPOCH.fetch_add(1, Ordering::Release);
    if woken.is_empty() {
        return;
    }
    if let Ok(home) = crate::browser_smp::homes().current() {
        for &tid in woken {
            if let Some(tok) = tid_wait_token(tid) {
                home.wake(&tok, true);
            }
        }
    }
}

fn current_win64_tid(teb_va: u64) -> u64 {
    if teb_va == 0 {
        return 0;
    }
    // SAFETY: TEB client_id_thread is at fixed offset 0x48 on Win64.
    unsafe { ((teb_va + 0x48) as *const u64).read_volatile() }
}

fn choose_worker_cpu() -> usize {
    let cpus = crate::browser_smp::homes().cpu_count();
    if cpus <= 1 {
        return 0;
    }
    // Spread Win64 worker threads across AP cores (1..cpus), keeping CPU 0 for foreground.
    let idx = NEXT_WORKER_CPU.fetch_add(1, Ordering::Relaxed);
    1 + (idx % (cpus - 1))
}

pub(crate) fn spawn_pending_on_home(
    scheduler: &'static Scheduler<'static, ClockIrq<'static>>,
    frames: &'static Frames,
) {
    let Some(cpu) = crate::arch::runtime::current_cpu_index() else {
        return;
    };
    let jobs: Vec<PendingWorker> = {
        let mut pending = PENDING_WORKERS.lock();
        if !pending.iter().any(|j| j.home == cpu) {
            return;
        }
        let mut mine = Vec::new();
        let mut i = 0;
        while i < pending.len() {
            if pending[i].home == cpu {
                mine.push(pending.remove(i));
            } else {
                i += 1;
            }
        }
        mine
    };
    for job in jobs {
        let Ok(stack) = PageStack::allocate(frames, 256) else {
            finish_worker_tid(job.tid, 1);
            continue;
        };
        let Ok(tls) = ProbeTls::allocate(frames, cpu) else {
            finish_worker_tid(job.tid, 1);
            continue;
        };
        let tid = job.tid;
        match scheduler.spawn(
            Box::new(stack),
            Box::new(tls),
            Task::new(move |_thread| {
                run_win64_worker(job);
                Exit(0)
            }),
        ) {
            Ok(handle) => WORKER_HANDLES.lock().push((cpu, handle)),
            Err(_) => finish_worker_tid(tid, 1),
        }
    }
}

pub(crate) fn reap_finished_on_home(scheduler: &'static Scheduler<'static, ClockIrq<'static>>) {
    let Some(cpu) = crate::arch::runtime::current_cpu_index() else {
        return;
    };
    let mut handles = WORKER_HANDLES.lock();
    let mut i = 0;
    while i < handles.len() {
        if handles[i].0 == cpu {
            if let Ok(Some(_)) = scheduler.try_join(&mut handles[i].1) {
                let _ = handles.remove(i);
                continue;
            }
        }
        i += 1;
    }
}

fn finish_worker_tid(tid: u64, exit_code: u32) {
    let woken = SYNC_ENGINE
        .lock()
        .as_mut()
        .map(|s| s.complete_thread(tid, exit_code))
        .unwrap_or_default();
    wake_tids(&woken);
    LIVE_WORKERS.fetch_sub(1, Ordering::AcqRel);
}

fn run_win64_worker(job: PendingWorker) {
    let mut teb = Box::new(Teb::init(0, job.peb_va, 0, 0, job.pid, job.tid));
    let teb_va = (&*teb as *const Teb) as u64;
    teb.self_ptr = teb_va;

    let mut tls_data = Vec::new();
    let mut tls_pointers = Vec::new();
    if !job.tls_template.is_empty() || job.tls_zero_fill > 0 {
        let total = job
            .tls_template
            .len()
            .saturating_add(job.tls_zero_fill)
            .max(16);
        tls_data.resize(total, 0);
        tls_data[..job.tls_template.len()].copy_from_slice(&job.tls_template);
        tls_pointers.push(tls_data.as_ptr() as u64);
        teb.tls_pointer = tls_pointers.as_ptr() as u64;
    }

    for &cb in &job.tls_callbacks {
        // SAFETY: callback VA validated inside PE image; worker TEB is pinned on this stack.
        unsafe {
            call_win64_callback(cb, job.load_base, 2, 0, 0, teb_va);
        }
    }

    // SAFETY: worker entry VA validated inside PE image; TEB/PEB stay live until return/ExitThread.
    let exit_code = unsafe { call_win64_with_exit(job.entry, job.param, 0, 0, 0, teb_va) };
    drop(tls_pointers);
    drop(tls_data);
    drop(teb);
    finish_worker_tid(job.tid, exit_code);
}

pub(crate) fn launch(arguments: &[u8]) -> bool {
    if !is_supported() {
        crate::application_runtime::log_line(format_args!(
            "AluminOS: win64-run error=unsupported-architecture"
        ));
        return false;
    }
    let raw = arguments.split(|&b| b == 0).next().unwrap_or(&[]);
    let path = if raw.is_empty() {
        "/native/win64/hello_pe.exe"
    } else {
        match core::str::from_utf8(raw) {
            Ok(s) => s,
            Err(_) => {
                crate::application_runtime::log_line(format_args!(
                    "AluminOS: win64-run error=invalid-utf8"
                ));
                return false;
            }
        }
    };
    if !path.starts_with("/native/win64/") || path.split('/').any(|seg| seg == "..") {
        crate::application_runtime::log_line(format_args!(
            "AluminOS: win64-run path={path} error=path-outside-native-win64"
        ));
        return false;
    }
    let Some(env) = HOST_ENV.get() else {
        crate::application_runtime::log_line(format_args!(
            "AluminOS: win64-run path={path} error=host-not-installed"
        ));
        return false;
    };
    let start_ns = Host::now_ns(env.host);
    match run_pe_file(env, path) {
        Ok(code) => {
            let elapsed_us = Host::now_ns(env.host).saturating_sub(start_ns) / 1000;
            crate::application_runtime::log_line(format_args!(
                "AluminOS: win64-run path={path} exit={code} elapsed_us={elapsed_us}"
            ));
            true
        }
        Err(reason) => {
            let elapsed_us = Host::now_ns(env.host).saturating_sub(start_ns) / 1000;
            crate::application_runtime::log_line(format_args!(
                "AluminOS: win64-run path={path} error={reason} elapsed_us={elapsed_us}"
            ));
            false
        }
    }
}

fn get_backend() -> Result<&'static Backend, &'static str> {
    let raw_backend = BACKEND_PTR.load(Ordering::Acquire);
    if raw_backend.is_null() {
        return Err("backend-not-installed");
    }
    // SAFETY: installed once from a leaked &'static Backend on the foreground home.
    Ok(unsafe { &*raw_backend })
}

fn read_ext4_file(path: &str) -> Result<Vec<u8>, &'static str> {
    let backend = get_backend()?;
    let options = OpenOptions {
        access: FileAccess::Read,
        create: false,
        exclusive: false,
        truncate: false,
        directory: false,
        follow_links: true,
        permissions: CreationPermissions::from(NativePermissions {
            read: true,
            write: false,
            execute: false,
        }),
    };
    let handle = backend
        .open(path.as_bytes(), options)
        .map_err(|_| "ext4-open-failed")?;
    let mut bytes = Vec::new();
    let mut offset = 0u64;
    let mut chunk = [0u8; 4096];
    loop {
        let got = backend
            .read_at(&handle, offset, &mut chunk)
            .map_err(|_| "ext4-read-failed")?;
        if got == 0 {
            break;
        }
        if bytes.len().saturating_add(got) > 64 * 1024 * 1024 {
            return Err("pe-too-large");
        }
        bytes.extend_from_slice(&chunk[..got]);
        offset += got as u64;
    }
    Ok(bytes)
}

fn access_from_section(access: SectionAccess) -> ReservationAccess {
    match access {
        SectionAccess::ReadOnly => ReservationAccess::ReadOnly,
        SectionAccess::ReadWrite => ReservationAccess::ReadWrite,
        SectionAccess::ReadExecute | SectionAccess::ReadWriteExecute => {
            ReservationAccess::ReadExecute
        }
    }
}

fn access_from_win32(protect: u32) -> Option<(ReservationAccess, bool)> {
    let guard = (protect & PAGE_GUARD) != 0;
    let base = match protect & 0xFF {
        PAGE_NOACCESS => ReservationAccess::NoAccess,
        PAGE_READONLY => ReservationAccess::ReadOnly,
        PAGE_READWRITE => ReservationAccess::ReadWrite,
        PAGE_EXECUTE | PAGE_EXECUTE_READ | PAGE_EXECUTE_READWRITE => ReservationAccess::ReadExecute,
        _ => return None,
    };
    Some((base, guard))
}

fn win32_from_access(access: ReservationAccess, guard: bool) -> u32 {
    let base = match access {
        ReservationAccess::NoAccess => PAGE_NOACCESS,
        ReservationAccess::ReadOnly => PAGE_READONLY,
        ReservationAccess::ReadWrite => PAGE_READWRITE,
        ReservationAccess::ReadExecute => PAGE_EXECUTE_READ,
    };
    if guard { base | PAGE_GUARD } else { base }
}

fn commit_zeroed_range(
    env: &HostEnv,
    res: &mut OwnedReservation,
    offset: u64,
    page_count: usize,
) -> Result<(), &'static str> {
    for i in 0..page_count {
        let page = env
            .frames
            .allocate(1, 1)
            .map_err(|_| "frame-alloc-failed")?;
        env.host
            .commit_owned(res, offset + (i as u64) * PAGE_BYTES, page)
            .map_err(|_| "commit-owned-failed")?;
    }
    Ok(())
}

fn commit_huge_range(
    env: &HostEnv,
    res: &mut OwnedReservation,
    offset: u64,
    total_pages: usize,
) -> Result<(), &'static str> {
    let mut done = 0usize;
    while done < total_pages {
        let remain = total_pages - done;
        let chunk = if remain >= HUGEPAGE_PAGES as usize {
            HUGEPAGE_PAGES as usize
        } else {
            remain
        };
        let pages = env
            .frames
            .allocate_view(chunk as u64)
            .map_err(|_| "huge-frame-alloc-failed")?;
        env.host
            .commit_owned(res, offset + (done as u64) * PAGE_BYTES, pages)
            .map_err(|_| "huge-commit-owned-failed")?;
        done += chunk;
    }
    Ok(())
}

fn run_pe_file(env: &HostEnv, path: &str) -> Result<u32, &'static str> {
    let raw = read_ext4_file(path)?;
    let pe = PeImage::parse(&raw).map_err(|_| "pe-parse-failed")?;
    let image_bytes = ((u64::from(pe.size_of_image) + PAGE_BYTES - 1) / PAGE_BYTES) * PAGE_BYTES;
    if image_bytes == 0 || image_bytes > 64 * 1024 * 1024 {
        return Err("pe-image-size-invalid");
    }
    let image_pages = (image_bytes / PAGE_BYTES) as usize;

    let mut image_res = env
        .host
        .reserve_owned(image_bytes, 65536)
        .map_err(|_| "reserve-image-failed")?;
    if let Err(err) = commit_zeroed_range(env, &mut image_res, 0, image_pages) {
        if let Ok(retired) = env.host.retire_reserved(image_res) {
            retired.release();
        }
        return Err(err);
    }
    let load_base = image_res.address();

    let mut missing_import: Option<String> = None;
    let plan = match LoadedImagePlan::prepare(&pe, load_base, &mut |dll, sym| {
        let name = match sym {
            ImportSymbol::Name(n) => n,
            ImportSymbol::Ordinal(_) => return None,
        };
        match resolve_win32_symbol(dll, name) {
            Some(addr) => Some(addr),
            None => {
                if missing_import.is_none() {
                    missing_import = Some(alloc::format!("{dll}!{name}"));
                }
                None
            }
        }
    }) {
        Ok(p) => p,
        Err(err) => {
            if let Some(m) = missing_import {
                crate::application_runtime::log_line(format_args!(
                    "AluminOS: win64-missing-import {m}"
                ));
            }
            crate::application_runtime::log_line(format_args!(
                "AluminOS: win64-prepare-error {err:?}"
            ));
            if let Ok(retired) = env.host.retire_reserved(image_res) {
                retired.release();
            }
            return Err("pe-prepare-failed");
        }
    };

    // SAFETY: image_res has `image_bytes >= plan.image.len()` committed RW pages exclusively owned here.
    unsafe {
        ptr::copy_nonoverlapping(plan.image.as_ptr(), load_base as *mut u8, plan.image.len());
    }

    let mut page_access = vec![ReservationAccess::ReadOnly; image_pages];
    for (span, sec_access) in &plan.protections {
        let target = access_from_section(*sec_access);
        let first = span.start / (PAGE_BYTES as usize);
        let last = span.end.div_ceil(PAGE_BYTES as usize).min(image_pages);
        for slot in &mut page_access[first..last] {
            *slot = target;
        }
    }
    for (idx, &access) in page_access.iter().enumerate() {
        if access != ReservationAccess::ReadWrite {
            if env
                .host
                .protect_reserved(&mut image_res, (idx as u64) * PAGE_BYTES, PAGE_BYTES, access)
                .is_err()
            {
                if let Ok(retired) = env.host.retire_reserved(image_res) {
                    retired.release();
                }
                return Err("pe-protect-failed");
            }
        }
    }

    let pid = NEXT_PID.fetch_add(1, Ordering::Relaxed);
    let tid = NEXT_TID.fetch_add(1, Ordering::Relaxed);
    let mut peb = Box::new(Peb::init(
        load_base,
        crate::browser_smp::homes().cpu_count() as u32,
    ));
    peb.process_heap = PROCESS_HEAP_HANDLE;
    let peb_va = (&*peb as *const Peb) as u64;

    let mut teb = Box::new(Teb::init(0, peb_va, 0, 0, pid, tid));
    let teb_va = (&*teb as *const Teb) as u64;
    teb.self_ptr = teb_va;

    let mut tls_data = Vec::new();
    let mut tls_pointers = Vec::new();
    let mut tls_callbacks = Vec::new();
    let mut tls_zero_fill = 0usize;
    if let Some(ref tls) = plan.tls {
        tls_zero_fill = tls.size_of_zero_fill as usize;
        let total = plan
            .tls_template
            .len()
            .saturating_add(tls_zero_fill)
            .max(16);
        tls_data.resize(total, 0);
        tls_data[..plan.tls_template.len()].copy_from_slice(&plan.tls_template);
        tls_pointers.push(tls_data.as_ptr() as u64);
        teb.tls_pointer = tls_pointers.as_ptr() as u64;
        if tls.address_of_index >= load_base
            && tls.address_of_index + 4 <= load_base + image_bytes
        {
            // SAFETY: verified within this loaded PE image's committed reservation.
            unsafe { (tls.address_of_index as *mut u32).write(0) };
        }
        tls_callbacks = tls.callback_vas.clone();
    }

    let mut cmd_line_a = path.as_bytes().to_vec();
    cmd_line_a.push(0);
    let mut cmd_line_w: Vec<u16> = path.encode_utf16().collect();
    cmd_line_w.push(0);

    let image_region = VirtualRegion {
        reservation: image_res,
        huge: false,
        page_committed: vec![true; image_pages],
        page_access,
        page_guard: vec![false; image_pages],
    };

    let proc_state = Win64Process {
        image_base: load_base,
        image_end: load_base + image_bytes,
        pid,
        peb_va,
        tls_template: plan.tls_template.clone(),
        tls_zero_fill,
        tls_callbacks: tls_callbacks.clone(),
        veh: VehRegistry::new(),
        regions: vec![image_region],
        heap_blocks: BTreeMap::new(),
        stdout_buf: Vec::new(),
        cmd_line_a,
        cmd_line_w,
        _peb: peb,
        _teb: teb,
        _tls_pointers: tls_pointers,
        _tls_data: tls_data,
    };

    {
        let mut active = ACTIVE.lock();
        if active.is_some() {
            drop(active);
            proc_state.retire_all(env.host);
            return Err("win64-busy");
        }
        *active = Some(proc_state);
    }
    TLS_ALLOCATED.store(0, Ordering::Release);
    *SYNC_ENGINE.lock() = Some(NtSyncEngine::new());

    install_pf_handler(win64_pf_handler);

    for cb in tls_callbacks {
        if cb >= load_base && cb < load_base + image_bytes {
            // SAFETY: callback VA verified inside relocated PE image; TEB is valid and pinned.
            unsafe {
                call_win64_callback(cb, load_base, 1, 0, 0, teb_va);
            }
        }
    }

    // SAFETY: entry VA is relocated inside RX PE image; TEB/PEB remain live across the call.
    let exit_code = unsafe { call_win64_with_exit(plan.entry_va, 0, 0, 0, 0, teb_va) };

    // Wait for any spawned Win64 worker threads to leave PE code before retiring the image.
    let drain_deadline = Host::now_ns(env.host).saturating_add(5_000_000_000);
    while LIVE_WORKERS.load(Ordering::Acquire) > 0 && Host::now_ns(env.host) < drain_deadline {
        if let Ok(home) = crate::browser_smp::homes().current() {
            home.yield_now();
        } else {
            core::hint::spin_loop();
        }
    }

    clear_pf_handler();
    *SYNC_ENGINE.lock() = None;
    TID_TOKENS.lock().clear();
    if let Some(finished) = ACTIVE.lock().take() {
        finished.retire_all(env.host);
    }
    Ok(exit_code)
}

#[repr(C)]
struct ExceptionPointers {
    exception_record: *mut ExceptionRecord,
    context_record: *mut Win64Context,
}

fn context_from_trap(frame: &Win64TrapFrame) -> Win64Context {
    let mut ctx = Win64Context::init();
    ctx.context_flags = 0x0010_000F;
    ctx.eflags = frame.rflags as u32;
    ctx.rax = frame.rax;
    ctx.rbx = frame.rbx;
    ctx.rcx = frame.rcx;
    ctx.rdx = frame.rdx;
    ctx.rsi = frame.rsi;
    ctx.rdi = frame.rdi;
    ctx.rbp = frame.rbp;
    ctx.rsp = frame.rsp;
    ctx.r8 = frame.r8;
    ctx.r9 = frame.r9;
    ctx.r10 = frame.r10;
    ctx.r11 = frame.r11;
    ctx.r12 = frame.r12;
    ctx.r13 = frame.r13;
    ctx.r14 = frame.r14;
    ctx.r15 = frame.r15;
    ctx.rip = frame.rip;
    ctx
}

fn apply_context_to_trap(
    frame: &mut Win64TrapFrame,
    ctx: &Win64Context,
    image_base: u64,
    image_end: u64,
) {
    frame.rax = ctx.rax;
    frame.rbx = ctx.rbx;
    frame.rcx = ctx.rcx;
    frame.rdx = ctx.rdx;
    frame.rsi = ctx.rsi;
    frame.rdi = ctx.rdi;
    frame.rbp = ctx.rbp;
    frame.rsp = ctx.rsp;
    frame.r8 = ctx.r8;
    frame.r9 = ctx.r9;
    frame.r10 = ctx.r10;
    frame.r11 = ctx.r11;
    frame.r12 = ctx.r12;
    frame.r13 = ctx.r13;
    frame.r14 = ctx.r14;
    frame.r15 = ctx.r15;
    if ctx.rip >= image_base && ctx.rip < image_end {
        frame.rip = ctx.rip;
    }
    frame.rflags = (frame.rflags & !STATUS_ARITHMETIC_RFLAGS)
        | (u64::from(ctx.eflags) & STATUS_ARITHMETIC_RFLAGS);
}

extern "C" fn win64_pf_handler(frame: &mut Win64TrapFrame) -> u64 {
    let Some(env) = HOST_ENV.get() else {
        return 0;
    };
    let fault_addr = frame.fault_addr;
    let write_flag = if (frame.error_code & 2) != 0 { 1u64 } else { 0u64 };

    let (exception_code, handlers, image_base, image_end) = {
        let mut guard = ACTIVE.lock();
        let Some(proc_state) = guard.as_mut() else {
            return 0;
        };
        let mut code = STATUS_ACCESS_VIOLATION;
        for region in &mut proc_state.regions {
            if region.contains(fault_addr) {
                let page_idx = ((fault_addr - region.base()) / PAGE_BYTES) as usize;
                if page_idx < region.page_guard.len() && region.page_guard[page_idx] {
                    region.page_guard[page_idx] = false;
                    let base_access = region.page_access[page_idx];
                    if env
                        .host
                        .protect_reserved(
                            &mut region.reservation,
                            (page_idx as u64) * PAGE_BYTES,
                            PAGE_BYTES,
                            base_access,
                        )
                        .is_err()
                    {
                        return 0;
                    }
                    code = STATUS_GUARD_PAGE_VIOLATION;
                }
                break;
            }
        }
        let handlers: Vec<u64> = proc_state.veh.iter().map(|&(_, va)| va).collect();
        (code, handlers, proc_state.image_base, proc_state.image_end)
    };

    if handlers.is_empty() {
        return 0;
    }

    let mut record = ExceptionRecord {
        exception_code,
        exception_flags: 0,
        exception_record: 0,
        exception_address: frame.rip,
        number_parameters: 2,
        _pad: 0,
        exception_information: [0; 15],
    };
    record.exception_information[0] = write_flag;
    record.exception_information[1] = fault_addr;

    let mut ctx = context_from_trap(frame);
    let mut ptrs = ExceptionPointers {
        exception_record: &mut record,
        context_record: &mut ctx,
    };

    for handler_va in handlers {
        if handler_va < image_base || handler_va >= image_end {
            continue;
        }
        // SAFETY: handler_va is inside active PE image; ACTIVE lock released before VEH call.
        let action = unsafe {
            call_win64_callback(
                handler_va,
                (&mut ptrs as *mut ExceptionPointers) as u64,
                0,
                0,
                0,
                frame.teb_va,
            )
        } as i32;
        if action == EXCEPTION_CONTINUE_EXECUTION {
            apply_context_to_trap(frame, &ctx, image_base, image_end);
            return 1;
        }
    }
    0
}

fn wait_objects_impl(handles: &[u64], wait_all: bool, timeout_ms: u32, tid: u64) -> u32 {
    if handles.is_empty() || handles.len() > 64 {
        return WAIT_FAILED;
    }
    // 1. Immediate lock-and-try fast path (no spin, no scheduler).
    let mut epoch = SYNC_EPOCH.load(Ordering::Acquire);
    {
        let mut lock = SYNC_ENGINE.lock();
        let Some(sync) = lock.as_mut() else {
            return WAIT_FAILED;
        };
        match sync.try_wait_multiple(handles, wait_all, tid) {
            WaitPoll::Ready(code) => return code,
            WaitPoll::Invalid => return WAIT_FAILED,
            WaitPoll::Pending => {}
        }
    }
    if timeout_ms == 0 {
        return WAIT_TIMEOUT;
    }

    let env = HOST_ENV.get();
    let now = env.map_or(0, |e| Host::now_ns(e.host));
    let deadline = if timeout_ms == INFINITE {
        None
    } else {
        Some(now.saturating_add(u64::from(timeout_ms) * 1_000_000))
    };

    // 2. Short adaptive spin on SYNC_EPOCH before parking on WaitDomain.
    let spin_until = now.saturating_add(ADAPTIVE_SPIN_NS);
    loop {
        let cur = SYNC_EPOCH.load(Ordering::Acquire);
        if cur != epoch {
            epoch = cur;
            let mut lock = SYNC_ENGINE.lock();
            if let Some(sync) = lock.as_mut() {
                match sync.try_wait_multiple(handles, wait_all, tid) {
                    WaitPoll::Ready(code) => return code,
                    WaitPoll::Invalid => return WAIT_FAILED,
                    WaitPoll::Pending => {}
                }
            } else {
                return WAIT_FAILED;
            }
        }
        let t = env.map_or(spin_until, |e| Host::now_ns(e.host));
        if deadline.is_some_and(|d| t >= d) {
            return WAIT_TIMEOUT;
        }
        if t >= spin_until {
            break;
        }
        core::hint::spin_loop();
    }

    // 3. Park cleanly on AluminOS WaitDomain with zero polling.
    let token = tid_wait_token(tid);
    loop {
        let observed = SYNC_EPOCH.load(Ordering::Acquire);
        {
            let mut lock = SYNC_ENGINE.lock();
            let Some(sync) = lock.as_mut() else {
                return WAIT_FAILED;
            };
            match sync.try_wait_multiple(handles, wait_all, tid) {
                WaitPoll::Ready(code) => {
                    sync.unregister_waiter(handles, tid);
                    return code;
                }
                WaitPoll::Invalid => {
                    sync.unregister_waiter(handles, tid);
                    return WAIT_FAILED;
                }
                WaitPoll::Pending => {
                    sync.register_waiter(handles, tid);
                }
            }
        }
        if let Some(d) = deadline {
            if env.is_some_and(|e| Host::now_ns(e.host) >= d) {
                if let Some(sync) = SYNC_ENGINE.lock().as_mut() {
                    sync.unregister_waiter(handles, tid);
                }
                return WAIT_TIMEOUT;
            }
        }
        if let (Some(tok), Ok(home)) = (&token, crate::browser_smp::homes().current()) {
            let _ = home.wait(tok, deadline, &mut || {
                SYNC_EPOCH.load(Ordering::Acquire) == observed
            });
        } else {
            core::hint::spin_loop();
        }
    }
}

fn normalize_win_path(raw: &str) -> String {
    let trimmed = if raw.len() >= 2 && raw.as_bytes()[1] == b':' {
        &raw[2..]
    } else {
        raw
    };
    let mut out = String::with_capacity(trimmed.len() + 1);
    for ch in trimmed.chars() {
        out.push(if ch == '\\' { '/' } else { ch });
    }
    if !out.starts_with('/') {
        let mut prefixed = String::from("/native/win64/");
        prefixed.push_str(&out);
        prefixed
    } else {
        out
    }
}

fn open_win32_file(path_str: &str, access_mask: u32) -> u64 {
    let Ok(backend) = get_backend() else {
        return INVALID_HANDLE_VALUE;
    };
    let norm = normalize_win_path(path_str);
    let readable = (access_mask & 0x8000_0000) != 0 || access_mask == 0;
    let writable = (access_mask & 0x4000_0000) != 0;
    let access = match (readable, writable) {
        (true, true) => FileAccess::ReadWrite,
        (false, true) => FileAccess::Write,
        _ => FileAccess::Read,
    };
    let options = OpenOptions {
        access,
        create: false,
        exclusive: false,
        truncate: false,
        directory: false,
        follow_links: true,
        permissions: CreationPermissions::from(NativePermissions {
            read: true,
            write: writable,
            execute: false,
        }),
    };
    let Ok(file) = backend.open(norm.as_bytes(), options) else {
        return INVALID_HANDLE_VALUE;
    };
    let size = backend.metadata(&file).map_or(0, |m| m.length);
    drop(file);
    SYNC_ENGINE
        .lock()
        .as_mut()
        .and_then(|s| s.open_file(norm, readable, writable, size))
        .unwrap_or(INVALID_HANDLE_VALUE)
}

fn resolve_win32_symbol(dll: &str, name: &str) -> Option<u64> {
    let api = Win32Api::lookup(dll, name)?;
    Some(match api {
        Win32Api::GetStdHandle => win32_get_std_handle as *const () as u64,
        Win32Api::WriteFile => win32_write_file as *const () as u64,
        Win32Api::WriteConsoleA => win32_write_console_a as *const () as u64,
        Win32Api::ExitProcess => win32_exit_process as *const () as u64,
        Win32Api::GetLastError => win32_get_last_error as *const () as u64,
        Win32Api::SetLastError => win32_set_last_error as *const () as u64,
        Win32Api::GetCurrentThreadId => win32_get_current_thread_id as *const () as u64,
        Win32Api::GetCurrentProcessId => win32_get_current_process_id as *const () as u64,
        Win32Api::GetCurrentProcess => win32_get_current_process as *const () as u64,
        Win32Api::GetCurrentThread => win32_get_current_thread as *const () as u64,
        Win32Api::TlsAlloc => win32_tls_alloc as *const () as u64,
        Win32Api::TlsFree => win32_tls_free as *const () as u64,
        Win32Api::TlsGetValue => win32_tls_get_value as *const () as u64,
        Win32Api::TlsSetValue => win32_tls_set_value as *const () as u64,
        Win32Api::VirtualAlloc => win32_virtual_alloc as *const () as u64,
        Win32Api::VirtualFree => win32_virtual_free as *const () as u64,
        Win32Api::VirtualProtect => win32_virtual_protect as *const () as u64,
        Win32Api::GetModuleHandleA => win32_get_module_handle_a as *const () as u64,
        Win32Api::GetModuleHandleW => win32_get_module_handle_w as *const () as u64,
        Win32Api::GetProcAddress => win32_get_proc_address as *const () as u64,
        Win32Api::QueryPerformanceCounter => win32_qpc as *const () as u64,
        Win32Api::QueryPerformanceFrequency => win32_qpf as *const () as u64,
        Win32Api::GetSystemTimeAsFileTime => win32_get_system_time as *const () as u64,
        Win32Api::AddVectoredExceptionHandler => win32_add_veh as *const () as u64,
        Win32Api::RemoveVectoredExceptionHandler => win32_remove_veh as *const () as u64,
        Win32Api::GetProcessHeap => win32_get_process_heap as *const () as u64,
        Win32Api::HeapAlloc => win32_heap_alloc as *const () as u64,
        Win32Api::HeapReAlloc => win32_heap_realloc as *const () as u64,
        Win32Api::HeapFree => win32_heap_free as *const () as u64,
        Win32Api::HeapSize => win32_heap_size as *const () as u64,
        Win32Api::GetCommandLineA => win32_get_command_line_a as *const () as u64,
        Win32Api::GetCommandLineW => win32_get_command_line_w as *const () as u64,
        Win32Api::GetStartupInfoW => win32_get_startup_info_w as *const () as u64,
        Win32Api::InitializeCriticalSection => win32_init_cs as *const () as u64,
        Win32Api::InitializeCriticalSectionEx => win32_init_cs_ex as *const () as u64,
        Win32Api::InitializeCriticalSectionAndSpinCount => win32_init_cs_spin as *const () as u64,
        Win32Api::EnterCriticalSection => win32_enter_cs as *const () as u64,
        Win32Api::TryEnterCriticalSection => win32_try_enter_cs as *const () as u64,
        Win32Api::LeaveCriticalSection => win32_leave_cs as *const () as u64,
        Win32Api::DeleteCriticalSection => win32_delete_cs as *const () as u64,
        Win32Api::EncodePointer | Win32Api::DecodePointer => win32_id_ptr as *const () as u64,
        Win32Api::IsProcessorFeaturePresent => {
            win32_is_processor_feature_present as *const () as u64
        }
        Win32Api::Sleep => win32_sleep as *const () as u64,
        Win32Api::SwitchToThread => win32_switch_to_thread as *const () as u64,
        Win32Api::CreateThread => win32_create_thread as *const () as u64,
        Win32Api::ExitThread => win32_exit_process as *const () as u64,
        Win32Api::GetExitCodeThread => win32_get_exit_code_thread as *const () as u64,
        Win32Api::ResumeThread => win32_one_1 as *const () as u64,
        Win32Api::SuspendThread => win32_zero_1 as *const () as u64,
        Win32Api::CreateEventA | Win32Api::CreateEventW => win32_create_event as *const () as u64,
        Win32Api::SetEvent => win32_set_event as *const () as u64,
        Win32Api::ResetEvent => win32_reset_event as *const () as u64,
        Win32Api::PulseEvent => win32_pulse_event as *const () as u64,
        Win32Api::CreateMutexA | Win32Api::CreateMutexW => win32_create_mutex as *const () as u64,
        Win32Api::ReleaseMutex => win32_release_mutex as *const () as u64,
        Win32Api::CreateSemaphoreA | Win32Api::CreateSemaphoreW => {
            win32_create_semaphore as *const () as u64
        }
        Win32Api::ReleaseSemaphore => win32_release_semaphore as *const () as u64,
        Win32Api::WaitForSingleObject => win32_wait_for_single_object as *const () as u64,
        Win32Api::WaitForSingleObjectEx => win32_wait_for_single_object_ex as *const () as u64,
        Win32Api::WaitForMultipleObjects => win32_wait_for_multiple_objects as *const () as u64,
        Win32Api::WaitForMultipleObjectsEx => {
            win32_wait_for_multiple_objects_ex as *const () as u64
        }
        Win32Api::CloseHandle => win32_close_handle as *const () as u64,
        Win32Api::DuplicateHandle => win32_duplicate_handle as *const () as u64,
        Win32Api::InitializeSRWLock | Win32Api::InitializeConditionVariable => {
            win32_zero_ptr_1 as *const () as u64
        }
        Win32Api::AcquireSRWLockExclusive => win32_acquire_srw_exclusive as *const () as u64,
        Win32Api::ReleaseSRWLockExclusive => win32_release_srw_exclusive as *const () as u64,
        Win32Api::AcquireSRWLockShared => win32_acquire_srw_shared as *const () as u64,
        Win32Api::ReleaseSRWLockShared => win32_release_srw_shared as *const () as u64,
        Win32Api::TryAcquireSRWLockExclusive => win32_try_acquire_srw_exclusive as *const () as u64,
        Win32Api::TryAcquireSRWLockShared => win32_try_acquire_srw_shared as *const () as u64,
        Win32Api::SleepConditionVariableSRW => win32_sleep_cv_srw as *const () as u64,
        Win32Api::SleepConditionVariableCS => win32_sleep_cv_cs as *const () as u64,
        Win32Api::WakeConditionVariable => win32_wake_cv_one as *const () as u64,
        Win32Api::WakeAllConditionVariable => win32_wake_cv_all as *const () as u64,
        Win32Api::WaitOnAddress => win32_wait_on_address as *const () as u64,
        Win32Api::WakeByAddressSingle => win32_wake_addr_single as *const () as u64,
        Win32Api::WakeByAddressAll => win32_wake_addr_all as *const () as u64,
        Win32Api::CreateFileA => win32_create_file_a as *const () as u64,
        Win32Api::CreateFileW => win32_create_file_w as *const () as u64,
        Win32Api::ReadFile => win32_read_file as *const () as u64,
        Win32Api::SetFilePointer => win32_set_file_pointer as *const () as u64,
        Win32Api::SetFilePointerEx => win32_set_file_pointer_ex as *const () as u64,
        Win32Api::GetFileSize => win32_get_file_size as *const () as u64,
        Win32Api::GetFileSizeEx => win32_get_file_size_ex as *const () as u64,
        Win32Api::GetFileType => win32_get_file_type as *const () as u64,
        Win32Api::FlushFileBuffers => win32_one_1 as *const () as u64,
        Win32Api::GetSystemInfo | Win32Api::GetNativeSystemInfo => {
            win32_get_system_info as *const () as u64
        }
        Win32Api::GlobalMemoryStatusEx => win32_global_memory_status_ex as *const () as u64,
        Win32Api::GetTickCount => win32_get_tick_count as *const () as u64,
        Win32Api::GetTickCount64 => win32_get_tick_count64 as *const () as u64,
        Win32Api::BCryptGenRandom => win32_bcrypt_gen_random as *const () as u64,
        Win32Api::RtlCaptureContext
        | Win32Api::RtlLookupFunctionEntry
        | Win32Api::RtlVirtualUnwind => win32_zero_4 as *const () as u64,
    })
}

// --- Win32 M0+M1 ABI thunks ---
win64_fn! {
fn win32_get_std_handle(kind: u32) -> u64 {
    match kind {
        STD_INPUT_HANDLE => CONSOLE_STDIN_HANDLE,
        STD_OUTPUT_HANDLE => CONSOLE_STDOUT_HANDLE,
        STD_ERROR_HANDLE => CONSOLE_STDERR_HANDLE,
        _ => INVALID_HANDLE_VALUE,
    }
}

fn win32_write_file(
    handle: u64,
    buffer: *const u8,
    bytes: u32,
    written: *mut u32,
    _overlapped: u64,
) -> i32 {
    unsafe {
        with_kernel_gs(|_| {
            if handle != CONSOLE_STDOUT_HANDLE && handle != CONSOLE_STDERR_HANDLE {
                return 0;
            }
            if bytes > 0 && buffer.is_null() {
                return 0;
            }
            let slice = if bytes == 0 {
                &[]
            } else {
                core::slice::from_raw_parts(buffer, bytes as usize)
            };
            if let Some(proc_state) = ACTIVE.lock().as_mut() {
                proc_state.stdout_buf.extend_from_slice(slice);
                proc_state.flush_stdout_lines(false);
            }
            if !written.is_null() {
                written.write(bytes);
            }
            1
        })
    }
}

fn win32_write_console_a(
    handle: u64,
    buffer: *const u8,
    chars: u32,
    written: *mut u32,
    _reserved: u64,
) -> i32 {
    win32_write_file(handle, buffer, chars, written, 0)
}

fn win32_exit_process(code: u32) -> ! {
    // SAFETY: invoked directly from Win64 ExitProcess/ExitThread thunk with TEB GS active.
    unsafe { exit_win64_thread(code) }
}

fn win32_get_last_error() -> u32 {
    unsafe {
        with_kernel_gs(|teb_va| {
            if teb_va == 0 {
                0
            } else {
                ((teb_va + 0x68) as *const u32).read_volatile()
            }
        })
    }
}

fn win32_set_last_error(code: u32) {
    unsafe {
        with_kernel_gs(|teb_va| {
            if teb_va != 0 {
                ((teb_va + 0x68) as *mut u32).write_volatile(code);
            }
        });
    }
}

fn win32_get_current_process_id() -> u32 {
    unsafe {
        with_kernel_gs(|teb_va| {
            if teb_va == 0 {
                0
            } else {
                ((teb_va + 0x40) as *const u64).read_volatile() as u32
            }
        })
    }
}

fn win32_get_current_thread_id() -> u32 {
    unsafe { with_kernel_gs(|teb_va| current_win64_tid(teb_va) as u32) }
}

fn win32_get_current_process() -> u64 {
    u64::MAX
}

fn win32_get_current_thread() -> u64 {
    u64::MAX - 1
}

fn win32_tls_alloc() -> u32 {
    unsafe {
        with_kernel_gs(|teb_va| {
            loop {
                let mask = TLS_ALLOCATED.load(Ordering::Acquire);
                let slot = mask.trailing_ones();
                if slot >= 64 {
                    return u32::MAX;
                }
                if TLS_ALLOCATED
                    .compare_exchange(mask, mask | (1u64 << slot), Ordering::AcqRel, Ordering::Acquire)
                    .is_ok()
                {
                    if teb_va != 0 {
                        ((teb_va + 0x1480 + u64::from(slot) * 8) as *mut u64).write_volatile(0);
                    }
                    return slot;
                }
            }
        })
    }
}

fn win32_tls_free(slot: u32) -> i32 {
    if slot >= 64 {
        return 0;
    }
    unsafe {
        with_kernel_gs(|teb_va| {
            let bit = 1u64 << slot;
            let prev = TLS_ALLOCATED.fetch_and(!bit, Ordering::AcqRel);
            if prev & bit == 0 {
                return 0;
            }
            if teb_va != 0 {
                ((teb_va + 0x1480 + u64::from(slot) * 8) as *mut u64).write_volatile(0);
            }
            1
        })
    }
}

fn win32_tls_get_value(slot: u32) -> u64 {
    if slot >= 64 {
        return 0;
    }
    unsafe {
        with_kernel_gs(|teb_va| {
            if teb_va == 0 {
                return 0;
            }
            ((teb_va + 0x68) as *mut u32).write_volatile(0);
            ((teb_va + 0x1480 + u64::from(slot) * 8) as *const u64).read_volatile()
        })
    }
}

fn win32_tls_set_value(slot: u32, value: u64) -> i32 {
    if slot >= 64 {
        return 0;
    }
    unsafe {
        with_kernel_gs(|teb_va| {
            if teb_va == 0 || (TLS_ALLOCATED.load(Ordering::Acquire) & (1u64 << slot)) == 0 {
                return 0;
            }
            ((teb_va + 0x1480 + u64::from(slot) * 8) as *mut u64).write_volatile(value);
            1
        })
    }
}

fn win32_virtual_alloc(
    address: u64,
    size: usize,
    alloc_type: u32,
    protect: u32,
) -> u64 {
    unsafe {
        with_kernel_gs(|_| {
            let Some(env) = HOST_ENV.get() else { return 0 };
            let Some((base_access, guard)) = access_from_win32(protect) else {
                return 0;
            };
            if size == 0 {
                return 0;
            }
            let aligned = ((size as u64).saturating_add(PAGE_BYTES - 1) / PAGE_BYTES) * PAGE_BYTES;
            let page_count = (aligned / PAGE_BYTES) as usize;
            let want_reserve = (alloc_type & MEM_RESERVE) != 0 || address == 0;
            let want_commit = (alloc_type & MEM_COMMIT) != 0;

            if want_reserve {
                let use_huge = want_commit
                    && !guard
                    && base_access == ReservationAccess::ReadWrite
                    && aligned >= HUGEPAGE_BYTES;
                let align = if use_huge { HUGEPAGE_BYTES } else { PAGE_BYTES };
                let Ok(mut res) = env.host.reserve_owned(aligned, align) else {
                    return 0;
                };
                let mut page_committed = vec![false; page_count];
                let page_access = vec![base_access; page_count];
                let page_guard = vec![guard; page_count];
                if want_commit {
                    let res_commit = if use_huge {
                        commit_huge_range(env, &mut res, 0, page_count)
                    } else {
                        commit_zeroed_range(env, &mut res, 0, page_count)
                    };
                    if res_commit.is_err() {
                        if let Ok(r) = env.host.retire_reserved(res) {
                            r.release();
                        }
                        return 0;
                    }
                    page_committed.fill(true);
                    let effective = if guard {
                        ReservationAccess::NoAccess
                    } else {
                        base_access
                    };
                    if !use_huge && effective != ReservationAccess::ReadWrite {
                        for i in 0..page_count {
                            if env
                                .host
                                .protect_reserved(
                                    &mut res,
                                    (i as u64) * PAGE_BYTES,
                                    PAGE_BYTES,
                                    effective,
                                )
                                .is_err()
                            {
                                if let Ok(r) = env.host.retire_reserved(res) {
                                    r.release();
                                }
                                return 0;
                            }
                        }
                    }
                }
                let base = res.address();
                if let Some(proc_state) = ACTIVE.lock().as_mut() {
                    proc_state.regions.push(VirtualRegion {
                        reservation: res,
                        huge: use_huge,
                        page_committed,
                        page_access,
                        page_guard,
                    });
                    base
                } else {
                    if let Ok(r) = env.host.retire_reserved(res) {
                        r.release();
                    }
                    0
                }
            } else if want_commit {
                let mut lock = ACTIVE.lock();
                let Some(proc_state) = lock.as_mut() else {
                    return 0;
                };
                let page_start = address & !(PAGE_BYTES - 1);
                let Some(region) = proc_state.regions.iter_mut().find(|r| r.contains(page_start))
                else {
                    return 0;
                };
                let first = ((page_start - region.base()) / PAGE_BYTES) as usize;
                let end = first.saturating_add(page_count).min(region.page_committed.len());
                let effective = if guard {
                    ReservationAccess::NoAccess
                } else {
                    base_access
                };
                for idx in first..end {
                    let off = (idx as u64) * PAGE_BYTES;
                    if !region.page_committed[idx] {
                        let Ok(page) = env.frames.allocate(1, 1) else {
                            return 0;
                        };
                        if env.host.commit_owned(&mut region.reservation, off, page).is_err() {
                            return 0;
                        }
                        region.page_committed[idx] = true;
                    }
                    if !region.huge
                        && env
                            .host
                            .protect_reserved(&mut region.reservation, off, PAGE_BYTES, effective)
                            .is_err()
                    {
                        return 0;
                    }
                    region.page_access[idx] = base_access;
                    region.page_guard[idx] = guard;
                }
                page_start
            } else {
                0
            }
        })
    }
}

fn win32_virtual_free(address: u64, size: usize, free_type: u32) -> i32 {
    unsafe {
        with_kernel_gs(|_| {
            let Some(env) = HOST_ENV.get() else { return 0 };
            let mut lock = ACTIVE.lock();
            let Some(proc_state) = lock.as_mut() else {
                return 0;
            };
            if (free_type & MEM_RELEASE) != 0 {
                let Some(pos) = proc_state
                    .regions
                    .iter()
                    .position(|r| r.base() == address && r.base() != proc_state.image_base)
                else {
                    return 0;
                };
                let region = proc_state.regions.remove(pos);
                drop(lock);
                match env.host.retire_reserved(region.reservation) {
                    Ok(retired) => {
                        retired.release();
                        1
                    }
                    Err(_) => 0,
                }
            } else if (free_type & MEM_DECOMMIT) != 0 && size > 0 {
                let page_start = address & !(PAGE_BYTES - 1);
                let aligned =
                    ((size as u64).saturating_add(PAGE_BYTES - 1) / PAGE_BYTES) * PAGE_BYTES;
                let Some(region) = proc_state.regions.iter_mut().find(|r| r.contains(page_start))
                else {
                    return 0;
                };
                let first = ((page_start - region.base()) / PAGE_BYTES) as usize;
                let count = (aligned / PAGE_BYTES) as usize;
                let end = first.saturating_add(count).min(region.page_committed.len());
                for idx in first..end {
                    if region.page_committed[idx] {
                        let off = (idx as u64) * PAGE_BYTES;
                        let Ok(retired) = env
                            .host
                            .decommit_owned(&mut region.reservation, off, PAGE_BYTES)
                        else {
                            return 0;
                        };
                        retired.release();
                        region.page_committed[idx] = false;
                        region.page_guard[idx] = false;
                    }
                }
                1
            } else {
                0
            }
        })
    }
}

fn win32_virtual_protect(
    address: u64,
    size: usize,
    new_protect: u32,
    old_protect: *mut u32,
) -> i32 {
    unsafe {
        with_kernel_gs(|_| {
            let Some(env) = HOST_ENV.get() else { return 0 };
            let Some((base_access, guard)) = access_from_win32(new_protect) else {
                return 0;
            };
            if size == 0 || old_protect.is_null() {
                return 0;
            }
            let page_start = address & !(PAGE_BYTES - 1);
            let page_end = address
                .saturating_add(size as u64)
                .saturating_add(PAGE_BYTES - 1)
                & !(PAGE_BYTES - 1);
            let mut lock = ACTIVE.lock();
            let Some(proc_state) = lock.as_mut() else {
                return 0;
            };
            let Some(region) = proc_state.regions.iter_mut().find(|r| r.contains(page_start))
            else {
                return 0;
            };
            let first = ((page_start - region.base()) / PAGE_BYTES) as usize;
            let last = (((page_end - region.base()) / PAGE_BYTES) as usize)
                .min(region.page_committed.len());
            if first >= last {
                return 0;
            }
            let prev = win32_from_access(region.page_access[first], region.page_guard[first]);
            let effective = if guard {
                ReservationAccess::NoAccess
            } else {
                base_access
            };
            for idx in first..last {
                if !region.page_committed[idx] {
                    return 0;
                }
                if env
                    .host
                    .protect_reserved(
                        &mut region.reservation,
                        (idx as u64) * PAGE_BYTES,
                        PAGE_BYTES,
                        effective,
                    )
                    .is_err()
                {
                    return 0;
                }
                region.page_access[idx] = base_access;
                region.page_guard[idx] = guard;
            }
            old_protect.write(prev);
            1
        })
    }
}

fn win32_create_thread(
    _sec: u64,
    _stack_size: usize,
    start_routine: u64,
    param: u64,
    _flags: u32,
    out_tid: *mut u32,
) -> u64 {
    unsafe {
        with_kernel_gs(|_| {
            let (pid, peb_va, load_base, image_end, tls_template, tls_zero_fill, tls_callbacks) = {
                let lock = ACTIVE.lock();
                let Some(p) = lock.as_ref() else { return 0 };
                (
                    p.pid,
                    p.peb_va,
                    p.image_base,
                    p.image_end,
                    p.tls_template.clone(),
                    p.tls_zero_fill,
                    p.tls_callbacks.clone(),
                )
            };
            if start_routine < load_base || start_routine >= image_end {
                return 0;
            }
            let tid = NEXT_TID.fetch_add(1, Ordering::Relaxed);
            let Some(handle) = SYNC_ENGINE
                .lock()
                .as_mut()
                .and_then(|s| s.create_thread_object(tid))
            else {
                return 0;
            };
            if !out_tid.is_null() {
                out_tid.write(tid as u32);
            }
            let home = choose_worker_cpu();
            LIVE_WORKERS.fetch_add(1, Ordering::AcqRel);
            PENDING_WORKERS.lock().push(PendingWorker {
                home,
                pid,
                tid,
                entry: start_routine,
                param,
                peb_va,
                load_base,
                tls_template,
                tls_zero_fill,
                tls_callbacks,
            });
            crate::browser_smp::notify_home(home);
            handle
        })
    }
}

fn win32_get_exit_code_thread(handle: u64, out_code: *mut u32) -> i32 {
    unsafe {
        with_kernel_gs(|_| {
            if out_code.is_null() {
                return 0;
            }
            let res = SYNC_ENGINE
                .lock()
                .as_ref()
                .map(|s| s.get_thread_exit_code(handle));
            match res {
                Some(Ok(code)) => {
                    out_code.write(code);
                    1
                }
                _ => 0,
            }
        })
    }
}

fn win32_create_event(
    _sec: u64,
    manual_reset: i32,
    initial_state: i32,
    _name: u64,
) -> u64 {
    unsafe {
        with_kernel_gs(|_| {
            SYNC_ENGINE
                .lock()
                .as_mut()
                .and_then(|s| s.create_event(manual_reset != 0, initial_state != 0))
                .unwrap_or(0)
        })
    }
}

fn win32_set_event(handle: u64) -> i32 {
    unsafe {
        with_kernel_gs(|_| {
            let res = SYNC_ENGINE.lock().as_mut().map(|s| s.set_event(handle));
            match res {
                Some(Ok(woken)) => {
                    wake_tids(&woken);
                    1
                }
                _ => 0,
            }
        })
    }
}

fn win32_reset_event(handle: u64) -> i32 {
    unsafe {
        with_kernel_gs(|_| {
            i32::from(
                SYNC_ENGINE
                    .lock()
                    .as_mut()
                    .is_some_and(|s| s.reset_event(handle).is_ok()),
            )
        })
    }
}

fn win32_pulse_event(handle: u64) -> i32 {
    unsafe {
        with_kernel_gs(|_| {
            let res = SYNC_ENGINE.lock().as_mut().map(|s| s.pulse_event(handle));
            match res {
                Some(Ok(woken)) => {
                    wake_tids(&woken);
                    1
                }
                _ => 0,
            }
        })
    }
}

fn win32_create_mutex(_sec: u64, initial_owner: i32, _name: u64) -> u64 {
    unsafe {
        with_kernel_gs(|teb_va| {
            let owner = if initial_owner != 0 {
                Some(current_win64_tid(teb_va))
            } else {
                None
            };
            SYNC_ENGINE
                .lock()
                .as_mut()
                .and_then(|s| s.create_mutex(owner))
                .unwrap_or(0)
        })
    }
}

fn win32_release_mutex(handle: u64) -> i32 {
    unsafe {
        with_kernel_gs(|teb_va| {
            let tid = current_win64_tid(teb_va);
            let res = SYNC_ENGINE
                .lock()
                .as_mut()
                .map(|s| s.release_mutex(handle, tid));
            match res {
                Some(Ok(woken)) => {
                    wake_tids(&woken);
                    1
                }
                _ => 0,
            }
        })
    }
}

fn win32_create_semaphore(_sec: u64, initial_count: i32, max_count: i32, _name: u64) -> u64 {
    unsafe {
        with_kernel_gs(|_| {
            SYNC_ENGINE
                .lock()
                .as_mut()
                .and_then(|s| s.create_semaphore(initial_count, max_count).ok())
                .unwrap_or(0)
        })
    }
}

fn win32_release_semaphore(handle: u64, release_count: i32, prev_count: *mut i32) -> i32 {
    unsafe {
        with_kernel_gs(|_| {
            let res = SYNC_ENGINE
                .lock()
                .as_mut()
                .map(|s| s.release_semaphore(handle, release_count));
            match res {
                Some(Ok((prev, woken))) => {
                    if !prev_count.is_null() {
                        prev_count.write(prev);
                    }
                    wake_tids(&woken);
                    1
                }
                _ => 0,
            }
        })
    }
}

fn win32_wait_for_single_object(handle: u64, timeout_ms: u32) -> u32 {
    unsafe {
        with_kernel_gs(|teb_va| {
            let tid = current_win64_tid(teb_va);
            wait_objects_impl(&[handle], false, timeout_ms, tid)
        })
    }
}

fn win32_wait_for_single_object_ex(handle: u64, timeout_ms: u32, _alertable: i32) -> u32 {
    win32_wait_for_single_object(handle, timeout_ms)
}

fn win32_wait_for_multiple_objects(
    count: u32,
    handles_ptr: *const u64,
    wait_all: i32,
    timeout_ms: u32,
) -> u32 {
    unsafe {
        with_kernel_gs(|teb_va| {
            if count == 0 || count > 64 || handles_ptr.is_null() {
                return WAIT_FAILED;
            }
            let slice = core::slice::from_raw_parts(handles_ptr, count as usize);
            let tid = current_win64_tid(teb_va);
            wait_objects_impl(slice, wait_all != 0, timeout_ms, tid)
        })
    }
}

fn win32_wait_for_multiple_objects_ex(
    count: u32,
    handles_ptr: *const u64,
    wait_all: i32,
    timeout_ms: u32,
    _alertable: i32,
) -> u32 {
    win32_wait_for_multiple_objects(count, handles_ptr, wait_all, timeout_ms)
}

fn win32_close_handle(handle: u64) -> i32 {
    unsafe {
        with_kernel_gs(|_| {
            if matches!(
                handle,
                CONSOLE_STDIN_HANDLE | CONSOLE_STDOUT_HANDLE | CONSOLE_STDERR_HANDLE
            ) {
                return 1;
            }
            let closed = SYNC_ENGINE
                .lock()
                .as_mut()
                .is_some_and(|s| s.close_handle(handle));
            i32::from(closed)
        })
    }
}

fn win32_duplicate_handle(
    _src_proc: u64,
    src_handle: u64,
    _dst_proc: u64,
    dst_handle: *mut u64,
    _access: u32,
    _inherit: i32,
    _options: u32,
) -> i32 {
    unsafe {
        with_kernel_gs(|_| {
            if dst_handle.is_null() {
                return 0;
            }
            let dup = SYNC_ENGINE
                .lock()
                .as_mut()
                .and_then(|s| s.duplicate_handle(src_handle));
            if let Some(h) = dup {
                dst_handle.write(h);
                1
            } else {
                0
            }
        })
    }
}

fn win32_acquire_srw_exclusive(lock_va: u64) {
    unsafe {
        with_kernel_gs(|teb_va| {
            let tid = current_win64_tid(teb_va);
            let token = tid_wait_token(tid);
            loop {
                let observed = SYNC_EPOCH.load(Ordering::Acquire);
                {
                    let mut lock = SYNC_ENGINE.lock();
                    let Some(sync) = lock.as_mut() else { return };
                    if sync.srw_try_acquire_exclusive(lock_va, tid) {
                        sync.srw_unregister_waiter(lock_va, tid);
                        return;
                    }
                    sync.srw_register_waiter(lock_va, tid, true);
                }
                for _ in 0..64 {
                    if SYNC_EPOCH.load(Ordering::Acquire) != observed {
                        break;
                    }
                    core::hint::spin_loop();
                }
                if SYNC_EPOCH.load(Ordering::Acquire) != observed {
                    continue;
                }
                if let (Some(tok), Ok(home)) = (&token, crate::browser_smp::homes().current()) {
                    let _ = home.wait(tok, None, &mut || {
                        SYNC_EPOCH.load(Ordering::Acquire) == observed
                    });
                }
            }
        });
    }
}

fn win32_release_srw_exclusive(lock_va: u64) {
    unsafe {
        with_kernel_gs(|_| {
            let woken = SYNC_ENGINE
                .lock()
                .as_mut()
                .map(|s| s.srw_release_exclusive(lock_va))
                .unwrap_or_default();
            wake_tids(&woken);
        });
    }
}

fn win32_acquire_srw_shared(lock_va: u64) {
    unsafe {
        with_kernel_gs(|teb_va| {
            let tid = current_win64_tid(teb_va);
            let token = tid_wait_token(tid);
            loop {
                let observed = SYNC_EPOCH.load(Ordering::Acquire);
                {
                    let mut lock = SYNC_ENGINE.lock();
                    let Some(sync) = lock.as_mut() else { return };
                    if sync.srw_try_acquire_shared(lock_va) {
                        sync.srw_unregister_waiter(lock_va, tid);
                        return;
                    }
                    sync.srw_register_waiter(lock_va, tid, false);
                }
                for _ in 0..64 {
                    if SYNC_EPOCH.load(Ordering::Acquire) != observed {
                        break;
                    }
                    core::hint::spin_loop();
                }
                if SYNC_EPOCH.load(Ordering::Acquire) != observed {
                    continue;
                }
                if let (Some(tok), Ok(home)) = (&token, crate::browser_smp::homes().current()) {
                    let _ = home.wait(tok, None, &mut || {
                        SYNC_EPOCH.load(Ordering::Acquire) == observed
                    });
                }
            }
        });
    }
}

fn win32_release_srw_shared(lock_va: u64) {
    unsafe {
        with_kernel_gs(|_| {
            let woken = SYNC_ENGINE
                .lock()
                .as_mut()
                .map(|s| s.srw_release_shared(lock_va))
                .unwrap_or_default();
            wake_tids(&woken);
        });
    }
}

fn win32_try_acquire_srw_exclusive(lock_va: u64) -> u8 {
    unsafe {
        with_kernel_gs(|teb_va| {
            let tid = current_win64_tid(teb_va);
            u8::from(
                SYNC_ENGINE
                    .lock()
                    .as_mut()
                    .is_some_and(|s| s.srw_try_acquire_exclusive(lock_va, tid)),
            )
        })
    }
}

fn win32_try_acquire_srw_shared(lock_va: u64) -> u8 {
    unsafe {
        with_kernel_gs(|_| {
            u8::from(
                SYNC_ENGINE
                    .lock()
                    .as_mut()
                    .is_some_and(|s| s.srw_try_acquire_shared(lock_va)),
            )
        })
    }
}

fn win32_sleep_cv_srw(cv_va: u64, srw_va: u64, timeout_ms: u32, flags: u32) -> i32 {
    unsafe {
        with_kernel_gs(|teb_va| {
            let tid = current_win64_tid(teb_va);
            let shared = (flags & 1) != 0;
            let token = tid_wait_token(tid);
            let observed = SYNC_EPOCH.load(Ordering::Acquire);
            let woken = {
                let mut lock = SYNC_ENGINE.lock();
                let Some(sync) = lock.as_mut() else { return 0 };
                sync.cv_register_waiter(cv_va, tid);
                if shared {
                    sync.srw_release_shared(srw_va)
                } else {
                    sync.srw_release_exclusive(srw_va)
                }
            };
            wake_tids(&woken);
            let deadline = if timeout_ms == INFINITE {
                None
            } else {
                HOST_ENV
                    .get()
                    .map(|e| Host::now_ns(e.host).saturating_add(u64::from(timeout_ms) * 1_000_000))
            };
            if let (Some(tok), Ok(home)) = (&token, crate::browser_smp::homes().current()) {
                let _ = home.wait(tok, deadline, &mut || {
                    SYNC_EPOCH.load(Ordering::Acquire) == observed
                });
            }
            if let Some(sync) = SYNC_ENGINE.lock().as_mut() {
                sync.cv_unregister_waiter(cv_va, tid);
            }
            if shared {
                win32_acquire_srw_shared(srw_va);
            } else {
                win32_acquire_srw_exclusive(srw_va);
            }
            1
        })
    }
}

fn win32_sleep_cv_cs(cv_va: u64, cs_va: u64, timeout_ms: u32) -> i32 {
    win32_sleep_cv_srw(cv_va, cs_va, timeout_ms, 0)
}

fn win32_wake_cv_one(cv_va: u64) {
    unsafe {
        with_kernel_gs(|_| {
            let woken = SYNC_ENGINE
                .lock()
                .as_mut()
                .map(|s| s.cv_wake_one(cv_va))
                .unwrap_or_default();
            wake_tids(&woken);
        });
    }
}

fn win32_wake_cv_all(cv_va: u64) {
    unsafe {
        with_kernel_gs(|_| {
            let woken = SYNC_ENGINE
                .lock()
                .as_mut()
                .map(|s| s.cv_wake_all(cv_va))
                .unwrap_or_default();
            wake_tids(&woken);
        });
    }
}

fn win32_wait_on_address(
    addr: *const u8,
    compare: *const u8,
    size: usize,
    timeout_ms: u32,
) -> i32 {
    unsafe {
        with_kernel_gs(|teb_va| {
            if addr.is_null() || compare.is_null() || !matches!(size, 1 | 2 | 4 | 8) {
                return 0;
            }
            let matches_now = || {
                core::slice::from_raw_parts(addr, size)
                    == core::slice::from_raw_parts(compare, size)
            };
            if !matches_now() {
                return 1;
            }
            let tid = current_win64_tid(teb_va);
            let token = tid_wait_token(tid);
            let va = addr as u64;
            let deadline = if timeout_ms == INFINITE {
                None
            } else {
                HOST_ENV
                    .get()
                    .map(|e| Host::now_ns(e.host).saturating_add(u64::from(timeout_ms) * 1_000_000))
            };
            let observed = SYNC_EPOCH.load(Ordering::Acquire);
            if let Some(sync) = SYNC_ENGINE.lock().as_mut() {
                sync.addr_register_waiter(va, tid);
            }
            if matches_now() {
                if let (Some(tok), Ok(home)) = (&token, crate::browser_smp::homes().current()) {
                    let _ = home.wait(tok, deadline, &mut || {
                        SYNC_EPOCH.load(Ordering::Acquire) == observed
                    });
                }
            }
            if let Some(sync) = SYNC_ENGINE.lock().as_mut() {
                sync.addr_unregister_waiter(va, tid);
            }
            1
        })
    }
}

fn win32_wake_addr_single(addr: u64) {
    unsafe {
        with_kernel_gs(|_| {
            let woken = SYNC_ENGINE
                .lock()
                .as_mut()
                .map(|s| s.addr_wake_single(addr))
                .unwrap_or_default();
            wake_tids(&woken);
        });
    }
}

fn win32_wake_addr_all(addr: u64) {
    unsafe {
        with_kernel_gs(|_| {
            let woken = SYNC_ENGINE
                .lock()
                .as_mut()
                .map(|s| s.addr_wake_all(addr))
                .unwrap_or_default();
            wake_tids(&woken);
        });
    }
}

fn win32_create_file_a(
    name: *const u8,
    access: u32,
    _share: u32,
    _sec: u64,
    _disp: u32,
    _flags: u32,
    _template: u64,
) -> u64 {
    unsafe {
        with_kernel_gs(|_| {
            if name.is_null() {
                return INVALID_HANDLE_VALUE;
            }
            let mut len = 0usize;
            while len < 1024 && *name.add(len) != 0 {
                len += 1;
            }
            let Ok(path_str) = core::str::from_utf8(core::slice::from_raw_parts(name, len)) else {
                return INVALID_HANDLE_VALUE;
            };
            open_win32_file(path_str, access)
        })
    }
}

fn win32_create_file_w(
    name: *const u16,
    access: u32,
    _share: u32,
    _sec: u64,
    _disp: u32,
    _flags: u32,
    _template: u64,
) -> u64 {
    unsafe {
        with_kernel_gs(|_| {
            if name.is_null() {
                return INVALID_HANDLE_VALUE;
            }
            let mut len = 0usize;
            while len < 1024 && *name.add(len) != 0 {
                len += 1;
            }
            let units = core::slice::from_raw_parts(name, len);
            let mut path_str = String::with_capacity(len);
            for ch in char::decode_utf16(units.iter().copied()) {
                match ch {
                    Ok(c) => path_str.push(c),
                    Err(_) => return INVALID_HANDLE_VALUE,
                }
            }
            open_win32_file(&path_str, access)
        })
    }
}

fn win32_read_file(
    handle: u64,
    buffer: *mut u8,
    bytes: u32,
    read_out: *mut u32,
    _overlapped: u64,
) -> i32 {
    unsafe {
        with_kernel_gs(|_| {
            if bytes > 0 && buffer.is_null() {
                return 0;
            }
            let Ok(backend) = get_backend() else { return 0 };
            let (path, offset) = {
                let mut lock = SYNC_ENGINE.lock();
                let Some(f) = lock.as_mut().and_then(|s| s.file_mut(handle)) else {
                    return 0;
                };
                (f.path.clone(), f.offset)
            };
            let dst = if bytes == 0 {
                &mut []
            } else {
                core::slice::from_raw_parts_mut(buffer, bytes as usize)
            };
            let options = OpenOptions {
                access: FileAccess::Read,
                create: false,
                exclusive: false,
                truncate: false,
                directory: false,
                follow_links: true,
                permissions: CreationPermissions::from(NativePermissions {
                    read: true,
                    write: false,
                    execute: false,
                }),
            };
            let Ok(owned) = backend.open(path.as_bytes(), options) else {
                return 0;
            };
            let got = match backend.read_at(&owned, offset, dst) {
                Ok(n) => n,
                Err(_) => return 0,
            };
            if let Some(f) = SYNC_ENGINE.lock().as_mut().and_then(|s| s.file_mut(handle)) {
                f.offset = f.offset.saturating_add(got as u64);
            }
            if !read_out.is_null() {
                read_out.write(got as u32);
            }
            1
        })
    }
}

fn win32_set_file_pointer_ex(
    handle: u64,
    distance: i64,
    new_pos: *mut i64,
    method: u32,
) -> i32 {
    unsafe {
        with_kernel_gs(|_| {
            let mut lock = SYNC_ENGINE.lock();
            let Some(f) = lock.as_mut().and_then(|s| s.file_mut(handle)) else {
                return 0;
            };
            let base: i64 = match method {
                0 => 0,
                1 => f.offset as i64,
                2 => f.size as i64,
                _ => return 0,
            };
            let Some(target) = base.checked_add(distance) else {
                return 0;
            };
            if target < 0 {
                return 0;
            }
            f.offset = target as u64;
            if !new_pos.is_null() {
                new_pos.write(target);
            }
            1
        })
    }
}

fn win32_set_file_pointer(handle: u64, dist_lo: i32, dist_hi: *mut i32, method: u32) -> u32 {
    let hi = if dist_hi.is_null() {
        0i64
    } else {
        // SAFETY: caller-provided optional PLONG high word.
        i64::from(unsafe { dist_hi.read() })
    };
    let dist = (hi << 32) | i64::from(dist_lo as u32);
    let mut new_pos = 0i64;
    if win32_set_file_pointer_ex(handle, dist, &mut new_pos, method) == 0 {
        return u32::MAX;
    }
    if !dist_hi.is_null() {
        // SAFETY: caller-provided optional PLONG output.
        unsafe { dist_hi.write((new_pos >> 32) as i32) };
    }
    new_pos as u32
}

fn win32_get_file_size_ex(handle: u64, out_size: *mut i64) -> i32 {
    unsafe {
        with_kernel_gs(|_| {
            if out_size.is_null() {
                return 0;
            }
            let size = SYNC_ENGINE
                .lock()
                .as_mut()
                .and_then(|s| s.file_mut(handle).map(|f| f.size));
            if let Some(sz) = size {
                out_size.write(sz as i64);
                1
            } else {
                0
            }
        })
    }
}

fn win32_get_file_size(handle: u64, out_hi: *mut u32) -> u32 {
    let mut sz = 0i64;
    if win32_get_file_size_ex(handle, &mut sz) == 0 {
        return u32::MAX;
    }
    if !out_hi.is_null() {
        // SAFETY: caller-provided optional LPDWORD output.
        unsafe { out_hi.write((sz as u64 >> 32) as u32) };
    }
    sz as u32
}

fn win32_get_file_type(handle: u64) -> u32 {
    match handle {
        CONSOLE_STDIN_HANDLE | CONSOLE_STDOUT_HANDLE | CONSOLE_STDERR_HANDLE => 2,
        _ => 1,
    }
}

fn win32_get_system_info(out: *mut u8) {
    unsafe {
        with_kernel_gs(|_| {
            if out.is_null() {
                return;
            }
            ptr::write_bytes(out, 0, 48);
            (out as *mut u16).write(9); // PROCESSOR_ARCHITECTURE_AMD64
            (out.add(4) as *mut u32).write(4096); // dwPageSize
            (out.add(8) as *mut u64).write(0x10000); // lpMinimumApplicationAddress
            (out.add(16) as *mut u64).write(0x7FFF_FFFE_FFFF); // lpMaximumApplicationAddress
            let cpus = crate::browser_smp::homes().cpu_count() as u32;
            (out.add(24) as *mut u64).write(if cpus >= 64 { u64::MAX } else { (1u64 << cpus) - 1 });
            (out.add(32) as *mut u32).write(cpus); // dwNumberOfProcessors
            (out.add(36) as *mut u32).write(8664); // dwProcessorType
            (out.add(40) as *mut u32).write(65536); // dwAllocationGranularity
        });
    }
}

fn win32_global_memory_status_ex(out: *mut u8) -> i32 {
    if out.is_null() {
        return 0;
    }
    // SAFETY: MEMORYSTATUSEX is 64 bytes on Win64.
    unsafe {
        ptr::write_bytes(out, 0, 64);
        (out as *mut u32).write(64);
        (out.add(4) as *mut u32).write(25); // 25% load
        let total = 32u64 * 1024 * 1024 * 1024;
        (out.add(8) as *mut u64).write(total);
        (out.add(16) as *mut u64).write(total / 2);
        (out.add(24) as *mut u64).write(total);
        (out.add(32) as *mut u64).write(total / 2);
        (out.add(40) as *mut u64).write(0x7FFF_FFFF_0000);
        (out.add(48) as *mut u64).write(0x7FFF_0000_0000);
    }
    1
}

fn win32_get_tick_count() -> u32 {
    win32_get_tick_count64() as u32
}

fn win32_get_tick_count64() -> u64 {
    unsafe {
        with_kernel_gs(|_| {
            HOST_ENV
                .get()
                .map_or(0, |env| Host::now_ns(env.host) / 1_000_000)
        })
    }
}

fn win32_bcrypt_gen_random(_alg: u64, buf: *mut u8, len: u32, _flags: u32) -> i32 {
    unsafe {
        with_kernel_gs(|_| {
            if len > 0 && buf.is_null() {
                return -1073741811i32; // STATUS_INVALID_PARAMETER
            }
            let dst = if len == 0 {
                &mut []
            } else {
                core::slice::from_raw_parts_mut(buf, len as usize)
            };
            if crate::arch::entropy::fill(dst).is_ok() {
                0
            } else {
                -1073741823i32
            }
        })
    }
}

fn win32_qpc(out: *mut i64) -> i32 {
    unsafe {
        with_kernel_gs(|_| {
            let Some(env) = HOST_ENV.get() else { return 0 };
            if out.is_null() {
                return 0;
            }
            out.write(Host::now_ns(env.host) as i64);
            1
        })
    }
}

fn win32_qpf(out: *mut i64) -> i32 {
    if out.is_null() {
        return 0;
    }
    unsafe { out.write(1_000_000_000) };
    1
}

fn win32_get_system_time(out: *mut u64) {
    unsafe {
        with_kernel_gs(|_| {
            if out.is_null() {
                return;
            }
            let ns = HOST_ENV.get().map_or(0, |env| Host::now_ns(env.host));
            out.write(134_118_720_000_000_000u64.saturating_add(ns / 100));
        });
    }
}

fn win32_add_veh(first: u32, handler: u64) -> u64 {
    unsafe {
        with_kernel_gs(|_| {
            ACTIVE
                .lock()
                .as_mut()
                .map_or(0, |p| p.veh.add(first != 0, handler))
        })
    }
}

fn win32_remove_veh(handle: u64) -> u32 {
    unsafe {
        with_kernel_gs(|_| {
            u32::from(
                ACTIVE
                    .lock()
                    .as_mut()
                    .is_some_and(|p| p.veh.remove(handle)),
            )
        })
    }
}

fn win32_sleep(ms: u32) {
    unsafe {
        with_kernel_gs(|_| {
            let yield_once = || {
                if let Ok(home) = crate::browser_smp::homes().current() {
                    home.yield_now();
                } else {
                    core::hint::spin_loop();
                }
            };
            if ms == 0 {
                yield_once();
                return;
            }
            let Some(env) = HOST_ENV.get() else { return };
            let deadline = Host::now_ns(env.host).saturating_add(u64::from(ms) * 1_000_000);
            while Host::now_ns(env.host) < deadline {
                yield_once();
            }
        });
    }
}

fn win32_switch_to_thread() -> i32 {
    win32_sleep(0);
    1
}

fn win32_get_module_handle_a(name: *const u8) -> u64 {
    unsafe {
        with_kernel_gs(|_| {
            if name.is_null() {
                ACTIVE.lock().as_ref().map_or(0, |p| p.image_base)
            } else {
                0x7FFF_0000_0000
            }
        })
    }
}

fn win32_get_module_handle_w(name: *const u16) -> u64 {
    unsafe {
        with_kernel_gs(|_| {
            if name.is_null() {
                ACTIVE.lock().as_ref().map_or(0, |p| p.image_base)
            } else {
                0x7FFF_0000_0000
            }
        })
    }
}

fn win32_get_proc_address(_module: u64, name: *const u8) -> u64 {
    unsafe {
        with_kernel_gs(|_| {
            if name.is_null() || (name as usize) < 0x10000 {
                return 0;
            }
            let mut len = 0usize;
            while len < 256 && *name.add(len) != 0 {
                len += 1;
            }
            let Ok(sym) = core::str::from_utf8(core::slice::from_raw_parts(name, len)) else {
                return 0;
            };
            resolve_win32_symbol("kernel32.dll", sym)
                .or_else(|| resolve_win32_symbol("ntdll.dll", sym))
                .or_else(|| resolve_win32_symbol("bcrypt.dll", sym))
                .unwrap_or(0)
        })
    }
}

fn win32_get_process_heap() -> u64 {
    PROCESS_HEAP_HANDLE
}

fn win32_heap_alloc(_heap: u64, flags: u32, size: usize) -> u64 {
    unsafe {
        with_kernel_gs(|_| {
            let alloc_size = size.max(1);
            let Ok(layout) = AllocLayout::from_size_align(alloc_size, 16) else {
                return 0;
            };
            let raw = if (flags & 0x08) != 0 {
                alloc::alloc::alloc_zeroed(layout)
            } else {
                alloc::alloc::alloc(layout)
            };
            if raw.is_null() {
                return 0;
            }
            let addr = raw as u64;
            if let Some(p) = ACTIVE.lock().as_mut() {
                p.heap_blocks.insert(
                    addr,
                    HeapBlock {
                        ptr: addr,
                        size: alloc_size,
                        align: 16,
                    },
                );
            }
            addr
        })
    }
}

fn win32_heap_realloc(heap: u64, flags: u32, old_ptr: u64, new_size: usize) -> u64 {
    if old_ptr == 0 {
        return win32_heap_alloc(heap, flags, new_size);
    }
    let fresh = win32_heap_alloc(heap, flags, new_size);
    if fresh == 0 {
        return 0;
    }
    unsafe {
        with_kernel_gs(|_| {
            let old_size = ACTIVE
                .lock()
                .as_ref()
                .and_then(|p| p.heap_blocks.get(&old_ptr))
                .map_or(0, |b| b.size);
            let copy_len = old_size.min(new_size);
            if copy_len > 0 {
                ptr::copy_nonoverlapping(old_ptr as *const u8, fresh as *mut u8, copy_len);
            }
        });
    }
    win32_heap_free(heap, 0, old_ptr);
    fresh
}

fn win32_heap_free(_heap: u64, _flags: u32, ptr_val: u64) -> i32 {
    if ptr_val == 0 {
        return 1;
    }
    unsafe {
        with_kernel_gs(|_| {
            let block = ACTIVE
                .lock()
                .as_mut()
                .and_then(|p| p.heap_blocks.remove(&ptr_val));
            if let Some(b) = block {
                if let Ok(layout) = AllocLayout::from_size_align(b.size.max(1), b.align) {
                    alloc::alloc::dealloc(b.ptr as *mut u8, layout);
                }
                1
            } else {
                0
            }
        })
    }
}

fn win32_heap_size(_heap: u64, _flags: u32, ptr_val: u64) -> usize {
    unsafe {
        with_kernel_gs(|_| {
            ACTIVE
                .lock()
                .as_ref()
                .and_then(|p| p.heap_blocks.get(&ptr_val))
                .map_or(usize::MAX, |b| b.size)
        })
    }
}

fn win32_get_command_line_a() -> *const u8 {
    unsafe {
        with_kernel_gs(|_| {
            ACTIVE
                .lock()
                .as_ref()
                .map_or(ptr::null(), |p| p.cmd_line_a.as_ptr())
        })
    }
}

fn win32_get_command_line_w() -> *const u16 {
    unsafe {
        with_kernel_gs(|_| {
            ACTIVE
                .lock()
                .as_ref()
                .map_or(ptr::null(), |p| p.cmd_line_w.as_ptr())
        })
    }
}

fn win32_get_startup_info_w(info: *mut u8) {
    if !info.is_null() {
        unsafe {
            ptr::write_bytes(info, 0, 104);
            (info as *mut u32).write(104);
        }
    }
}

fn win32_init_cs(cs: *mut u8) {
    if !cs.is_null() {
        unsafe { ptr::write_bytes(cs, 0, 40) };
    }
}

fn win32_init_cs_ex(cs: *mut u8, _spin: u32, _flags: u32) -> i32 {
    win32_init_cs(cs);
    1
}

fn win32_init_cs_spin(cs: *mut u8, _spin: u32) -> i32 {
    win32_init_cs(cs);
    1
}

fn win32_enter_cs(cs: u64) {
    win32_acquire_srw_exclusive(cs);
}

fn win32_try_enter_cs(cs: u64) -> i32 {
    i32::from(win32_try_acquire_srw_exclusive(cs))
}

fn win32_leave_cs(cs: u64) {
    win32_release_srw_exclusive(cs);
}

fn win32_delete_cs(_cs: u64) {}

fn win32_zero_ptr_1(p: *mut u64) {
    if !p.is_null() {
        unsafe { p.write(0) };
    }
}

fn win32_id_ptr(p: u64) -> u64 {
    p
}

fn win32_is_processor_feature_present(feature: u32) -> i32 {
    match feature {
        6 | 10 | 12 | 13 | 17 | 23 | 28 => 1,
        _ => 0,
    }
}

fn win32_zero_1(_a: u64) -> u32 {
    0
}

fn win32_one_1(_a: u64) -> u32 {
    1
}

fn win32_zero_4(_a: u64, _b: u64, _c: u64, _d: u64) -> u64 {
    0
}
}
