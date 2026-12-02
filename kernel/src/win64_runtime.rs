//! Milestone M0 Win64 PE32+ runtime inside AluminOS's single address space.
#![allow(unused_unsafe)]
use alloc::{boxed::Box, collections::BTreeMap, string::String, vec, vec::Vec};
use aluminos_acpi::host::Host;
use aluminos_scheduler::Thread as _;
use aluminos_native_services::{
    Access as FileAccess, CreationPermissions, NativeServices as _, OpenOptions,
    Permissions as NativePermissions,
};
use aluminos_win64::{
    abi::{TlsTable, VehRegistry, Win32Api},
    loader::LoadedImagePlan,
    pe::{ImportSymbol, PeImage, SectionAccess},
    seh::{
        EXCEPTION_CONTINUE_EXECUTION, ExceptionRecord, STATUS_ACCESS_VIOLATION,
        STATUS_GUARD_PAGE_VIOLATION, Win64Context,
    },
    teb::{Peb, Teb},
};
use core::{
    alloc::Layout as AllocLayout,
    ptr,
    sync::atomic::{AtomicPtr, AtomicU64, Ordering},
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
};

const PAGE_BYTES: u64 = 4096;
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

struct HostEnv {
    host: &'static BootstrapHost,
    frames: &'static Frames,
}

static HOST_ENV: spin::Once<HostEnv> = spin::Once::new();
static BACKEND_PTR: AtomicPtr<Backend> = AtomicPtr::new(ptr::null_mut());
static ACTIVE: spin::Mutex<Option<Win64Process>> = spin::Mutex::new(None);
static NEXT_PID: AtomicU64 = AtomicU64::new(100);

struct VirtualRegion {
    reservation: OwnedReservation,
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
    tid: u64,
    tls_table: TlsTable,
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

fn read_ext4_file(path: &str) -> Result<Vec<u8>, &'static str> {
    let raw_backend = BACKEND_PTR.load(Ordering::Acquire);
    if raw_backend.is_null() {
        return Err("backend-not-installed");
    }
    // SAFETY: installed once from a leaked &'static Backend on the foreground home.
    let backend: &'static Backend = unsafe { &*raw_backend };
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
    // Commit in 4 KiB-aligned backing so per-page VirtualProtect never cuts a 2 MiB leaf.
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

    // Copy relocated & IAT-resolved flat image bytes into the committed reservation.
    // SAFETY: image_res has `image_bytes >= plan.image.len()` committed RW pages exclusively owned here.
    unsafe {
        ptr::copy_nonoverlapping(plan.image.as_ptr(), load_base as *mut u8, plan.image.len());
    }

    // Apply W^X section protections page-by-page.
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

    // Prepare PEB, TEB, and optional implicit PE TLS template block.
    let pid = NEXT_PID.fetch_add(1, Ordering::Relaxed);
    let tid = pid * 10 + 1;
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
    if let Some(ref tls) = plan.tls {
        let total = plan
            .tls_template
            .len()
            .saturating_add(tls.size_of_zero_fill as usize)
            .max(16);
        tls_data.resize(total, 0);
        tls_data[..plan.tls_template.len()].copy_from_slice(&plan.tls_template);
        tls_pointers.push(tls_data.as_ptr() as u64);
        teb.tls_pointer = tls_pointers.as_ptr() as u64;
        if tls.address_of_index >= load_base
            && tls.address_of_index + 4 <= load_base + image_bytes
        {
            // Write module TLS index 0 into the loaded image's writable TLS index slot.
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
        page_committed: vec![true; image_pages],
        page_access,
        page_guard: vec![false; image_pages],
    };

    let proc_state = Win64Process {
        image_base: load_base,
        image_end: load_base + image_bytes,
        pid,
        tid,
        tls_table: TlsTable::new(),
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

    install_pf_handler(win64_pf_handler);

    // Invoke PE TLS callbacks (DLL_PROCESS_ATTACH = 1).
    for cb in tls_callbacks {
        if cb >= load_base && cb < load_base + image_bytes {
            // SAFETY: callback VA verified inside relocated PE image; TEB is valid and pinned.
            unsafe {
                call_win64_callback(cb, load_base, 1, 0, 0, teb_va);
            }
        }
    }

    // Execute PE entry point; ExitProcess returns cleanly via exit_win64_thread.
    // SAFETY: entry VA is relocated inside RX PE image; TEB/PEB remain live across the call.
    let exit_code = unsafe { call_win64_with_exit(plan.entry_va, 0, 0, 0, 0, teb_va) };

    clear_pf_handler();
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

fn apply_context_to_trap(frame: &mut Win64TrapFrame, ctx: &Win64Context, image_base: u64, image_end: u64) {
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
        // SAFETY: handler_va is inside the active PE image; ACTIVE lock was released before call
        // so VEH handlers may invoke VirtualProtect or other Win32 APIs without deadlocking.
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
        Win32Api::EnterCriticalSection => win32_noop_1 as *const () as u64,
        Win32Api::LeaveCriticalSection => win32_noop_1 as *const () as u64,
        Win32Api::DeleteCriticalSection => win32_noop_1 as *const () as u64,
        Win32Api::EncodePointer | Win32Api::DecodePointer => win32_id_ptr as *const () as u64,
        Win32Api::IsProcessorFeaturePresent => win32_is_processor_feature_present as *const () as u64,
        Win32Api::Sleep => win32_sleep as *const () as u64,
        Win32Api::RtlCaptureContext
        | Win32Api::RtlLookupFunctionEntry
        | Win32Api::RtlVirtualUnwind => win32_zero_4 as *const () as u64,
    })
}

// --- Win32 M0 ABI thunks (`extern "win64"`) ---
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
    // SAFETY: entered from Win64 code with TEB GS active.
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
    // SAFETY: invoked directly from Win64 ExitProcess thunk with TEB GS active and no live guards.
    unsafe { exit_win64_thread(code) }
}

fn win32_get_last_error() -> u32 {
    // SAFETY: entered from Win64 code; TEB last_error is at offset 0x68.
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
    // SAFETY: entered from Win64 code; TEB last_error is at offset 0x68.
    unsafe {
        with_kernel_gs(|teb_va| {
            if teb_va != 0 {
                ((teb_va + 0x68) as *mut u32).write_volatile(code);
            }
        });
    }
}

fn win32_get_current_process_id() -> u32 {
    // SAFETY: entered from Win64 code.
    unsafe { with_kernel_gs(|_| ACTIVE.lock().as_ref().map_or(0, |p| p.pid as u32)) }
}

fn win32_get_current_thread_id() -> u32 {
    // SAFETY: entered from Win64 code.
    unsafe { with_kernel_gs(|_| ACTIVE.lock().as_ref().map_or(0, |p| p.tid as u32)) }
}

fn win32_get_current_process() -> u64 {
    u64::MAX
}

fn win32_get_current_thread() -> u64 {
    u64::MAX - 1
}

fn win32_tls_alloc() -> u32 {
    // SAFETY: entered from Win64 code.
    unsafe {
        with_kernel_gs(|teb_va| {
            let slot = ACTIVE
                .lock()
                .as_mut()
                .and_then(|p| p.tls_table.alloc())
                .unwrap_or(u32::MAX);
            if slot < 64 && teb_va != 0 {
                ((teb_va + 0x1480 + u64::from(slot) * 8) as *mut u64).write_volatile(0);
            }
            slot
        })
    }
}

fn win32_tls_free(slot: u32) -> i32 {
    // SAFETY: entered from Win64 code.
    unsafe {
        with_kernel_gs(|teb_va| {
            let ok = ACTIVE
                .lock()
                .as_mut()
                .is_some_and(|p| p.tls_table.free(slot));
            if ok && slot < 64 && teb_va != 0 {
                ((teb_va + 0x1480 + u64::from(slot) * 8) as *mut u64).write_volatile(0);
            }
            i32::from(ok)
        })
    }
}

fn win32_tls_get_value(slot: u32) -> u64 {
    // SAFETY: entered from Win64 code.
    unsafe {
        with_kernel_gs(|teb_va| {
            if teb_va != 0 {
                ((teb_va + 0x68) as *mut u32).write_volatile(0);
            }
            ACTIVE
                .lock()
                .as_ref()
                .and_then(|p| p.tls_table.get(slot))
                .unwrap_or(0)
        })
    }
}

fn win32_tls_set_value(slot: u32, value: u64) -> i32 {
    // SAFETY: entered from Win64 code.
    unsafe {
        with_kernel_gs(|teb_va| {
            let ok = ACTIVE
                .lock()
                .as_mut()
                .is_some_and(|p| p.tls_table.set(slot, value));
            if ok && slot < 64 && teb_va != 0 {
                ((teb_va + 0x1480 + u64::from(slot) * 8) as *mut u64).write_volatile(value);
            }
            i32::from(ok)
        })
    }
}

fn win32_virtual_alloc(
    address: u64,
    size: usize,
    alloc_type: u32,
    protect: u32,
) -> u64 {
    // SAFETY: entered from Win64 code.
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
                let Ok(mut res) = env.host.reserve_owned(aligned, PAGE_BYTES) else {
                    return 0;
                };
                let mut page_committed = vec![false; page_count];
                let page_access = vec![base_access; page_count];
                let page_guard = vec![guard; page_count];
                if want_commit {
                    if commit_zeroed_range(env, &mut res, 0, page_count).is_err() {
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
                    if effective != ReservationAccess::ReadWrite {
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
                    if env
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
    // SAFETY: entered from Win64 code.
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
                let aligned = ((size as u64).saturating_add(PAGE_BYTES - 1) / PAGE_BYTES) * PAGE_BYTES;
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
    // SAFETY: entered from Win64 code.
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

fn win32_qpc(out: *mut i64) -> i32 {
    // SAFETY: entered from Win64 code.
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
    // SAFETY: caller supplied valid output pointer for LARGE_INTEGER.
    unsafe { out.write(1_000_000_000) };
    1
}

fn win32_get_system_time(out: *mut u64) {
    // SAFETY: entered from Win64 code.
    unsafe {
        with_kernel_gs(|_| {
            if out.is_null() {
                return;
            }
            let ns = HOST_ENV.get().map_or(0, |env| Host::now_ns(env.host));
            // 100-ns ticks since 1601-01-01 (base offset 2026-01-01 + monotonic).
            out.write(134_118_720_000_000_000u64.saturating_add(ns / 100));
        });
    }
}

fn win32_add_veh(first: u32, handler: u64) -> u64 {
    // SAFETY: entered from Win64 code.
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
    // SAFETY: entered from Win64 code.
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
    // SAFETY: entered from Win64 code.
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

fn win32_get_module_handle_a(name: *const u8) -> u64 {
    // SAFETY: entered from Win64 code.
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
    // SAFETY: entered from Win64 code.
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
    // SAFETY: entered from Win64 code; read NUL-terminated ASCII symbol name.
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
                .unwrap_or(0)
        })
    }
}

fn win32_get_process_heap() -> u64 {
    PROCESS_HEAP_HANDLE
}

fn win32_heap_alloc(_heap: u64, flags: u32, size: usize) -> u64 {
    // SAFETY: entered from Win64 code.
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
    // SAFETY: copy min(old_size, new_size) between distinct valid heap allocations.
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
    // SAFETY: entered from Win64 code; deallocates matching HeapBlock layout.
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
    // SAFETY: entered from Win64 code.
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
    // SAFETY: entered from Win64 code.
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
    // SAFETY: entered from Win64 code.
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
        // SAFETY: STARTUPINFOW is 104 bytes on Win64; zero-initialize and set cb=104.
        unsafe {
            ptr::write_bytes(info, 0, 104);
            (info as *mut u32).write(104);
        }
    }
}

fn win32_init_cs(cs: *mut u8) {
    if !cs.is_null() {
        // SAFETY: RTL_CRITICAL_SECTION is 40 bytes on Win64.
        unsafe { ptr::write_bytes(cs, 0, 40) };
    }
}

fn win32_noop_1(_a: u64) {}

fn win32_id_ptr(p: u64) -> u64 {
    p
}

fn win32_is_processor_feature_present(feature: u32) -> i32 {
    match feature {
        6 | 10 | 12 | 13 | 17 | 23 | 28 => 1,
        _ => 0,
    }
}

fn win32_zero_4(_a: u64, _b: u64, _c: u64, _d: u64) -> u64 {
    0
}
}
