//! Milestone M0+M1+M2 Win64 PE32+ runtime inside AluminOS's single address space.
#![allow(unused_unsafe)]
use crate::browser_guest::wait_tracing::win64_event;
use crate::derpl_bridge as core_api;
use alloc::{boxed::Box, collections::BTreeMap, string::String, sync::Arc, vec, vec::Vec};
use aluminos_acpi::host::Host;
use aluminos_native_services::{
    Access as FileAccess, CreationPermissions, NativeServices as _, OpenOptions,
    Permissions as NativePermissions,
};
use aluminos_scheduler::{Exit, JoinHandle, Scheduler, Task, Thread as _, WaitToken};
use aluminos_win64::{
    builtin,
    objects::{MappingGrant, SectionView},
    abi::{Overlapped, file_offset, mapping_view_range, VehRegistry, Win32Api, is_crt_dll, is_vulkan_dll},
    extended_abi::ExtendedWin32Api,
    loader::{LoadedImagePlan, ModuleIndex, ModuleState},
    pe::{ExportDirectory, ExportTarget, ImportSymbol, PeImage, SectionAccess},
    seh::{
        DISPOSITION_COLLIDED_UNWIND, DISPOSITION_CONTINUE_EXECUTION, DispatcherContext,
        EXCEPTION_COLLIDED_UNWIND, EXCEPTION_CONTINUE_EXECUTION, EXCEPTION_EXIT_UNWIND,
        EXCEPTION_NONCONTINUABLE, EXCEPTION_TARGET_UNWIND, EXCEPTION_UNWINDING, ExceptionRecord,
        RuntimeFunction, STATUS_ACCESS_VIOLATION, STATUS_GUARD_PAGE_VIOLATION, STATUS_LONGJUMP,
        STATUS_UNWIND, STATUS_UNWIND_CONSOLIDATE, UNW_FLAG_EHANDLER, UNW_FLAG_UHANDLER,
        Win64Context, lookup_runtime_function_index, virtual_unwind_detailed,
    },
    sync::{FileGrant, INFINITE, SyncInitial, SyncKind, WAIT_FAILED, WAIT_TIMEOUT},
    teb::{Peb, TEB_TLS_EXPANSION_OFFSET, Teb},
    vulkan::{
        SHARED_DEVICE_FEATURE_EXTS, VK_KHR_WIN32_SURFACE_NAME, VkExtensionProperties,
        VkWin32SurfaceCreateInfoKHR, VulkanSpecial, classify_vulkan_proc,
        make_extension_properties, merge_shared_device_extensions,
        merge_shared_instance_extensions, vulkan_int_arity,
    },
    window::{
        ClassId, GIDC_ARRIVAL, POINTER_ID_MOUSE, POINTER_MESSAGE_FLAG_FIFTHBUTTON,
        POINTER_MESSAGE_FLAG_FIRSTBUTTON, POINTER_MESSAGE_FLAG_FOURTHBUTTON,
        POINTER_MESSAGE_FLAG_INCONTACT, POINTER_MESSAGE_FLAG_INRANGE,
        POINTER_MESSAGE_FLAG_PRIMARY, POINTER_MESSAGE_FLAG_SECONDBUTTON,
        POINTER_MESSAGE_FLAG_THIRDBUTTON, PT_MOUSE, RID_HEADER, RID_INPUT, RIDEV_DEVNOTIFY,
        RIDEV_REMOVE, RI_MOUSE_BUTTON_4_DOWN, RI_MOUSE_BUTTON_4_UP, RI_MOUSE_BUTTON_5_DOWN,
        RI_MOUSE_BUTTON_5_UP, RI_MOUSE_HWHEEL, RI_MOUSE_LEFT_BUTTON_DOWN,
        RI_MOUSE_LEFT_BUTTON_UP, RI_MOUSE_MIDDLE_BUTTON_DOWN, RI_MOUSE_MIDDLE_BUTTON_UP,
        RI_MOUSE_RIGHT_BUTTON_DOWN, RI_MOUSE_RIGHT_BUTTON_UP, RI_MOUSE_WHEEL, RawInputPacket,
        WM_ACTIVATE, WM_ACTIVATEAPP, WM_CHAR, WM_CLOSE, WM_CREATE, WM_INPUT,
        WM_INPUT_DEVICE_CHANGE, WM_KEYDOWN, WM_KEYUP, WM_KILLFOCUS, WM_LBUTTONDOWN, WM_LBUTTONUP,
        WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEHWHEEL, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCCREATE,
        WM_POINTERDOWN, WM_POINTERUP, WM_POINTERUPDATE, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SETFOCUS,
        WM_SIZE, WM_XBUTTONDOWN, WM_XBUTTONUP, WinMsg, WinPoint, DESKTOP_WINDOW, WinRect,
        WindowManager, WindowState, hid_scancode_to_win32, key_lparam, vk_to_unicode_char,
    },
};
use core::{
    alloc::Layout as AllocLayout,
    ffi::{c_char, c_void},
    ptr,
    sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, AtomicU64, AtomicUsize, Ordering},
};

use crate::{
    acpi_host::BootstrapHost,
    arch::{
        memory::owned::{OwnedReservation, ReservationAccess},
        win64::{
            Win64TrapFrame, alloc_sysv_int_thunk, aluminos_win64_call_consolidate,
            aluminos_win64_call_seh_handler, aluminos_win64_restore_context, call_win64_callback,
            call_win64_with_exit, capture_context_addr, clear_pf_handler, clear_seh_handlers,
            current_teb_raw, exit_win64_thread, install_pf_handler, install_seh_handlers,
            is_supported, raise_exception_addr, reset_sysv_thunks, rtl_unwind_addr,
            rtl_unwind_ex_addr, win64_fn, with_kernel_gs,
        },
    },
    frame_owner::Frames,
    native_window::{
        Geometry, Input as NativeInput, Output as NativeOutput, aluminos_window_v1_create,
        aluminos_window_v1_destroy, aluminos_window_v1_geometry, aluminos_window_v1_output,
        aluminos_window_v1_poll, aluminos_window_v1_relative, aluminos_window_v1_title,
        aluminos_window_v1_visible, aluminos_window_v1_vulkan_proc,
        aluminos_window_v1_vulkan_support, aluminos_window_v1_vulkan_surface,
    },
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
const MEM_TOP_DOWN: u32 = 0x0010_0000;
const MEM_DECOMMIT: u32 = 0x4000;
const MEM_RELEASE: u32 = 0x8000;

#[allow(dead_code)]
const STD_INPUT_HANDLE: u32 = (-10i32) as u32;
#[allow(dead_code)]
const STD_OUTPUT_HANDLE: u32 = (-11i32) as u32;
#[allow(dead_code)]
const STD_ERROR_HANDLE: u32 = (-12i32) as u32;
const CONSOLE_STDOUT_HANDLE: u64 = 0x1001;
const CONSOLE_STDERR_HANDLE: u64 = 0x1002;
const CONSOLE_STDIN_HANDLE: u64 = 0x1000;
const CONSOLE_NULL_HANDLE: u64 = 0x1003;
const INVALID_HANDLE_VALUE: u64 = u64::MAX;
const PROCESS_HEAP_HANDLE: u64 = 0x0000_0000_1000_0001;
const STATUS_ARITHMETIC_RFLAGS: u64 = 0x0000_0DD5;
static WIN32_HAS_MESSAGES: AtomicBool = AtomicBool::new(false);
// Snapshot before polling. The scheduler evaluates its park predicate under
// WaitDomain, where taking ACTIVE or PROCESSES can deadlock a concurrent wake.
static WIN32_MSG_EPOCH: AtomicU64 = AtomicU64::new(0);
static WIN32_MSG_WAIT: spin::Once<aluminos_scheduler::WaitToken> = spin::Once::new();
// Do not retain message payloads, window titles or user input.
// Reset on the next trace request, so busy startup cannot exhaust the sample.
#[derive(Clone, Copy, Default)]
struct PumpActivity {
    pid: u32,
    polls: u64,
    waits: u64,
    sent: u64,
    dispatched: u64,
    last: u32,
    target: u64,
    callback: u64,
    frames: [u64; 12],
}
static PUMPS: spin::Mutex<(u64, BTreeMap<u32, PumpActivity>)> =
    spin::Mutex::new((0, BTreeMap::new()));

fn trace_pump(change: impl FnOnce(&mut PumpActivity)) {
    use crate::browser_guest::wait_tracing;
    if !wait_tracing::enabled() { return; }
    let generation = wait_tracing::generation();
    let tid = win32_get_current_thread_id();
    let pid = win32_get_current_process_id();
    let mut trace = PUMPS.lock();
    if trace.0 != generation {
        trace.1.clear();
        trace.0 = generation;
    }
    if trace.1.len() >= 32 && !trace.1.contains_key(&tid) { return; }
    let activity = trace.1.entry(tid).or_default();
    activity.pid = pid;
    let previous = activity.waits;
    change(activity);
    if previous != activity.waits && activity.waits.is_power_of_two() {
        drop(trace);
        let frames = guest_frames(true);
        let mut trace = PUMPS.lock();
        if trace.0 == generation && let Some(a) = trace.1.get_mut(&tid) {
            a.frames = frames;
        }
    }
}

fn guest_frames(deep: bool) -> [u64; 12] {
    let mut frames = [0; 12];
    if let Some((pc, sp, bp)) = crate::browser_guest::wait_tracing::guest_caller() {
        frames[0] = pc;
        if deep {
            let mut ctx = aluminos_win64::seh::Win64Context::init();
            ctx.rip = pc;
            ctx.rsp = sp;
            ctx.rbp = bp;
            walk_guest_frames(current_teb_any(), ctx, |i, module, offset| {
                frames[i] = module.base + offset;
            });
        }
    }
    frames
}

struct WaitDetail(u64);
type ObjectWait = (u64, u32, [u64; 12]);
static OBJECT_WAITS: spin::Mutex<BTreeMap<u64, ObjectWait>> = spin::Mutex::new(BTreeMap::new());
// Even an infinite wait can complete immediately. Bound DWARF walks on
// hot paths, and leave the PC empty instead of reusing a stale call stack.
static WAIT_SAMPLE: spin::Mutex<BTreeMap<u64, u64>> = spin::Mutex::new(BTreeMap::new());
impl WaitDetail {
    fn record(tid: u64, handles: &[u64], timeout: u32) -> Self {
        let frames = if crate::browser_guest::wait_tracing::enabled() {
            let now = HOST_ENV.get().map_or(0, |e| Host::now_ns(e.host));
            let sample = {
                let mut last = WAIT_SAMPLE.lock();
                let next = last.entry(tid).or_default();
                if now >= *next {
                    *next = now.saturating_add(500_000_000);
                    true
                } else {
                    false
                }
            };
            if sample { guest_frames(timeout >= 5000) } else { [0; 12] }
        } else {
            [0; 12]
        };
        OBJECT_WAITS.lock().insert(tid, (handles.first().copied().unwrap_or(0), timeout, frames));
        Self(tid)
    }
}
impl Drop for WaitDetail {
    fn drop(&mut self) {
        OBJECT_WAITS.lock().remove(&self.0);
    }
}

pub(crate) fn describe_fault(out: &mut impl core::fmt::Write) {
    let Some((vector, pc, address)) = crate::arch::terminal_exception() else { return };
    let _ = write!(out, "terminal-exception vector={vector} pc={pc:#x} address={address:#x}");
    crate::arch::describe_terminal_frame(out);
    let _ = writeln!(out);
    let Some(active) = ACTIVE.try_lock() else { return };
    let Some(p) = active.as_ref() else { return };
    let rsp = crate::arch::terminal_frame_sp();
    if let Some((teb, _)) = p.stacks.iter().find(|(_, stack)| stack.contains(&rsp)) {
        let _ = writeln!(out, "win64-fault stack-teb={teb:#x}");
    }
    for (name, va) in [("pc", pc), ("address", address)] {
        if let Some(region) = p.find_region(va) {
            let index = ((va - region.base()) / PAGE_BYTES) as usize;
            let state = region.pages.get(index);
            let _ = writeln!(out,
                "win64-fault {name} base={:#x} page={index} requested={:#x} access={:?} committed={} guard={} dynamic-pid={}",
                region.base(), state.protection(), state.access, state.committed, state.guard, state.dynamic_pid);
        } else if let Some(module) = p.modules.iter().find(|m| (m.base..m.end).contains(&va)) {
            let _ = writeln!(out, "win64-fault {name} {}+{:#x}", module.name, va - module.base);
        }
    }
}

static WIN64_INPUT_REG_CALLS: AtomicU32 = AtomicU32::new(0);
static WIN64_INPUT_REG_FLAGS: AtomicU32 = AtomicU32::new(0);
static WIN64_INPUT_RAW_DATA_CALLS: AtomicU32 = AtomicU32::new(0);
static WIN64_INPUT_RAW_BUF_CALLS: AtomicU32 = AtomicU32::new(0);
static WIN64_INPUT_RAW_BUF_ITEMS: AtomicU32 = AtomicU32::new(0);
static WIN64_INPUT_LBTN_DISP: AtomicU32 = AtomicU32::new(0);
static WIN64_INPUT_LBTN_HTCAP: AtomicU32 = AtomicU32::new(0);
static WIN64_INPUT_CURSOR_CALLS: AtomicU32 = AtomicU32::new(0);
static WIN64_MOUSE_IN_POINTER: AtomicBool = AtomicBool::new(false);
static WIN64_POINTER_FRAME: AtomicU32 = AtomicU32::new(1);

fn pointer_message_wparam(input: &aluminos_win64::window::WindowManager) -> u64 {
    let mut flags = POINTER_MESSAGE_FLAG_INRANGE | POINTER_MESSAGE_FLAG_PRIMARY;
    let mut any_button = false;
    if input.is_key_down(0x01) { flags |= POINTER_MESSAGE_FLAG_FIRSTBUTTON; any_button = true; }
    if input.is_key_down(0x02) { flags |= POINTER_MESSAGE_FLAG_SECONDBUTTON; any_button = true; }
    if input.is_key_down(0x04) { flags |= POINTER_MESSAGE_FLAG_THIRDBUTTON; any_button = true; }
    if input.is_key_down(0x05) { flags |= POINTER_MESSAGE_FLAG_FOURTHBUTTON; any_button = true; }
    if input.is_key_down(0x06) { flags |= POINTER_MESSAGE_FLAG_FIFTHBUTTON; any_button = true; }
    if any_button { flags |= POINTER_MESSAGE_FLAG_INCONTACT; }
    (flags << 16) | u64::from(POINTER_ID_MOUSE)
}

pub(crate) fn describe_pumps(out: &mut impl core::fmt::Write) {
    crate::win64_multiprocess::describe_children(out);
    crate::win64_multiprocess::describe_pipes(out);
    crate::win64_winsock::describe_local_sockets(out);
    crate::win64_overlapped::describe(out);
    crate::win64_sync_once::describe_ports(out);
    if let Some(waits) = OBJECT_WAITS.try_lock() {
        for (tid, (first, timeout, frames)) in waits.iter().take(512) {
            let _ = write!(out, "win64-object tid={tid} first={first:#x} ms={timeout} pc={:#x}", frames[0]);
            if frames[1] != 0 {
                for pc in frames[1..].iter().take_while(|&&pc| pc != 0) {
                    let _ = write!(out, ",{pc:#x}");
                }
            }
            let _ = writeln!(out);
        }
    }
    for shard in &CV_WAIT_SHARDS {
        if let Some(map) = shard.0.try_lock() {
            for (&va, tids) in map.iter() {
                if !tids.is_empty() {
                    let _ = writeln!(out, "win64-cv-wait va={va:#x} tids={tids:?}");
                }
            }
        }
    }
    for shard in &SRW_WAIT_SHARDS {
        if let Some(map) = shard.0.try_lock() {
            for (&va, tids) in map.iter() {
                if !tids.is_empty() {
                    let _ = writeln!(out, "win64-srw-wait va={va:#x} tids={tids:?}");
                }
            }
        }
    }
    for shard in &ADDR_WAIT_SHARDS {
        if let Some(map) = shard.0.try_lock() {
            for (&va, tids) in map.iter() {
                if !tids.is_empty() {
                    let _ = writeln!(out, "win64-addr-wait va={va:#x} tids={tids:?}");
                }
            }
        }
    }
    let (dirty_files, dirty_bytes, flushing_files) = crate::win64_page_cache::dirty_stats();
    let _ = writeln!(out, "win64-page-cache dirty_files={dirty_files} dirty_bytes={dirty_bytes} flushing={flushing_files}");
    if let Some(sync) = SYNC_HANDLES.try_lock() {
        for (&(pid, h), alias) in sync.aliases.iter().take(64) {
            let _ = writeln!(out, "win64-ipc pid={pid} h={h:#x} object={} access={:#x}", alias.identity, alias.access);
        }
    }
    if let Some(active) = ACTIVE.try_lock() && let Some(p) = active.as_ref() {
        for w in p.windows.records.iter().take(96) {
            let _ = writeln!(out,
                "win64-window pid={} tid={} h={:#x} native={} atom={} style={:#x} visible={} pos={},{} size={}x{} proc={:#x} parent={:#x} ex={:#x} focus={}",
                w.owner_pid, w.owner_tid, w.hwnd, core_api::ww_info(w.hwnd).native, w.class_atom, w.style, p.windows.is_visible(w.hwnd),
                w.x, w.y, w.width, w.height, w.wnd_proc, p.windows.parent_or_owner(w.hwnd).unwrap_or(0), w.ex_style, core_api::ww_input().focus == w.hwnd);
        }
        let _ = writeln!(
            out,
            "win64-input raw_mouse={} raw_kbd={} target=({:#x},{:#x}) reg={} reg_flags={:#x} raw_data={} raw_buf={} raw_buf_items={} lbtn={} htcap={} cursor_pos={} cursor=({},{}) dpi={}",
            p.windows.input.raw_mouse_enabled,
            p.windows.input.raw_keyboard_enabled,
            p.windows.input.raw_mouse_target,
            p.windows.input.raw_keyboard_target,
            WIN64_INPUT_REG_CALLS.load(Ordering::Relaxed),
            WIN64_INPUT_REG_FLAGS.load(Ordering::Relaxed),
            WIN64_INPUT_RAW_DATA_CALLS.load(Ordering::Relaxed),
            WIN64_INPUT_RAW_BUF_CALLS.load(Ordering::Relaxed),
            WIN64_INPUT_RAW_BUF_ITEMS.load(Ordering::Relaxed),
            WIN64_INPUT_LBTN_DISP.load(Ordering::Relaxed),
            WIN64_INPUT_LBTN_HTCAP.load(Ordering::Relaxed),
            WIN64_INPUT_CURSOR_CALLS.load(Ordering::Relaxed),
            p.windows.input.cursor_pos.x,
            p.windows.input.cursor_pos.y,
            crate::desktop_window::desktop_dpi(),
        );
    }
    let Some(trace) = PUMPS.try_lock() else { return };
    if trace.0 != crate::browser_guest::wait_tracing::generation() { return; }
    for (tid, a) in &trace.1 {
        let _ = write!(out, "win64-ui pid={} tid={tid} polls={} waits={} posted={} dispatched={} last={:#x} h={:#x} cb={:#x}",
            a.pid, a.polls, a.waits, a.sent, a.dispatched, a.last, a.target, a.callback);
        for pc in a.frames.iter().take_while(|&&pc| pc != 0) {
            let _ = write!(out, " {pc:#x}");
        }
        let _ = writeln!(out);
    }
}

// PeekMessage can skip the process lock after its first call on a thread.
fn ensure_user_queue() {
    let teb = current_teb_any();
    if teb == 0 { return; }
    let marker = teb + core::mem::offset_of!(aluminos_win64::teb::Teb, user_queue) as u64;
    if crate::win64_extended::get::<u32>(marker) == Some(1) { return; }
    crate::win64_extended::kernel(|_| {
        let tid = current_win64_tid(teb);
        let pid = win32_get_current_process_id();
        let guard = ACTIVE.lock();
        if guard.is_some() && SYNC_HANDLES.lock().threads.get(&tid) == Some(&pid)
            && (core_api::ww_has_queue(pid, tid) || core_api::ww_ensure_queue(pid, tid))
        {
            crate::win64_extended::put(marker, 1u32);
        }
    });
}

fn win32_msg_wake() {
    WIN32_HAS_MESSAGES.store(true, Ordering::Release);
    WIN32_MSG_EPOCH.fetch_add(1, Ordering::Release);
    if let (Some(tok), Ok(home)) = (WIN32_MSG_WAIT.get(), crate::browser_smp::homes().current()) {
        let _ = home.wake(tok, true);
    }
}
const SRW_LOCKED: u64 = 1;
const SRW_WAITERS: u64 = 2;
const SRW_SHARED_UNIT: u64 = 4;
const WIN64_MAIN_STACK_BYTES: usize = 16 * 1024 * 1024;
const WIN64_WORKER_STACK_BYTES: usize = 2 * 1024 * 1024;
const MAX_TLS_MODULES: usize = 128;
const CW_USEDEFAULT: i32 = i32::MIN;
const FILETIME_AT_BOOT: u64 = 134_118_720_000_000_000;
const UNIX_TO_FILETIME_SECS: u64 = 11_644_473_600;

fn unix_to_filetime(unix_secs: u64, subsec_nanos: u32) -> u64 {
    unix_secs
        .saturating_add(UNIX_TO_FILETIME_SECS)
        .saturating_mul(10_000_000)
        .saturating_add(u64::from(subsec_nanos) / 100)
}

fn current_system_filetime(now_ns: u64) -> u64 {
    #[cfg(not(test))]
    if let Some((secs, nanos)) = crate::application_runtime::services()
        .and_then(|services| services.clock.read(now_ns))
    {
        return unix_to_filetime(secs, nanos);
    }
    FILETIME_AT_BOOT.saturating_add(now_ns / 100)
}

const HMOD_KERNEL32: u64 = 0x7FFF_0001_0000;
const HMOD_NTDLL: u64 = 0x7FFF_0002_0000;
const HMOD_USER32: u64 = 0x7FFF_0003_0000;
const HMOD_GDI32: u64 = 0x7FFF_0004_0000;
const HMOD_WINMM: u64 = 0x7FFF_0005_0000;
const HMOD_ADVAPI32: u64 = 0x7FFF_0006_0000;
const HMOD_BCRYPT: u64 = 0x7FFF_0007_0000;
const HMOD_VULKAN1: u64 = 0x7FFF_0008_0000;
const HMOD_UCRT: u64 = 0x7FFF_0009_0000;
const HMOD_SETUPAPI: u64 = 0x7FFF_000A_0000;
const HMOD_VERSION: u64 = 0x7FFF_000B_0000;
const HMOD_PATH: u64 = 0x7FFF_000C_0000;
const HMOD_SHELL32: u64 = 0x7FFF_000D_0000;
const HMOD_SHLWAPI: u64 = 0x7FFF_000E_0000;
const HMOD_XINPUT: u64 = 0x7FFF_000F_0000;
const HMOD_OLE32: u64 = 0x7FFF_0010_0000;
const HMOD_OLEAUT32: u64 = 0x7FFF_0011_0000;
const HMOD_POWRPROF: u64 = 0x7FFF_0012_0000;
const HMOD_WS2_32: u64 = 0x7FFF_0013_0000;
const HMOD_HID: u64 = 0x7FFF_0014_0000;
const HMOD_DBGHELP: u64 = 0x7FFF_0015_0000;
const HMOD_CFGMGR32: u64 = 0x7FFF_0016_0000;
const HMOD_CRYPT32: u64 = 0x7FFF_0017_0000;
const HMOD_IPHLPAPI: u64 = 0x7FFF_0018_0000;
const HMOD_MSWSOCK: u64 = 0x7FFF_0019_0000;
const HMOD_NORMALIZ: u64 = 0x7FFF_001A_0000;
const HMOD_WININET: u64 = 0x7FFF_001B_0000;
const HMOD_WLDAP32: u64 = 0x7FFF_001C_0000;
const HMOD_SECUR32: u64 = 0x7FFF_001D_0000;
const HMOD_SECURITY: u64 = 0x7FFF_001E_0000;
const HMOD_WINHTTP: u64 = 0x7FFF_001F_0000;
const HMOD_USERENV: u64 = 0x7FFF_0020_0000;
const HMOD_RPCRT4: u64 = 0x7FFF_0021_0000;
const HMOD_PSAPI: u64 = 0x7FFF_0022_0000;
const HMOD_DWMAPI: u64 = 0x7FFF_0023_0000;
const HMOD_SHCORE: u64 = 0x7FFF_0024_0000;
const HMOD_IMM32: u64 = 0x7FFF_0025_0000;
const HMOD_UXTHEME: u64 = 0x7FFF_0026_0000;
const HMOD_DXCORE: u64 = 0x7FFF_0027_0000;
const HMOD_WINTRUST: u64 = 0x7FFF_0028_0000;
const HMOD_WTSAPI32: u64 = 0x7FFF_0029_0000;
const HMOD_AVRT: u64 = 0x7FFF_002A_0000;
const HMOD_BCRYPTPRIMITIVES: u64 = 0x7FFF_002B_0000;
const HMOD_PROPSYS: u64 = 0x7FFF_002C_0000;
const HMOD_KTMW32: u64 = 0x7FFF_002D_0000;
const HMOD_WINDOWSCODECS: u64 = 0x7FFF_002E_0000;
const HMOD_DWRITE: u64 = 0x7FFF_002F_0000;
const HMOD_DNSAPI: u64 = 0x7FFF_0030_0000;
const HMOD_DHCPCSVC: u64 = 0x7FFF_0031_0000;
const HMOD_URLMON: u64 = 0x7FFF_0032_0000;
const HMOD_NETAPI32: u64 = 0x7FFF_0033_0000;
const HMOD_OLEACC: u64 = 0x7FFF_0034_0000;
const HMOD_UIAUTOMATIONCORE: u64 = 0x7FFF_0035_0000;
const HMOD_NCRYPT: u64 = 0x7FFF_0036_0000;
const HMOD_CREDUI: u64 = 0x7FFF_0037_0000;
const HMOD_WINSPOOL: u64 = 0x7FFF_0038_0000;
const HMOD_COMDLG32: u64 = 0x7FFF_0039_0000;
const HMOD_COMCTL32: u64 = 0x7FFF_003A_0000;
const HMOD_IMAGEHLP: u64 = 0x7FFF_003B_0000;
const HMOD_MSIMG32: u64 = 0x7FFF_003C_0000;
const HMOD_OPENGL32: u64 = 0x7FFF_003D_0000;
const HMOD_USP10: u64 = 0x7FFF_003E_0000;
const HMOD_MSDMO: u64 = 0x7FFF_003F_0000;
const HMOD_WEVTAPI: u64 = 0x7FFF_0040_0000;

const EXTRA_MODULES: &[(&str, u64)] = &[
    ("shell32.dll", HMOD_SHELL32),
    ("shlwapi.dll", HMOD_SHLWAPI),
    ("xinput9_1_0.dll", HMOD_XINPUT),
    ("xinput1_4.dll", HMOD_XINPUT),
    ("xinput1_3.dll", HMOD_XINPUT),
    ("ole32.dll", HMOD_OLE32),
    ("oleaut32.dll", HMOD_OLEAUT32),
    ("powrprof.dll", HMOD_POWRPROF),
    ("ws2_32.dll", HMOD_WS2_32),
    ("wsock32.dll", HMOD_WS2_32),
    ("hid.dll", HMOD_HID),
    ("dbghelp.dll", HMOD_DBGHELP),
    ("cfgmgr32.dll", HMOD_CFGMGR32),
    ("crypt32.dll", HMOD_CRYPT32),
    ("iphlpapi.dll", HMOD_IPHLPAPI),
    ("mswsock.dll", HMOD_MSWSOCK),
    ("normaliz.dll", HMOD_NORMALIZ),
    ("wininet.dll", HMOD_WININET),
    ("wldap32.dll", HMOD_WLDAP32),
    ("secur32.dll", HMOD_SECUR32),
    ("security.dll", HMOD_SECURITY),
    ("winhttp.dll", HMOD_WINHTTP),
    ("userenv.dll", HMOD_USERENV),
    ("rpcrt4.dll", HMOD_RPCRT4),
    ("psapi.dll", HMOD_PSAPI),
    ("dwmapi.dll", HMOD_DWMAPI),
    ("shcore.dll", HMOD_SHCORE),
    ("imm32.dll", HMOD_IMM32),
    ("uxtheme.dll", HMOD_UXTHEME),
    ("dxcore.dll", HMOD_DXCORE),
    ("wintrust.dll", HMOD_WINTRUST),
    ("wtsapi32.dll", HMOD_WTSAPI32),
    ("avrt.dll", HMOD_AVRT),
    ("bcryptprimitives.dll", HMOD_BCRYPTPRIMITIVES),
    ("propsys.dll", HMOD_PROPSYS),
    ("ktmw32.dll", HMOD_KTMW32),
    ("windowscodecs.dll", HMOD_WINDOWSCODECS),
    ("dwrite.dll", HMOD_DWRITE),
    ("dnsapi.dll", HMOD_DNSAPI),
    ("dhcpcsvc.dll", HMOD_DHCPCSVC),
    ("urlmon.dll", HMOD_URLMON),
    ("netapi32.dll", HMOD_NETAPI32),
    ("oleacc.dll", HMOD_OLEACC),
    ("uiautomationcore.dll", HMOD_UIAUTOMATIONCORE),
    ("ncrypt.dll", HMOD_NCRYPT),
    ("credui.dll", HMOD_CREDUI),
    ("winspool.drv", HMOD_WINSPOOL),
    ("comdlg32.dll", HMOD_COMDLG32),
    ("comctl32.dll", HMOD_COMCTL32),
    ("imagehlp.dll", HMOD_IMAGEHLP),
    ("msimg32.dll", HMOD_MSIMG32),
    ("opengl32.dll", HMOD_OPENGL32),
    ("usp10.dll", HMOD_USP10),
    ("msdmo.dll", HMOD_MSDMO),
    ("wevtapi.dll", HMOD_WEVTAPI),
];

const SOFTWARE_GRAPHICS_MODULES: &[(&str, u64)] = &[
    ("dxgi.dll", 0x7FFF_0041_0000),
    ("d3d11.dll", 0x7FFF_0042_0000),
];
const DXGI_ERROR_UNSUPPORTED: u32 = 0x887a0004;

static NEXT_LUID: AtomicU64 = AtomicU64::new(0x1000);
pub(crate) fn allocate_luid()->u64 { NEXT_LUID.fetch_add(1, Ordering::Relaxed) }

static NEXT_MAPPING_HANDLE: AtomicU64 = AtomicU64::new(0x2000_0000);

const FIRST_HMOD: u64 = HMOD_KERNEL32;
const BUILTIN_BYTES: u64 = SOFTWARE_GRAPHICS_MODULES[SOFTWARE_GRAPHICS_MODULES.len() - 1].1 - FIRST_HMOD + builtin::IMAGE_SIZE;
static BUILTIN_HMOD_BASE: AtomicU64 = AtomicU64::new(0);

struct BuiltinImages {
    reservation: OwnedReservation,
    entries: BTreeMap<(u64, u64), u64>,
    next: [u64; (BUILTIN_BYTES / builtin::IMAGE_SIZE) as usize],
}
static BUILTIN_IMAGES: spin::Mutex<Option<BuiltinImages>> = spin::Mutex::new(None);

fn ensure_builtin_images(env: &HostEnv) -> Result<(), &'static str> {
    let mut guard = BUILTIN_IMAGES.lock();
    if guard.is_some() {
        return Ok(());
    }
    let mut res = env.host.reserve_owned(BUILTIN_BYTES, builtin::IMAGE_SIZE)
        .map_err(|_| "builtin-reserve")?;
    let base = res.address();
    for offset in (0..BUILTIN_BYTES).step_by(builtin::IMAGE_SIZE as usize) {
        let mut install = || {
            let mut frames = env.frames.allocate(builtin::IMAGE_SIZE / PAGE_BYTES, 1).ok()?;
            builtin::initialize(frames.as_bytes_mut(), base + offset);
            env.host.commit_owned(&mut res, offset, frames).ok()?;
            env.host.protect_reserved(&mut res, offset, builtin::TEXT, ReservationAccess::ReadOnly).ok()?;
            env.host.protect_reserved(&mut res, offset + builtin::TEXT,
                builtin::DATA - builtin::TEXT, ReservationAccess::ReadExecute).ok()
        };
        if install().is_none() {
            if let Ok(retired) = env.host.retire_reserved(res) {
                retired.release();
            }
            return Err("builtin-install");
        }
    }
    *guard = Some(BuiltinImages {
        reservation: res,
        entries: BTreeMap::new(),
        next: [0; (BUILTIN_BYTES / builtin::IMAGE_SIZE) as usize],
    });
    BUILTIN_HMOD_BASE.store(base, Ordering::Release);
    Ok(())
}

fn builtin_image_for(addr: u64) -> Option<u64> {
    let base = BUILTIN_HMOD_BASE.load(Ordering::Acquire);
    (base != 0 && addr.wrapping_sub(base) < BUILTIN_BYTES)
        .then_some(addr & !(builtin::IMAGE_SIZE - 1))
}

fn hmod_to_guest(logical: u64) -> u64 {
    let base = BUILTIN_HMOD_BASE.load(Ordering::Acquire);
    if base != 0 && logical.wrapping_sub(FIRST_HMOD) < BUILTIN_BYTES {
        return base + (logical - FIRST_HMOD);
    }
    logical
}

fn hmod_from_guest(addr: u64) -> u64 {
    let base = BUILTIN_HMOD_BASE.load(Ordering::Acquire);
    if base != 0 && addr.wrapping_sub(base) < BUILTIN_BYTES {
        return FIRST_HMOD + (addr - base);
    }
    addr
}

fn builtin_entry(dll: &str, target: u64) -> Option<u64> {
    // A data import must keep its address. Forwarded procedures already
    // resolved to a guest image also need no second jump.
    if !((&raw const crate::__text_start as u64)..(&raw const crate::__rodata_start as u64)).contains(&target) {
        return Some(target);
    }
    let Some((_, logical)) = lookup_builtin_module_logical(dll) else { return Some(target) };
    let mut guard = BUILTIN_IMAGES.lock();
    let images = guard.as_mut()?;
    if let Some(&entry) = images.entries.get(&(logical, target)) {
        return Some(entry);
    }
    let offset = logical.checked_sub(FIRST_HMOD)?;
    let index = images.next.get_mut((offset / builtin::IMAGE_SIZE) as usize)?;
    if *index >= builtin::CAPACITY {
        return None;
    }
    let module = images.reservation.address() + offset;
    let entry = module + builtin::TEXT + *index * builtin::ENTRY_SIZE;
    let slot = module + builtin::DATA + *index * builtin::ENTRY_SIZE;
    // SAFETY: this aligned slot belongs to the committed RW section. The
    // lock pins the reservation and assigns each slot once before publication.
    unsafe { (*(slot as *const AtomicU64)).store(target, Ordering::Release) };
    *index += 1;
    images.entries.insert((logical, target), entry);
    Some(entry)
}

unsafe extern "C" {
    fn aluminos_libc_thread_create(
        stack: usize,
        entry: unsafe extern "C" fn(*mut c_void) -> *mut c_void,
        arg: *mut c_void,
        out: *mut *mut c_void,
    ) -> i32;
    fn aluminos_libc_stack_bounds(base: *mut *mut c_void, bytes: *mut usize) -> i32;
    fn pthread_detach(thread: *mut c_void) -> i32;
}

// A reservation belongs to its loader until publication into the region
// table. All early returns, including process handle exhaustion, release it.
pub(crate) struct ImageReservation {
    pub(crate) host: &'static BootstrapHost,
    reservation: Option<OwnedReservation>,
}
impl ImageReservation {
    pub(crate) fn new(host: &'static BootstrapHost, res: OwnedReservation) -> Self {
        Self { host, reservation: Some(res) }
    }
    fn publish(mut self) -> OwnedReservation {
        self.reservation.take().expect("unpublished PE image")
    }
}
impl Drop for ImageReservation {
    fn drop(&mut self) {
        if let Some(res) = self.reservation.take()
            && let Ok(retired) = self.host.retire_reserved(res)
        {
            retired.release();
        }
    }
}

struct HostEnv {
    host: &'static BootstrapHost,
    frames: &'static Frames,
}

const SYNC_WAIT_SHARDS: usize = 64;

#[inline]
fn sync_va_shard(va: u64) -> usize {
    (((va >> 3) ^ (va >> 12)) as usize) & (SYNC_WAIT_SHARDS - 1)
}

pub(crate) fn isolated_host() -> Option<(&'static BootstrapHost, &'static Frames)> {
    HOST_ENV.get().map(|env| (env.host,env.frames))
}
static HOST_ENV: spin::Once<HostEnv> = spin::Once::new();
static BACKEND_PTR: AtomicPtr<Backend> = AtomicPtr::new(ptr::null_mut());
static LAUNCH_RUNNING: AtomicBool = AtomicBool::new(false);
static ACTIVE: spin::Mutex<Option<Win64Process>> = spin::Mutex::new(None);
static SRW_WAIT_SHARDS: [AlignedSpinMutex<BTreeMap<u64, Vec<(u64, bool)>>>; SYNC_WAIT_SHARDS] =
    [const { AlignedSpinMutex::new(BTreeMap::new()) }; SYNC_WAIT_SHARDS];
static CV_WAIT_SHARDS: [AlignedSpinMutex<BTreeMap<u64, Vec<u64>>>; SYNC_WAIT_SHARDS] =
    [const { AlignedSpinMutex::new(BTreeMap::new()) }; SYNC_WAIT_SHARDS];
static ADDR_WAIT_SHARDS: [AlignedSpinMutex<BTreeMap<u64, Vec<u64>>>; SYNC_WAIT_SHARDS] =
    [const { AlignedSpinMutex::new(BTreeMap::new()) }; SYNC_WAIT_SHARDS];
static INIT_ONCE_WAITERS_MAP: spin::Mutex<BTreeMap<u64, Vec<u64>>> = spin::Mutex::new(BTreeMap::new());

fn sharded_register_waiter(
    shards: &[AlignedSpinMutex<BTreeMap<u64, Vec<u64>>>; SYNC_WAIT_SHARDS],
    key: u64,
    tid: u64,
) {
    let mut m = shards[sync_va_shard(key)].lock();
    let list = m.entry(key).or_default();
    if !list.contains(&tid) {
        list.push(tid);
    }
}

fn sharded_unregister_waiter(
    shards: &[AlignedSpinMutex<BTreeMap<u64, Vec<u64>>>; SYNC_WAIT_SHARDS],
    key: u64,
    tid: u64,
) {
    let mut m = shards[sync_va_shard(key)].lock();
    if let Some(list) = m.get_mut(&key) {
        list.retain(|&t| t != tid);
        if list.is_empty() {
            m.remove(&key);
        }
    }
}

fn sharded_wake_waiters(
    shards: &[AlignedSpinMutex<BTreeMap<u64, Vec<u64>>>; SYNC_WAIT_SHARDS],
    key: u64,
    all: bool,
) -> Vec<u64> {
    let mut m = shards[sync_va_shard(key)].lock();
    if all {
        m.remove(&key).unwrap_or_default()
    } else if let Some(list) = m.get_mut(&key) {
        let out = if list.is_empty() { Vec::new() } else { alloc::vec![list.remove(0)] };
        if list.is_empty() {
            m.remove(&key);
        }
        out
    } else {
        Vec::new()
    }
}

fn srw_shard_register(
    map: &mut BTreeMap<u64, Vec<(u64, bool)>>,
    lock_va: u64,
    tid: u64,
    exclusive: bool,
) {
    let list = map.entry(lock_va).or_default();
    if !list.iter().any(|&(t, _)| t == tid) {
        list.push((tid, exclusive));
    }
}

fn srw_shard_unregister(map: &mut BTreeMap<u64, Vec<(u64, bool)>>, lock_va: u64, tid: u64) {
    if let Some(list) = map.get_mut(&lock_va) {
        list.retain(|&(t, _)| t != tid);
        if list.is_empty() {
            map.remove(&lock_va);
        }
    }
}

fn srw_shard_has_waiters(map: &BTreeMap<u64, Vec<(u64, bool)>>, lock_va: u64) -> bool {
    map.get(&lock_va).is_some_and(|l| !l.is_empty())
}

fn srw_shard_wake_waiters(map: &mut BTreeMap<u64, Vec<(u64, bool)>>, lock_va: u64) -> Vec<u64> {
    let Some(list) = map.get_mut(&lock_va) else {
        return Vec::new();
    };
    if list.is_empty() {
        map.remove(&lock_va);
        return Vec::new();
    }
    let out = if list[0].1 {
        alloc::vec![list.remove(0).0]
    } else {
        let mut shared = Vec::new();
        while let Some(&(_, excl)) = list.first() {
            if excl {
                break;
            }
            shared.push(list.remove(0).0);
        }
        shared
    };
    if list.is_empty() {
        map.remove(&lock_va);
    }
    out
}

fn map_register_waiter(map: &spin::Mutex<BTreeMap<u64, Vec<u64>>>, key: u64, tid: u64) {
    let mut m = map.lock();
    let list = m.entry(key).or_default();
    if !list.contains(&tid) {
        list.push(tid);
    }
}

fn map_unregister_waiter(map: &spin::Mutex<BTreeMap<u64, Vec<u64>>>, key: u64, tid: u64) {
    let mut m = map.lock();
    if let Some(list) = m.get_mut(&key) {
        list.retain(|&t| t != tid);
        if list.is_empty() {
            m.remove(&key);
        }
    }
}

fn map_wake_waiters(map: &spin::Mutex<BTreeMap<u64, Vec<u64>>>, key: u64, all: bool) -> Vec<u64> {
    let mut m = map.lock();
    if all {
        m.remove(&key).unwrap_or_default()
    } else if let Some(list) = m.get_mut(&key) {
        let out = if list.is_empty() { Vec::new() } else { alloc::vec![list.remove(0)] };
        if list.is_empty() {
            m.remove(&key);
        }
        out
    } else {
        Vec::new()
    }
}

fn srw_release_in_kernel(lock_va: u64, shared: bool) -> Vec<u64> {
    let Some(atom) = srw_word(lock_va) else { return Vec::new() };
    if !shared {
        if atom.compare_exchange(SRW_LOCKED, 0, Ordering::Release, Ordering::Relaxed).is_ok() {
            return Vec::new();
        }
    } else {
        let mut cur = atom.load(Ordering::Relaxed);
        while (cur & SRW_WAITERS) == 0 && (cur >> 2) > 0 {
            let next = if (cur >> 2) == 1 { 0 } else { cur - SRW_SHARED_UNIT };
            match atom.compare_exchange_weak(cur, next, Ordering::Release, Ordering::Relaxed) {
                Ok(_) => return Vec::new(),
                Err(observed) => cur = observed,
            }
        }
    }
    srw_release_slow(lock_va, shared)
}
static NEXT_PID: AtomicU64 = AtomicU64::new(100);
static NEXT_TID: AtomicU64 = AtomicU64::new(1000);
static PRIMARY_EXIT_CODE: AtomicU64 = AtomicU64::new(u64::MAX);
static PROCESS_EXITING: AtomicBool = AtomicBool::new(false);
static LIVE_WORKERS: AtomicUsize = AtomicUsize::new(0);
static DISPLAY_MODE_OVERRIDE: AtomicU64 = AtomicU64::new(0);

pub(crate) fn win64_cpu_count() -> usize {
    crate::browser_smp::homes().cpu_count().max(1)
}

fn win64_allowed_mask() -> u64 {
    let cpus = crate::browser_smp::homes().cpu_count().clamp(1, 64);
    let all = if cpus >= 64 { u64::MAX } else { (1u64 << cpus) - 1 };
    // Always keep CPU 0 free for the desktop compositor, input-poll, and
    // remote control so heavy multi-process Win64 workloads (Steam/Chromium/UE5)
    // can never starve window presentation or input handling.
    if cpus > 1 {
        all & !1u64
    } else {
        all
    }
}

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
static PENDING_WORKERS_COUNT: AtomicUsize = AtomicUsize::new(0);
static WIN32_THREAD_PRIORITIES: spin::Mutex<BTreeMap<u64, i32>> = spin::Mutex::new(BTreeMap::new());
static WIN32_THREAD_PRIORITIES_COUNT: AtomicUsize = AtomicUsize::new(0);
static WIN32_AFFINITY_COUNT: AtomicUsize = AtomicUsize::new(0);

pub(crate) fn has_pending_workers() -> bool {
    PENDING_WORKERS_COUNT.load(Ordering::Acquire) != 0
}
static WORKER_HANDLES: spin::Mutex<Vec<(usize, JoinHandle)>> = spin::Mutex::new(Vec::new());
static WORKER_HANDLES_COUNT: AtomicUsize = AtomicUsize::new(0);
static TID_TOKENS: spin::Mutex<BTreeMap<u64, (Arc<WaitToken>, Arc<AtomicU64>, Arc<AtomicBool>)>> =
    spin::Mutex::new(BTreeMap::new());
#[repr(align(64))]
struct TidSlot {
    token: WaitToken,
    epoch: AtomicU64,
    parked: AtomicBool,
}
enum TidWaitRef {
    Fast(&'static TidSlot),
    Slow(Arc<WaitToken>, Arc<AtomicU64>, Arc<AtomicBool>),
}
impl TidWaitRef {
    fn token(&self) -> &WaitToken {
        match self {
            Self::Fast(slot) => &slot.token,
            Self::Slow(tok, _, _) => tok,
        }
    }
    fn epoch(&self) -> &AtomicU64 {
        match self {
            Self::Fast(slot) => &slot.epoch,
            Self::Slow(_, ep, _) => ep,
        }
    }
    fn parked(&self) -> &AtomicBool {
        match self {
            Self::Fast(slot) => &slot.parked,
            Self::Slow(_, _, parked) => parked,
        }
    }
}
const FAST_TID_BASE: u64 = 1000;
const FAST_TID_SLOTS: usize = 4096;
static TID_SLOTS: [spin::Once<TidSlot>; FAST_TID_SLOTS] =
    [const { spin::Once::new() }; FAST_TID_SLOTS];

// Only handle policy lives here. DerpL owns every object, generation and wait.
// Inheritance preserves the guest number while acquiring a distinct PID-local lease.
#[derive(Clone, Copy)]
struct SyncAlias {
    raw: u64,
    identity: u64,
    access: u32,
    kind: u32,
    inherit: bool,
}

struct SyncHandles {
    primary: u32,
    threads: BTreeMap<u64, u32>,
    aliases: BTreeMap<(u32, u64), SyncAlias>,
    names: BTreeMap<String, u64>,
    exits: BTreeMap<u64, u32>,
}

static SYNC_HANDLES: spin::Mutex<SyncHandles> = spin::Mutex::new(SyncHandles {
    primary: 0,
    threads: BTreeMap::new(),
    aliases: BTreeMap::new(),
    names: BTreeMap::new(),
    exits: BTreeMap::new(),
});

const SYNCHRONIZE: u32 = 0x10_0000;
const THREAD_ALL: u32 = 0x1f_ffff;

fn is_sync_handle(h: u64) -> bool {
    h & !0x00ff_fffc == 0x5400_0000
}

fn sync_access(kind: u32, access: u32) -> Result<u32, u32> {
    let modify = if kind == 2 { 1 } else { 2 };
    let all = match kind { 2 => 0x1f_0001, 4 => THREAD_ALL, _ => 0x1f_0003 };
    let mut rights = access & 0x0fff_ffff;
    if access & 0x1000_0000 != 0 { rights |= all; }
    if access & 0x8000_0000 != 0 { rights |= 0x20000 | if kind == 4 { 0x840 } else { 1 }; }
    if access & 0x4000_0000 != 0 { rights |= 0x20000 | modify; }
    if access & 0x2000_0000 != 0 { rights |= SYNCHRONIZE | 0x20000; }
    if rights & !all != 0 { Err(5) } else { Ok(rights) }
}

impl SyncHandles {
    fn alias(&self, pid: u32, h: u64) -> Result<SyncAlias, u32> {
        self.aliases.get(&(pid, h)).copied().ok_or(6)
    }

    fn publish(&mut self, c: core_api::WsCreate, inherit: bool, open: bool) -> Result<(u64, u32), u32> {
        let mut raw = 0;
        let error = if open {
            core_api::ws_open_named(c.pid, c.name, c.kind, c.access, &mut raw)
        } else {
            core_api::ws_create(c, &mut raw)
        };
        if !matches!(error, 0 | 183) { return Err(error); }
        let identity = if c.name != 0 { c.name } else if c.kind == 4 {
            (1 << 62) | c.tid
        } else { (1 << 63) | raw };
        self.aliases.insert((c.pid, raw), SyncAlias { raw, identity, kind: c.kind, access: c.access, inherit });
        Ok((raw, error))
    }

    fn thread(&mut self, pid: u32, tid: u64, access: u32, inherit: bool) -> Result<u64, u32> {
        let c = core_api::WsCreate {
            pid, kind: 4, name: 0, tid, access: sync_access(4, access)?,
            initial: 0, maximum: 0, manual: false,
        };
        self.publish(c, inherit, false).map(|p| p.0)
    }

    fn duplicate(&mut self, src: u32, h: u64, dest: u32, access: Option<u32>, inherit: bool, inherited: bool) -> Result<u64, u32> {
        let original = self.alias(src, h)?;
        let access = sync_access(original.kind, access.unwrap_or(original.access))?;
        let mut raw = 0;
        let error = core_api::ws_duplicate_handle(src, original.raw, dest, access, &mut raw);
        if error != 0 { return Err(error); }
        let handle = if inherited { h } else { raw };
        self.aliases.insert((dest, handle), SyncAlias { raw, access, inherit, ..original });
        Ok(handle)
    }

    fn close(&mut self, pid: u32, h: u64, wakes: &mut core_api::WsWakes) -> Result<(), u32> {
        let alias = self.alias(pid, h)?;
        let error = core_api::ws_close_handle(pid, alias.raw, wakes);
        if error != 0 { return Err(error); }
        self.aliases.remove(&(pid, h));
        Ok(())
    }

    fn retire(&mut self, pid: u32) {
        core_api::ws_retire_process(pid);
        self.aliases.retain(|&(owner, _), _| owner != pid);
        self.threads.retain(|_, owner| *owner != pid);
    }
}

fn inherit_sync(parent: u32, child: u32, list: Option<&[u64]>) -> Result<(), u32> {
    let mut sync = SYNC_HANDLES.lock();
    let handles: Vec<_> = sync.aliases.range((parent, 0)..=(parent, u64::MAX))
        .filter_map(|(&(_, h), a)| (a.inherit && list.is_none_or(|l| l.contains(&h))).then_some(h))
        .collect();
    for h in handles { sync.duplicate(parent, h, child, None, true, true)?; }
    Ok(())
}

fn new_wakes() -> core_api::WsWakes {
    core_api::WsWakes { count: 0, tids: [0; core_api::WS_WAITERS] }
}

fn deliver_wakes(wakes: &core_api::WsWakes) {
    if wakes.count != 0 { wake_tids(&wakes.tids[..wakes.count as usize]); }
}

fn close_sync(pid: u32, h: u64) -> Result<(), u32> {
    let mut wakes = new_wakes();
    let result = SYNC_HANDLES.lock().close(pid, h, &mut wakes);
    deliver_wakes(&wakes);
    result
}

fn complete_sync_thread(tid: u64, code: u32) {
    let mut wakes = new_wakes();
    {
        let mut sync = SYNC_HANDLES.lock();
        sync.threads.remove(&tid);
        core_api::ws_complete_thread(tid, code, &mut wakes);
    }
    deliver_wakes(&wakes);
}

fn reset_sync() {
    loop {
        let tid = SYNC_HANDLES.lock().threads.keys().next().copied();
        let Some(tid) = tid else { break };
        complete_sync_thread(tid, 1);
    }
    let mut sync = SYNC_HANDLES.lock();
    let primary = sync.primary;
    if primary != 0 { sync.retire(primary); }
    while let Some((&(pid, _), _)) = sync.aliases.first_key_value() { sync.retire(pid); }
    sync.primary = 0;
    sync.names.clear();
    sync.exits.clear();
}

// Exit events must outlive the child and its parent until the process broker
// releases its final reference. They are never published as guest handles.
fn private_event(pid: u32) -> Result<u64, u32> {
    let mut raw = 0;
    let error = core_api::ws_create(core_api::WsCreate {
        pid, kind: 1, access: SYNCHRONIZE | 2, name: 0, tid: 0, manual: true, initial: 0, maximum: 0,
    }, &mut raw);
    if error == 0 { Ok(raw) } else { Err(error) }
}

fn process_exit_event() -> Result<u64, u32> {
    let mut sync = SYNC_HANDLES.lock();
    let pid = sync.primary;
    let raw = private_event(pid)?;
    sync.exits.insert(raw, pid);
    Ok(raw)
}

fn close_private(pid: u32, raw: u64) {
    let mut wakes = new_wakes();
    core_api::ws_close_handle(pid, raw, &mut wakes);
    deliver_wakes(&wakes);
}

fn signal_private(pid: u32, raw: u64) -> bool {
    let mut wakes = new_wakes();
    let error = core_api::ws_set_event(pid, raw, &mut wakes);
    deliver_wakes(&wakes);
    error == 0
}

fn signal_exit(event: u64) -> bool {
    let owner = SYNC_HANDLES.lock().exits.get(&event).copied();
    owner.is_some_and(|pid| signal_private(pid, event))
}

fn query_thread(h: u64) -> Result<(u64, u32), u32> {
    let pid = win32_get_current_process_id();
    let raw = SYNC_HANDLES.lock().alias(pid, h)?.raw;
    let (mut tid, mut code) = (0, 0);
    let status = core_api::ws_query_thread(pid, raw, &mut tid, &mut code);
    if status == 0 { Ok((tid, code)) } else { Err(status) }
}

fn resolve_thread_tid_with_access(handle: u64, required_access: u32) -> Result<u64, u32> {
    if handle == u64::MAX - 1 {
        let tid = current_win64_tid(current_teb_any());
        return if tid != 0 { Ok(tid) } else { Err(6) };
    }
    let pid = win32_get_current_process_id();
    let alias = SYNC_HANDLES.lock().alias(pid, handle)?;
    if alias.access & required_access == 0 {
        return Err(5);
    }
    let (mut tid, mut code) = (0u64, 0u32);
    let status = core_api::ws_query_thread(pid, alias.raw, &mut tid, &mut code);
    if status == 0 && tid != 0 {
        Ok(tid)
    } else {
        Err(if status != 0 { status } else { 6 })
    }
}

static VK_CMD_LINE_WIDTH: AtomicUsize = AtomicUsize::new(0);
static VK_CMD_DEPTH_BIAS: AtomicUsize = AtomicUsize::new(0);
static VK_CMD_BLEND_CONSTANTS: AtomicUsize = AtomicUsize::new(0);
static VK_CMD_DEPTH_BOUNDS: AtomicUsize = AtomicUsize::new(0);
static VK_CMD_MIN_SAMPLE_SHADING: AtomicUsize = AtomicUsize::new(0);
static VK_CMD_EXTRA_PRIM_OVEREST: AtomicUsize = AtomicUsize::new(0);
static VK_SET_MEM_PRIORITY: AtomicUsize = AtomicUsize::new(0);
static VK_QUEUE_SUBMIT: AtomicUsize = AtomicUsize::new(0);
static VK_QUEUE_SUBMIT2: AtomicUsize = AtomicUsize::new(0);
static VK_QUEUE_PRESENT_KHR: AtomicUsize = AtomicUsize::new(0);
static VK_QUEUE_WAIT_IDLE: AtomicUsize = AtomicUsize::new(0);
static VK_QUEUE_BIND_SPARSE: AtomicUsize = AtomicUsize::new(0);
static VK_DEVICE_WAIT_IDLE: AtomicUsize = AtomicUsize::new(0);
static VK_QUEUE_LOCKED: AtomicBool = AtomicBool::new(false);
static VK_QUEUE_WAIT_EPOCH: AtomicU64 = AtomicU64::new(0);
static VK_QUEUE_WAIT: spin::Once<aluminos_scheduler::WaitToken> = spin::Once::new();

struct VkQueueGuard;

impl VkQueueGuard {
    fn lock() -> Self {
        if VK_QUEUE_LOCKED
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_ok()
        {
            return Self;
        }
        for _ in 0..32 {
            core::hint::spin_loop();
            if VK_QUEUE_LOCKED
                .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
                .is_ok()
            {
                return Self;
            }
        }
        let tok = VK_QUEUE_WAIT.try_call_once(aluminos_scheduler::WaitToken::new).ok();
        loop {
            let observed = VK_QUEUE_WAIT_EPOCH.load(Ordering::Acquire);
            if VK_QUEUE_LOCKED
                .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
                .is_ok()
            {
                return Self;
            }
            if let (Some(tok), Ok(home)) = (tok, crate::browser_smp::homes().current()) {
                let deadline = HOST_ENV
                    .get()
                    .map(|e| Host::now_ns(e.host).saturating_add(1_000_000));
                let _ = home.wait(tok, deadline, &mut || {
                    VK_QUEUE_LOCKED.load(Ordering::Acquire)
                        && VK_QUEUE_WAIT_EPOCH.load(Ordering::Acquire) == observed
                });
            } else if let Ok(home) = crate::browser_smp::homes().current() {
                home.yield_now();
            } else {
                core::hint::spin_loop();
            }
        }
    }
}

impl Drop for VkQueueGuard {
    fn drop(&mut self) {
        VK_QUEUE_LOCKED.store(false, Ordering::Release);
        VK_QUEUE_WAIT_EPOCH.fetch_add(1, Ordering::Release);
        if let (Some(tok), Ok(home)) = (VK_QUEUE_WAIT.get(), crate::browser_smp::homes().current()) {
            let _ = home.wake(tok, true);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PageSpan {
    start: usize,
    len: usize,
    committed: bool,
    access: ReservationAccess,
    guard: bool,
    // Win32's dynamic-code permission is logical. A physical page is
    // either writable or executable, including during a protection change.
    dynamic_pid: u32,
}

impl PageSpan {
    fn protection(self) -> u32 {
        if self.dynamic_pid == 0 { return win32_from_access(self.access, self.guard); }
        PAGE_EXECUTE_READWRITE | if self.guard { PAGE_GUARD } else { 0 }
    }

    fn end(self) -> usize {
        self.start + self.len
    }

    fn same_state(self, other: Self) -> bool {
        (self.committed, self.access, self.guard, self.dynamic_pid) == (other.committed, other.access, other.guard, other.dynamic_pid)
    }
}

struct PageStateMap {
    spans: Vec<PageSpan>,
    total_pages: usize,
}

impl PageStateMap {
    fn new(total_pages: usize, committed: bool, access: ReservationAccess, guard: bool)
        -> Result<Self, &'static str>
    {
        let mut spans = Vec::new();
        if total_pages != 0 {
            spans.try_reserve_exact(1).map_err(|_| "page-state-allocation-failed")?;
            spans.push(PageSpan { start: 0, len: total_pages, committed, access, guard, dynamic_pid: 0 });
        }
        Ok(Self { spans, total_pages })
    }

    // Callers check the region bounds before looking up an intersecting span.
    fn index(&self, page: usize) -> usize {
        self.spans.partition_point(|span| span.end() <= page)
    }

    fn get(&self, page: usize) -> PageSpan {
        self.spans[self.index(page)]
    }

    #[cfg(test)]
    fn run_len_from(&self, page: usize) -> usize {
        self.get(page).end() - page
    }

    fn intersecting(&self, start: usize, end: usize) -> impl Iterator<Item = &PageSpan> {
        self.spans[self.index(start)..].iter().take_while(move |span| span.start < end)
    }

    // Each replacement can split at two boundaries. Reserve before changing host mappings.
    fn prepare_update(&mut self) -> Result<(), &'static str> {
        self.spans.try_reserve(2).map_err(|_| "page-state-allocation-failed")
    }

    fn split_at(&mut self, page: usize) -> usize {
        let index = self.index(page);
        if let Some(span) = self.spans.get(index).copied().filter(|s| s.start < page) {
            self.spans[index].len = page - span.start;
            self.spans.insert(index + 1, PageSpan { start: page, len: span.end() - page, ..span });
            index + 1
        } else {
            index
        }
    }

    fn set_range(&mut self, start: usize, count: usize, committed: bool, access: ReservationAccess, guard: bool) {
        self.set_protection(start, count, committed, access, guard, 0)
    }

    fn set_protection(&mut self, start: usize, count: usize, committed: bool, access: ReservationAccess, guard: bool, dynamic_pid: u32) {
        if count == 0 { return; }
        let first = self.split_at(start);
        let end = self.split_at(start + count);
        self.spans.drain(first + 1..end);
        self.spans[first] = PageSpan { start, len: count, committed, access, guard, dynamic_pid };
        if first + 1 < self.spans.len() && self.spans[first].same_state(self.spans[first + 1]) {
            let right = self.spans.remove(first + 1);
            self.spans[first].len += right.len;
        }
        if first > 0 && self.spans[first - 1].same_state(self.spans[first]) {
            let right = self.spans.remove(first);
            self.spans[first - 1].len += right.len;
        }
    }
    fn reset_committed_rw(&mut self, committed_pages: usize) {
        self.spans.clear();
        if committed_pages != 0 {
            self.spans.push(PageSpan {
                start: 0,
                len: committed_pages,
                committed: true,
                access: ReservationAccess::ReadWrite,
                guard: false,
                dynamic_pid: 0,
            });
        }
        if committed_pages < self.total_pages {
            self.spans.push(PageSpan {
                start: committed_pages,
                len: self.total_pages - committed_pages,
                committed: false,
                access: ReservationAccess::NoAccess,
                guard: false,
                dynamic_pid: 0,
            });
        }
    }
}

enum VirtualBacking {
    Reservation(OwnedReservation),
    Huge(crate::arch::memory::owned::OwnedMapping),
}

impl VirtualBacking {
    fn address(&self) -> u64 {
        match self {
            Self::Reservation(r) => r.address(),
            Self::Huge(m) => m.address(),
        }
    }
    fn bytes(&self) -> u64 {
        match self {
            Self::Reservation(r) => r.bytes(),
            Self::Huge(m) => m.bytes(),
        }
    }
    fn release(self, host: &BootstrapHost) -> bool {
        match self {
            Self::Reservation(r) => {
                if let Ok(retired) = host.retire_reserved(r) {
                    retired.release();
                    true
                } else {
                    false
                }
            }
            Self::Huge(m) => host.unmap_owned(m).is_ok(),
        }
    }
}

struct VirtualRegion {
    backing: VirtualBacking,
    allocation_protect: u32,
    pages: PageStateMap,
    dirty_bytes: u64,
    all_backed: bool,
    rw_only: bool,
    lazy_chunks: Option<Vec<u64>>,
}

const LAZY_CHUNK_PAGES: usize = 512; // 2 MiB demand-zero fault granularity (huge-page eligible)
const LAZY_CHUNK_BYTES: u64 = (LAZY_CHUNK_PAGES as u64) * PAGE_BYTES;
static LAZY_REGIONS_COUNT: AtomicUsize = AtomicUsize::new(0);
static LAZY_RANGE_MIN: AtomicU64 = AtomicU64::new(u64::MAX);
static LAZY_RANGE_MAX: AtomicU64 = AtomicU64::new(0);

#[inline]
fn record_lazy_region_bounds(base: u64, len: u64) {
    LAZY_RANGE_MIN.fetch_min(base, Ordering::Release);
    LAZY_RANGE_MAX.fetch_max(base.saturating_add(len), Ordering::Release);
}

#[inline]
fn reset_lazy_region_bounds() {
    LAZY_RANGE_MIN.store(u64::MAX, Ordering::Release);
    LAZY_RANGE_MAX.store(0, Ordering::Release);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LazyCommit {
    NewlyCommitted,
    AlreadyCommitted,
    Failed,
}

fn commit_lazy_chunk(
    env: &HostEnv,
    region: &mut VirtualRegion,
    chunk_idx: usize,
    allow_huge: bool,
) -> LazyCommit {
    let Some(bits) = region.lazy_chunks.as_mut() else {
        return LazyCommit::Failed;
    };
    let word = chunk_idx / 64;
    let mask = 1u64 << (chunk_idx % 64);
    if word >= bits.len() {
        return LazyCommit::Failed;
    }
    if (bits[word] & mask) != 0 {
        return LazyCommit::AlreadyCommitted;
    }
    let start_page = chunk_idx * LAZY_CHUNK_PAGES;
    let total_pages = region.pages.total_pages;
    if start_page >= total_pages {
        return LazyCommit::Failed;
    }
    let count = LAZY_CHUNK_PAGES.min(total_pages - start_page);
    if let VirtualBacking::Reservation(ref mut res) = region.backing {
        let start_off = (start_page as u64) * PAGE_BYTES;
        if allow_huge
            && count == HUGEPAGE_PAGES as usize
            && (res.address() + start_off) % HUGEPAGE_BYTES == 0
        {
            if let Ok(backing) = env.frames.allocate(HUGEPAGE_PAGES, HUGEPAGE_PAGES) {
                if env.host.commit_owned_huge(res, start_off, backing).is_ok() {
                    bits[word] |= mask;
                    return LazyCommit::NewlyCommitted;
                }
            }
        }
        let mut done = 0usize;
        while done < count {
            let off = ((start_page + done) as u64) * PAGE_BYTES;
            let Ok(n) = commit_base_chunk(env, res, off, count - done) else {
                if done > 0 {
                    if let Ok(retired) = env.host.decommit_owned(
                        res,
                        start_off,
                        (done as u64) * PAGE_BYTES,
                    ) {
                        retired.release();
                    }
                }
                return LazyCommit::Failed;
            };
            done += n;
        }
        bits[word] |= mask;
        LazyCommit::NewlyCommitted
    } else {
        LazyCommit::Failed
    }
}

fn ensure_lazy_range_committed(env: &HostEnv, addr: u64, len: u64) -> bool {
    if len == 0 || LAZY_REGIONS_COUNT.load(Ordering::Acquire) == 0 {
        return true;
    }
    let Some(end) = addr.checked_add(len) else { return false };
    if end <= LAZY_RANGE_MIN.load(Ordering::Acquire)
        || addr >= LAZY_RANGE_MAX.load(Ordering::Acquire)
    {
        return true;
    }
    let mut guard = ACTIVE.lock();
    let Some(p) = guard.as_mut() else { return true };
    for region in &mut p.regions {
        if region.lazy_chunks.is_none() {
            continue;
        }
        let rbase = region.base();
        let rend = rbase.saturating_add(region.len());
        if end <= rbase || addr >= rend {
            continue;
        }
        let lo = addr.max(rbase) - rbase;
        let hi = end.min(rend) - rbase;
        let first_chunk = (lo / LAZY_CHUNK_BYTES) as usize;
        let last_chunk = (hi.div_ceil(LAZY_CHUNK_BYTES)) as usize;
        for c in first_chunk..last_chunk {
            if commit_lazy_chunk(env, region, c, true) == LazyCommit::Failed {
                return false;
            }
        }
    }
    true
}

impl VirtualRegion {
    fn base(&self) -> u64 {
        self.backing.address()
    }
    fn len(&self) -> u64 {
        self.backing.bytes()
    }
    fn contains(&self, addr: u64) -> bool {
        addr >= self.base() && addr < self.base().saturating_add(self.len())
    }
}

const WIN32_HEAP_MMAP_THRESHOLD: usize = 256 * 1024;
const FAST_HEAP_MAGIC: u64 = 0xA105_4845_4150_1616;

#[repr(C, align(16))]
struct FastHeapHeader {
    magic: u64,
    size: usize,
}

const HEAP_LARGE_SHARDS_LEN: usize = 32;
static HEAP_LARGE: [AlignedSpinMutex<BTreeMap<u64, HeapBlock>>; HEAP_LARGE_SHARDS_LEN] =
    [const { AlignedSpinMutex::new(BTreeMap::new()) }; HEAP_LARGE_SHARDS_LEN];
static HEAP_LARGE_COUNT: AtomicUsize = AtomicUsize::new(0);
const HEAP_LARGE_CACHE_MAX_BYTES: usize = 1536 * 1024 * 1024;
const HEAP_LARGE_CACHE_MAX_BLOCK: usize = 256 * 1024 * 1024;
const HEAP_LARGE_CPU_MAX_BYTES: usize = 64 * 1024 * 1024;
const HEAP_LARGE_CPU_MAX_BLOCK: usize = 16 * 1024 * 1024;
static HEAP_LARGE_CPU_CACHE: [AlignedSpinMutex<(Vec<HeapBlock>, usize)>; 64] =
    [const { AlignedSpinMutex::new((Vec::new(), 0)) }; 64];
static HEAP_LARGE_CACHE: spin::Mutex<(Vec<HeapBlock>, usize)> = spin::Mutex::new((Vec::new(), 0));
const VA_CACHE_SMALL_MAX_BYTES: usize = 256 * 1024 * 1024;
const VA_CACHE_HUGE_MAX_BYTES: usize = 8192 * 1024 * 1024;
const VA_CACHE_MAX_REGION: u64 = 256 * 1024 * 1024;
/// VirtualAlloc regions > VA_CACHE_MAX_REGION (256 MiB) use demand-zero lazy
/// 2 MiB commits so giant sparsely-touched virtual arenas never pay eager
/// allocation or eager zeroing while <=256 MiB regions stay in `va_cache_huge`
/// with zero page faults and zero eviction shootdowns.
const VA_LAZY_THRESHOLD: u64 = 16 * 1024 * 1024;
const VA_CACHE_LAZY_MAX_REGIONS: usize = 16;
const VA_CACHE_LAZY_MAX_COMMITTED_BYTES: usize = 512 * 1024 * 1024;

#[inline]
fn heap_large_shard(addr: u64) -> usize {
    ((addr >> 21) as usize) & (HEAP_LARGE_SHARDS_LEN - 1)
}

#[inline]
fn lazy_committed_bytes(bits: &[u64]) -> usize {
    bits.iter().map(|w| w.count_ones() as usize).sum::<usize>() * (LAZY_CHUNK_BYTES as usize)
}

fn zero_lazy_committed_chunks(base: u64, region_len: u64, bits: &[u64]) -> u64 {
    let mut zeroed = 0u64;
    for (word_idx, &word) in bits.iter().enumerate() {
        let mut w = word;
        while w != 0 {
            let bit = w.trailing_zeros() as usize;
            w &= w - 1;
            let chunk_idx = word_idx * 64 + bit;
            let off = (chunk_idx as u64).saturating_mul(LAZY_CHUNK_BYTES);
            if off < region_len {
                let len = (region_len - off).min(LAZY_CHUNK_BYTES);
                zero_raw_bytes(base + off, len as usize);
                zeroed = zeroed.saturating_add(len);
            }
        }
    }
    zeroed
}

fn va_bucket_bytes(aligned: u64) -> Option<u64> {
    if aligned > crate::win64_va_slab::MAX_VA_SLAB_BYTES {
        // Round > 512 KiB allocations to 2 MiB multiples (instead of power-of-two)
        // so every large RW allocation uses native 2 MiB huge pages with minimal waste.
        aligned.checked_next_multiple_of(HUGEPAGE_BYTES)
    } else {
        aligned.max(64 * 1024).checked_next_power_of_two()
    }
}

/// Select the best-fit cached block (LIFO tie-breaking for hot L3/TLB reuse)
/// whose capacity is at least `want` and at most `want + max(want / 2, 2 MiB)`.
fn best_fit_cache_pos<T, F: Fn(&T) -> u64>(cache: &[T], want: u64, cap_of: F) -> Option<usize> {
    let max_cap = want.saturating_add((want / 2).max(HUGEPAGE_BYTES));
    let mut best: Option<(usize, u64)> = None;
    for (idx, item) in cache.iter().enumerate().rev() {
        let cap = cap_of(item);
        if cap == want {
            return Some(idx);
        }
        if cap > want && cap <= max_cap {
            if best.is_none_or(|(_, best_cap)| cap < best_cap) {
                best = Some((idx, cap));
            }
        }
    }
    best.map(|(idx, _)| idx)
}

/// Prefer already-scrubbed (`dirty_bytes == 0`) regions in `va_cache_huge` so
/// `VirtualAlloc` hits avoid synchronous zeroing on the calling thread; fall
/// back to the tightest dirty region when no pre-scrubbed region fits.
fn best_fit_clean_first_cache_pos(cache: &[VirtualRegion], want: u64) -> Option<usize> {
    let max_cap = want.saturating_add((want / 2).max(HUGEPAGE_BYTES));
    let mut best_clean: Option<(usize, u64)> = None;
    let mut best_dirty: Option<(usize, u64)> = None;
    for (idx, item) in cache.iter().enumerate().rev() {
        let cap = item.len();
        if cap < want || cap > max_cap {
            continue;
        }
        if item.dirty_bytes == 0 {
            if cap == want {
                return Some(idx);
            }
            if best_clean.is_none_or(|(_, best_cap)| cap < best_cap) {
                best_clean = Some((idx, cap));
            }
        } else if best_dirty.is_none_or(|(_, best_cap)| cap < best_cap) {
            best_dirty = Some((idx, cap));
        }
    }
    best_clean.or(best_dirty).map(|(idx, _)| idx)
}
#[repr(align(64))]
struct AlignedAtomicUsize(AtomicUsize);
impl AlignedAtomicUsize {
    const fn new(v: usize) -> Self {
        Self(AtomicUsize::new(v))
    }
}
static ADDR_WAITERS: [AlignedAtomicUsize; SYNC_WAIT_SHARDS] =
    [const { AlignedAtomicUsize::new(0) }; SYNC_WAIT_SHARDS];
static CV_WAITERS_UNALIGNED: AtomicUsize = AtomicUsize::new(0);
static INIT_ONCE_WAITERS: AtomicUsize = AtomicUsize::new(0);
static VA_CACHE_SCRUB_IN_FLIGHT: AtomicBool = AtomicBool::new(false);
static VA_CACHE_SCRUB_CPU: AtomicUsize = AtomicUsize::new(usize::MAX);
static VA_CACHE_SCRUB_WAKE: AtomicBool = AtomicBool::new(false);

#[inline]
fn zero_raw_bytes(addr: u64, len: usize) {
    if addr != 0 && len != 0 {
        unsafe {
            #[cfg(not(test))]
            crate::native_memory_copy::aluminos_x86_zero_streaming(addr as *mut u8, len);
            #[cfg(test)]
            ptr::write_bytes(addr as *mut u8, 0, len);
        }
    }
}

static WIN64_RECLAIMING: AtomicBool = AtomicBool::new(false);

/// Dynamic memory-pressure check matching `linux_runtime`: keep freed Win64
/// VA / large-heap blocks cached only while physical free RAM stays above a
/// 25% low watermark.
#[inline]
fn va_cache_has_headroom(env: &HostEnv, extra_bytes: u64) -> bool {
    let (total, free) = env.frames.memory_budget();
    let low_watermark = total / 4;
    free.saturating_sub(extra_bytes) > low_watermark
}

/// Non-blocking shrinker invoked under physical frame pressure (`VirtualAlloc`,
/// `HeapAlloc`, PE commit, or native thread stack allocation). Uses `try_lock`
/// everywhere so callers holding any Win64 or scheduler lock can never deadlock.
pub(crate) fn reclaim_memory_on_pressure() -> u64 {
    let Some(env) = HOST_ENV.get() else {
        return 0;
    };
    if WIN64_RECLAIMING.swap(true, Ordering::AcqRel) {
        return 0;
    }
    let mut reclaimed = 0u64;
    Frames::drain_prezero_pool();
    crate::win64_page_cache::clear_clean_cache();
    reclaimed = reclaimed.saturating_add(crate::file_cache::reclaim_clean_pages(usize::MAX) as u64);
    reclaimed = reclaimed.saturating_add((crate::folio_pool::try_drain() as u64).saturating_mul(PAGE_BYTES));
    crate::personality_threads::flush_recycled_stacks(env.host);

    for cpu_cache in &HEAP_LARGE_CPU_CACHE {
        let drained = if let Some(mut cache) = cpu_cache.0.try_lock() {
            let bytes = cache.1 as u64;
            cache.1 = 0;
            reclaimed = reclaimed.saturating_add(bytes);
            core::mem::take(&mut cache.0)
        } else {
            Vec::new()
        };
        for block in drained {
            block.release(env.host);
        }
    }
    let cached_large = if let Some(mut cache) = HEAP_LARGE_CACHE.try_lock() {
        let bytes = cache.1 as u64;
        cache.1 = 0;
        reclaimed = reclaimed.saturating_add(bytes);
        core::mem::take(&mut cache.0)
    } else {
        Vec::new()
    };
    for block in cached_large {
        block.release(env.host);
    }

    let (small, huge, lazy) = if let Some(mut guard) = ACTIVE.try_lock() {
        if let Some(proc_state) = guard.as_mut() {
            reclaimed = reclaimed
                .saturating_add(proc_state.va_cache_small_bytes as u64)
                .saturating_add(proc_state.va_cache_huge_bytes as u64)
                .saturating_add(proc_state.va_cache_lazy_committed_bytes as u64);
            proc_state.va_cache_small_bytes = 0;
            proc_state.va_cache_huge_bytes = 0;
            proc_state.va_cache_lazy_committed_bytes = 0;
            (
                core::mem::take(&mut proc_state.va_cache_small),
                core::mem::take(&mut proc_state.va_cache_huge),
                core::mem::take(&mut proc_state.va_cache_lazy),
            )
        } else {
            (Vec::new(), Vec::new(), Vec::new())
        }
    } else {
        (Vec::new(), Vec::new(), Vec::new())
    };
    for region in small {
        region.backing.release(env.host);
    }
    for region in huge {
        region.backing.release(env.host);
    }
    for region in lazy {
        region.backing.release(env.host);
    }
    if let Ok(flushed) = env.host.flush_deferred_retires() {
        for r in flushed {
            reclaimed = reclaimed.saturating_add(PAGE_BYTES);
            r.release();
        }
    }
    WIN64_RECLAIMING.store(false, Ordering::Release);
    reclaimed
}

/// Allocate a 2 MiB-aligned `OwnedReservation` backed by native 2 MiB PDEs,
/// popping each 2 MiB chunk from `PREZERO_2M_POOL` (fast pre-zeroed frames)
/// instead of requiring large contiguous physical runs or hot-core zeroing.
fn alloc_huge_reservation(env: &HostEnv, huge_bytes: u64) -> Option<OwnedReservation> {
    if huge_bytes == 0 || (huge_bytes % HUGEPAGE_BYTES) != 0 {
        return None;
    }
    let align = if huge_bytes >= 4 * 1024 * 1024 {
        4 * 1024 * 1024
    } else {
        HUGEPAGE_BYTES
    };
    let mut res = env.host.reserve_owned(huge_bytes, align).ok()?;
    let mut off = 0u64;
    let mut reclaimed_once = false;
    while off < huge_bytes {
        let phys = match env.frames.allocate(HUGEPAGE_PAGES, HUGEPAGE_PAGES) {
            Ok(phys) => phys,
            Err(_) if !reclaimed_once => {
                reclaimed_once = true;
                let _ = reclaim_memory_on_pressure();
                let Ok(phys) = env.frames.allocate(HUGEPAGE_PAGES, HUGEPAGE_PAGES) else {
                    if let Ok(retired) = env.host.retire_reserved(res) {
                        retired.release();
                    }
                    return None;
                };
                phys
            }
            Err(_) => {
                if let Ok(retired) = env.host.retire_reserved(res) {
                    retired.release();
                }
                return None;
            }
        };
        if env.host.commit_owned_huge(&mut res, off, phys).is_err() {
            if let Ok(retired) = env.host.retire_reserved(res) {
                retired.release();
            }
            return None;
        }
        off += HUGEPAGE_BYTES;
    }
    Some(res)
}

/// Returns `true` while a Win64 process is actively executing.
pub(crate) fn is_running() -> bool {
    LAUNCH_RUNNING.load(Ordering::Relaxed)
}

/// Designated idle VA-scrubber CPU (`cpus - 2` on 6+ CPU systems so it sits on
/// LP-E #0, avoiding both `io_service_home` / `ext4_owner` on `cpus - 3` and
/// `net_cpu` / `remote_control` on `cpus - 1`).
pub(crate) fn va_cache_scrub_cpu(cpus: usize) -> usize {
    if cpus >= 6 {
        cpus - 2
    } else {
        cpus.saturating_sub(1)
    }
}

pub(crate) fn take_va_cache_scrub_wake() -> bool {
    VA_CACHE_SCRUB_WAKE.swap(false, Ordering::AcqRel)
}

#[inline]
fn notify_va_cache_scrubber() {
    VA_CACHE_SCRUB_WAKE.store(true, Ordering::Release);
    #[cfg(not(test))]
    {
        if crate::arch::smp::active_compute_cpu_count() <= 1 {
            let scrub_cpu = VA_CACHE_SCRUB_CPU.load(Ordering::Acquire);
            if scrub_cpu != usize::MAX && crate::smp_runtime::admitted() {
                crate::smp_runtime::notify_home(scrub_cpu);
            }
        }
    }
}

/// Background Zero-Page Daemon for cached huge and lazy `VirtualAlloc` regions.
/// Runs on the designated idle LP-E scrubber CPU (`cpus - 2`, zero L3 cache,
/// separate power island) when at most one L3-backed compute core is active
/// (`active_compute_cpu_count() <= 1`), scrubbing freed regions with
/// non-temporal streaming stores (`movntiq`, zero L3 cache pollution) and
/// immediately yielding whenever multi-core compute runs (`active > 1`) or
/// peer work arrives on the scrubber CPU.
pub(crate) fn try_background_scrub_va_cache(cpu: usize, cpus: usize) -> bool {
    if cpus < 4 || cpu != va_cache_scrub_cpu(cpus) {
        return false;
    }
    VA_CACHE_SCRUB_CPU.store(cpu, Ordering::Release);
    if !LAUNCH_RUNNING.load(Ordering::Acquire) || PROCESS_EXITING.load(Ordering::Acquire) {
        VA_CACHE_SCRUB_WAKE.store(false, Ordering::Release);
        return false;
    }
    if crate::arch::smp::active_compute_cpu_count() > 1
        || crate::smp_runtime::has_pending_external(cpu)
    {
        VA_CACHE_SCRUB_WAKE.store(true, Ordering::Release);
        return false;
    }
    if VA_CACHE_SCRUB_IN_FLIGHT.swap(true, Ordering::AcqRel) {
        return false;
    }
    enum ScrubTarget {
        Huge(VirtualRegion),
        Lazy(VirtualRegion, usize),
    }
    let popped = {
        let Some(mut lock) = ACTIVE.try_lock() else {
            VA_CACHE_SCRUB_IN_FLIGHT.store(false, Ordering::Release);
            return false;
        };
        if let Some(proc_state) = lock.as_mut() {
            if let Some(pos) = proc_state.va_cache_lazy.iter().rposition(|r| r.dirty_bytes > 0) {
                let region = proc_state.va_cache_lazy.swap_remove(pos);
                let committed = region
                    .lazy_chunks
                    .as_deref()
                    .map_or(0, lazy_committed_bytes);
                proc_state.va_cache_lazy_committed_bytes = proc_state
                    .va_cache_lazy_committed_bytes
                    .saturating_sub(committed);
                Some(ScrubTarget::Lazy(region, committed))
            } else if let Some(pos) = proc_state.va_cache_huge.iter().rposition(|r| r.dirty_bytes > 0) {
                let region = proc_state.va_cache_huge.swap_remove(pos);
                proc_state.va_cache_huge_bytes =
                    proc_state.va_cache_huge_bytes.saturating_sub(region.len() as usize);
                Some(ScrubTarget::Huge(region))
            } else {
                VA_CACHE_SCRUB_WAKE.store(false, Ordering::Release);
                None
            }
        } else {
            VA_CACHE_SCRUB_WAKE.store(false, Ordering::Release);
            None
        }
    };
    let Some(target) = popped else {
        VA_CACHE_SCRUB_IN_FLIGHT.store(false, Ordering::Release);
        return false;
    };
    let mut aborted = false;
    let mut preempted = false;
    match target {
        ScrubTarget::Huge(mut region) => {
            // Scrub at most one 2 MiB chunk per idle-loop turn and shrink
            // `dirty_bytes` incrementally so partial scrubs make forward
            // progress without ever delaying peer services or IRQs.
            let total = region.dirty_bytes.min(region.len());
            if total > 0 {
                if PROCESS_EXITING.load(Ordering::Acquire) {
                    aborted = true;
                } else if crate::arch::smp::active_compute_cpu_count() > 1
                    || crate::smp_runtime::has_pending_external(cpu)
                {
                    preempted = true;
                } else {
                    let chunk = total.min(HUGEPAGE_BYTES) as usize;
                    let off = total - chunk as u64;
                    zero_raw_bytes(region.base() + off, chunk);
                    region.dirty_bytes = off;
                }
            }
            if !aborted && !PROCESS_EXITING.load(Ordering::Acquire) {
                let mut lock = ACTIVE.lock();
                if let Some(proc_state) = lock.as_mut() {
                    let still_dirty = region.dirty_bytes > 0;
                    proc_state.va_cache_huge_bytes =
                        proc_state.va_cache_huge_bytes.saturating_add(region.len() as usize);
                    proc_state.va_cache_huge.push(region);
                    if preempted || still_dirty {
                        VA_CACHE_SCRUB_WAKE.store(true, Ordering::Release);
                    }
                } else if let Some(env) = HOST_ENV.get() {
                    drop(lock);
                    region.backing.release(env.host);
                }
            } else if let Some(env) = HOST_ENV.get() {
                region.backing.release(env.host);
            }
        }
        ScrubTarget::Lazy(mut region, committed) => {
            let base = region.base();
            let rlen = region.len();
            if let Some(bits) = region.lazy_chunks.as_deref() {
                'outer: for (word_idx, &word) in bits.iter().enumerate() {
                    let mut w = word;
                    while w != 0 {
                        if PROCESS_EXITING.load(Ordering::Acquire) {
                            aborted = true;
                            break 'outer;
                        }
                        if crate::arch::smp::active_compute_cpu_count() > 1
                            || crate::smp_runtime::has_pending_external(cpu)
                        {
                            preempted = true;
                            break 'outer;
                        }
                        let bit = w.trailing_zeros() as usize;
                        w &= w - 1;
                        let chunk_idx = word_idx * 64 + bit;
                        let off = (chunk_idx as u64).saturating_mul(LAZY_CHUNK_BYTES);
                        if off < rlen {
                            let len = (rlen - off).min(LAZY_CHUNK_BYTES);
                            zero_raw_bytes(base + off, len as usize);
                        }
                    }
                }
            }
            if !aborted && !preempted {
                region.dirty_bytes = 0;
            }
            if !aborted && !PROCESS_EXITING.load(Ordering::Acquire) {
                let mut lock = ACTIVE.lock();
                if let Some(proc_state) = lock.as_mut() {
                    proc_state.va_cache_lazy_committed_bytes = proc_state
                        .va_cache_lazy_committed_bytes
                        .saturating_add(committed);
                    proc_state.va_cache_lazy.push(region);
                    if preempted {
                        VA_CACHE_SCRUB_WAKE.store(true, Ordering::Release);
                    }
                } else if let Some(env) = HOST_ENV.get() {
                    drop(lock);
                    region.backing.release(env.host);
                }
            } else if let Some(env) = HOST_ENV.get() {
                region.backing.release(env.host);
            }
        }
    }
    VA_CACHE_SCRUB_IN_FLIGHT.store(false, Ordering::Release);
    !aborted && !preempted
}

enum HeapBacking {
    Mapped(OwnedReservation),
    Huge(crate::arch::memory::owned::OwnedMapping),
    Slab,
}

struct HeapBlock {
    ptr: u64,
    size: usize,
    capacity: usize,
    backing: HeapBacking,
}

impl HeapBlock {
    fn release(self, host: &BootstrapHost) {
        match self.backing {
            HeapBacking::Mapped(res) => {
                if let Ok(retired) = host.retire_reserved(res) {
                    retired.release();
                }
            }
            HeapBacking::Huge(mapping) => {
                let _ = host.unmap_owned(mapping);
            }
            HeapBacking::Slab => {
                let _ = crate::win64_va_slab::heap_release(self.ptr);
            }
        }
    }
}

#[derive(Clone, Copy)]
struct LoaderContext {
    pid: u64,
    // A child's imports are relocated by its creator. Only the child's
    // initial thread may run their process-attach callbacks.
    teb: Option<u64>,
}

impl LoaderContext {
    fn current(teb: u64) -> Self {
        let teb = if teb != 0 { teb } else { current_teb_any() };
        Self { pid: read_teb_u64(teb, 0x40), teb: (teb != 0).then_some(teb) }
    }
}

struct LoadedModule {
    pid: u64,
    name: String,
    full_path: String,
    base: u64,
    end: u64,
    entry: u64,
    pdata_rva: u32,
    pdata_size: u32,
    attached: bool,
    exports: Option<ExportDirectory>,
}

#[derive(Clone)]
struct ModuleTlsTemplate {
    pid: u64,
    slot: usize,
    load_base: u64,
    raw: Vec<u8>,
    zero_fill: usize,
    callbacks: Vec<u64>,
}

const EXT4_HEAP_LIMIT: usize = 64 * 1024;
const MAX_FILE_BYTES: usize = 1024 * 1024 * 1024;
const MAX_FILE_MAPPING_BYTES: u64 = 1u64 << 40; // 1 TiB disk-backed file mapping ceiling
const EXT4_READ_CHUNK: usize = 1024 * 1024;

enum Ext4FileBuf {
    Heap(Vec<u8>),
    Mapped {
        host: &'static BootstrapHost,
        reservation: Option<OwnedReservation>,
        bytes: &'static mut [u8],
    },
}

impl Ext4FileBuf {
    fn zeroed(len: usize) -> Result<Self, &'static str> {
        if len > MAX_FILE_BYTES {
            return Err("pe-too-large");
        }
        let use_mapped = len > EXT4_HEAP_LIMIT;
        if !use_mapped {
            let mut bytes = Vec::new();
            if bytes.try_reserve_exact(len).is_ok() {
                bytes.resize(len, 0);
                return Ok(Self::Heap(bytes));
            }
        }
        if let Some(env) = HOST_ENV.get() {
            let pages = len.max(1).div_ceil(PAGE_BYTES as usize);
            let total_bytes = (pages as u64) * PAGE_BYTES;
            let (reservation, already_committed) = if total_bytes >= HUGEPAGE_BYTES
                && let Some(huge_bytes) = total_bytes.checked_next_multiple_of(HUGEPAGE_BYTES)
                && let Some(owner) = alloc_huge_reservation(env, huge_bytes)
            {
                (owner, true)
            } else {
                let res = match env.host.reserve_owned(total_bytes, PAGE_BYTES) {
                    Ok(res) => res,
                    Err(_) => {
                        let _ = reclaim_memory_on_pressure();
                        env.host
                            .reserve_owned(total_bytes, PAGE_BYTES)
                            .map_err(|_| "reserve-file-buffer-failed")?
                    }
                };
                (res, false)
            };
            // Install the owner before committing so Drop retires partial backing on error.
            let mut buffer = Self::Mapped {
                host: env.host,
                reservation: Some(reservation),
                bytes: &mut [],
            };
            if let Self::Mapped { reservation: Some(owner), bytes, .. } = &mut buffer {
                if !already_committed {
                    commit_pe_backing(env, owner, pages)?;
                }
                // SAFETY: all pages are now zeroed, writable and exclusively owned.
                // The slice is only reborrowed through buffer and cleared before retirement.
                *bytes = unsafe { core::slice::from_raw_parts_mut(owner.address() as *mut u8, len) };
            }
            return Ok(buffer);
        }
        Err("pe-buffer-alloc-failed")
    }
}

impl core::ops::Deref for Ext4FileBuf {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        match self {
            Self::Heap(bytes) => bytes,
            Self::Mapped { bytes, .. } => bytes,
        }
    }
}

impl core::ops::DerefMut for Ext4FileBuf {
    fn deref_mut(&mut self) -> &mut [u8] {
        match self {
            Self::Heap(bytes) => bytes,
            Self::Mapped { bytes, .. } => bytes,
        }
    }
}

impl Drop for Ext4FileBuf {
    fn drop(&mut self) {
        if let Self::Mapped { host, reservation, bytes } = self {
            *bytes = &mut [];
            if let Some(owner) = reservation.take() {
                match host.retire_reserved(owner) {
                    Ok(retired) => retired.release(),
                    Err(err) => crate::application_runtime::log_line(format_args!(
                        "AluminOS: win64-filebuf-retire-error err={err:?}"
                    )),
                }
            }
        }
    }
}

enum ReadFileBytes {
    Cached(Arc<Vec<u8>>),
    Owned(Ext4FileBuf),
}

impl core::ops::Deref for ReadFileBytes {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        match self {
            Self::Cached(bytes) => bytes,
            Self::Owned(buf) => buf,
        }
    }
}

mod section;

#[derive(Clone)]
enum MappingData {
    Anonymous(Arc<section::Section>),
    ReadOnly {
        bytes: Arc<Vec<u8>>,
        len: usize,
    },
    Writable(Arc<spin::Mutex<Ext4FileBuf>>),
    /// Lazy disk-backed mapping for large files (> CLEAN_FILE_MAX_BYTES up to 1 TiB).
    /// `CreateFileMapping` returns in O(1) with 0 RAM; `MapViewOfFile` materializes
    /// only the requested `[offset .. offset + view_len]` window from cache / ext4.
    FileBacked {
        path: Arc<str>,
        inode: u32,
        file_size: u64,
        max_size: u64,
        readonly: bool,
    },
}

impl MappingData {
    fn len(&self) -> usize {
        match self {
            Self::Anonymous(section) => section.len,
            Self::ReadOnly { len, .. } => *len,
            Self::Writable(buf) => buf.lock().len(),
            Self::FileBacked { max_size, .. } => (*max_size).min(usize::MAX as u64) as usize,
        }
    }
}

#[derive(Clone)]
struct MappedViewBacking {
    path: Arc<str>,
    file_offset: u64,
    buf_offset: usize,
    view_len: usize,
    file_size: u64,
}

#[derive(Clone)]
struct FileMappingObj {
    grant: MappingGrant,
    name: Option<String>,
    data: MappingData,
    /// Backing normalized ext4 path + initial file size for shared writable file mappings.
    writable_backing: Option<(Arc<str>, u64)>,
}

#[repr(align(64))]
struct AlignedSpinMutex<T>(spin::Mutex<T>);

impl<T> AlignedSpinMutex<T> {
    const fn new(val: T) -> Self {
        Self(spin::Mutex::new(val))
    }

    #[inline]
    fn lock(&self) -> spin::MutexGuard<'_, T> {
        self.0.lock()
    }
}

const FAST_FILE_BASE: u64 = 0x1000_0000;
const FAST_FILE_LIMIT: u64 = 0x2000_0000;
const FAST_FILE_SHARDS_LEN: usize = 64;

struct WinFileState {
    path: Arc<str>,
    inode: u32,
    offset: u64,
    is_dir: bool,
    size: u64,
    delete_on_close: bool,
    has_open_read_file: bool,
    disk_reads: u32,
    open_handles: AtomicU32,
    ram_data: Option<Vec<u8>>,
    cached_clean: Option<(Arc<Vec<u8>>, u64)>,
    cached_folio: Option<(u64, u64, crate::file_cache::FolioBytes)>,
}

impl WinFileState {
    #[inline]
    fn is_ram_backed(&self) -> bool {
        self.ram_data.is_some()
    }

    fn ram_read(&self, offset: u64, dst: &mut [u8]) -> Option<usize> {
        let data = self.ram_data.as_ref()?;
        let start = usize::try_from(offset).ok()?;
        if start >= data.len() || dst.is_empty() {
            return Some(0);
        }
        let avail = (data.len() - start).min(dst.len());
        dst[..avail].copy_from_slice(&data[start..start + avail]);
        Some(avail)
    }

    fn ram_write(&mut self, offset: u64, src: &[u8]) -> Option<usize> {
        let data = self.ram_data.as_mut()?;
        let start = usize::try_from(offset).ok()?;
        let end = start.checked_add(src.len())?;
        if end > data.len() {
            data.try_reserve(end - data.len()).ok()?;
            data.resize(end, 0);
        }
        data[start..end].copy_from_slice(src);
        self.size = data.len() as u64;
        Some(src.len())
    }

    fn ram_truncate(&mut self, new_size: u64) -> bool {
        let Some(data) = self.ram_data.as_mut() else {
            return false;
        };
        let Ok(target) = usize::try_from(new_size) else {
            return false;
        };
        if target > data.len() && data.try_reserve(target - data.len()).is_err() {
            return false;
        }
        data.resize(target, 0);
        self.size = new_size;
        true
    }
}

#[derive(Clone)]
struct WinFileHandle {
    state: Arc<spin::Mutex<WinFileState>>,
    grant: FileGrant,
}

static NEXT_FAST_FILE_HANDLE: AtomicU64 = AtomicU64::new(FAST_FILE_BASE);
static FAST_FILE_SHARDS: [AlignedSpinMutex<BTreeMap<u64, WinFileHandle>>; FAST_FILE_SHARDS_LEN] =
    [const { AlignedSpinMutex::new(BTreeMap::new()) }; FAST_FILE_SHARDS_LEN];

#[inline]
fn is_fast_file_handle(handle: u64) -> bool {
    (FAST_FILE_BASE..FAST_FILE_LIMIT).contains(&handle)
}

#[inline]
fn fast_file_shard(handle: u64) -> usize {
    ((handle >> 2) as usize) & (FAST_FILE_SHARDS_LEN - 1)
}

fn alloc_fast_file_handle() -> Option<u64> {
    let h = NEXT_FAST_FILE_HANDLE.fetch_add(4, Ordering::Relaxed);
    if is_fast_file_handle(h) {
        Some(h)
    } else {
        None
    }
}

fn fast_file_insert(grant: FileGrant, state: WinFileState) -> Option<u64> {
    let handle = alloc_fast_file_handle()?;
    FAST_FILE_SHARDS[fast_file_shard(handle)]
        .lock()
        .insert(handle, WinFileHandle { state: Arc::new(spin::Mutex::new(state)), grant });
    Some(handle)
}

fn fast_file_get(handle: u64) -> Option<WinFileHandle> {
    if !is_fast_file_handle(handle) {
        return None;
    }
    FAST_FILE_SHARDS[fast_file_shard(handle)]
        .lock()
        .get(&handle)
        .cloned()
}

fn fast_file_contains(handle: u64) -> bool {
    if !is_fast_file_handle(handle) {
        return false;
    }
    FAST_FILE_SHARDS[fast_file_shard(handle)]
        .lock()
        .contains_key(&handle)
}

fn fast_file_duplicate(src: u64, access: u32, same: bool) -> Result<u64, u32> {
    let (new_handle, duplicate) = {
        let shard = FAST_FILE_SHARDS[fast_file_shard(src)].lock();
        let source = shard.get(&src).ok_or(6u32)?;
        let grant = source.grant.duplicate(access, same).ok_or(5u32)?;
        let new_handle = alloc_fast_file_handle().ok_or(8u32)?;
        // Reserve the reference before CloseHandle can remove the source.
        source.state.lock().open_handles.fetch_add(1, Ordering::AcqRel);
        (new_handle, WinFileHandle { state: source.state.clone(), grant })
    };
    FAST_FILE_SHARDS[fast_file_shard(new_handle)].lock().insert(new_handle, duplicate);
    Ok(new_handle)
}

fn fast_file_remove(handle: u64) -> Option<WinFileHandle> {
    if !is_fast_file_handle(handle) {
        return None;
    }
    let removed = FAST_FILE_SHARDS[fast_file_shard(handle)]
        .lock()
        .remove(&handle);
    if removed.is_some() {
        search_close_owner(handle);
    }
    removed
}

fn fast_file_reset_all() {
    for shard in &FAST_FILE_SHARDS {
        shard.lock().clear();
    }
    // Keep NEXT_FAST_FILE_HANDLE monotonic across process lifecycles so stale
    // per-CPU read-file cache entries on other cores can never alias a new handle.
}

const MAPPING_HANDLE_BASE: u64 = 0x2000_0000;
const MAPPING_HANDLE_LIMIT: u64 = 0x3000_0000;
const MAPPING_SHARDS_LEN: usize = 32;

static MAPPING_SHARDS: [AlignedSpinMutex<BTreeMap<(u32, u64), FileMappingObj>>; MAPPING_SHARDS_LEN] =
    [const { AlignedSpinMutex::new(BTreeMap::new()) }; MAPPING_SHARDS_LEN];
static NAMED_MAPPINGS_COUNT: AtomicUsize = AtomicUsize::new(0);
struct MappedView {
    pid: u32,
    base: u64,
    len: u64,
    protection: u32,
    data: MappingData,
    backing: Option<MappedViewBacking>,
    _reservation: Option<ImageReservation>,
}

static MAPPED_VIEW_SHARDS: [AlignedSpinMutex<Vec<MappedView>>; MAPPING_SHARDS_LEN] =
    [const { AlignedSpinMutex::new(Vec::new()) }; MAPPING_SHARDS_LEN];
static MAPPED_VIEWS_COUNT: AtomicUsize = AtomicUsize::new(0);

#[inline]
fn is_mapping_handle(handle: u64) -> bool {
    (MAPPING_HANDLE_BASE..MAPPING_HANDLE_LIMIT).contains(&handle)
}

#[inline]
fn mapping_shard(handle: u64) -> usize {
    (handle as usize) & (MAPPING_SHARDS_LEN - 1)
}

#[inline]
fn view_shard(addr: u64) -> usize {
    (((addr >> 6) ^ (addr >> 16) ^ (addr >> 21)) as usize) & (MAPPING_SHARDS_LEN - 1)
}

fn mapping_insert(pid: u32, obj: FileMappingObj) -> u64 {
    let is_named = obj.name.is_some();
    let handle = NEXT_MAPPING_HANDLE.fetch_add(1, Ordering::Relaxed);
    MAPPING_SHARDS[mapping_shard(handle)]
        .lock()
        .insert((pid, handle), obj);
    if is_named {
        NAMED_MAPPINGS_COUNT.fetch_add(1, Ordering::Release);
    }
    handle
}

fn trace_section(args: core::fmt::Arguments<'_>) {
    if crate::browser_guest::wait_tracing::enabled() {
        crate::application_runtime::log_line(format_args!(
            "AluminOS: win64-section pid={} {args}", win32_get_current_process_id()
        ));
    }
}

fn mapping_get(handle: u64) -> Option<FileMappingObj> {
    let pid = win32_get_current_process_id();
    MAPPING_SHARDS[mapping_shard(handle)].lock().get(&(pid, handle)).cloned()
}

fn mapping_remove(pid: u32, handle: u64) -> bool {
    let Some(old) = MAPPING_SHARDS[mapping_shard(handle)].lock().remove(&(pid, handle)) else {
        return false;
    };
    if old.name.is_some() {
        NAMED_MAPPINGS_COUNT.fetch_sub(1, Ordering::Release);
    }
    true
}

fn inherit_mappings(parent: u32, child: u32, list: Option<&[u64]>) {
    for shard in &MAPPING_SHARDS {
        let mut table = shard.lock();
        let inherited: Vec<_> = table.range((parent, 0)..=(parent, u64::MAX))
            .filter(|((_, h), m)| m.grant.inherited(*h, list))
            .map(|((_, h), m)| ((child, *h), m.clone()))
            .collect();
        for (key, m) in inherited {
            if m.name.is_some() { NAMED_MAPPINGS_COUNT.fetch_add(1, Ordering::Release); }
            table.insert(key, m);
        }
    }
}

fn release_mappings(pid: u32) {
    // Drop owners after unlocking. Retiring a VA can initiate a TLB shootdown.
    for shard in &MAPPED_VIEW_SHARDS {
        let retired: Vec<_> = shard.lock().extract_if(.., |v| v.pid == pid).collect();
        MAPPED_VIEWS_COUNT.fetch_sub(retired.len(), Ordering::Release);
        for view in retired { flush_view(view); }
    }
    for shard in &MAPPING_SHARDS {
        shard.lock().retain(|&(owner, _), mapping| {
            if owner != pid { return true; }
            if mapping.name.is_some() { NAMED_MAPPINGS_COUNT.fetch_sub(1, Ordering::Release); }
            false
        });
    }
}

fn mapping_find_by_name(wanted: &str) -> Option<FileMappingObj> {
    if NAMED_MAPPINGS_COUNT.load(Ordering::Acquire) == 0 {
        return None;
    }
    MAPPING_SHARDS.iter().find_map(|shard| {
        shard.lock().values().find(|m| m.name.as_deref()
            .is_some_and(|n| n.eq_ignore_ascii_case(wanted))).cloned()
    })
}

fn flush_mapped_view_entry(data: &MappingData, backing: &MappedViewBacking, rel_off: usize, req_len: usize) -> bool {
    let MappingData::Writable(buf) = data else {
        return true;
    };
    if rel_off >= backing.view_len {
        return true;
    }
    let avail = backing.view_len - rel_off;
    let len = if req_len == 0 { avail } else { req_len.min(avail) };
    if len == 0 {
        return true;
    }
    let abs_start = backing.buf_offset.saturating_add(rel_off);
    const VIEW_FLUSH_CHUNK: usize = 1024 * 1024;
    let mut done = 0usize;
    while done < len {
        let mut chunk = Vec::new();
        {
            let guard = buf.lock();
            let pos = abs_start.saturating_add(done);
            if pos >= guard.len() {
                break;
            }
            let end = pos.saturating_add((len - done).min(VIEW_FLUSH_CHUNK)).min(guard.len());
            let take = end - pos;
            if chunk.try_reserve_exact(take).is_err() {
                return false;
            }
            chunk.extend_from_slice(&guard[pos..end]);
        }
        if chunk.is_empty() {
            break;
        }
        let target_off = backing.file_offset.saturating_add((rel_off + done) as u64);
        match crate::win64_page_cache::try_stage_write(
            &backing.path,
            target_off,
            &chunk,
            backing.file_size,
        ) {
            Some(over_limit) => {
                if over_limit {
                    flush_page_cache_lru();
                }
            }
            None => {
                if !write_large_direct(&backing.path, target_off, &chunk) {
                    return false;
                }
            }
        }
        done += chunk.len();
    }
    true
}

fn flush_mapped_view_range(addr: u64, bytes: usize) -> bool {
    if MAPPED_VIEWS_COUNT.load(Ordering::Acquire) == 0 {
        return true;
    }
    let pid = win32_get_current_process_id();
    for shard in &MAPPED_VIEW_SHARDS {
        let found = shard.lock().iter().find_map(|v| {
            let b = v.backing.as_ref()?;
            let rel = addr.checked_sub(v.base)?;
            (v.pid == pid && rel < b.view_len as u64)
                .then(|| (v.data.clone(), b.clone(), rel as usize))
        });
        if let Some((data, backing, rel)) = found {
            return flush_mapped_view_entry(&data, &backing, rel, bytes);
        }
    }
    true
}

fn flush_view(view: MappedView) {
    if let Some(b) = view.backing {
        let _ = flush_mapped_view_entry(&view.data, &b, 0, b.view_len);
    }
}

fn mapping_reset_all() {
    for shard in &MAPPING_SHARDS {
        shard.lock().clear();
    }
    NAMED_MAPPINGS_COUNT.store(0, Ordering::Release);
    for shard in &MAPPED_VIEW_SHARDS {
        let drained = core::mem::take(&mut *shard.lock());
        for view in drained { flush_view(view); }
    }
    MAPPED_VIEWS_COUNT.store(0, Ordering::Release);
    NEXT_MAPPING_HANDLE.store(MAPPING_HANDLE_BASE, Ordering::Release);
}

fn insert_view(view: MappedView) {
    let mut shard = MAPPED_VIEW_SHARDS[view_shard(view.base)].lock();
    shard.push(view);
    MAPPED_VIEWS_COUNT.fetch_add(1, Ordering::Release);
}

fn mapped_view_insert(base: u64, data: MappingData, backing: Option<MappedViewBacking>) {
    let len = backing.as_ref().map_or_else(|| data.len(), |b| b.view_len);
    let protection = if matches!(data, MappingData::ReadOnly { .. }) { PAGE_READONLY } else { PAGE_READWRITE };
    insert_view(MappedView {
        base, data, backing, protection,
        pid: win32_get_current_process_id(),
        len: (len as u64).next_multiple_of(PAGE_BYTES),
        _reservation: None,
    });
}

fn mapped_view_remove(pid: u32, addr: u64) -> bool {
    let removed = {
        let mut shard = MAPPED_VIEW_SHARDS[view_shard(addr)].lock();
        let Some(pos) = shard.iter().position(|v| v.pid == pid && v.base == addr) else {
            return false;
        };
        MAPPED_VIEWS_COUNT.fetch_sub(1, Ordering::Release);
        shard.swap_remove(pos)
    };
    flush_view(removed);
    true
}

fn mapped_view_query(addr: u64) -> Option<(u64, u64, u32)> {
    if MAPPED_VIEWS_COUNT.load(Ordering::Acquire) == 0 { return None; }
    let pid = win32_get_current_process_id();
    for shard in &MAPPED_VIEW_SHARDS {
        let guard = shard.lock();
        for view in guard.iter() {
            if view.pid == pid && addr >= view.base && addr - view.base < view.len {
                return Some((view.base, view.len, view.protection));
            }
        }
    }
    None
}

struct DirScanPayload {
    dir: Arc<str>,
    entries: Arc<Vec<crate::win64_page_cache::CachedDirEntry>>,
    pattern: Option<String>,
}

static DIR_SCAN_PAYLOADS: [AlignedSpinMutex<Option<DirScanPayload>>; crate::derpl_bridge::WDS_MAX_SCANS] =
    [const { AlignedSpinMutex::new(None) }; crate::derpl_bridge::WDS_MAX_SCANS];

fn search_insert(
    dir: Arc<str>,
    entries: Arc<Vec<crate::win64_page_cache::CachedDirEntry>>,
    start_index: usize,
    pattern: Option<String>,
) -> Option<u64> {
    let total = u32::try_from(entries.len()).ok()?;
    let start = u32::try_from(start_index).ok()?;
    let opened = crate::derpl_bridge::wds_open_find(total, start, pattern.is_some());
    if !opened.ok {
        return None;
    }
    let slot = opened.slot as usize;
    *DIR_SCAN_PAYLOADS[slot].lock() = Some(DirScanPayload { dir, entries, pattern });
    Some(opened.handle)
}

fn search_next(handle: u64) -> Option<(String, u32, u64, [u64; 3])> {
    let cursor = crate::derpl_bridge::wds_peek(handle);
    if !cursor.valid || cursor.kind != crate::derpl_bridge::WDS_KIND_FIND {
        return None;
    }
    let slot = cursor.slot as usize;
    let payload_guard = DIR_SCAN_PAYLOADS[slot].lock();
    let payload = payload_guard.as_ref()?;
    let mut idx = cursor.index as usize;
    while idx < payload.entries.len() {
        let item = &payload.entries[idx];
        idx += 1;
        if let Some(ref pat) = payload.pattern {
            if !crate::win64_extended::matches_filename(pat, &item.name) {
                continue;
            }
        }
        let attr = if item.is_dir { 0x10 } else { 0x80 };
        let len = if item.is_dir {
            item.size
        } else {
            crate::win64_page_cache::effective_size_child(&payload.dir, &item.name, item.size)
        };
        let out = (item.name.clone(), attr, len, item.times);
        drop(payload_guard);
        let _ = crate::derpl_bridge::wds_advance(handle, idx as u32);
        return Some(out);
    }
    let end = payload.entries.len() as u32;
    drop(payload_guard);
    let _ = crate::derpl_bridge::wds_advance(handle, end);
    None
}

fn search_close(handle: u64) -> bool {
    let res = crate::derpl_bridge::wds_close(handle);
    if res.closed {
        *DIR_SCAN_PAYLOADS[res.slot as usize].lock() = None;
    }
    res.closed
}

fn search_close_owner(owner_handle: u64) {
    let res = crate::derpl_bridge::wds_close_owner(owner_handle);
    if res.closed {
        *DIR_SCAN_PAYLOADS[res.slot as usize].lock() = None;
    }
}

fn search_reset_all() {
    crate::derpl_bridge::wds_reset();
    for slot in &DIR_SCAN_PAYLOADS {
        *slot.lock() = None;
    }
    crate::win64_gui_compat::reset_mm_timers();
    crate::derpl_bridge::wue_reset();
    crate::win64_shell_net::reset_cred_store();
}

static CURRENT_DIR: spin::Mutex<Option<Arc<String>>> = spin::Mutex::new(None);
static CURRENT_DIR_SET: AtomicBool = AtomicBool::new(false);

fn lookup_process_env(key: &str) -> Option<String> {
    let pid = win32_get_current_process_id();
    if let Some(found) = crate::win64_multiprocess::with_child(pid, |c| {
        c.env_vars
            .get(key)
            .or_else(|| {
                c.env_vars
                    .iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case(key))
                    .map(|(_, v)| v)
            })
            .cloned()
    }) {
        return found;
    }
    ACTIVE.lock().as_ref().and_then(|p| {
        p.env_vars
            .get(key)
            .or_else(|| {
                p.env_vars
                    .iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case(key))
                    .map(|(_, v)| v)
            })
            .cloned()
    })
}

fn update_process_env(key: String, value: Option<String>) -> bool {
    let apply = |map: &mut BTreeMap<String, String>, key: String, value: Option<String>| {
        if let Some(existing) = map
            .keys()
            .find(|k| k.eq_ignore_ascii_case(&key))
            .cloned()
        {
            map.remove(&existing);
        }
        if let Some(v) = value {
            map.insert(key, v);
        }
    };
    let pid = win32_get_current_process_id();
    if crate::win64_multiprocess::with_child_mut(pid, |c| {
        apply(&mut c.env_vars, key.clone(), value.clone());
    })
    .is_some()
    {
        return true;
    }
    let mut guard = ACTIVE.lock();
    let Some(p) = guard.as_mut() else {
        return false;
    };
    apply(&mut p.env_vars, key, value);
    true
}

fn pe_range_writable(base: u64, addr: u64, end: u64) -> bool {
    let Some(lfanew) = crate::win64_extended::get::<u32>(base.wrapping_add(0x3C)) else {
        return false;
    };
    let pe = base.wrapping_add(u64::from(lfanew));
    if crate::win64_extended::get::<u32>(pe) != Some(0x0000_4550) {
        return false;
    }
    let num_secs = crate::win64_extended::get::<u16>(pe.wrapping_add(6)).unwrap_or(0) as usize;
    let opt_size = crate::win64_extended::get::<u16>(pe.wrapping_add(20)).unwrap_or(0) as u64;
    let sec_base = pe.wrapping_add(24).wrapping_add(opt_size);
    let rva_start = addr.saturating_sub(base);
    let rva_end = end.saturating_sub(base);
    for i in 0..num_secs.min(96) {
        let s = sec_base.wrapping_add((i as u64) * 40);
        let vsize = u64::from(crate::win64_extended::get::<u32>(s.wrapping_add(8)).unwrap_or(0));
        let va = u64::from(crate::win64_extended::get::<u32>(s.wrapping_add(12)).unwrap_or(0));
        let rsize = u64::from(crate::win64_extended::get::<u32>(s.wrapping_add(16)).unwrap_or(0));
        let span = vsize.max(rsize);
        let chars = crate::win64_extended::get::<u32>(s.wrapping_add(36)).unwrap_or(0);
        if rva_start >= va && rva_end <= va.saturating_add(span) {
            return (chars & 0x8000_0000) != 0;
        }
    }
    false
}

fn with_current_dir<R>(f: impl FnOnce(&str) -> R) -> R {
    let pid = win32_get_current_process_id();
    if let Some(child_dir) = crate::win64_multiprocess::child_current_dir(pid) {
        return f(child_dir.as_str());
    }
    if !CURRENT_DIR_SET.load(Ordering::Acquire) {
        return f(r"C:\");
    }
    let guard = CURRENT_DIR.lock();
    f(guard.as_deref().map_or(r"C:\", String::as_str))
}

fn get_current_dir() -> Arc<String> {
    let pid = win32_get_current_process_id();
    if let Some(child_dir) = crate::win64_multiprocess::child_current_dir(pid) {
        return child_dir;
    }
    if !CURRENT_DIR_SET.load(Ordering::Acquire) {
        return Arc::new(String::from(r"C:\"));
    }
    CURRENT_DIR
        .lock()
        .as_ref()
        .cloned()
        .unwrap_or_else(|| Arc::new(String::from(r"C:\")))
}

fn set_current_dir_shared(dir: String) {
    let pid = win32_get_current_process_id();
    if crate::win64_multiprocess::set_child_current_dir(pid, dir.clone()) {
        return;
    }
    *CURRENT_DIR.lock() = Some(Arc::new(dir));
    CURRENT_DIR_SET.store(true, Ordering::Release);
}

struct WorkerTlsState {
    pointers: Arc<[AtomicU64; MAX_TLS_MODULES]>,
    blocks: Vec<Vec<u8>>,
}

impl WorkerTlsState {
    fn new() -> Self {
        Self {
            pointers: Arc::new(core::array::from_fn(|_| AtomicU64::new(0))),
            blocks: Vec::new(),
        }
    }

    fn install_slot(&mut self, slot: usize, raw: &[u8], zero_fill: usize) -> Result<(), &'static str> {
        if slot >= MAX_TLS_MODULES {
            return Err("pe-tls-slots-exhausted");
        }
        let size = raw
            .len()
            .checked_add(zero_fill)
            .ok_or("pe-tls-size-invalid")?
            .max(16);
        let mut block = Vec::new();
        block
            .try_reserve_exact(size)
            .map_err(|_| "pe-tls-allocation-failed")?;
        block.extend_from_slice(raw);
        block.resize(size, 0);
        let ptr = block.as_ptr() as u64;
        self.blocks.push(block);
        self.pointers[slot].store(ptr, Ordering::Release);
        Ok(())
    }
}

const HWND_MESSAGE: u64 = u64::MAX - 2;

fn root_native(hwnd: u64) -> u64 {
    let info = core_api::ww_info(hwnd);
    if info.parent == 0 { info.native } else { 0 }
}

fn window_bounds(w: &WindowState) -> core_api::WwBounds {
    let client = w.client_rect();
    core_api::WwBounds {
        x: w.x, y: w.y, width: w.width as i32, height: w.height as i32,
        client_w: client.right, client_h: client.bottom,
    }
}

fn accepts_input(w: &WindowState) -> bool {
    w.style & 0x0800_0000 == 0 && w.ex_style & 0x20 == 0
}

fn publish_bounds(w: &WindowState) -> bool {
    core_api::ww_set_bounds(w.hwnd, window_bounds(w), accepts_input(w))
}

fn clip_rect(a: WinRect, b: WinRect) -> Option<WinRect> {
    let rect = |r: WinRect| core_api::WwRect { left: r.left, top: r.top, right: r.right, bottom: r.bottom };
    let r = core_api::ww_subsurface_clip(rect(a), rect(b));
    (r.left < r.right && r.top < r.bottom).then_some(WinRect {
        left: r.left, top: r.top, right: r.right, bottom: r.bottom,
    })
}

#[derive(Default)]
struct PaintRegion {
    pieces: Vec<WinRect>,
    erase: bool,
}

impl PaintRegion {
    fn subtract(&mut self, area: WinRect) {
        for i in (0..self.pieces.len()).rev() {
            let r = self.pieces[i];
            let Some(cut) = clip_rect(r, area) else { continue };
            self.pieces.swap_remove(i);
            let band = WinRect { top: cut.top, bottom: cut.bottom, ..r };
            for piece in [
                WinRect { bottom: cut.top, ..r }, WinRect { top: cut.bottom, ..r },
                WinRect { right: cut.left, ..band }, WinRect { left: cut.right, ..band },
            ] {
                if piece.left < piece.right && piece.top < piece.bottom { self.pieces.push(piece); }
            }
        }
    }
}

// ACTIVE serializes metadata with ww_* calls. Only the class registry and
// raw keyboard/mouse helpers of the personality are used. No HWND is inserted
// into its manager. Record order is used only for non-desktop siblings.
#[derive(Default)]
struct UserWindows {
    input: WindowManager,
    records: Vec<WindowState>,
    updates: BTreeMap<u64, PaintRegion>,
    payloads: BTreeMap<u64, (u64, WinMsg)>,
    next_payload: u64,
    unseen: BTreeMap<u64, u32>,
    quit: BTreeMap<u64, i32>,
}

impl UserWindows {
    fn get(&self, h: u64) -> Option<&WindowState> { self.records.iter().find(|w| w.hwnd == h) }
    fn get_mut(&mut self, h: u64) -> Option<&mut WindowState> { self.records.iter_mut().find(|w| w.hwnd == h) }

    fn top_level(&self) -> impl Iterator<Item = u64> {
        core::iter::successors(Some(core_api::ww_next_top(0)), |&h|
            (h != 0).then(|| core_api::ww_next_top(h))).take_while(|&h| h != 0)
    }

    fn find(&self, parent: u64, after: u64, atom: Option<u16>, class: Option<&str>, title: Option<&str>) -> Option<u64> {
        let parent = if parent == DESKTOP_WINDOW { 0 } else { parent };
        if after != 0 && (self.get(after).is_none() || core_api::ww_info(after).parent != parent) { return None; }
        let matches = |w: &WindowState| atom.is_none_or(|a| a == w.class_atom)
            && class.is_none_or(|c| c.eq_ignore_ascii_case(&w.class_name))
            && title.is_none_or(|t| t.eq_ignore_ascii_case(&w.title));
        if parent == 0 {
            let mut h = after;
            loop {
                h = core_api::ww_next_top(h);
                if matches(self.get(h)?) { return Some(h); }
            }
        }
        let start = if after == 0 { 0 } else { self.records.iter().position(|w| w.hwnd == after)? + 1 };
        self.records[start..].iter().find(|w| core_api::ww_info(w.hwnd).parent == parent && matches(w)).map(|w| w.hwnd)
    }

    fn set_z_order(&mut self, hwnd: u64, after: u64) -> bool {
        if hwnd == after { return self.get(hwnd).is_some(); }
        let parent = core_api::ww_info(hwnd).parent;
        if parent == 0 { return core_api::ww_set_z_order(hwnd, after); }
        let Some(index) = self.records.iter().position(|w| w.hwnd == hwnd) else { return false };
        let target = match after {
            0 | u64::MAX => 0,
            1 => self.records.len(),
            v if v == u64::MAX - 1 => 0,
            _ => {
                if core_api::ww_info(after).parent != parent { return false; }
                let Some(i) = self.records.iter().position(|w| w.hwnd == after) else { return false };
                i + 1
            }
        };
        let w = self.records.remove(index);
        self.records.insert(target - usize::from(index < target), w);
        true
    }

    fn is_visible(&self, h: u64) -> bool { core_api::ww_info(h).visible }

    fn is_child(&self, parent: u64, mut h: u64) -> bool {
        if self.get(parent).is_none() { return false; }
        while h != 0 && h != HWND_MESSAGE {
            h = core_api::ww_info(h).parent;
            if h == parent { return true; }
        }
        false
    }

    // WindowState.parent holds only a non-structural popup owner.
    fn parent_or_owner(&self, h: u64) -> Option<u64> {
        let w = self.get(h)?;
        let parent = core_api::ww_info(h).parent;
        Some(if parent == 0 { w.parent } else { parent })
    }

    fn valid_link(&self, h: u64, mut next: u64) -> bool {
        for _ in 0..=self.records.len() {
            if matches!(next, 0 | HWND_MESSAGE | DESKTOP_WINDOW) { return true; }
            if h == next { return false; }
            let Some(parent) = self.parent_or_owner(next) else { return false };
            next = parent;
        }
        false
    }

    fn ancestor(&self, mut h: u64, flags: u32) -> Option<u64> {
        if !matches!(flags, 1..=3) { return None; }
        for _ in 0..self.records.len() {
            self.get(h)?;
            let p = if flags == 3 { self.parent_or_owner(h)? } else { core_api::ww_info(h).parent };
            if flags == 1 { return Some(if p == 0 { DESKTOP_WINDOW } else { p }); }
            if matches!(p, 0 | HWND_MESSAGE) { return Some(h); }
            h = p;
        }
        None
    }

    fn frame(w: &WindowState) -> WinRect {
        w.nc_frame.unwrap_or_else(|| if w.uses_client_decorations() { WinRect::default() } else { w.default_frame(96) })
    }

    fn screen_rect(&self, hwnd: u64) -> Option<WinRect> {
        let w = self.get(hwnd)?;
        let (mut x, mut y) = (w.x, w.y);
        let mut p = core_api::ww_info(hwnd).parent;
        while !matches!(p, 0 | HWND_MESSAGE) {
            let parent = self.get(p)?;
            let frame = Self::frame(parent);
            x = x.checked_add(parent.x)?.checked_sub(frame.left)?;
            y = y.checked_add(parent.y)?.checked_sub(frame.top)?;
            p = core_api::ww_info(p).parent;
        }
        Some(WinRect { left: x, top: y, right: x.checked_add(w.width as i32)?, bottom: y.checked_add(w.height as i32)? })
    }

    fn translation(&self, from: u64, to: u64) -> Option<WinPoint> {
        let origin = |h| {
            if matches!(h, 0 | DESKTOP_WINDOW) { return Some(WinPoint::default()); }
            let rect = self.screen_rect(h)?;
            let frame = Self::frame(self.get(h)?);
            Some(WinPoint { x: rect.left.checked_sub(frame.left)?, y: rect.top.checked_sub(frame.top)? })
        };
        let (a, b) = (origin(from)?, origin(to)?);
        Some(WinPoint { x: a.x.checked_sub(b.x)?, y: a.y.checked_sub(b.y)? })
    }

    fn pointer_position(&self, hwnd: u64, x: i32, y: i32) -> WinPoint {
        let p = self.translation(hwnd, 0).unwrap_or_default();
        WinPoint { x: p.x.saturating_add(x), y: p.y.saturating_add(y) }
    }

    fn hit_child(&self, mut root: u64, pt: WinPoint) -> u64 {
        while let Some(w) = self.get(root) {
            let origin = self.pointer_position(root, 0, 0);
            let client = w.client_rect();
            let x = pt.x.saturating_sub(origin.x);
            let y = pt.y.saturating_sub(origin.y);
            if !(0..client.right).contains(&x) || !(0..client.bottom).contains(&y) { break; }
            let Some(child) = self.records.iter().find(|child| {
                let info = core_api::ww_info(child.hwnd);
                info.parent == root && info.visible && accepts_input(child)
                    && (child.x..child.x.saturating_add(child.width as i32)).contains(&x)
                    && (child.y..child.y.saturating_add(child.height as i32)).contains(&y)
            }) else { break };
            root = child.hwnd;
        }
        root
    }

    fn keyboard_target(&self, root: u64) -> u64 {
        let focus = core_api::ww_input().focus;
        if self.is_child(root, focus) { focus } else { root }
    }

    fn pointer_target(&self, root: u64, pt: WinPoint) -> (u64, WinPoint) {
        let capture = core_api::ww_input().capture;
        let h = if capture != 0 { capture } else { self.hit_child(root, pt) };
        let origin = self.pointer_position(h, 0, 0);
        (h, WinPoint { x: pt.x.saturating_sub(origin.x), y: pt.y.saturating_sub(origin.y) })
    }

    fn presentation_id(&self, mut hwnd: u64) -> Option<u64> {
        loop {
            let w = self.get(hwnd)?;
            let info = core_api::ww_info(hwnd);
            if info.native != 0 { return Some(info.native); }
            let parent = self.get(info.parent)?;
            let client = parent.client_rect();
            let size = (w.width, w.height);
            if w.x != 0 || w.y != 0 || (size != (parent.width, parent.height)
                && size != (client.right as u32, client.bottom as u32)) { return None; }
            hwnd = info.parent;
        }
    }

    fn subsurface_layout(&self, h: u64) -> Option<(u64, WinRect, (u32, u32), bool)> {
        let w = self.get(h)?;
        let layout = core_api::ww_subsurface_layout(h);
        let r = layout.rect;
        (layout.root != 0).then_some((layout.root, WinRect {
            left: r.left, top: r.top, right: r.right, bottom: r.bottom,
        }, (w.width, w.height), layout.visible))
    }

    fn invalidate_rect(&mut self, h: u64, rect: Option<WinRect>, erase: bool) -> bool {
        let Some(w) = self.get(h) else { return false };
        let full = w.client_rect();
        let paintable = w.wnd_proc != 0;
        let Some(area) = clip_rect(rect.unwrap_or(full), full) else { return true };
        let update = self.updates.entry(h).or_default();
        if area == full { update.pieces.clear(); } else { update.subtract(area); }
        update.pieces.push(area);
        update.erase |= erase;
        core_api::ww_set_dirty(h, paintable)
    }

    fn validate_rect(&mut self, h: u64, rect: Option<WinRect>) -> bool {
        if let Some(area) = rect && let Some(update) = self.updates.get_mut(&h) {
            update.subtract(area);
            if !update.pieces.is_empty() { return true; }
        }
        self.updates.remove(&h);
        core_api::ww_set_dirty(h, false)
    }

    fn update_rect(&self, h: u64) -> Option<(WinRect, bool)> {
        let update = self.updates.get(&h)?;
        let rect = update.pieces.iter().copied().reduce(|a, b| WinRect {
            left: a.left.min(b.left), top: a.top.min(b.top),
            right: a.right.max(b.right), bottom: a.bottom.max(b.bottom),
        })?;
        Some((rect, update.erase))
    }

    fn take_update(&mut self, h: u64) -> Option<(WinRect, bool)> {
        let update = self.update_rect(h)?;
        self.validate_rect(h, None);
        Some(update)
    }

    // The core FIFO stores an opaque payload key. WinMsg also contains the HWND,
    // timestamp and cursor point, which do not fit in the wire record.
    fn post(&mut self, tid: u64, msg: WinMsg) -> Result<(), u32> {
        let key = self.next_payload.checked_add(1).ok_or(1816u32)?;
        let error = core_api::ww_post_thread_message(tid, core_api::WwMessage {
            code: msg.message, wparam: key, lparam: msg.hwnd,
        });
        if error != 0 { return Err(error); }
        self.next_payload = key;
        self.payloads.insert(key, (tid, msg));
        Ok(())
    }

    fn post_message(&mut self, msg: WinMsg) -> bool {
        let tid = core_api::ww_info(msg.hwnd).tid;
        tid != 0 && self.post(tid, msg).is_ok()
    }

    fn status(&mut self, tid: u64, mask: u32) -> u32 {
        let bits = core_api::ww_get_queue_status(tid);
        let mut current = bits >> 16;
        let mut fresh = (bits & 0xffff) | self.unseen.remove(&tid).unwrap_or(0);
        if self.quit.contains_key(&tid) { current |= 8; }
        if current & 8 != 0 { current |= 0x100; }
        if bits & 8 != 0 { fresh |= 0x100; }
        fresh &= current;
        if fresh & !mask != 0 { self.unseen.insert(tid, fresh & !mask); }
        ((current & mask) << 16) | (fresh & mask)
    }

    // Only the FIFO head is exposed. For a selective read rotate one bounded
    // batch under ACTIVE, restoring the original order and freshness of survivors.
    fn select(&mut self, tid: u64, remove: bool, matches: impl Fn(&core_api::WwMessage) -> bool) -> Option<WinMsg> {
        let mut item = core_api::WwMessage { code: 0, wparam: 0, lparam: 0 };
        if !core_api::ww_peek_thread_message(tid, false, &mut item) { return None; }
        if matches(&item) {
            if remove {
                core_api::ww_peek_thread_message(tid, true, &mut item);
                return self.payloads.remove(&item.wparam).map(|p| p.1);
            }
            return self.payloads.get(&item.wparam).map(|p| p.1);
        }
        let first = item.wparam;
        self.status(tid, 0);
        let mut selected = None;
        for _ in 0..16 {
            if !core_api::ww_peek_thread_message(tid, true, &mut item) { break; }
            let take = selected.is_none() && matches(&item);
            if take { selected = self.payloads.get(&item.wparam).map(|p| p.1); }
            if take && remove {
                self.payloads.remove(&item.wparam);
            } else {
                core_api::ww_post_thread_message(tid, item);
            }
            if !core_api::ww_peek_thread_message(tid, false, &mut item) || item.wparam == first { break; }
        }
        core_api::ww_get_queue_status(tid);
        selected
    }

    fn peek_message_for_thread(&mut self, tid: u64, hwnd: u64, min: u32, max: u32, flags: u32) -> Option<WinMsg> {
        use aluminos_win64::window::{WM_PAINT, WM_QUIT};
        let remove = flags & 1 != 0;
        let code = |m| (min == 0 && max == 0) || (min..=max).contains(&m);
        let window = |mut target| {
            if hwnd == 0 || target == hwnd || (hwnd == u64::MAX && target == 0) { return true; }
            while target != 0 && target != HWND_MESSAGE {
                target = core_api::ww_info(target).parent;
                if target == hwnd { return true; }
            }
            false
        };
        if let Some(msg) = self.select(tid, remove, |m| m.code == WM_QUIT || (window(m.lparam) && code(m.code))) {
            return Some(msg);
        }
        if let Some(&exit) = self.quit.get(&tid) {
            if remove { self.quit.remove(&tid); }
            return Some(WinMsg { message: WM_QUIT, wparam: exit as u64, ..WinMsg::default() });
        }
        if !code(WM_PAINT) { return None; }
        let hwnd = self.updates.keys().copied().find(|&h| {
            let info = core_api::ww_info(h);
            info.tid == tid && info.dirty && info.visible && window(h)
        })?;
        self.status(tid, 0x20);
        Some(WinMsg { hwnd, message: WM_PAINT, pt: self.input.cursor_pos, ..WinMsg::default() })
    }

    fn is_message_queue_empty(&self) -> bool {
        self.payloads.is_empty() && self.quit.is_empty() && !self.updates.keys().any(|&h| {
            let info = core_api::ww_info(h);
            info.dirty && info.visible
        })
    }

    fn unregister_class(&mut self, pid: u32, id: ClassId<'_>) -> Result<(), u32> {
        let name = &self.input.get_class(pid, id).ok_or(1411u32)?.name;
        if self.records.iter().any(|w| w.owner_pid == pid && w.class_name.eq_ignore_ascii_case(name)) {
            return Err(1412);
        }
        let atom = self.input.class_by_name(pid, name).ok_or(1411u32)?.atom;
        self.input.unregister_class(pid, atom)
    }

    fn class(&self, pid: u32, id: ClassId<'_>) -> Option<(String, u16, u64)> {
        let class = match id {
            ClassId::Name(name) => self.input.class_by_name(pid, name),
            ClassId::Atom(atom) => self.input.class_by_atom(pid, atom),
        };
        if let Some(c) = class { return Some((c.name.clone(), c.atom, c.wnd_proc)); }
        let name = match id {
            ClassId::Atom(a @ 0x8000..=0x8004) => alloc::format!("#{a}"),
            ClassId::Name(n) if BUILTIN_CLASSES.iter().any(|b| b.eq_ignore_ascii_case(n)) => String::from(n),
            _ => return None,
        };
        Some((name, 0, 0))
    }
}

const BUILTIN_CLASSES: &[&str] = &[
    "STATIC", "BUTTON", "EDIT", "LISTBOX", "COMBOBOX",
    "SCROLLBAR", "MDICLIENT", "#32770", "#32768", "#32769",
    "#32771", "#32772", "msctls_progress32", "msctls_statusbar32", "msctls_trackbar32",
    "msctls_updown32", "SysListView32", "SysTreeView32", "SysTabControl32", "SysHeader32",
    "SysLink", "ToolbarWindow32", "tooltips_class32", "ReBarWindow32", "ComboBoxEx32",
    "RichEdit20W", "RichEdit20A", "RICHEDIT50W",
];

struct Win64Process {
    image_base: u64,
    image_end: u64,
    pid: u64,
    peb_va: u64,
    launch_source: u64,
    desktop_started: bool,
    last_vk_instance: u64,
    vk_instance_refs: u32,
    vk_devices: Vec<(u64, u64, u32)>,
    vk_surfaces: Vec<(u64, u64, u64)>,
    vk_swapchains: Vec<(u64, u64)>,
    windows: UserWindows,
    modules: Vec<LoadedModule>,
    module_index: ModuleIndex,
    stacks: BTreeMap<u64, core::ops::Range<u64>>,
    module_tls: Vec<ModuleTlsTemplate>,
    exe_path: String,
    exe_dir: String,
    std_handles: [u64;3],
    error_mode: u32,
    socket_errors: BTreeMap<u32,i32>,
    address_strings: BTreeMap<u32,Box<[u8;16]>>,
    affinity_masks: BTreeMap<u64, u64>,
    env_vars: BTreeMap<String, String>,
    env_cstrs: BTreeMap<String, Vec<u8>>,
    tls_template: Vec<u8>,
    tls_zero_fill: usize,
    tls_callbacks: Vec<u64>,
    veh: VehRegistry,
    seh_dispatch_stacks: BTreeMap<u64, Vec<Win64Context>>,
    regions: Vec<VirtualRegion>,
    va_cache_small: Vec<VirtualRegion>,
    va_cache_small_bytes: usize,
    va_cache_huge: Vec<VirtualRegion>,
    va_cache_huge_bytes: usize,
    va_cache_lazy: Vec<VirtualRegion>,
    va_cache_lazy_committed_bytes: usize,
    heap_blocks: BTreeMap<u64, HeapBlock>,
    cmd_line_a: Vec<u8>,
    cmd_line_w: Vec<u16>,
    _peb: Box<Peb>,
    _teb: Box<Teb>,
    child_pebs: Vec<Box<Peb>>,
    tls_pointers: Box<[u64; MAX_TLS_MODULES]>,
    tls_blocks: Vec<Vec<u8>>,
    tls_expansion_blocks: Vec<Box<[u64; 1024]>>,
    worker_tls: BTreeMap<u64, WorkerTlsState>,
}

impl Win64Process {
    /// Maintain `regions` strictly sorted by `base()` for O(log N) lookup on
    /// `VirtualProtect`, `VirtualAlloc`, `VirtualFree`, `VirtualQuery`, and faults.
    fn insert_region(&mut self, region: VirtualRegion) {
        let base = region.base();
        let pos = self.regions.partition_point(|r| r.base() < base);
        self.regions.insert(pos, region);
    }
    fn find_region_idx(&self, addr: u64) -> Option<usize> {
        let pos = self.regions.partition_point(|r| r.base() <= addr);
        let idx = pos.checked_sub(1)?;
        self.regions[idx].contains(addr).then_some(idx)
    }
    fn find_region(&self, addr: u64) -> Option<&VirtualRegion> {
        self.find_region_idx(addr).map(|i| &self.regions[i])
    }
    fn find_region_mut(&mut self, addr: u64) -> Option<&mut VirtualRegion> {
        self.find_region_idx(addr).map(|i| &mut self.regions[i])
    }

    fn retire_local_only(mut self, host: &BootstrapHost) {
        for region in self.regions.drain(..) {
            region.backing.release(host);
        }
        for region in self.va_cache_small.drain(..) {
            region.backing.release(host);
        }
        self.va_cache_small_bytes = 0;
        for region in self.va_cache_huge.drain(..) {
            region.backing.release(host);
        }
        self.va_cache_huge_bytes = 0;
        for region in self.va_cache_lazy.drain(..) {
            region.backing.release(host);
        }
        self.va_cache_lazy_committed_bytes = 0;
        for (_, block) in core::mem::take(&mut self.heap_blocks) {
            block.release(host);
        }
    }

    fn retire_all(self, host: &BootstrapHost) {
        flush_stdout_batch(true);
        self.retire_local_only(host);
        LAZY_REGIONS_COUNT.store(0, Ordering::Release);
        reset_lazy_region_bounds();
        WIN32_THREAD_PRIORITIES.lock().clear();
        WIN32_THREAD_PRIORITIES_COUNT.store(0, Ordering::Release);
        WIN32_AFFINITY_COUNT.store(0, Ordering::Release);
        crate::win64_va_slab::reset_process(host);
        HEAP_LARGE_COUNT.store(0, Ordering::Release);
        for shard in &HEAP_LARGE {
            let large = core::mem::take(&mut *shard.lock());
            for (_, block) in large {
                block.release(host);
            }
        }
        for cpu_cache in &HEAP_LARGE_CPU_CACHE {
            let drained = {
                let mut cache = cpu_cache.lock();
                cache.1 = 0;
                core::mem::take(&mut cache.0)
            };
            for block in drained {
                block.release(host);
            }
        }
        let cached_large = {
            let mut cache = HEAP_LARGE_CACHE.lock();
            cache.1 = 0;
            core::mem::take(&mut cache.0)
        };
        for block in cached_large {
            block.release(host);
        }
        crate::win64_heap::reset_process(host);
        crate::win64_page_cache::clear_clean_cache();
        crate::personality_threads::flush_recycled_stacks(host);
    }
}

pub(crate) fn install(
    host: &'static BootstrapHost,
    frames: &'static Frames,
    backend: &'static Backend,
) {
    let _ = crate::arch::fast_now_ns();
    let _ = BACKEND_PTR.compare_exchange(
        ptr::null_mut(),
        (backend as *const Backend).cast_mut(),
        Ordering::Release,
        Ordering::Relaxed,
    );
    HOST_ENV.call_once(|| HostEnv { host, frames });
}

fn tid_wait_entry(tid: u64) -> Option<TidWaitRef> {
    if let Some(off) = tid.checked_sub(FAST_TID_BASE) {
        let idx = off as usize;
        if idx < FAST_TID_SLOTS {
            let slot = TID_SLOTS[idx]
                .try_call_once(|| {
                    Ok::<_, ()>(TidSlot {
                        token: WaitToken::new().map_err(|_| ())?,
                        epoch: AtomicU64::new(1),
                        parked: AtomicBool::new(false),
                    })
                })
                .ok()?;
            return Some(TidWaitRef::Fast(slot));
        }
    }
    let mut map = TID_TOKENS.lock();
    if let Some(entry) = map.get(&tid) {
        return Some(TidWaitRef::Slow(entry.0.clone(), entry.1.clone(), entry.2.clone()));
    }
    let tok = Arc::new(WaitToken::new().ok()?);
    let epoch = Arc::new(AtomicU64::new(1));
    let parked = Arc::new(AtomicBool::new(false));
    map.insert(tid, (tok.clone(), epoch.clone(), parked.clone()));
    Some(TidWaitRef::Slow(tok, epoch, parked))
}

fn wake_all_tids() {
    let home = crate::browser_smp::homes().current().ok();
    for slot in &TID_SLOTS {
        if let Some(s) = slot.get() {
            s.epoch.fetch_add(1, Ordering::SeqCst);
            if let Some(ref home) = home {
                home.wake(&s.token, true);
            }
        }
    }
    let slow: Vec<(Arc<WaitToken>, Arc<AtomicU64>)> = TID_TOKENS
        .lock()
        .values()
        .map(|(t, e, _)| (t.clone(), e.clone()))
        .collect();
    for (tok, ep) in slow {
        ep.fetch_add(1, Ordering::SeqCst);
        if let Some(ref home) = home {
            home.wake(&tok, true);
        }
    }
}

pub(crate) fn request_shutdown() {
    PROCESS_EXITING.store(true, Ordering::Release);
    crate::win64_multiprocess::signal_shutdown();
    drain_worker_pool();
    wake_all_tids();
    win32_msg_wake();
}

pub(crate) fn join_shutdown(host: &BootstrapHost) {
    request_shutdown();
    let deadline = host.now_ns().saturating_add(5_000_000_000);
    while (LAUNCH_RUNNING.load(Ordering::Acquire)
        || LIVE_WORKERS.load(Ordering::Acquire) != 0
        || POOLED_PTHREADS_ALIVE.load(Ordering::Acquire) != 0)
        && host.now_ns() < deadline
    {
        drain_worker_pool();
        wake_all_tids();
        win32_msg_wake();
        if let Ok(home) = crate::browser_smp::homes().current() {
            home.yield_now();
        } else {
            core::hint::spin_loop();
        }
    }
    flush_all_page_cache();
    crate::desktop_window::release_scanout();
    if LAUNCH_RUNNING.load(Ordering::Acquire) || LIVE_WORKERS.load(Ordering::Acquire) != 0 {
        return;
    }
    BUILTIN_HMOD_BASE.store(0, Ordering::Release);
    if let Some(images) = BUILTIN_IMAGES.lock().take() {
        if let Ok(retired) = host.retire_reserved(images.reservation) {
            retired.release();
        }
    }
}

pub(crate) fn wake_tids(woken: &[u64]) {
    if woken.is_empty() {
        return;
    }
    let mut home = None;
    for &tid in woken {
        if let Some(entry) = tid_wait_entry(tid) {
            // Dekker's protocol paired with `win64_home_wait_adaptive`:
            // publish the new epoch with SeqCst before reading `parked`.
            // If the waiter is still in its brief adaptive spin (`parked == false`),
            // it observes the epoch bump directly via cache coherence in ~30 ns
            // with zero WaitDomain lock and zero IPI.
            entry.epoch().fetch_add(1, Ordering::SeqCst);
            if entry.parked().load(Ordering::SeqCst) {
                let h = home.get_or_insert_with(|| crate::browser_smp::homes().current().ok());
                if let Some(h) = h.as_ref() {
                    h.wake(entry.token(), true);
                }
            }
        }
    }
}

const SCHED_TEB_CACHE_LEN: usize = 512;
static SCHED_TEB_KEYS: [AtomicU64; SCHED_TEB_CACHE_LEN] =
    [const { AtomicU64::new(0) }; SCHED_TEB_CACHE_LEN];
static SCHED_TEB_VALS: [AtomicU64; SCHED_TEB_CACHE_LEN] =
    [const { AtomicU64::new(0) }; SCHED_TEB_CACHE_LEN];
static SCHED_TEB_MAP: spin::Mutex<BTreeMap<u64, u64>> = spin::Mutex::new(BTreeMap::new());

struct SchedTebGuard {
    sched_id: u64,
}

impl SchedTebGuard {
    fn register(teb_va: u64) -> Self {
        let sched_id = crate::browser_smp::homes()
            .current()
            .ok()
            .map(|h| h.current_id().get())
            .unwrap_or(0);
        if sched_id != 0 && teb_va != 0 {
            let slot = (sched_id as usize) & (SCHED_TEB_CACHE_LEN - 1);
            let mut map = SCHED_TEB_MAP.lock();
            map.insert(sched_id, teb_va);
            if SCHED_TEB_KEYS[slot].load(Ordering::Relaxed) == 0 {
                SCHED_TEB_VALS[slot].store(teb_va, Ordering::Relaxed);
                SCHED_TEB_KEYS[slot].store(sched_id, Ordering::Release);
            }
        }
        Self { sched_id }
    }
}

impl Drop for SchedTebGuard {
    fn drop(&mut self) {
        if self.sched_id != 0 {
            let slot = (self.sched_id as usize) & (SCHED_TEB_CACHE_LEN - 1);
            let mut map = SCHED_TEB_MAP.lock();
            map.remove(&self.sched_id);
            if SCHED_TEB_KEYS[slot].load(Ordering::Relaxed) == self.sched_id {
                SCHED_TEB_KEYS[slot].store(0, Ordering::Release);
                SCHED_TEB_VALS[slot].store(0, Ordering::Release);
            }
        }
    }
}

/// Returns the calling Win64 thread's TEB address whether GS currently holds
/// the Win64 TEB (guest ABI boundary) or kernel GS (inside `with_kernel_gs`).
fn current_teb_any() -> u64 {
    let raw = current_teb_raw();
    if raw != 0 {
        return raw;
    }
    let Ok(home) = crate::browser_smp::homes().current() else {
        return 0;
    };
    let sched_id = home.current_id().get();
    if sched_id == 0 {
        return 0;
    }
    let slot = (sched_id as usize) & (SCHED_TEB_CACHE_LEN - 1);
    if SCHED_TEB_KEYS[slot].load(Ordering::Acquire) == sched_id {
        let teb = SCHED_TEB_VALS[slot].load(Ordering::Acquire);
        if teb != 0 {
            return teb;
        }
    }
    SCHED_TEB_MAP.lock().get(&sched_id).copied().unwrap_or(0)
}

#[inline]
fn read_teb_u64(teb_va: u64, offset: u64) -> u64 {
    if teb_va == 0 {
        return 0;
    }
    // SAFETY: caller passes a valid live Win64 TEB and an 8-byte-aligned field offset.
    unsafe { ((teb_va + offset) as *const u64).read_volatile() }
}

#[inline]
fn tls_pid_from_teb(teb_va: u64) -> u32 {
    let pid = if teb_va != 0 { read_teb_u64(teb_va, 0x40) as u32 } else { 0 };
    if pid != 0 { pid } else { u32::MAX }
}

#[inline]
fn read_teb_home_cpu(teb_va: u64) -> Option<usize> {
    if teb_va == 0 {
        return None;
    }
    let raw = read_teb_u64(teb_va, aluminos_win64::teb::TEB_HOME_CPU_OFFSET) as u32;
    (raw < 64).then_some(raw as usize)
}

fn current_win64_tid(teb_va: u64) -> u64 {
    read_teb_u64(teb_va, 0x48)
}

fn worker_exiting(tid: u64) -> bool {
    // A control or system shutdown can arrive while the primary is
    // inside Sleep or a wait, before it has called ExitProcess itself.
    tid != 0 && (PROCESS_EXITING.load(Ordering::Acquire) || crate::win64_multiprocess::thread_cancelled(tid))
}

// Return through with_kernel_gs and release wait tokens and locks before
// jumping back to the worker entry boundary with its TEB in GS.
pub(crate) fn status_summary() -> (bool, usize) {
    (
        LAUNCH_RUNNING.load(Ordering::Acquire),
        LIVE_WORKERS.load(Ordering::Acquire),
    )
}

fn park_while_suspended(tid: u64, rsp: u64) {
    if !crate::derpl_bridge::wth_is_suspended(tid) {
        return;
    }
    crate::derpl_bridge::wth_enter_park(tid, rsp);
    let entry = tid_wait_entry(tid);
    while crate::derpl_bridge::wth_is_suspended(tid) && !worker_exiting(tid) {
        if let (Some(entry), Ok(home)) = (&entry, crate::browser_smp::homes().current()) {
            let observed = entry.epoch().load(Ordering::Acquire);
            if crate::derpl_bridge::wth_is_suspended(tid) {
                let _ = win64_home_wait_adaptive(home, tid, entry, observed, None, 0);
            }
        } else if let Ok(home) = crate::browser_smp::homes().current() {
            home.yield_now();
        } else {
            core::hint::spin_loop();
        }
    }
    crate::derpl_bridge::wth_leave_park(tid);
}

#[track_caller]
fn worker_wait<R>(wait: impl FnOnce(u64) -> R) -> R {
    let caller = core::panic::Location::caller();
    let result = unsafe {
        with_kernel_gs(|entry_teb| {
            let teb = if entry_teb != 0 {
                entry_teb
            } else {
                current_teb_any()
            };
            let tid = current_win64_tid(teb);
            if entry_teb != 0 && worker_exiting(tid) {
                return None;
            }
            let stack_anchor: u64 = 0;
            let rsp = (&raw const stack_anchor) as u64;
            crate::derpl_bridge::wth_enter_park(tid, rsp);
            let _trace = crate::browser_guest::wait_tracing::enter_wait("win64", tid, caller);
            let value = wait(tid);
            if entry_teb != 0 && !worker_exiting(tid) && crate::derpl_bridge::wth_is_suspended(tid) {
                park_while_suspended(tid, rsp);
            } else {
                crate::derpl_bridge::wth_leave_park(tid);
            }
            if entry_teb != 0 && worker_exiting(tid) {
                None
            } else {
                Some(value)
            }
        })
    };
    result.unwrap_or_else(|| win32_exit_thread(0))
}

pub(crate) fn spawn_pending_on_home(
    scheduler: &'static Scheduler<'static, ClockIrq<'static>>,
    frames: &'static Frames,
) {
    if PENDING_WORKERS_COUNT.load(Ordering::Acquire) == 0 {
        return;
    }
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
        PENDING_WORKERS_COUNT.store(pending.len(), Ordering::Release);
        mine
    };
    for job in jobs {
        let Ok(stack) = PageStack::allocate(frames, 256) else {
            finish_worker_tid(job.pid as u32, job.tid, 1);
            continue;
        };
        let Ok(tls) = ProbeTls::allocate(frames, cpu) else {
            finish_worker_tid(job.pid as u32, job.tid, 1);
            continue;
        };
        let tid = job.tid;
        let pid = job.pid;
        match scheduler.spawn(
            Box::new(stack),
            Box::new(tls),
            Task::new(move |_thread| {
                run_win64_worker(job);
                if cpu < WORKER_REAP_PENDING.len() {
                    WORKER_REAP_PENDING[cpu].fetch_add(1, Ordering::Release);
                }
                Exit(0)
            }),
        ) {
            Ok(handle) => {
                let mut handles = WORKER_HANDLES.lock();
                handles.push((cpu, handle));
                WORKER_HANDLES_COUNT.store(handles.len(), Ordering::Release);
            }
            Err(_) => finish_worker_tid(pid as u32, tid, 1),
        }
    }
}

static WORKER_REAP_PENDING: [AtomicUsize; 64] = [const { AtomicUsize::new(0) }; 64];

pub(crate) fn reap_finished_on_home(scheduler: &'static Scheduler<'static, ClockIrq<'static>>) {
    if WORKER_HANDLES_COUNT.load(Ordering::Acquire) == 0 {
        return;
    }
    let Some(cpu) = crate::arch::runtime::current_cpu_index() else {
        return;
    };
    if cpu < WORKER_REAP_PENDING.len() && WORKER_REAP_PENDING[cpu].load(Ordering::Acquire) == 0 {
        return;
    }
    let mut handles = WORKER_HANDLES.lock();
    let mut reaped = 0usize;
    let mut i = 0;
    while i < handles.len() {
        if handles[i].0 == cpu {
            if let Ok(Some(_)) = scheduler.try_join(&mut handles[i].1) {
                let _ = handles.remove(i);
                reaped += 1;
                continue;
            }
        }
        i += 1;
    }
    if reaped > 0 && cpu < WORKER_REAP_PENDING.len() {
        WORKER_REAP_PENDING[cpu].fetch_sub(reaped, Ordering::AcqRel);
    }
    WORKER_HANDLES_COUNT.store(handles.len(), Ordering::Release);
}

fn retire_child_images(pid: u32) {
    let Some(env) = HOST_ENV.get() else { return };
    let target = u64::from(pid);
    let retired_regions = {
        let mut guard = ACTIVE.lock();
        let Some(p) = guard.as_mut() else { return };
        if p.pid == target {
            return;
        }
        let mut bases = Vec::new();
        p.modules.retain(|m| {
            if m.pid == target {
                bases.push(m.base);
                false
            } else {
                true
            }
        });
        p.module_index.retire_pid(target);
        if bases.is_empty() {
            return;
        }
        p.module_tls.retain(|m| m.pid != target);
        let mut drained = Vec::new();
        let mut idx = 0usize;
        while idx < p.regions.len() {
            if bases.contains(&p.regions[idx].base()) {
                drained.push(p.regions.remove(idx));
            } else {
                idx += 1;
            }
        }
        drained
    };
    if retired_regions.is_empty() {
        return;
    }
    let mut total_bytes = 0u64;
    let count = retired_regions.len();
    for region in retired_regions {
        total_bytes = total_bytes.saturating_add(region.len());
        region.backing.release(env.host);
    }
    crate::application_runtime::log_line(format_args!(
        "AluminOS: win64-child-reclaimed pid={pid} images={count} bytes={total_bytes}"
    ));
}

fn finish_worker_tid(pid: u32, tid: u64, exit_code: u32) {
    let _ = crate::derpl_bridge::wth_unregister(tid);
    WAIT_SAMPLE.lock().remove(&tid);
    crate::win64_jobs::release_thread(pid, tid);
    crate::win64_user_gdi_ext::retire_timers(None, tid);
    crate::win64_winsock::overlapped::retire_thread(tid);
    crate::win64_multiprocess::retire_pipe_io(tid);
    retire_windows(WindowRemoval::Thread(tid));
    win64_event(format_args!("finish tid={tid} exit={exit_code}"));
    if WIN32_THREAD_PRIORITIES_COUNT.load(Ordering::Acquire) != 0 {
        let mut map = WIN32_THREAD_PRIORITIES.lock();
        map.remove(&tid);
        WIN32_THREAD_PRIORITIES_COUNT.store(map.len(), Ordering::Release);
    }
    complete_sync_thread(tid, exit_code);
    if let Some((pid, event)) = crate::win64_multiprocess::retire_thread(tid) {
        retire_windows(WindowRemoval::Process(pid));
        crate::win64_multiprocess::retire_pipes(pid);
        crate::win64_user_gdi_ext::retire_user_objects(pid);
        release_mappings(pid);
        registered_wait::retire(pid);
        SYNC_HANDLES.lock().retire(pid);
        crate::win64_dwrite::retire(pid);
        crate::win64_extended::retire_fls(pid);
        crate::derpl_bridge::wtls_retire_process(pid);
        crate::derpl_bridge::wth_retire_process(pid);
        retire_dll_dirs(pid);
        crate::win64_extended::retire_allocator(pid);
        crate::win64_security::retire(pid);
        crate::win64_multiprocess::info::retire(pid);
        crate::win64_jobs::retire(pid);
        retire_child_images(pid);
        win64_event(format_args!("retired-child pid={pid}"));
        if event != 0 { let _ = signal_exit(event); }
    }
    LIVE_WORKERS.fetch_sub(1, Ordering::AcqRel);
}

fn native_stack_bounds() -> Option<core::ops::Range<u64>> {
    let mut base = ptr::null_mut();
    let mut bytes = 0;
    // SAFETY: query the live pthread owner before entering PE code.
    if unsafe { aluminos_libc_stack_bounds(&mut base, &mut bytes) } != 0 || base.is_null() {
        return None;
    }
    let bottom = base as u64;
    Some(bottom..bottom.checked_add(bytes as u64)?)
}

pub(crate) mod registered_wait {
    //! RegisterWaitForSingleObject uses a pooled Win64 worker in the caller's
    //! process. The cancellation event has priority over the observed object.
    use super::*;
    use spin::Mutex;

    static WAITS: Mutex<BTreeMap<(u32, u64), Arc<Registration>>> = Mutex::new(BTreeMap::new());
    static NEXT: AtomicU64 = AtomicU64::new(0x4510_0001);

    pub(super) fn retire(pid: u32) {
        WAITS.lock().retain(|&(owner, _), _| owner != pid);
    }

    pub(super) fn reset() {
        WAITS.lock().clear();
        NEXT.store(0x4510_0001, Ordering::Release);
    }

    struct State {
        active: u64,
        cancelled: bool,
        completion: Option<Arc<PrivateAlias>>,
    }

    pub(super) struct Registration {
        object: PrivateAlias,
        cancel: PrivateAlias,
        once: bool,
        timeout: u32,
        start_ns: u64,
        state: Mutex<State>,
    }

    impl Registration {
        pub(super) fn run(&self, tid: u64, mut callback: impl FnMut(bool)) {
            let mut start = self.start_ns;
            loop {
                let timeout = if self.timeout == INFINITE {
                    INFINITE
                } else {
                    let elapsed = cp2077::now_ns().saturating_sub(start) / 1_000_000;
                    u64::from(self.timeout).saturating_sub(elapsed) as u32
                };
                let mut handles = core_api::WsHandles { items: [0; 64] };
                handles.items[..2].copy_from_slice(&[self.cancel.raw, self.object.raw]);
                let result = wait_snapshot(self.cancel.pid, tid, &mut handles, 2, false, timeout);
                if !matches!(result, 1 | WAIT_TIMEOUT) || worker_exiting(tid) {
                    return;
                }
                {
                    let mut state = self.state.lock();
                    if state.cancelled {
                        return;
                    }
                    state.active = tid;
                }
                callback(result == WAIT_TIMEOUT);
                let mut state = self.state.lock();
                state.active = 0;
                if state.cancelled {
                    let event = state.completion.take();
                    drop(state);
                    if let Some(event) = event {
                        signal_private(event.pid, event.raw);
                    }
                    return;
                }
                if self.once || worker_exiting(tid) {
                    return;
                }
                drop(state);
                start = cp2077::now_ns();
            }
        }
    }

    pub(crate) fn register(
        out: u64,
        object: u64,
        cb: u64,
        ctx: u64,
        ms: u32,
        flags: u32,
    ) -> Result<(), u32> {
        if out == 0 || cb == 0 {
            return Err(87);
        }
        // No persistent worker or impersonation transfer.
        if flags & !(1 | 4 | 8 | 16) != 0 {
            return Err(50);
        }
        let pid = win32_get_current_process_id();
        let object = PrivateAlias::pin(pid, object, false)?;
        let cancel = PrivateAlias::event(pid)?;
        let wait = Arc::new(Registration {
            object,
            cancel,
            once: flags & 8 != 0,
            timeout: ms,
            start_ns: cp2077::now_ns(),
            state: Mutex::new(State {
                active: 0,
                cancelled: false,
                completion: None,
            }),
        });
        let handle = NEXT.fetch_add(1, Ordering::Relaxed);
        WAITS.lock().insert((pid, handle), wait.clone());
        // The callback can run before registration returns, including unregistering itself.
        crate::win64_extended::put(out, handle);
        let child = crate::win64_multiprocess::with_child(pid, |c| (u64::from(c.pid), c.peb_va));
        let thread = spawn_win64_thread_for_process(
            None,
            child,
            cb,
            ctx,
            ptr::null_mut(),
            0,
            0,
            WorkerKind::Wait(wait),
        );
        if thread == 0 {
            WAITS.lock().remove(&(pid, handle));
            crate::win64_extended::put(out, 0u64);
            return Err(8);
        }
        cp2077::close_sync_handle(thread);
        Ok(())
    }

    pub(crate) fn unregister(handle: u64, completion: u64) -> Result<(), u32> {
        let synchronous = completion == u64::MAX;
        let pid = win32_get_current_process_id();
        let key = (pid, handle);
        let mut waits = WAITS.lock();
        let wait = waits.get(&key).ok_or(6u32)?.clone();
        let mut state = wait.state.lock();
        let active = state.active != 0;
        let tid = current_win64_tid(current_teb_any());
        if synchronous && active && state.active == tid { return Err(1131); }
        let event = if synchronous && active {
            Some(Arc::new(PrivateAlias::event(pid)?))
        } else if !synchronous && completion != 0 {
            Some(Arc::new(PrivateAlias::pin(pid, completion, true)?))
        } else { None };
        state.cancelled = true;
        if active { state.completion = event.clone(); }
        waits.remove(&key);
        drop(waits);
        drop(state);
        signal_private(pid, wait.cancel.raw);
        if active && !synchronous { return Err(997); }
        if let Some(event) = event {
            if active {
                let mut list = core_api::WsHandles { items: [0; 64] };
                list.items[0] = event.raw;
                if wait_snapshot(pid, tid, &mut list, 1, false, INFINITE) != 0 { return Err(995); }
            } else {
                signal_private(pid, event.raw);
            }
        }
        Ok(())
    }
}

enum WorkerKind {
    Thread,
    Child,
    Wait(Arc<registered_wait::Registration>),
}

struct PthreadWorkerJob {
    kind: WorkerKind,
    isolated: Option<Box<crate::win64_isolated::Child>>,
    handle: u64,
    pid: u64,
    tid: u64,
    entry: u64,
    param: u64,
    peb_va: u64,
    poolable: bool,
    is_child_main: bool,
}

const WORKER_POOL_MAX: usize = 24;
const WORKER_POOL_SPIN_ITERS: u32 = 0;

struct PooledWorkerSlot {
    job: spin::Mutex<Option<PthreadWorkerJob>>,
    job_ready: AtomicBool,
    parked: AtomicBool,
    token: WaitToken,
}

static WORKER_POOL_IDLE: spin::Mutex<Vec<Arc<PooledWorkerSlot>>> = spin::Mutex::new(Vec::new());
static POOLED_PTHREADS_ALIVE: AtomicUsize = AtomicUsize::new(0);

fn drain_worker_pool() {
    let parked = core::mem::take(&mut *WORKER_POOL_IDLE.lock());
    if let Ok(home) = crate::browser_smp::homes().current() {
        for slot in parked {
            slot.job_ready.store(true, Ordering::SeqCst);
            home.wake(&slot.token, true);
        }
    }
}

static WIN64_CPU_MASK: AtomicU64 = AtomicU64::new(0);

/// Called by `Host::migrated_in(WIN64_TASK_TAG)` on the destination CPU before
/// a migrated Win64 thread executes its first instruction there.
pub(crate) fn on_thread_migrated_in() {
    let _ = record_win64_cpu();
}

/// Record the current CPU as a participant in the active Win64 process's
/// translation set. On first join, reloads local CR3 after SeqCst publication
/// so no stale TLB entry from a prior scoped `VirtualProtect` can survive.
fn record_win64_cpu() -> u64 {
    crate::arch::runtime::with_local_interrupts_masked(|| {
        if let Some(cpu) = crate::arch::runtime::current_cpu_index() {
            if cpu < 64 {
                let bit = 1u64 << cpu;
                let prev = WIN64_CPU_MASK.fetch_or(bit, Ordering::SeqCst);
                if (prev & bit) == 0 {
                    crate::arch::smp::flush_local_tlb();
                }
                return prev | bit;
            }
        }
        u64::MAX
    })
}

fn execute_win64_pthread_job(
    job: PthreadWorkerJob,
    teb: &mut Teb,
    stack: &Option<core::ops::Range<u64>>,
    stack_registered: &mut bool,
) {
    let _ = record_win64_cpu();
    let (pre_limit, pre_base) = stack.as_ref().map_or((0, 0), |r| (r.start, r.end));
    let pre_rsp_anchor: u64 = 0;
    let pre_rsp = (&raw const pre_rsp_anchor) as u64;
    let _ = crate::derpl_bridge::wth_bind_stack(
        job.tid,
        (teb as *const Teb) as u64,
        pre_limit,
        pre_base,
        pre_rsp,
    );
    park_while_suspended(job.tid, pre_rsp);
    if worker_exiting(job.tid) {
        finish_worker_tid(job.pid as u32, job.tid, 0);
        return;
    }
    if let Some(child) = job.isolated {
        let code = child.run(job.pid, job.tid, || worker_exiting(job.tid));
        if let Some(event) = crate::win64_multiprocess::mark_child_exited(job.pid as u32, code) {
            let _ = signal_exit(event);
            crate::win64_multiprocess::finish_child_cleanup(job.pid as u32);
            crate::win64_winsock::retire_process(job.pid as u32);
        }
        finish_worker_tid(job.pid as u32, job.tid, code);
        return;
    }
    win64_event(format_args!("start tid={}", job.tid));
    let preset_prio = if WIN32_THREAD_PRIORITIES_COUNT.load(Ordering::Acquire) != 0 {
        let mut map = WIN32_THREAD_PRIORITIES.lock();
        let res = if let Some(prio) = map.remove(&job.handle) {
            map.insert(job.tid, prio);
            Some(prio)
        } else {
            map.get(&job.tid).copied()
        };
        WIN32_THREAD_PRIORITIES_COUNT.store(map.len(), Ordering::Release);
        res
    } else {
        None
    };
    if let Some(prio) = preset_prio {
        if let Ok(home) = crate::browser_smp::homes().current() {
            let (class, nice) = aluminos_scheduler::entity::win32_priority_to_class_nice(prio);
            home.set_current_priority(class, nice);
        }
    }
    let preset_affinity = if WIN32_AFFINITY_COUNT.load(Ordering::Acquire) != 0 {
        ACTIVE.lock().as_mut().and_then(|p| {
            let res = p
                .affinity_masks
                .remove(&job.handle)
                .inspect(|&m| {
                    p.affinity_masks.insert(job.tid, m);
                })
                .or_else(|| p.affinity_masks.get(&job.tid).copied());
            WIN32_AFFINITY_COUNT.store(p.affinity_masks.len(), Ordering::Release);
            res
        })
    } else {
        None
    };
    if let Some(mask) = preset_affinity {
        let effective = mask & win64_allowed_mask();
        if effective != 0 {
            if let Ok(home) = crate::browser_smp::homes().current() {
                home.set_current_allowed(effective);
            }
        }
    }
    let (stack_limit, stack_base) = stack.as_ref().map_or((0, 0), |r| (r.start, r.end));
    let teb_va = (teb as *const Teb) as u64;
    *teb = Teb::init(teb_va, job.peb_va, stack_base, stack_limit, job.pid, job.tid);
    teb.home_cpu = crate::arch::runtime::current_cpu_index().map_or(u32::MAX, |c| c as u32);
    let mut worker_tls_state = WorkerTlsState::new();
    let tls_pointers = Arc::clone(&worker_tls_state.pointers);
    let tls_templates: Vec<ModuleTlsTemplate>;
    let mut attach = Vec::new();
    {
        let mut guard = ACTIVE.lock();
        if let Some(p) = guard.as_mut() {
            if !*stack_registered {
                if let Some(stack) = stack.clone() {
                    p.stacks.insert(teb_va, stack);
                    *stack_registered = true;
                }
            }
            tls_templates = p.module_tls.iter().filter(|m| m.pid == job.pid).cloned().collect();
            for m in &tls_templates {
                if worker_tls_state.install_slot(m.slot, &m.raw, m.zero_fill).is_err() {
                    drop(guard);
                    finish_worker_tid(job.pid as u32, job.tid, 8);
                    return;
                }
            }
            if job.is_child_main {
                for m in p.modules.iter_mut().filter(|m| m.pid == job.pid) {
                    // The executable has TLS callbacks but no DllMain.
                    attach.push((m.base, if m.attached { 0 } else { m.entry }));
                    m.attached = true;
                }
            }
            p.worker_tls.insert(teb_va, worker_tls_state);
        } else {
            drop(guard);
            finish_worker_tid(job.pid as u32, job.tid, 0);
            return;
        }
    }
    teb.tls_pointer = tls_pointers.as_ptr() as u64;

    // Run initializers with the child's own PEB, TEB and command line,
    // after publishing every dependency. No loader lock spans guest calls.
    let mut initialized = true;
    if job.is_child_main {
        for (base, entry) in attach {
            if worker_exiting(job.tid) { break; }
            if let Some(template) = tls_templates.iter().find(|m| m.load_base == base) {
                attach_tls_callbacks("child", &template.callbacks, base, teb_va);
            }
            if entry != 0 {
                if attach_dll(entry, base, teb_va) == 0 {
                    let callbacks = tls_templates.iter().find(|m| m.load_base == base)
                        .map_or(&[][..], |m| m.callbacks.as_slice());
                    reject_dll(entry, base, teb_va, callbacks);
                    initialized = false;
                    break;
                }
            }
        }
    } else {
        for m in &tls_templates {
            for &cb in &m.callbacks {
                unsafe { call_win64_callback(cb, m.load_base, 2, 0, 0, teb_va); }
            }
        }
    }

    let exit_code = if !initialized {
        0xc000_0142 // STATUS_DLL_INIT_FAILED
    } else if worker_exiting(job.tid) {
        0
    } else {
        unsafe {
            let code = if let WorkerKind::Wait(wait) = &job.kind {
                wait.run(job.tid, |timeout| {
                    call_win64_with_exit(job.entry, job.param, u64::from(timeout), 0, 0, teb_va);
                });
                0
            } else {
                call_win64_with_exit(job.entry, job.param, 0, 0, 0, teb_va)
            };
            if !worker_exiting(job.tid) {
                for _ in 0..4 {
                    let cbs = crate::win64_extended::take_fls_callbacks_for_thread(
                        job.tid as u32,
                        teb_va,
                    );
                    if cbs.is_empty() {
                        break;
                    }
                    for (cb, val) in cbs {
                        call_win64_callback(cb, val, 0, 0, 0, teb_va);
                    }
                }
                for m in tls_templates.iter().rev() {
                    for &cb in m.callbacks.iter().rev() {
                        call_win64_callback(cb, m.load_base, if job.is_child_main { 0 } else { 3 }, 0, 0, teb_va);
                    }
                }
            }
            code
        }
    };
    crate::win64_heap::flush_teb(teb_va);
    crate::win64_extended::clear_fls_for_thread(job.tid as u32, teb_va);
    crate::win64_sysinfo_fs::retire_directory_thread(job.tid as u32);
    if let Some(p) = ACTIVE.lock().as_mut() {
        p.worker_tls.remove(&teb_va);
        p.seh_dispatch_stacks.remove(&teb_va);
        if !job.poolable && *stack_registered {
            p.stacks.remove(&teb_va);
            *stack_registered = false;
        }
        if WIN32_AFFINITY_COUNT.load(Ordering::Acquire) != 0 {
            p.affinity_masks.remove(&job.tid);
            p.affinity_masks.remove(&job.handle);
            WIN32_AFFINITY_COUNT.store(p.affinity_masks.len(), Ordering::Release);
        }
    }
    drop(tls_pointers);
    if job.is_child_main {
        if exit_code != 0 {
            crate::application_runtime::log_line(format_args!(
                "AluminOS: win64-child-exit pid={} tid={} code={exit_code:#x}",
                job.pid, job.tid
            ));
        }
        if let Some(ev) = crate::win64_multiprocess::mark_child_exited(job.pid as u32, exit_code) {
            let _ = signal_exit(ev);
            crate::win64_multiprocess::finish_child_cleanup(job.pid as u32);
            crate::win64_winsock::retire_process(job.pid as u32);
        }
    }
    finish_worker_tid(job.pid as u32, job.tid, exit_code);
}

unsafe extern "C" fn run_win64_pthread_worker(arg: *mut c_void) -> *mut c_void {
    // SAFETY: pointer came from Box::into_raw in spawn_win64_thread and is consumed once here.
    let job = unsafe { *Box::from_raw(arg.cast::<PthreadWorkerJob>()) };
    let poolable = job.poolable;
    let stack = native_stack_bounds();
    let (stack_limit, stack_base) = stack.as_ref().map_or((0, 0), |r| (r.start, r.end));
    let mut teb = Box::new(Teb::init(0, job.peb_va, stack_base, stack_limit, job.pid, job.tid));
    let teb_va = (&*teb as *const Teb) as u64;
    teb.self_ptr = teb_va;
    let _sched_teb = SchedTebGuard::register(teb_va);
    let mut stack_registered = false;
    execute_win64_pthread_job(job, &mut teb, &stack, &mut stack_registered);
    if !poolable || PROCESS_EXITING.load(Ordering::Acquire) {
        if stack_registered {
            if let Some(p) = ACTIVE.lock().as_mut() {
                p.stacks.remove(&teb_va);
            }
        }
        return ptr::null_mut();
    }
    let Ok(token) = WaitToken::new() else {
        if stack_registered {
            if let Some(p) = ACTIVE.lock().as_mut() {
                p.stacks.remove(&teb_va);
            }
        }
        return ptr::null_mut();
    };
    let slot = Arc::new(PooledWorkerSlot {
        job: spin::Mutex::new(None),
        job_ready: AtomicBool::new(false),
        parked: AtomicBool::new(false),
        token,
    });
    POOLED_PTHREADS_ALIVE.fetch_add(1, Ordering::AcqRel);
    loop {
        if let Ok(home) = crate::browser_smp::homes().current() {
            home.set_current_priority(aluminos_scheduler::entity::SchedClass::Fair, 0);
            home.set_current_allowed(win64_allowed_mask());
        }
        slot.job_ready.store(false, Ordering::Release);
        let parked = {
            let mut pool = WORKER_POOL_IDLE.lock();
            if PROCESS_EXITING.load(Ordering::Acquire) || pool.len() >= WORKER_POOL_MAX {
                false
            } else {
                pool.push(slot.clone());
                true
            }
        };
        if !parked {
            break;
        }
        let mut ready = false;
        for _ in 0..WORKER_POOL_SPIN_ITERS {
            if slot.job_ready.load(Ordering::Acquire) || PROCESS_EXITING.load(Ordering::Acquire) {
                ready = true;
                break;
            }
            core::hint::spin_loop();
        }
        if !ready {
            if let Ok(home) = crate::browser_smp::homes().current() {
                slot.parked.store(true, Ordering::SeqCst);
                if !slot.job_ready.load(Ordering::SeqCst) && !PROCESS_EXITING.load(Ordering::Acquire) {
                    let _ = home.wait(&slot.token, None, &mut || {
                        !PROCESS_EXITING.load(Ordering::Acquire) && !slot.job_ready.load(Ordering::Acquire)
                    });
                }
                slot.parked.store(false, Ordering::Release);
            } else {
                break;
            }
        }
        let next = slot.job.lock().take();
        if let Some(next_job) = next {
            execute_win64_pthread_job(next_job, &mut teb, &stack, &mut stack_registered);
            if PROCESS_EXITING.load(Ordering::Acquire) {
                break;
            }
        } else {
            let mut pool = WORKER_POOL_IDLE.lock();
            pool.retain(|s| !Arc::ptr_eq(s, &slot));
            break;
        }
    }
    if stack_registered {
        if let Some(p) = ACTIVE.lock().as_mut() {
            p.stacks.remove(&teb_va);
        }
    }
    POOLED_PTHREADS_ALIVE.fetch_sub(1, Ordering::AcqRel);
    ptr::null_mut()
}

fn win64_worker_stack_bytes(requested: usize) -> usize {
    const MAX_WORKER_STACK: usize = 16 * 1024 * 1024;
    let clamped = requested.clamp(WIN64_WORKER_STACK_BYTES, MAX_WORKER_STACK);
    (clamped + 4095) & !4095
}

pub(crate) fn spawn_win64_thread(start_routine: u64, param: u64, out_tid: *mut u32, stack_size: usize, flags: u32) -> u64 {
    let caller_pid = win32_get_current_process_id();
    let child_ctx = crate::win64_multiprocess::with_child(caller_pid, |c| (u64::from(c.pid), c.peb_va));
    spawn_win64_thread_for_process(None, child_ctx, start_routine, param, out_tid, stack_size, flags, WorkerKind::Thread)
}

fn spawn_win64_thread_for_process(
    isolated: Option<Box<crate::win64_isolated::Child>>,
    override_proc: Option<(u64, u64)>,
    start_routine: u64,
    param: u64,
    out_tid: *mut u32,
    stack_size: usize,
    flags: u32,
    kind: WorkerKind,
) -> u64 {
    let is_child_main = matches!(kind, WorkerKind::Child);
    let fail = |reason: &str, status: core::fmt::Arguments<'_>| {
        crate::application_runtime::log_line(format_args!(
            "AluminOS: win64-create-thread-fail reason={reason} status={status} live_workers={}",
            LIVE_WORKERS.load(Ordering::Acquire)
        ));
        0
    };
    let (pid, peb_va, valid) = {
        let lock = ACTIVE.lock();
        let Some(p) = lock.as_ref() else {
            drop(lock);
            return fail("no-process", format_args!("n/a"));
        };
        let valid = isolated.is_some() || p
            .modules
            .iter()
            .any(|m| start_routine >= m.base && start_routine < m.end);
        let (pid, peb_va) = override_proc.unwrap_or((p.pid, p.peb_va));
        (pid, peb_va, valid)
    };
    if !valid {
        return fail("invalid-start-routine", format_args!("n/a"));
    }
    PROF_THREADS.fetch_add(1, Ordering::Relaxed);
    LIVE_WORKERS.fetch_add(1, Ordering::AcqRel);
    if PROCESS_EXITING.load(Ordering::Acquire) {
        LIVE_WORKERS.fetch_sub(1, Ordering::AcqRel);
        return fail("process-exiting", format_args!("n/a"));
    }
    let tid = NEXT_TID.fetch_add(1, Ordering::Relaxed);
    let owner = win32_get_current_process_id();
    let handle = {
        let mut sync = SYNC_HANDLES.lock();
        let Ok(handle) = sync.thread(owner, tid, THREAD_ALL, false) else {
            drop(sync);
            LIVE_WORKERS.fetch_sub(1, Ordering::AcqRel);
            return fail("sync-thread-object", format_args!("n/a"));
        };
        sync.threads.insert(tid, pid as u32);
        handle
    };
    if !crate::win64_multiprocess::register_thread(pid as u32, tid) {
        let _ = close_sync(owner, handle);
        complete_sync_thread(tid, 1);
        LIVE_WORKERS.fetch_sub(1, Ordering::AcqRel);
        return fail("child-exiting", format_args!("pid={pid}"));
    }
    let reserve = win64_worker_stack_bytes(stack_size);
    if let Some(account)=crate::win64_jobs::account(pid as u32) {
        if !account.lock().block(aluminos_win64::commit::Block::Thread(tid),reserve as u64){
            let _ = close_sync(owner, handle);
            finish_worker_tid(pid as u32, tid,8);
            return fail("stack-limit",format_args!("pid={pid}"));
        }
    }
    const CREATE_SUSPENDED: u32 = 0x4;
    if !crate::derpl_bridge::wth_register(
        tid,
        pid as u32,
        0,
        0,
        0,
        start_routine,
        flags & CREATE_SUSPENDED != 0,
    ) {
        let _ = close_sync(owner, handle);
        finish_worker_tid(pid as u32, tid, 8);
        return fail("wth-register", format_args!("pid={pid} tid={tid}"));
    }
    let poolable = !is_child_main && reserve == WIN64_WORKER_STACK_BYTES;
    win64_event(format_args!("spawn pid={pid} tid={tid} handle={handle:#x} flags={flags:#x}"));
    let job = PthreadWorkerJob {
        kind,
        isolated,
        handle,
        pid,
        tid,
        entry: start_routine,
        param,
        peb_va,
        poolable,
        is_child_main,
    };
    let mut pt = ptr::null_mut();
    let pooled_slot = if poolable {
        WORKER_POOL_IDLE.lock().pop()
    } else {
        None
    };
    if let Some(slot) = pooled_slot {
        *slot.job.lock() = Some(job);
        slot.job_ready.store(true, Ordering::SeqCst);
        if slot.parked.load(Ordering::SeqCst) {
            if let Ok(home) = crate::browser_smp::homes().current() {
                home.wake(&slot.token, true);
            }
        }
    } else {
        let raw_job = Box::into_raw(Box::new(job));
        let status = crate::browser_guest::with_win64_creation_migratable(
            None,
            win64_allowed_mask(),
            crate::thread_runtime::WIN64_TASK_TAG,
            || unsafe {
                aluminos_libc_thread_create(
                    reserve,
                    run_win64_pthread_worker,
                    raw_job.cast(),
                    &mut pt,
                )
            },
        );
        if status != 0 {
            unsafe { drop(Box::from_raw(raw_job)) };
            let _ = crate::derpl_bridge::wth_unregister(tid);
            let _ = close_sync(owner, handle);
            finish_worker_tid(pid as u32, tid, 1);
            return fail(
                "libc-thread-create",
                format_args!("{status} req={stack_size} reserve={reserve} flags={flags:#x}"),
            );
        }
    }
    unsafe {
        if !out_tid.is_null() {
            out_tid.write(tid as u32);
        }
        if !pt.is_null() {
            let _ = pthread_detach(pt);
        }
    }
    handle
}

pub(crate) unsafe fn read_ansi_string_pub(ptr: *const u8, max_len: usize) -> Option<String> {
    unsafe { read_ansi_string(ptr, max_len) }
}

pub(crate) unsafe fn read_wide_string_pub(ptr: *const u16, max_len: usize) -> Option<String> {
    unsafe { read_wide_string(ptr, max_len) }
}

fn read_ext4_file_coherent(resolved: &str) -> Option<Vec<u8>> {
    if !crate::win64_page_cache::has_pending_write(resolved) {
        return read_ext4_file(resolved).ok();
    }
    let meta = crate::win64_page_cache::read_meta(resolved);
    if let Some(logical_sz) = meta.logical_size {
        let len = usize::try_from(logical_sz).ok()?;
        if len <= MAX_FILE_BYTES {
            let mut out = Vec::new();
            if out.try_reserve_exact(len).is_ok() {
                out.resize(len, 0);
                if crate::win64_page_cache::try_read_exact(resolved, 0, &mut out) {
                    return Some(out);
                }
                if let Some(got) =
                    crate::win64_page_cache::try_read_dirty_from_clean_base(resolved, 0, &mut out)
                {
                    out.truncate(got);
                    return Some(out);
                }
            }
        }
    }
    let backend = get_backend().ok()?;
    let handle = backend.open(resolved.as_bytes(), read_options()).ok()?;
    let disk_size = handle
        .opened_size()
        .unwrap_or_else(|| backend.metadata(&handle).map_or(0, |m| m.length));
    let effective_size = meta.logical_size.unwrap_or(disk_size);
    let len = usize::try_from(effective_size).ok()?;
    if len > MAX_FILE_BYTES {
        return None;
    }
    let mut out = Vec::new();
    out.try_reserve_exact(len).ok()?;
    out.resize(len, 0);
    let disk_valid_end = meta
        .disk_valid_limit
        .map_or(disk_size, |l| l.min(disk_size))
        .min(effective_size) as usize;
    let mut off = 0usize;
    while off < disk_valid_end {
        let chunk = (disk_valid_end - off).min(EXT4_READ_CHUNK);
        match backend.read_at(&handle, off as u64, &mut out[off..off + chunk]) {
            Ok(0) => break,
            Ok(n) => off += n,
            Err(_) => return None,
        }
    }
    crate::win64_page_cache::overlay_read(resolved, 0, &mut out);
    Some(out)
}

pub(crate) fn read_ext4_file_opt(path: &str) -> Option<Vec<u8>> {
    let norm = normalize_win_path_fast(path);
    let resolved = get_backend()
        .ok()
        .and_then(|b| resolve_ext4_path(b, norm.as_str()));
    let target = resolved.as_deref().unwrap_or(norm.as_str());
    read_ext4_file_coherent(target)
}

pub(crate) fn write_ext4_file_opt(path: &str, data: &[u8]) -> bool {
    let Ok(backend) = get_backend() else {
        return false;
    };
    let norm_in = normalize_win_path_fast(path);
    let norm = resolve_ext4_for_open(backend, norm_in.as_str(), true);
    write_ext4_resolved_path(backend, &norm, data)
}

fn write_ext4_resolved_path(backend: &Backend, norm: &str, data: &[u8]) -> bool {
    crate::win64_page_cache::discard(norm);
    evict_open_read_files_for_path(norm);
    let options = OpenOptions {
        access: FileAccess::ReadWrite,
        create: true,
        exclusive: false,
        truncate: true,
        directory: false,
        follow_links: true,
        permissions: CreationPermissions::from(NativePermissions {
            read: true,
            write: true,
            execute: false,
        }),
    };
    let owned = match backend.open(norm.as_bytes(), options) {
        Ok(f) => f,
        Err(_) => {
            ensure_parent_dirs(backend, norm);
            let Ok(f) = backend.open(norm.as_bytes(), options) else {
                return false;
            };
            f
        }
    };
    let mut off = 0usize;
    while off < data.len() {
        let chunk = (data.len() - off).min(65536);
        let pos = aluminos_native_services::WritePosition::At(off as u64);
        let Ok(res) = backend.write(&owned, pos, &data[off..off + chunk]) else {
            return false;
        };
        if res.bytes == 0 {
            return false;
        }
        off += res.bytes;
    }
    crate::win64_page_cache::on_file_flushed(norm);
    true
}

pub(crate) fn describe_terminal_win64(pc: u64, sp: u64, out: &mut impl core::fmt::Write) {
    let Some(guard) = ACTIVE.try_lock() else {
        return;
    };
    let Some(p) = guard.as_ref() else {
        return;
    };
    let find_mod = |addr: u64| -> Option<(&str, u64)> {
        if let Some(m) = p.modules.iter().find(|m| addr >= m.base && addr < m.end) {
            return Some((m.name.as_str(), addr - m.base));
        }
        if addr >= p.image_base && addr < p.image_end {
            let exe = p.exe_path.rsplit('/').next().unwrap_or(p.exe_path.as_str());
            return Some((exe, addr - p.image_base));
        }
        None
    };
    if let Some((name, rva)) = find_mod(pc) {
        let _ = write!(out, " win64={name}+{rva:#x}");
    } else if pc == 0 {
        let _ = write!(out, " win64=null-pc");
    } else {
        return;
    }
    if sp >= 0x1_0000 && sp & 7 == 0 {
        let _ = write!(out, " bt=[");
        let mut shown = 0usize;
        for slot in 0..128u64 {
            let Some(val) = crate::win64_extended::get::<u64>(sp.wrapping_add(slot * 8)) else {
                break;
            };
            if let Some((mname, mrva)) = find_mod(val) {
                if shown > 0 {
                    let _ = write!(out, ",");
                }
                let _ = write!(out, "{mname}+{mrva:#x}");
                shown += 1;
                if shown >= 8 {
                    break;
                }
            }
        }
        let _ = write!(out, "]");
    }
}

pub(crate) fn log_abort_backtrace(caller_rip: u64, caller_rsp: u64) {
    let modules: Vec<(String, u64, u64)> = ACTIVE
        .lock()
        .as_ref()
        .map(|p| {
            p.modules
                .iter()
                .map(|m| (m.name.clone(), m.base, m.end))
                .collect()
        })
        .unwrap_or_default();
    let describe = |addr: u64| -> Option<(String, u64)> {
        modules
            .iter()
            .find(|(_, b, e)| addr >= *b && addr < *e)
            .map(|(n, b, _)| (n.clone(), addr - *b))
    };
    if let Some((name, rva)) = describe(caller_rip) {
        crate::application_runtime::log_line(format_args!(
            "AluminOS: win64-abort caller={name}+{rva:#x} rip={caller_rip:#x}"
        ));
    } else {
        crate::application_runtime::log_line(format_args!(
            "AluminOS: win64-abort caller=unknown rip={caller_rip:#x}"
        ));
    }
    if caller_rsp >= 0x10000 {
        let mut shown = 0usize;
        for i in 1..64usize {
            // SAFETY: scanning top 512 bytes of current thread's stack to find return addresses inside loaded PE modules.
            let val = unsafe { *((caller_rsp as *const u64).add(i)) };
            if let Some((name, rva)) = describe(val) {
                crate::application_runtime::log_line(format_args!(
                    "AluminOS: win64-abort frame[{shown}]={name}+{rva:#x} (+{:#x})",
                    i * 8
                ));
                shown += 1;
                if shown >= 12 {
                    break;
                }
            }
        }
    }
}

/// Flush batched `win64-stdout` lines once the formatted buffer reaches 1 KiB.
const STDOUT_BATCH_FLUSH_BYTES: usize = 1024;
/// Flush non-empty `win64-stdout` batches if lines have waited >= 20 ms.
const STDOUT_BATCH_MAX_AGE_NS: u64 = 20_000_000;

struct StdoutBatcher {
    pending_line: Vec<u8>,
    batch_buf: String,
    batch_start_ns: u64,
}

impl StdoutBatcher {
    const fn new() -> Self {
        Self {
            pending_line: Vec::new(),
            batch_buf: String::new(),
            batch_start_ns: 0,
        }
    }

    fn append_formatted_line(&mut self, raw_line: &[u8], now_ns: u64, verbose_prof: bool) -> bool {
        let line = core::str::from_utf8(raw_line)
            .unwrap_or("<non-utf8>")
            .trim_end_matches('\r');
        let mut immediate = false;
        if verbose_prof
            && (line.contains("Running ")
                || line.contains("Single-Core")
                || line.contains("Multi-Core"))
        {
            use core::fmt::Write as _;
            let t_ms = now_ns / 1_000_000;
            let (tu, tc) = HOST_ENV.get().map_or((0, 0), |e| e.host.table_pages());
            let (pkg_c, _, _, perf_lim, hwp_tag, max_mhz, avg_mhz) =
                crate::arch::diag_power_telemetry();
            let wmask = WIN64_CPU_MASK.load(Ordering::Relaxed);
            if !self.batch_buf.is_empty() {
                self.batch_buf.push('\n');
            } else {
                self.batch_start_ns = now_ns;
            }
            let _ = write!(
                self.batch_buf,
                "AluminOS: win64-prof t_ms={t_ms} tables={tu}/{tc} hl={} hs={} hr={} fio={} fcm={} va={} vf={} vh={} vhg={} vlh={} vzb={}MB mp={} mb={} ev={} lf={} srw={} sh={} sp={} th={} pkg={pkg_c}C mhz={max_mhz}/{avg_mhz} lim={perf_lim:#x} hwp={hwp_tag} wmask={wmask:#x} {line}",
                PROF_HEAP_LARGE.load(Ordering::Relaxed),
                PROF_HEAP_SLOW.load(Ordering::Relaxed),
                PROF_HEAP_REALLOC.load(Ordering::Relaxed),
                prof_load_file_io(),
                prof_load_file_cache_miss(),
                PROF_VALLOC.load(Ordering::Relaxed),
                PROF_VFREE.load(Ordering::Relaxed),
                PROF_VA_HIT.load(Ordering::Relaxed),
                PROF_VA_HUGE.load(Ordering::Relaxed),
                PROF_VA_LAZY_HIT.load(Ordering::Relaxed),
                PROF_VA_ZERO_BYTES.load(Ordering::Relaxed) >> 20,
                PROF_VA_MISS_PROT.load(Ordering::Relaxed),
                PROF_VA_MISS_BIG.load(Ordering::Relaxed),
                PROF_VA_EVICT.load(Ordering::Relaxed),
                PROF_LAZY_FAULTS.load(Ordering::Relaxed),
                PROF_SRW_SLOW.load(Ordering::Relaxed),
                PROF_SYNC_SPIN_HIT.load(Ordering::Relaxed),
                PROF_SYNC_PARK.load(Ordering::Relaxed),
                PROF_THREADS.load(Ordering::Relaxed),
            );
            immediate = true;
        }
        if !self.batch_buf.is_empty() {
            self.batch_buf.push('\n');
        } else {
            self.batch_start_ns = now_ns;
        }
        self.batch_buf.push_str("AluminOS: win64-stdout ");
        self.batch_buf.push_str(line);
        immediate
    }

    fn push_bytes(&mut self, bytes: &[u8], now_ns: u64, verbose_prof: bool) -> bool {
        if bytes.is_empty() {
            return false;
        }
        let mut immediate = false;
        let mut start = 0usize;
        for (i, &b) in bytes.iter().enumerate() {
            if b == b'\n' {
                if !self.pending_line.is_empty() {
                    self.pending_line.extend_from_slice(&bytes[start..i]);
                    let line_bytes = core::mem::take(&mut self.pending_line);
                    immediate |= self.append_formatted_line(&line_bytes, now_ns, verbose_prof);
                    self.pending_line = line_bytes;
                    self.pending_line.clear();
                } else {
                    immediate |=
                        self.append_formatted_line(&bytes[start..i], now_ns, verbose_prof);
                }
                start = i + 1;
            }
        }
        if start < bytes.len() {
            self.pending_line.extend_from_slice(&bytes[start..]);
        }
        let has_batch = !self.batch_buf.is_empty();
        STDOUT_BATCH_PENDING.store(has_batch, Ordering::Release);
        immediate
            || self.batch_buf.len() >= STDOUT_BATCH_FLUSH_BYTES
            || (has_batch
                && now_ns != 0
                && self.batch_start_ns != 0
                && now_ns.saturating_sub(self.batch_start_ns) >= STDOUT_BATCH_MAX_AGE_NS)
    }

    fn take_batch(&mut self, force_partial: bool, now_ns: u64) -> Option<String> {
        if force_partial && !self.pending_line.is_empty() {
            let line_bytes = core::mem::take(&mut self.pending_line);
            let _ = self.append_formatted_line(&line_bytes, now_ns, false);
            self.pending_line = line_bytes;
            self.pending_line.clear();
        }
        if self.batch_buf.is_empty() {
            STDOUT_BATCH_PENDING.store(false, Ordering::Release);
            return None;
        }
        self.batch_start_ns = 0;
        STDOUT_BATCH_PENDING.store(false, Ordering::Release);
        Some(core::mem::take(&mut self.batch_buf))
    }
}

/// Lock ordering: ALWAYS acquire `STDOUT_EMIT_LOCK` before `STDOUT_STATE`, and
/// drop `STDOUT_STATE` before invoking `application_runtime::log_line`.
static STDOUT_EMIT_LOCK: spin::Mutex<()> = spin::Mutex::new(());
static STDOUT_STATE: spin::Mutex<StdoutBatcher> = spin::Mutex::new(StdoutBatcher::new());
static STDOUT_BATCH_PENDING: AtomicBool = AtomicBool::new(false);

fn flush_stdout_batch(force_partial: bool) {
    if !force_partial && !STDOUT_BATCH_PENDING.load(Ordering::Acquire) {
        return;
    }
    let now_ns = crate::arch::fast_now_ns().unwrap_or(0);
    let _emit = STDOUT_EMIT_LOCK.lock();
    let batch = {
        #[cfg(not(test))]
        let _mask = crate::arch::runtime::LocalMask::new();
        STDOUT_STATE.lock().take_batch(force_partial, now_ns)
    };
    if let Some(text) = batch {
        crate::application_runtime::log_line(format_args!("{text}"));
    }
}

pub(crate) fn write_stdout_bytes(bytes: &[u8]) {
    if bytes.is_empty() {
        return;
    }
    let now_ns = crate::arch::fast_now_ns().unwrap_or(0);
    let verbose_prof = crate::browser_diagnostics::verbose_diagnostics();
    let should_flush = {
        #[cfg(not(test))]
        let _mask = crate::arch::runtime::LocalMask::new();
        STDOUT_STATE.lock().push_bytes(bytes, now_ns, verbose_prof)
    };
    if should_flush {
        flush_stdout_batch(false);
    }
}

pub(crate) fn get_env_var_cstr(key: &str) -> *const u8 {
    let mut guard = ACTIVE.lock();
    let Some(p) = guard.as_mut() else {
        return ptr::null();
    };
    if let Some(buf) = p.env_cstrs.get(key) {
        return buf.as_ptr();
    }
    if let Some(val) = p.env_vars.get(key).cloned() {
        let mut bytes = val.into_bytes();
        bytes.push(0);
        let ptr_out = bytes.as_ptr();
        p.env_cstrs.insert(String::from(key), bytes);
        return ptr_out;
    }
    ptr::null()
}

fn run_win64_worker(job: PendingWorker) {
    let _ = record_win64_cpu();
    let stack_marker = 0u64;
    let sp = (&stack_marker as *const u64) as u64;
    let stack_base = (sp + 0x10000) & !0xfff;
    let stack_limit = stack_base.saturating_sub(WIN64_WORKER_STACK_BYTES as u64);
    let mut teb = Box::new(Teb::init(0, job.peb_va, stack_base, stack_limit, job.pid, job.tid));
    let teb_va = (&*teb as *const Teb) as u64;
    teb.self_ptr = teb_va;
    let _sched_teb = SchedTebGuard::register(teb_va);
    let _ = crate::derpl_bridge::wth_register(
        job.tid,
        job.pid as u32,
        teb_va,
        stack_limit,
        stack_base,
        job.entry,
        false,
    );
    let _ = crate::derpl_bridge::wth_bind_stack(
        job.tid,
        teb_va,
        stack_limit,
        stack_base,
        sp,
    );
    teb.home_cpu = crate::arch::runtime::current_cpu_index().map_or(u32::MAX, |c| c as u32);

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
    let exit_code = if PROCESS_EXITING.load(Ordering::Acquire) {
        0
    } else {
        unsafe {
            let code = call_win64_with_exit(job.entry, job.param, 0, 0, 0, teb_va);
            if !PROCESS_EXITING.load(Ordering::Acquire) {
                for _ in 0..4 {
                    let cbs = crate::win64_extended::take_fls_callbacks_for_thread(
                        job.tid as u32,
                        teb_va,
                    );
                    if cbs.is_empty() {
                        break;
                    }
                    for (cb, val) in cbs {
                        call_win64_callback(cb, val, 0, 0, 0, teb_va);
                    }
                }
                for &cb in job.tls_callbacks.iter().rev() {
                    call_win64_callback(cb, job.load_base, 3, 0, 0, teb_va);
                }
            }
            code
        }
    };
    crate::win64_heap::flush_teb(teb_va);
    crate::win64_extended::clear_fls_for_thread(job.tid as u32, teb_va);
    crate::win64_sysinfo_fs::retire_directory_thread(job.tid as u32);
    drop(tls_pointers);
    drop(tls_data);
    drop(teb);
    finish_worker_tid(job.pid as u32, job.tid, exit_code);
}

struct LaunchJob {
    path: String,
    args: Vec<String>,
    source: u64,
}

unsafe extern "C" fn run_win64_process_thread(arg: *mut c_void) -> *mut c_void {
    // SAFETY: pointer came from Box::into_raw in launch() and is consumed once here.
    let job = unsafe { Box::from_raw(arg.cast::<LaunchJob>()) };
    if let Some(env) = HOST_ENV.get() {
        prof_reset();
        if LIVE_WORKERS.load(Ordering::Acquire) == 0 {
            WIN64_CPU_MASK.store(0, Ordering::SeqCst);
        }
        let _ = record_win64_cpu();
        crate::win64_dwrite::reset();
        crate::win64_user_gdi_ext::reset();
        let start_ns = Host::now_ns(env.host);
        let run_result = run_pe_file(env, &job.path, &job.args, job.source);
        if LIVE_WORKERS.load(Ordering::Acquire) == 0 {
            WIN64_CPU_MASK.store(0, Ordering::SeqCst);
        }
        crate::win64_dwrite::reset();
        crate::win64_user_gdi_ext::reset();
        match run_result {
            Ok(code) => {
                let elapsed_us = Host::now_ns(env.host).saturating_sub(start_ns) / 1000;
                let (tu, tc) = env.host.table_pages();
                if let Some((misc, pref, pwr, pat, pl, psys, hwp_req)) = crate::arch::diag_msr_audit() {
                    crate::application_runtime::log_line(format_args!(
                        "AluminOS: MSR-AUDIT misc={misc:#x} pref={pref:#x} pwr={pwr:#x} pat={pat:#x} pl={pl:#x} psys={psys:#x} hwp_req={hwp_req:#x}"
                    ));
                }
                crate::application_runtime::log_line(format_args!(
                    "AluminOS: win64-run path={} exit={code} elapsed_us={elapsed_us} tables={tu}/{tc} hl={} va={} vf={} vh={} vhg={} mp={} mb={} ev={} lf={} th={}",
                    job.path,
                    PROF_HEAP_LARGE.load(Ordering::Relaxed),
                    PROF_VALLOC.load(Ordering::Relaxed),
                    PROF_VFREE.load(Ordering::Relaxed),
                    PROF_VA_HIT.load(Ordering::Relaxed),
                    PROF_VA_HUGE.load(Ordering::Relaxed),
                    PROF_VA_MISS_PROT.load(Ordering::Relaxed),
                    PROF_VA_MISS_BIG.load(Ordering::Relaxed),
                    PROF_VA_EVICT.load(Ordering::Relaxed),
                    PROF_LAZY_FAULTS.load(Ordering::Relaxed),
                    PROF_THREADS.load(Ordering::Relaxed),
                ));
            }
            Err(reason) => {
                let elapsed_us = Host::now_ns(env.host).saturating_sub(start_ns) / 1000;
                let (tu, tc) = env.host.table_pages();
                if let Some((misc, pref, pwr, pat, pl, psys, hwp_req)) = crate::arch::diag_msr_audit() {
                    crate::application_runtime::log_line(format_args!(
                        "AluminOS: MSR-AUDIT misc={misc:#x} pref={pref:#x} pwr={pwr:#x} pat={pat:#x} pl={pl:#x} psys={psys:#x} hwp_req={hwp_req:#x}"
                    ));
                }
                crate::application_runtime::log_line(format_args!(
                    "AluminOS: win64-run path={} error={reason} elapsed_us={elapsed_us} tables={tu}/{tc}",
                    job.path
                ));
            }
        }
    }
    LAUNCH_RUNNING.store(false, Ordering::Release);
    ptr::null_mut()
}

pub(crate) fn launch(arguments: &[u8]) -> bool {
    if !is_supported() {
        crate::application_runtime::log_line(format_args!(
            "AluminOS: win64-run error=unsupported-architecture"
        ));
        return false;
    }
    let mut tokens = arguments.split(|&b| b == 0);
    let raw = tokens.next().unwrap_or(&[]);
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
    if !(path.starts_with("/native/win64/")
        || path.starts_with("/native/games/")
        || path.starts_with("/home/browser/Downloads/"))
        || path.split('/').any(|seg| seg == "..") {
        crate::application_runtime::log_line(format_args!(
            "AluminOS: win64-run path={path} error=path-outside-allowed-dirs"
        ));
        return false;
    }
    let mut args = Vec::new();
    for token in tokens.filter(|token| !token.is_empty()) {
        let Ok(arg) = core::str::from_utf8(token) else {
            crate::application_runtime::log_line(format_args!("AluminOS: win64-run error=invalid-utf8"));
            return false;
        };
        args.push(String::from(arg));
    }
    if HOST_ENV.get().is_none() {
        crate::application_runtime::log_line(format_args!(
            "AluminOS: win64-run path={path} error=host-not-installed"
        ));
        return false;
    }
    if LIVE_WORKERS.load(Ordering::Acquire) != 0 || LAUNCH_RUNNING
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        crate::application_runtime::log_line(format_args!(
            "AluminOS: win64-run path={path} error=win64-busy"
        ));
        return false;
    }
    let source = crate::shell_native::aluminos_shell_launch_source_v1();
    let raw_job = Box::into_raw(Box::new(LaunchJob {
        path: String::from(path),
        args,
        source,
    }));
    let mut handle = ptr::null_mut();
    // SAFETY: spawns one detached migratable Win64 main thread with a 16 MiB
    // stack and full mlibc TLS; initial placement selects the highest-rank P-core.
    let status = crate::browser_guest::with_win64_launch_migratable(
        win64_allowed_mask(),
        crate::thread_runtime::WIN64_TASK_TAG,
        || unsafe {
            aluminos_libc_thread_create(
                WIN64_MAIN_STACK_BYTES,
                run_win64_process_thread,
                raw_job.cast(),
                &mut handle,
            )
        },
    );
    if status != 0 {
        unsafe { drop(Box::from_raw(raw_job)) };
        LAUNCH_RUNNING.store(false, Ordering::Release);
        crate::application_runtime::log_line(format_args!(
            "AluminOS: win64-run path={path} error=thread-spawn-failed status={status}"
        ));
        return false;
    }
    unsafe {
        let _ = pthread_detach(handle);
    }
    true
}

fn get_backend() -> Result<&'static Backend, &'static str> {
    let raw_backend = BACKEND_PTR.load(Ordering::Acquire);
    if raw_backend.is_null() {
        return Err("backend-not-installed");
    }
    // SAFETY: installed once from a leaked &'static Backend on the foreground home.
    Ok(unsafe { &*raw_backend })
}

fn read_options() -> OpenOptions {
    OpenOptions {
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
    }
}


fn read_ext4_file(path: &str) -> Result<Vec<u8>, &'static str> {
    if let Some((cached, _)) = crate::win64_page_cache::try_get_clean(path) {
        return Ok(cached.as_ref().clone());
    }
    let backend = get_backend()?;
    let pre_clean_gen = crate::win64_page_cache::clean_generation();
    let pre_meta_gen = crate::win64_page_cache::fs_meta_generation();
    let handle = backend
        .open(path.as_bytes(), read_options())
        .map_err(|_| "ext4-open-failed")?;
    let mut bytes = Vec::new();
    let meta = backend.metadata(&handle).ok();
    let mut fc_key_gen = None;
    if let Some(metadata) = meta {
        if metadata.length > MAX_FILE_BYTES as u64 {
            return Err("pe-too-large");
        }
        crate::win64_page_cache::put_stat_present(
            path,
            path,
            cached_stat_from_meta(&metadata),
            pre_meta_gen,
        );
        let key = crate::file_cache::InodeKey::new(
            crate::file_cache::ROOT_MOUNT,
            metadata.object as u32,
        );
        if !crate::win64_page_cache::has_pending_write(path) {
            if let Some((cached, _)) = crate::file_cache::try_get_whole_clean(key) {
                if cached.len() as u64 == metadata.length {
                    crate::win64_page_cache::put_clean_if_gen(
                        path,
                        Arc::clone(&cached),
                        pre_clean_gen,
                    );
                    return Ok(cached.as_ref().clone());
                }
            }
        }
        fc_key_gen = Some((key, crate::file_cache::inode_generation(key)));
        bytes
            .try_reserve_exact(metadata.length as usize)
            .map_err(|_| "pe-buffer-alloc-failed")?;
    }
    let mut offset = 0u64;
    let mut chunk = vec![0u8; 1024 * 1024];
    loop {
        let got = backend
            .read_at(&handle, offset, &mut chunk)
            .map_err(|_| "ext4-read-failed")?;
        if got == 0 {
            break;
        }
        if bytes.len().saturating_add(got) > MAX_FILE_BYTES {
            return Err("pe-too-large");
        }
        bytes.try_reserve(got).map_err(|_| "pe-buffer-alloc-failed")?;
        bytes.extend_from_slice(&chunk[..got]);
        offset += got as u64;
    }
    if bytes.len() <= crate::win64_page_cache::CLEAN_FILE_MAX_BYTES {
        let mut copy_buf = Vec::new();
        if copy_buf.try_reserve_exact(bytes.len()).is_ok() {
            copy_buf.extend_from_slice(&bytes);
            let arc = Arc::new(copy_buf);
            if let Some((key, fc_gen)) = fc_key_gen {
                crate::file_cache::put_whole_clean_if_gen(key, Arc::clone(&arc), fc_gen);
            }
            crate::win64_page_cache::put_clean_if_gen(path, arc, pre_clean_gen);
        }
    }
    Ok(bytes)
}

fn read_ext4_exact(
    dst: &mut [u8],
    mut read_at: impl FnMut(u64, &mut [u8]) -> Result<usize, &'static str>,
) -> Result<(), &'static str> {
    let mut offset = 0;
    while offset < dst.len() {
        let end = (offset + EXT4_READ_CHUNK).min(dst.len());
        let got = read_at(offset as u64, &mut dst[offset..end])?;
        if got == 0 || got > end - offset {
            return Err("ext4-read-failed");
        }
        offset += got;
    }
    Ok(())
}

fn read_ext4_file_mapped(path: &str) -> Result<ReadFileBytes, &'static str> {
    if let Some((cached, _)) = crate::win64_page_cache::try_get_clean(path) {
        return Ok(ReadFileBytes::Cached(cached));
    }
    let backend = get_backend()?;
    let pre_clean_gen = crate::win64_page_cache::clean_generation();
    let pre_meta_gen = crate::win64_page_cache::fs_meta_generation();
    let handle = backend
        .open(path.as_bytes(), read_options())
        .map_err(|_| "ext4-open-failed")?;
    let metadata = backend
        .metadata(&handle)
        .map_err(|_| "ext4-metadata-failed")?;
    crate::win64_page_cache::put_stat_present(
        path,
        path,
        cached_stat_from_meta(&metadata),
        pre_meta_gen,
    );
    let len = usize::try_from(metadata.length).map_err(|_| "pe-too-large")?;
    let fc_key = crate::file_cache::InodeKey::new(crate::file_cache::ROOT_MOUNT, metadata.object as u32);
    if !crate::win64_page_cache::has_pending_write(path) {
        if let Some((cached, _)) = crate::file_cache::try_get_whole_clean(fc_key) {
            if cached.len() == len {
                crate::win64_page_cache::put_clean_if_gen(path, Arc::clone(&cached), pre_clean_gen);
                return Ok(ReadFileBytes::Cached(cached));
            }
        }
    }
    let fc_gen = crate::file_cache::inode_generation(fc_key);
    if len <= crate::win64_page_cache::CLEAN_FILE_MAX_BYTES {
        let mut heap_bytes = Vec::new();
        if heap_bytes.try_reserve_exact(len).is_err() {
            if let Some(svc) = crate::application_runtime::services() {
                let _ = crate::heap_growth::ensure_bytes(svc.frames, len.max(16 * 1024 * 1024));
            }
        }
        if heap_bytes.try_reserve_exact(len).is_ok() {
            heap_bytes.resize(len, 0);
            read_ext4_exact(&mut heap_bytes, |offset, dst| {
                backend
                    .read_at(&handle, offset, dst)
                    .map_err(|_| "ext4-read-failed")
            })?;
            let arc = Arc::new(heap_bytes);
            crate::file_cache::put_whole_clean_if_gen(fc_key, Arc::clone(&arc), fc_gen);
            crate::win64_page_cache::put_clean_if_gen(path, Arc::clone(&arc), pre_clean_gen);
            return Ok(ReadFileBytes::Cached(arc));
        }
    }
    let mut bytes = Ext4FileBuf::zeroed(len)?;
    read_ext4_exact(&mut bytes, |offset, dst| {
        backend
            .read_at(&handle, offset, dst)
            .map_err(|_| "ext4-read-failed")
    })?;
    Ok(ReadFileBytes::Owned(bytes))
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

fn commit_pe_backing(env: &HostEnv, res: &mut OwnedReservation, pages: usize) -> Result<(), &'static str> {
    let mut done = 0;
    while done < pages {
        done += commit_base_chunk(env, res, done as u64 * PAGE_BYTES, pages - done)?;
    }
    Ok(())
}

/// Commit backing for a PE image, mapping uniform 2 MiB-aligned spans (`.text`,
/// `.rdata`, `.data`) as native 2 MiB huge pages for 512x iTLB/dTLB reach.
/// Any later 4 KiB `VirtualProtect` or `VirtualFree(MEM_DECOMMIT)` inside a
/// huge page atomically demotes only that single 2 MiB block to 512 x 4 KiB PTEs.
/// Returns the number of 2 MiB huge pages committed.
fn commit_pe_backing_huge(
    env: &HostEnv,
    res: &mut OwnedReservation,
    pe: &PeImage<'_>,
    image_pages: usize,
) -> Result<usize, &'static str> {
    if res.address() % HUGEPAGE_BYTES != 0 || image_pages < HUGEPAGE_PAGES as usize {
        commit_pe_backing(env, res, image_pages)?;
        return Ok(0);
    }
    let mut preview = PageStateMap::new(image_pages, true, ReservationAccess::ReadOnly, false)
        .map_err(|_| "pe-preview-oom")?;
    for s in &pe.sections {
        let at = s.virtual_address as usize;
        let span_len = s.virtual_size.max(s.raw_size) as usize;
        let first = at / PAGE_BYTES as usize;
        let last = at.saturating_add(span_len).div_ceil(PAGE_BYTES as usize).min(image_pages);
        if first < last {
            preview.prepare_update().map_err(|_| "pe-preview-oom")?;
            preview.set_range(first, last - first, true, access_from_section(s.access()), false);
        }
    }

    let hp = HUGEPAGE_PAGES as usize;
    let mut page = 0usize;
    let mut huge_count = 0usize;
    while page < image_pages {
        let remain = image_pages - page;
        if page % hp == 0 && remain >= hp {
            let st = preview.get(page);
            if st.end() >= page + hp && st.access != ReservationAccess::NoAccess {
                if let Ok(backing) = env.frames.allocate(HUGEPAGE_PAGES, HUGEPAGE_PAGES) {
                    if env.host.commit_owned_huge(res, (page as u64) * PAGE_BYTES, backing).is_ok() {
                        page += hp;
                        huge_count += 1;
                        continue;
                    }
                }
            }
        }
        let step_end = ((page / hp) + 1) * hp;
        let mut chunk_end = step_end.min(image_pages);
        if chunk_end == page {
            chunk_end = image_pages;
        }
        while page < chunk_end {
            page += commit_base_chunk(env, res, (page as u64) * PAGE_BYTES, chunk_end - page)?;
        }
    }
    Ok(huge_count)
}

fn protect_pe_pages(env: &HostEnv, res: &mut OwnedReservation, pages: &PageStateMap) -> Result<(), &'static str> {
    for span in &pages.spans {
        if span.access != ReservationAccess::ReadWrite {
            env.host.protect_reserved(res, span.start as u64 * PAGE_BYTES,
                span.len as u64 * PAGE_BYTES, span.access).map_err(|_| "pe-protect-failed")?;
        }
    }
    Ok(())
}

fn commit_base_chunk(
    env: &HostEnv,
    res: &mut OwnedReservation,
    offset: u64,
    pages: usize,
) -> Result<usize, &'static str> {
    let mut count = pages.min(511);
    let mut reclaimed = false;
    let backing = loop {
        match env.frames.allocate(count as u64, 1) {
            Ok(backing) => break backing,
            Err(_) if count > 1 => count /= 2,
            Err(_) if !reclaimed => {
                reclaimed = true;
                let _ = reclaim_memory_on_pressure();
            }
            Err(_) => return Err("frame-alloc-failed"),
        }
    };
    env.host.commit_owned(res, offset, backing)
        .map_err(|_| "commit-owned-failed")?;
    Ok(count)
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
        let chunk = remain.min(HUGEPAGE_PAGES as usize);
        if let Ok(pages) = env.frames.allocate_view(chunk as u64) {
            env.host
                .commit_owned(res, offset + (done as u64) * PAGE_BYTES, pages)
                .map_err(|_| "huge-commit-owned-failed")?;
            done += chunk;
        } else {
            done += commit_base_chunk(env, res, offset + (done as u64) * PAGE_BYTES, remain)?;
        }
    }
    Ok(())
}

fn basename_lower(raw: &str) -> String {
    let base = raw
        .rsplit(|c| c == '\\' || c == '/')
        .next()
        .unwrap_or(raw);
    let mut out = String::with_capacity(base.len());
    for b in base.bytes() {
        out.push((b as char).to_ascii_lowercase());
    }
    out
}

fn canonical_dll_basename(dll_name: &str) -> String {
    let base = dll_name
        .rsplit(|c| c == '\\' || c == '/')
        .next()
        .unwrap_or(dll_name);
    let mut lower = basename_lower(base);
    if !lower.is_empty() && !lower.contains('.') {
        lower.push_str(".dll");
    }
    lower
}

pub(crate) fn isolated_system_dll(dll: &str) -> bool {
    lookup_builtin_module_logical(dll).is_some() || is_crt_dll(dll) || is_vulkan_dll(dll)
        || dll.get(..7).is_some_and(|s| s.eq_ignore_ascii_case("api-ms-") || s.eq_ignore_ascii_case("ext-ms-"))
}

pub(crate) fn isolated_library(dll: &str, dir: &str) -> Option<impl core::ops::Deref<Target=[u8]> + use<>> {
    if dll.contains(['/', '\\', ':']) || dll == "." || dll == ".." {
        return None;
    }
    read_pe_dll_bytes(dll, dir, 0).map(|(_, file)| file)
}

pub(crate) fn file_version_resource(path: &str) -> Result<Vec<u8>, u32> {
    use aluminos_win64::version;
    if path.is_empty() { return Err(87); }
    let parts = path.rsplit_once(['\\', '/']);
    let system = parts.is_none_or(|(dir, _)| {
        dir.replace('/', "\\").eq_ignore_ascii_case("C:\\Windows\\System32")
    });
    if system && let Some((name, _)) = lookup_builtin_module_logical(path) {
        return Ok(version::builtin(name));
    }
    let pid = win32_get_current_process_id();
    let dir = crate::win64_multiprocess::with_child(pid, |c| c.exe_dir.clone())
        .or_else(|| ACTIVE.lock().as_ref().map(|p| p.exe_dir.clone()))
        .unwrap_or_default();
    let file = if parts.is_some() {
        let backend = get_backend().map_err(|_| 2u32)?;
        let resolved = resolve_ext4_path(backend, &normalize_win_path(path)).ok_or(2u32)?;
        read_ext4_file_mapped(&resolved).map_err(|_| 2u32)?
    } else {
        read_pe_dll_bytes(path, &dir, pid).ok_or(2u32)?.1
    };
    let pe = PeImage::parse(&file).map_err(|_| 1812u32)?;
    let resource = pe.resource(16, 1).and_then(version::resource).ok_or(1812u32)?;
    Ok(resource.to_vec())
}

struct DllSearchState {
    set_dir: BTreeMap<u32, String>,
    added_dirs: Vec<(u64, u32, String)>,
    next_cookie: u64,
}

impl DllSearchState {
    const fn new() -> Self {
        Self {
            set_dir: BTreeMap::new(),
            added_dirs: Vec::new(),
            next_cookie: 0x100,
        }
    }
}

static DLL_SEARCH_DIRS: spin::Mutex<DllSearchState> = spin::Mutex::new(DllSearchState::new());

fn normalize_dll_dir(raw: &str) -> String {
    let norm = normalize_win_path(raw.trim());
    let trimmed = norm.trim_end_matches('/');
    if trimmed.is_empty() {
        String::from("/")
    } else {
        String::from(trimmed)
    }
}

pub(crate) fn get_dll_directory(pid: u32) -> Option<String> {
    DLL_SEARCH_DIRS.lock().set_dir.get(&pid).cloned()
}

pub(crate) fn set_dll_directory(pid: u32, dir: Option<&str>) -> bool {
    let mut state = DLL_SEARCH_DIRS.lock();
    match dir {
        None => {
            state.set_dir.remove(&pid);
            true
        }
        Some(raw) if raw.trim().is_empty() => {
            state.set_dir.insert(pid, String::new());
            true
        }
        Some(raw) => {
            let norm = normalize_dll_dir(raw);
            crate::application_runtime::log_line(format_args!(
                "AluminOS: win64-dll-dir op=set pid={pid} dir={norm}"
            ));
            state.set_dir.insert(pid, norm);
            true
        }
    }
}

pub(crate) fn add_dll_directory(pid: u32, dir: &str) -> u64 {
    let trimmed = dir.trim();
    if trimmed.is_empty() {
        return 0;
    }
    let norm = normalize_dll_dir(trimmed);
    let mut state = DLL_SEARCH_DIRS.lock();
    let cookie = state.next_cookie;
    state.next_cookie = state.next_cookie.wrapping_add(1).max(0x100);
    if state.added_dirs.len() >= 128 {
        state.added_dirs.remove(0);
    }
    state.added_dirs.push((cookie, pid, norm.clone()));
    drop(state);
    crate::application_runtime::log_line(format_args!(
        "AluminOS: win64-dll-dir op=add pid={pid} cookie={cookie:#x} dir={norm}"
    ));
    cookie
}

pub(crate) fn remove_dll_directory(pid: u32, cookie: u64) -> bool {
    let mut state = DLL_SEARCH_DIRS.lock();
    if let Some(pos) = state
        .added_dirs
        .iter()
        .position(|&(c, owner, _)| c == cookie && (owner == pid || pid == 0))
    {
        state.added_dirs.remove(pos);
        true
    } else {
        false
    }
}

fn retire_dll_dirs(pid: u32) {
    let mut state = DLL_SEARCH_DIRS.lock();
    state.set_dir.remove(&pid);
    state.added_dirs.retain(|&(_, owner, _)| owner != pid);
}

fn reset_dll_dirs() {
    let mut state = DLL_SEARCH_DIRS.lock();
    state.set_dir.clear();
    state.added_dirs.clear();
    state.next_cookie = 0x100;
}

fn collect_dll_search_dirs(pid: u32) -> Vec<String> {
    let mut dirs = Vec::new();
    {
        let state = DLL_SEARCH_DIRS.lock();
        if let Some(d) = state.set_dir.get(&pid)
            && !d.is_empty()
        {
            dirs.push(d.clone());
        }
        for (_, owner, d) in state.added_dirs.iter().rev() {
            if *owner == pid && !d.is_empty() && !dirs.iter().any(|x| x == d) {
                dirs.push(d.clone());
            }
        }
    }
    let path_val = crate::win64_multiprocess::with_child(pid, |c| {
        c.env_vars
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("PATH"))
            .map(|(_, v)| v.clone())
    })
    .flatten()
    .or_else(|| {
        ACTIVE.lock().as_ref().and_then(|p| {
            p.env_vars
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case("PATH"))
                .map(|(_, v)| v.clone())
        })
    });
    if let Some(path_str) = path_val {
        for entry in path_str.split(';') {
            let trimmed = entry.trim().trim_matches('"');
            if trimmed.is_empty() {
                continue;
            }
            let norm = normalize_dll_dir(trimmed);
            if !norm.is_empty() && norm != "/" && !dirs.iter().any(|x| x == &norm) {
                dirs.push(norm);
            }
        }
    }
    dirs
}

fn read_pe_dll_bytes(dll_name: &str, exe_dir: &str, pid: u32) -> Option<(String, ReadFileBytes)> {
    let base = dll_name
        .rsplit(|c| c == '\\' || c == '/')
        .next()
        .unwrap_or(dll_name);
    let lower = basename_lower(base);
    let with_ext_base = if !base.is_empty() && !base.contains('.') {
        Some(alloc::format!("{base}.dll"))
    } else {
        None
    };
    let with_ext_lower = if !lower.is_empty() && !lower.contains('.') {
        Some(alloc::format!("{lower}.dll"))
    } else {
        None
    };
    let mut candidates: Vec<String> = Vec::new();
    // Always prefer AluminOS's native DXVK / VKD3D-Proton translators over game-shipped
    // Microsoft Agility SDK copies (e.g. UE5 `D3D12\D3D12Core.dll`).
    if matches!(
        lower.as_str(),
        "d3d12.dll" | "d3d12core.dll" | "d3d11.dll" | "d3d10core.dll" | "d3d9.dll" | "dxgi.dll"
    ) {
        candidates.push(alloc::format!("/native/win64/dlls/{lower}"));
    }
    if dll_name.contains('\\') || dll_name.contains('/') {
        let full = normalize_win_path(dll_name);
        candidates.push(full.clone());
        if !base.is_empty() && !base.contains('.') {
            candidates.push(alloc::format!("{full}.dll"));
        }
        let is_abs = dll_name.starts_with('\\')
            || dll_name.starts_with('/')
            || dll_name.as_bytes().get(1) == Some(&b':');
        if !is_abs && !exe_dir.is_empty() {
            let rel = dll_name.replace('\\', "/");
            let rel_clean = rel.trim_start_matches("./");
            let joined = alloc::format!("{exe_dir}/{rel_clean}");
            if joined != full {
                candidates.push(joined.clone());
                if !base.is_empty() && !base.contains('.') {
                    candidates.push(alloc::format!("{joined}.dll"));
                }
            }
        }
    }
    let mut names: Vec<&str> = Vec::new();
    names.push(base);
    if let Some(ref s) = with_ext_base {
        names.push(s.as_str());
    }
    if lower != base {
        names.push(lower.as_str());
    }
    if let Some(ref s) = with_ext_lower {
        if with_ext_base.as_deref() != Some(s.as_str()) {
            names.push(s.as_str());
        }
    }
    let cwd_raw = if pid != 0 {
        crate::win64_multiprocess::child_current_dir(pid).unwrap_or_else(get_current_dir)
    } else {
        get_current_dir()
    };
    let cwd = normalize_win_path(cwd_raw.as_str());
    let extra_dirs = if pid != 0 {
        collect_dll_search_dirs(pid)
    } else {
        Vec::new()
    };
    for name in names {
        if !exe_dir.is_empty() {
            candidates.push(alloc::format!("{exe_dir}/{name}"));
        }
        for dir in &extra_dirs {
            candidates.push(alloc::format!("{dir}/{name}"));
        }
        candidates.push(alloc::format!("/native/win64/dlls/{name}"));
        candidates.push(alloc::format!("/native/win64/{name}"));
        if !cwd.is_empty() && cwd != exe_dir && base == dll_name {
            candidates.push(alloc::format!("{cwd}/{name}"));
        }
    }
    let backend = get_backend().ok();
    for cand in candidates {
        let Some((resolved, stat)) = backend.and_then(|b| resolve_ext4_path_with_stat(b, &cand))
        else {
            continue;
        };
        if stat.kind == crate::win64_page_cache::CachedFileKind::Directory {
            continue;
        }
        match read_ext4_file_mapped(&resolved) {
            Ok(bytes) => return Some((String::from(&*resolved), bytes)),
            Err(err) => {
                crate::application_runtime::log_line(format_args!(
                    "AluminOS: win64-dll-read-err path={resolved} err={err}"
                ));
            }
        }
    }
    None
}

fn resolve_loaded_module_export(
    module_base: u64,
    sym: ImportSymbol<'_>,
    context: LoaderContext,
    depth: usize,
) -> Option<u64> {
    if depth > 8 {
        return None;
    }
    let found = {
        let guard = ACTIVE.lock();
        let p = guard.as_ref()?;
        let m = p.modules.iter().find(|m| m.pid == context.pid && m.base == module_base)?;
        let exp = m.exports.as_ref()?;
        let target = match sym {
            ImportSymbol::Name(n) => exp.find_by_name(n)?,
            ImportSymbol::Ordinal(o) => exp.find_by_ordinal(o)?,
        };
        match target {
            ExportTarget::Rva(rva) => Ok(m.base.saturating_add(u64::from(*rva))),
            ExportTarget::Forwarder(fwd) => Err(fwd.clone()),
        }
    };
    match found {
        Ok(va) => Some(va),
        Err(fwd) => {
            let (dll_part, sym_part) = fwd.split_once('.')?;
            let mut dll_full = String::from(dll_part);
            if !dll_full.ends_with(".dll") && !dll_full.ends_with(".DLL") {
                dll_full.push_str(".dll");
            }
            if let Some(ord_str) = sym_part.strip_prefix('#') {
                let ord: u16 = ord_str.parse().ok()?;
                resolve_import_symbol(&dll_full, ImportSymbol::Ordinal(ord), context, depth + 1)
            } else {
                resolve_import_symbol(&dll_full, ImportSymbol::Name(sym_part), context, depth + 1)
            }
        }
    }
}

fn resolve_win32_ordinal(dll: &str, ordinal: u16) -> Option<u64> {
    let api = ExtendedWin32Api::lookup_ordinal(dll, ordinal)?;
    builtin_entry(dll, crate::win64_extended::resolve_cp2077_symbol(api))
}

fn is_ucrt_pe_contract(dll: &str) -> bool {
    let base = dll.rsplit(|c| c == '\\' || c == '/').next().unwrap_or(dll);
    base.eq_ignore_ascii_case("ucrtbase.dll")
        || (base.get(..15).is_some_and(|p| p.eq_ignore_ascii_case("api-ms-win-crt-"))
            && base.get(base.len().saturating_sub(4)..).is_some_and(|p| p.eq_ignore_ascii_case(".dll")))
}

fn resolve_import_symbol(
    dll: &str,
    sym: ImportSymbol<'_>,
    context: LoaderContext,
    depth: usize,
) -> Option<u64> {
    if is_ucrt_pe_contract(dll) {
        let ucrt_base = load_pe_dll_into_active("ucrtbase.dll", context);
        if let Some(base) = ucrt_base {
            if let Some(addr) = resolve_loaded_module_export(base, sym, context, depth + 1) {
                return Some(addr);
            }
        }
        if let ImportSymbol::Name(name) = sym {
            return resolve_win32_symbol(dll, name);
        }
        return None;
    }
    if let ImportSymbol::Name(name) = sym {
        if is_vulkan_dll(dll) || is_crt_dll(dll) {
            return resolve_win32_symbol(dll, name);
        }
        if let Some(addr) = resolve_win32_symbol(dll, name) {
            return Some(addr);
        }
    }
    if let ImportSymbol::Ordinal(ord) = sym {
        if let Some(addr) = resolve_win32_ordinal(dll, ord) { return Some(addr); }
    }
    let base = load_pe_dll_into_active(dll, context)?;
    resolve_loaded_module_export(base, sym, context, depth + 1)
}

const DONT_RESOLVE_DLL_REFERENCES: u32 = 0x0000_0001;
const LOAD_LIBRARY_AS_DATAFILE: u32 = 0x0000_0002;
const LOAD_LIBRARY_AS_IMAGE_RESOURCE: u32 = 0x0000_0020;
const LOAD_LIBRARY_AS_DATAFILE_EXCLUSIVE: u32 = 0x0000_0040;
const NO_EXEC_LOAD_FLAGS: u32 = DONT_RESOLVE_DLL_REFERENCES
    | LOAD_LIBRARY_AS_DATAFILE
    | LOAD_LIBRARY_AS_IMAGE_RESOURCE
    | LOAD_LIBRARY_AS_DATAFILE_EXCLUSIVE;

fn load_pe_dll_into_active(dll_name: &str, context: LoaderContext) -> Option<u64> {
    load_pe_dll_into_active_ex(dll_name, context, 0)
}

fn load_pe_dll_into_active_ex(dll_name: &str, context: LoaderContext, flags: u32) -> Option<u64> {
    let env = HOST_ENV.get()?;
    let lower = canonical_dll_basename(dll_name);
    let no_exec = (flags & NO_EXEC_LOAD_FLAGS) != 0;
    let primary_dir = {
        let mut guard = ACTIVE.lock();
        let p = guard.as_mut()?;
        if no_exec {
            if let Some(addr) = p.module_index.address(context.pid, &lower, context.teb.unwrap_or(0)) {
                return Some(addr);
            }
            (p.pid == context.pid).then(|| p.exe_dir.clone())
        } else {
            match p.module_index.begin(context.pid, &lower) {
                Some(ModuleState::Loaded(address)) => return Some(address),
                Some(ModuleState::Attaching { base, teb }) if context.teb == Some(teb) => return Some(base),
                Some(_) => {
                    if let Some(teb) = context.teb { win32_set_last_error_teb(teb, 126); }
                    return None;
                }
                None => (p.pid == context.pid).then(|| p.exe_dir.clone()),
            }
        }
    };
    let exe_dir = primary_dir.or_else(|| {
        crate::win64_multiprocess::with_child(context.pid as u32, |c| c.exe_dir.clone())
    })?;
    let result = load_uncached_pe_dll(env, dll_name, &lower, &exe_dir, context, flags);
    if !no_exec && result.is_none() && let Some(p) = ACTIVE.lock().as_mut() {
        let error = p.module_index.fail(context.pid, &lower);
        if let Some(teb) = context.teb { win32_set_last_error_teb(teb, error); }
    }
    result
}

fn load_uncached_pe_dll(
    env: &HostEnv,
    dll_name: &str,
    lower: &str,
    exe_dir: &str,
    context: LoaderContext,
    flags: u32,
) -> Option<u64> {
    let no_exec = (flags & NO_EXEC_LOAD_FLAGS) != 0;
    crate::application_runtime::log_line(format_args!("AluminOS: win64-dll-load name={lower}"));
    let Some((full_path, raw)) = read_pe_dll_bytes(dll_name, exe_dir, context.pid as u32) else {
        crate::application_runtime::log_line(format_args!(
            "AluminOS: win64-dll-error name={lower} stage=read raw={dll_name}"
        ));
        return None;
    };
    let large_dll = raw.len() >= 16 * 1024 * 1024;
    if large_dll {
        crate::application_runtime::log_line(format_args!(
            "AluminOS: win64-dll-stage name={lower} stage=read bytes={}", raw.len()
        ));
    }
    let pe = match PeImage::parse(&raw) {
        Ok(pe) => pe,
        Err(err) => {
            crate::application_runtime::log_line(format_args!(
                "AluminOS: win64-dll-error name={lower} stage=parse err={err:?}"
            ));
            return None;
        }
    };
    let image_bytes = ((u64::from(pe.size_of_image) + PAGE_BYTES - 1) / PAGE_BYTES) * PAGE_BYTES;
    if large_dll {
        crate::application_runtime::log_line(format_args!(
            "AluminOS: win64-dll-stage name={lower} stage=parsed image_bytes={image_bytes} deps={}",
            pe.imports_dlls.len()
        ));
    }
    if image_bytes == 0 || image_bytes > MAX_FILE_BYTES as u64 {
        crate::application_runtime::log_line(format_args!(
            "AluminOS: win64-dll-error name={lower} stage=size image_bytes={image_bytes}"
        ));
        return None;
    }
    let charge=crate::win64_jobs::ImageCharge::reserve(context.pid as u32,image_bytes)?;
    let image_pages = (image_bytes / PAGE_BYTES) as usize;

    // Temporarily add the loaded DLL's own directory to the process search order
    // while pre-loading its transitive dependencies (matches Windows
    // LOAD_WITH_ALTERED_SEARCH_PATH / LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR).
    struct ScopedLoaderDir {
        pid: u32,
        cookie: u64,
    }
    impl Drop for ScopedLoaderDir {
        fn drop(&mut self) {
            if self.cookie != 0 {
                let _ = remove_dll_directory(self.pid, self.cookie);
            }
        }
    }
    let _loader_dir_guard = full_path
        .rsplit_once('/')
        .map(|(d, _)| d)
        .filter(|d| !d.is_empty() && *d != exe_dir)
        .map(|d| ScopedLoaderDir {
            pid: context.pid as u32,
            cookie: add_dll_directory(context.pid as u32, d),
        });

    // Pre-load non-builtin DLL dependencies in topological order before resolving IAT.
    // Skip for datafile/resource/no-resolve loads (LoadLibraryEx flags).
    if !no_exec {
        for dep in &pe.imports_dlls {
            if is_ucrt_pe_contract(dep) {
                let _ = load_pe_dll_into_active("ucrtbase.dll", context);
                continue;
            }
            if !is_vulkan_dll(dep) && !is_crt_dll(dep) && lookup_builtin_module(dep).is_none() {
                let _ = load_pe_dll_into_active(dep, context);
            }
        }
    }

    let image_align = if image_bytes >= HUGEPAGE_BYTES { HUGEPAGE_BYTES } else { 65536 };
    let mut image_res = match env.host.reserve_owned(image_bytes, image_align) {
        Ok(res) => res,
        Err(err) => {
            crate::application_runtime::log_line(format_args!(
                "AluminOS: win64-dll-error name={lower} stage=reserve err={err:?}"
            ));
            return None;
        }
    };
    if let Err(err) = commit_pe_backing_huge(env, &mut image_res, &pe, image_pages) {
        crate::application_runtime::log_line(format_args!(
            "AluminOS: win64-dll-error name={lower} stage=commit err={err}"
        ));
        if let Ok(r) = env.host.retire_reserved(image_res) {
            r.release();
        }
        return None;
    }
    let load_base = image_res.address();

    let mut missing_import: Option<String> = None;
    if large_dll {
        crate::application_runtime::log_line(format_args!(
            "AluminOS: win64-dll-stage name={lower} stage=committed base={load_base:#x}"
        ));
    }
    let plan = {
        // SAFETY: image_res has `image_bytes >= pe.size_of_image` committed RW pages exclusively owned here.
        let image_dest = unsafe {
            core::slice::from_raw_parts_mut(load_base as *mut u8, pe.size_of_image as usize)
        };
        match LoadedImagePlan::prepare_into(&pe, load_base, image_dest, &mut |imp_dll, sym| {
            if no_exec {
                return Some(0);
            }
            match resolve_import_symbol(imp_dll, sym, context, 0) {
                Some(addr) => Some(addr),
                None => {
                    if missing_import.is_none() {
                        missing_import = Some(alloc::format!("{lower} -> {imp_dll}!{sym:?}"));
                    }
                    None
                }
            }
        }).and_then(validate_tls_callbacks) {
            Ok(p) => p,
            Err(err) => {
                if let Some(m) = missing_import {
                    crate::application_runtime::log_line(format_args!(
                        "AluminOS: win64-dll-missing-import {m}"
                    ));
                }
                crate::application_runtime::log_line(format_args!(
                    "AluminOS: win64-dll-prepare-error dll={lower} err={err:?}"
                ));
                if let Ok(r) = env.host.retire_reserved(image_res) {
                    r.release();
                }
                return None;
            }
        }
    };

    if large_dll {
        crate::application_runtime::log_line(format_args!("AluminOS: win64-dll-stage name={lower} stage=prepared"));
    }
    drop(pe);
    drop(raw);
    if large_dll {
        crate::application_runtime::log_line(format_args!("AluminOS: win64-dll-stage name={lower} stage=raw-dropped"));
    }

    let tls_callbacks;
    {
        let mut guard = ACTIVE.lock();
        let result = guard.as_mut().ok_or("win64-process-missing").and_then(|p|
            finish_pe_tls_and_protect(p, &plan, env, &mut image_res, image_pages, context.pid, false)
        );
        if large_dll {
            match &result {
                Ok(_) => crate::application_runtime::log_line(format_args!(
                    "AluminOS: win64-dll-stage name={lower} stage=protected"
                )),
                Err(err) => crate::application_runtime::log_line(format_args!(
                    "AluminOS: win64-dll-stage name={lower} stage=protect-err err={err}"
                )),
            }
        }
        let (Some(p), Ok((pages, callbacks))) = (guard.as_mut(), result) else {
            drop(guard);
            if let Ok(r) = env.host.retire_reserved(image_res) {
                r.release();
            }
            return None;
        };
        tls_callbacks = callbacks;
        crate::application_runtime::log_line(format_args!(
            "AluminOS: win64-dll-ready name={lower} base={load_base:#x} image_bytes={image_bytes} pid={}", context.pid
        ));
        p.insert_region(VirtualRegion {
            backing: VirtualBacking::Reservation(image_res),
            allocation_protect: PAGE_READONLY,
            pages,
            dirty_bytes: image_bytes,
            all_backed: false,
            rw_only: false,
            lazy_chunks: None,
        });
        if !no_exec {
            if let Some(teb) = context.teb {
                p.module_index.attaching(context.pid, lower, load_base, teb);
            } else {
                p.module_index.publish(context.pid, lower, Some(load_base));
            }
        }
        p.modules.push(LoadedModule {
            pid: context.pid,
            name: String::from(lower),
            full_path,
            base: load_base,
            end: load_base + image_bytes,
            entry: plan.entry_va,
            pdata_rva: plan.pdata.start as u32,
            pdata_size: plan.pdata.len() as u32,
            attached: false,
            exports: plan.exports,
        });
    }

    charge.publish();
    let should_attach = plan.is_dll && !no_exec;
    if let Some(eff_teb) = context.teb {
        if should_attach {
            attach_tls_callbacks(lower, &tls_callbacks, load_base, eff_teb);
            if plan.entry_va != 0 {
                crate::application_runtime::log_line(format_args!(
                    "AluminOS: win64-dll-attach name={lower} base={load_base:#x} entry={:#x}",
                    plan.entry_va
                ));
                let ok = attach_dll(plan.entry_va, load_base, eff_teb);
                crate::application_runtime::log_line(format_args!(
                    "AluminOS: win64-dll-attached name={lower} ok={ok}"
                ));
                if ok == 0 {
                    reject_dll(plan.entry_va, load_base, eff_teb, &tls_callbacks);
                    return None;
                }
            }
        } else {
            crate::application_runtime::log_line(format_args!(
                "AluminOS: win64-dll-no-attach name={lower} is_dll={} flags={flags:#x}",
                plan.is_dll
            ));
        }
        if !no_exec {
            if let Some(p) = ACTIVE.lock().as_mut() {
                p.module_index.publish(context.pid, lower, Some(load_base));
                if let Some(m) = p.modules.iter_mut().find(|m| m.base == load_base) {
                    m.attached = true;
                }
            }
        }
    }
    Some(load_base)
}

fn select_tls_slot(main_image: bool, next_dll_slot: usize) -> Result<usize, &'static str> {
    if main_image {
        return Ok(0);
    }
    if next_dll_slot == 0 || next_dll_slot >= MAX_TLS_MODULES {
        return Err("pe-tls-slots-exhausted");
    }
    Ok(next_dll_slot)
}

// ACTIVE serializes slot assignment through protection and publication. On failure
// the caller retires the private image; no TLS slot or pointer has been published.
fn finish_pe_tls_and_protect(
    p: &mut Win64Process,
    plan: &LoadedImagePlan,
    env: &HostEnv,
    reservation: &mut OwnedReservation,
    image_pages: usize,
    pid: u64,
    main_image: bool,
) -> Result<(PageStateMap, Vec<u64>), &'static str> {
    let mut pages = PageStateMap::new(image_pages, true, ReservationAccess::ReadOnly, false)?;
    for (span, section_access) in &plan.protections {
        let first = span.start / PAGE_BYTES as usize;
        let last = span.end.div_ceil(PAGE_BYTES as usize).min(image_pages);
        if first < last {
            pages.prepare_update()?;
            pages.set_range(first, last - first, true, access_from_section(*section_access), false);
        }
    }
    let Some(tls) = &plan.tls else {
        protect_pe_pages(env, reservation, &pages)?;
        return Ok((pages, Vec::new()));
    };
    let next = 1 + p.module_tls.iter().filter(|m| m.pid == pid).map(|m| m.slot).max().unwrap_or(0);
    let slot = select_tls_slot(main_image, next)?;
    let zero_fill = tls.size_of_zero_fill as usize;
    let size = plan.tls_template.len().checked_add(zero_fill).ok_or("pe-tls-size-invalid")?.max(16);
    let mut block = Vec::new();
    block.try_reserve_exact(size).map_err(|_| "pe-tls-allocation-failed")?;
    block.extend_from_slice(&plan.tls_template);
    block.resize(size, 0);

    // TlsDirectory::parse validated all four bytes against the mapped image.
    unsafe { (tls.address_of_index as *mut u32).write_unaligned(slot as u32) };
    protect_pe_pages(env, reservation, &pages)?;

    if pid == p.pid {
        p.tls_pointers[slot] = block.as_ptr() as u64;
        p.tls_blocks.push(block);
    }
    for (&teb, worker) in &mut p.worker_tls {
        if read_teb_u64(teb, 0x40) == pid {
            worker.install_slot(slot, &plan.tls_template, zero_fill)?;
        }
    }
    if main_image && pid == p.pid {
        p.tls_template = plan.tls_template.clone();
        p.tls_zero_fill = zero_fill;
        p.tls_callbacks = tls.callback_vas.clone();
    }
    p.module_tls.push(ModuleTlsTemplate {
        pid,
        slot,
        load_base: plan.load_base,
        raw: plan.tls_template.clone(),
        zero_fill,
        callbacks: tls.callback_vas.clone(),
    });
    Ok((pages, tls.callback_vas.clone()))
}

fn validate_tls_callbacks(plan: LoadedImagePlan) -> Result<LoadedImagePlan, aluminos_win64::pe::PeError> {
    if let Some(tls) = &plan.tls {
        for &cb in &tls.callback_vas {
            let executable = cb.checked_sub(plan.load_base).is_some_and(|offset| {
                plan.protections.iter().any(|(span, access)| {
                    span.contains(&(offset as usize))
                        && matches!(access, SectionAccess::ReadExecute | SectionAccess::ReadWriteExecute)
                })
            });
            if !executable {
                crate::application_runtime::log_line(format_args!(
                    "AluminOS: win64-tls-invalid base={:#x} callback={cb:#x}", plan.load_base
                ));
                return Err(aluminos_win64::pe::PeError::Invalid);
            }
        }
    }
    Ok(plan)
}

fn reject_dll(entry: u64, base: u64, teb: u64, callbacks: &[u64]) {
    // Keep the mapping and TLS backing alive until all threads drain. A
    // callback may already have published pointers into them to a worker.
    crate::win64_extended::callback(entry, [base, 0, 0, 0], teb);
    for &cb in callbacks {
        crate::win64_extended::callback(cb, [base, 0, 0, 0], teb);
    }
    if let Some(p) = ACTIVE.lock().as_mut() {
        if let Some(i) = p.modules.iter().position(|m| m.base == base) {
            let m = p.modules.remove(i);
            // Deferred child attach has no enclosing LoadLibrary to unwind.
            if p.module_index.address(m.pid, &m.name, 0).is_some() {
                p.module_index.fail(m.pid, &m.name);
            }
        }
        p.module_tls.retain(|m| m.load_base != base);
    }
}

fn attach_dll(entry: u64, base: u64, teb: u64) -> u32 {
    // SAFETY: the live module owns the relocated PE entry, and the calling
    // thread has installed the process TLS blocks in its TEB.
    unsafe { call_win64_callback(entry, base, 1, 0, 0, teb) as u32 }
}

fn attach_tls_callbacks(name: &str, callbacks: &[u64], base: u64, teb: u64) {
    for &cb in callbacks {
        crate::application_runtime::log_line(format_args!(
            "AluminOS: win64-tls-attach name={name} callback={cb:#x}"
        ));
        // The loader validated each relocated callback before publishing the module.
        unsafe { call_win64_callback(cb, base, 1, 0, 0, teb) };
        crate::application_runtime::log_line(format_args!(
            "AluminOS: win64-tls-attached name={name} callback={cb:#x}"
        ));
    }
}

fn pe_command_line(path: &str, args: &[String]) -> String {
    let mut line = String::new();
    for arg in core::iter::once(path).chain(args.iter().map(String::as_str)) {
        if !line.is_empty() {
            line.push(' ');
        }
        if !arg.contains([' ', '\t', '"']) {
            line.push_str(arg);
            continue;
        }
        line.push('"');
        let mut slashes = 0;
        for ch in arg.chars() {
            if ch == '\\' {
                slashes += 1;
                continue;
            }
            let escapes = if ch == '"' { 2 * slashes + 1 } else { slashes };
            line.extend(core::iter::repeat_n('\\', escapes));
            line.push(ch);
            slashes = 0;
        }
        line.extend(core::iter::repeat_n('\\', 2 * slashes));
        line.push('"');
    }
    line
}

#[cfg(test)]
#[test]
fn game_command_line_preserves_windows_argument_boundaries() {
    let path = "/native/games/Cyberpunk 2077/bin/x64/Cyberpunk2077.exe";
    let args = ["--benchmark", "two words", r#"a"b"#, r"C:\game data\"].map(String::from);
    assert_eq!(pe_command_line(path, &args),
        r#""/native/games/Cyberpunk 2077/bin/x64/Cyberpunk2077.exe" --benchmark "two words" "a\"b" "C:\game data\\""#);
}

fn prepare_pe_into_owned_res(
    pe: &PeImage<'_>,
    load_base: u64,
    context: LoaderContext,
    missing_import: &mut Option<String>,
) -> Result<LoadedImagePlan, aluminos_win64::pe::PeError> {
    // SAFETY: caller committed `image_bytes >= pe.size_of_image` RW pages exclusively owned here.
    let image_dest = unsafe {
        core::slice::from_raw_parts_mut(load_base as *mut u8, pe.size_of_image as usize)
    };
    LoadedImagePlan::prepare_into(pe, load_base, image_dest, &mut |dll, sym| {
        match resolve_import_symbol(dll, sym, context, 0) {
            Some(addr) => Some(addr),
            None => {
                if missing_import.is_none() {
                    *missing_import = Some(alloc::format!("{dll}!{sym:?}"));
                }
                None
            }
        }
    })
    .and_then(validate_tls_callbacks)
}

fn resolve_child_exe_path(exe_token: &str, cwd: Option<&str>, parent_exe_dir: &str) -> Option<String> {
    let backend = get_backend().ok()?;
    let mut candidates: Vec<String> = Vec::new();
    let has_sep = exe_token.contains('\\') || exe_token.contains('/');
    let has_ext = exe_token
        .rsplit(|c| c == '\\' || c == '/')
        .next()
        .is_some_and(|b| b.contains('.'));
    let push_with_exe = |out: &mut Vec<String>, base: String| {
        if !has_ext {
            out.push(alloc::format!("{base}.exe"));
        }
        out.push(base);
    };
    if has_sep {
        push_with_exe(&mut candidates, normalize_win_path(exe_token));
    } else {
        if let Some(d) = cwd {
            let norm_dir = normalize_win_path(d);
            push_with_exe(&mut candidates, alloc::format!("{}/{exe_token}", norm_dir.trim_end_matches('/')));
        }
        if !parent_exe_dir.is_empty() {
            push_with_exe(&mut candidates, alloc::format!("{}/{exe_token}", parent_exe_dir.trim_end_matches('/')));
        }
        push_with_exe(&mut candidates, alloc::format!("/native/win64/Steam/{exe_token}"));
        push_with_exe(&mut candidates, alloc::format!("/native/win64/{exe_token}"));
    }
    for cand in candidates {
        if let Some((resolved, stat)) = resolve_ext4_path_with_stat(backend, &cand) {
            if stat.kind == crate::win64_page_cache::CachedFileKind::Regular {
                return Some(String::from(resolved.as_ref()));
            }
        }
    }
    None
}

fn spawn_child_process_impl(
    identity: Option<aluminos_win64::security::Token>,
    app: Option<&str>,
    cmd: Option<&str>,
    cwd: Option<&str>,
    env_override: Option<BTreeMap<String, String>>,
    std_handles_opt: Option<[u64; 3]>,
    inherit: bool,
    handles: Option<&[u64]>,
    deny_children:bool,
    jobs:&[u64],
    flags: u32,
) -> Result<(u64, u64, u32, u32), u32> {
    let parent_pid = win32_get_current_process_id();
    if crate::win64_multiprocess::with_child(parent_pid,|c|c.deny_children).unwrap_or(false) {
        return Err(5); // PROCESS_CREATION_CHILD_PROCESS_RESTRICTED
    }
    let env = HOST_ENV.get().ok_or(8u32)?;
    let (exe_token, full_cmd) =
        crate::win64_multiprocess::parse_create_process_spec(app, cmd).ok_or(87u32)?;
    let (parent_exe_dir, parent_env, parent_std) = {
        if let Some(res) = crate::win64_multiprocess::with_child(parent_pid, |c| {
            (c.exe_dir.clone(), c.env_vars.clone(), c.std_handles)
        }) {
            res
        } else {
            let guard = ACTIVE.lock();
            let p = guard.as_ref().ok_or(6u32)?;
            (p.exe_dir.clone(), p.env_vars.clone(), p.std_handles)
        }
    };
    let Some(mut launch_path) = resolve_child_exe_path(&exe_token, cwd, &parent_exe_dir) else {
        crate::application_runtime::log_line(format_args!(
            "AluminOS: win64-create-process-not-found exe={exe_token:?}"
        ));
        return Err(2); // ERROR_FILE_NOT_FOUND
    };
    let mut raw = read_ext4_file_mapped(&launch_path).map_err(|reason| {
        crate::application_runtime::log_line(format_args!(
            "AluminOS: win64-create-process-read-fail path={launch_path} reason={reason}"
        ));
        2u32
    })?;
    if matches!(
        aluminos_win64::nsis::classify_executable(&raw),
        aluminos_win64::nsis::ExecutableKind::Pe32Nsis { .. }
    ) {
        if identity.is_some() { return Err(50); }
        launch_path = crate::win64_installer::install_pe32_nsis(&launch_path, &raw)
            .map_err(|_| 193u32)?;
        raw = read_ext4_file_mapped(&launch_path).map_err(|_| 2u32)?;
    }
    let pe = PeImage::parse(&raw).map_err(|_| 193u32)?; // ERROR_BAD_EXE_FORMAT
    let image_bytes = ((u64::from(pe.size_of_image) + PAGE_BYTES - 1) / PAGE_BYTES) * PAGE_BYTES;
    if image_bytes == 0 || image_bytes > MAX_FILE_BYTES as u64 {
        return Err(193);
    }
    let image_pages = (image_bytes / PAGE_BYTES) as usize;
    let image_align = if image_bytes >= HUGEPAGE_BYTES { HUGEPAGE_BYTES } else { 65536 };
    let child_exe_dir = launch_path
        .rfind('/')
        .map_or_else(|| parent_exe_dir.clone(), |i| String::from(&launch_path[..i]));
    let mut isolated = if let Some(token) = identity.clone() {
        let child = crate::win64_isolated::Child::prepare(&pe, &full_cmd, &child_exe_dir, token)?;
        // The isolated worker has no handle broker yet.
        if inherit || std_handles_opt.is_some() {
            return Err(50);
        }
        Some(Box::new(child))
    } else {
        None
    };
    let (native, load_base, child_peb_va) = if let Some(child) = &isolated {
        (None, child.base(), child.peb())
    } else {
        let reservation = env.host.reserve_owned(image_bytes, image_align).map_err(|_| 8u32)?;
        let base = reservation.address();
        let mut peb = Box::new(Peb::init(base, win64_cpu_count() as u32));
        peb.process_heap = PROCESS_HEAP_HANDLE;
        let address = (&*peb as *const Peb) as u64;
        peb.process_parameters = address + 0x400;
        (Some((ImageReservation::new(env.host, reservation), peb)), base, address)
    };
    let child_pid = NEXT_PID.fetch_add(1, Ordering::Relaxed) as u32;
    let mut cmd_line_a = full_cmd.as_bytes().to_vec();
    cmd_line_a.push(0);
    let mut cmd_line_w: Vec<u16> = full_cmd.encode_utf16().collect();
    cmd_line_w.push(0);
    let exit_event = process_exit_event()?;
    let std_handles = std_handles_opt.unwrap_or(parent_std);
    let child_current_dir = match cwd.map(str::trim).filter(|s| !s.is_empty()) {
        Some(dir) => Arc::new(to_win_path(&normalize_win_path(dir))),
        None => get_current_dir(),
    };

    // Pre-register child record so DLL lookup sees `child_exe_dir` during import resolution.
    let proc_handle = crate::win64_multiprocess::register_child(
        crate::win64_multiprocess::ChildProcessRecord {
            parent: parent_pid,
            identity: identity.unwrap_or_else(crate::win64_security::session),
            deny_children,
            pid: child_pid,
            image_base: load_base,
            peb_va: child_peb_va,
            exe_path: launch_path.clone(),
            exe_dir: child_exe_dir.clone(),
            current_dir: child_current_dir,
            cmd_line_a,
            cmd_line_w,
            env_vars: env_override.unwrap_or(parent_env),
            std_handles,
            exit_event,
            exit_code: aluminos_win64::process::STILL_ACTIVE,
            exited: false,
            terminated: false,
        },
    )
    .ok_or_else(|| {
        cp2077::close_sync_handle(exit_event);
        8u32
    })?;

    // A loader or admission failure must not leave a live process record.
    struct PendingChild(u32,u64);
    impl Drop for PendingChild {
        fn drop(&mut self){
            SYNC_HANDLES.lock().retire(self.0);
            release_mappings(self.0);
            crate::win64_multiprocess::retire_pipes(self.0);
            crate::win64_user_gdi_ext::retire_user_objects(self.0);
            crate::win64_extended::retire_fls(self.0);
            crate::derpl_bridge::wtls_retire_process(self.0);
            crate::derpl_bridge::wth_retire_process(self.0);
            retire_dll_dirs(self.0);
            crate::win64_jobs::retire(self.0);
            let _=crate::win64_multiprocess::mark_child_exited(self.0,1);
            let _=crate::win64_multiprocess::close_process_handle(self.1);
        }
    }
    let pending=PendingChild(child_pid,proc_handle);
    crate::win64_jobs::start(parent_pid, child_pid, jobs)?;
    let bytes = isolated.as_ref().map_or(image_bytes, |child| child.bytes());
    let charge = crate::win64_jobs::ImageCharge::reserve(child_pid, bytes).ok_or(8u32)?;
    let entry_va = if let Some((mut image, child_peb)) = native {
        let image_res = image.reservation.as_mut().expect("unpublished PE image");
        commit_pe_backing_huge(env, image_res, &pe, image_pages).map_err(|_| 8u32)?;
        let context = LoaderContext { pid: u64::from(child_pid), teb: None };
        for dep in &pe.imports_dlls {
            if is_ucrt_pe_contract(dep) {
                let _ = load_pe_dll_into_active("ucrtbase.dll", context);
                continue;
            }
            if !is_vulkan_dll(dep) && !is_crt_dll(dep) && lookup_builtin_module(dep).is_none() {
                let _ = load_pe_dll_into_active(dep, context);
            }
        }

        let mut missing_import: Option<String> = None;
        let plan = match prepare_pe_into_owned_res(&pe, load_base, context, &mut missing_import) {
            Ok(p) => p,
            Err(err) => {
                if let Some(m) = missing_import {
                    crate::application_runtime::log_line(format_args!(
                        "AluminOS: win64-child-missing-import path={launch_path} {m}"
                    ));
                }
                crate::application_runtime::log_line(format_args!(
                    "AluminOS: win64-child-prepare-error path={launch_path} {err:?}"
                ));
                return Err(193);
            }
        };
        drop(pe);
        drop(raw);

        let entry_va = plan.entry_va;
        {
            let mut guard = ACTIVE.lock();
            let Some(p) = guard.as_mut() else {
                return Err(6);
            };
            let (pages, _tls_cbs) = match finish_pe_tls_and_protect(p, &plan, env, image_res, image_pages, context.pid, true) {
                Ok(res) => res,
                Err(_) => {
                    return Err(8);
                }
            };
            p.child_pebs.push(child_peb);
            p.insert_region(VirtualRegion {
                backing: VirtualBacking::Reservation(image.publish()),
                allocation_protect: PAGE_READONLY,
                pages,
                dirty_bytes: image_bytes,
                all_backed: false,
                rw_only: false,
                lazy_chunks: None,
            });
            p.module_index.publish_executable(context.pid, &basename_lower(&launch_path), load_base);
            p.modules.push(LoadedModule {
                pid: context.pid,
                name: basename_lower(&launch_path),
                full_path: launch_path.clone(),
                base: load_base,
                end: load_base + image_bytes,
                entry: entry_va,
                pdata_rva: plan.pdata.start as u32,
                pdata_size: plan.pdata.len() as u32,
                attached: true,
                exports: plan.exports,
            });
        }

        entry_va
    } else {
        load_base + u64::from(pe.entry_rva)
    };
    charge.publish();

    if inherit {
        crate::win64_multiprocess::inherit_pipes(parent_pid,child_pid,handles)?;
        inherit_mappings(parent_pid, child_pid, handles);
        inherit_sync(parent_pid, child_pid, handles)?;
    }
    let mut child_tid_val: u32 = 0;
    let thread_handle = spawn_win64_thread_for_process(
        isolated.take(),
        Some((u64::from(child_pid), child_peb_va)),
        entry_va,
        0,
        &mut child_tid_val as *mut u32,
        0,
        flags & 0x4, // CREATE_SUSPENDED
        WorkerKind::Child,
    );
    if thread_handle == 0 { return Err(8); }
    core::mem::forget(pending);
    let role = full_cmd.split_ascii_whitespace()
        .find_map(|arg| arg.strip_prefix("--type="))
        .filter(|value| value.len() <= 32 && value.bytes().all(|c| c.is_ascii_lowercase() || c == b'-'))
        .unwrap_or("main");
    crate::application_runtime::log_line(format_args!(
        "AluminOS: win64-child-spawned pid={child_pid} role={role} tid={child_tid_val} path={launch_path} base={load_base:#x} entry={entry_va:#x}"
    ));
    Ok((proc_handle, thread_handle, child_pid, child_tid_val))
}

fn run_pe_file(env: &HostEnv, path: &str, args: &[String], launch_source: u64) -> Result<u32, &'static str> {
    if PROCESS_EXITING.load(Ordering::Acquire) {
        if LIVE_WORKERS.load(Ordering::Acquire) != 0 {
            return Err("win64-drain-pending");
        }
        // A timed-out process may have finished draining since its last launch.
        if ACTIVE.lock().is_some() {
            retire_process(env);
        }
    }
    crate::application_runtime::log_line(format_args!("AluminOS: win64-load-start path={path}"));
    PRIMARY_EXIT_CODE.store(u64::MAX, Ordering::Release);
    PROCESS_EXITING.store(false, Ordering::Release);
    DISPLAY_MODE_OVERRIDE.store(0, Ordering::Release);
    crate::win64_crt::reset_crt_state();
    crate::win64_extended::reset_fls();
    crate::derpl_bridge::wtls_reset();
    crate::derpl_bridge::wth_reset();
    reset_dll_dirs();
    ensure_builtin_images(env)?;
    let mut launch_path = String::from(path);
    let mut raw = read_ext4_file_mapped(&launch_path)?;
    if matches!(
        aluminos_win64::nsis::classify_executable(&raw),
        aluminos_win64::nsis::ExecutableKind::Pe32Nsis { .. }
    ) {
        launch_path = crate::win64_installer::install_pe32_nsis(&launch_path, &raw)?;
        raw = read_ext4_file_mapped(&launch_path)?;
    }
    let path = launch_path.as_str();
    let pe = PeImage::parse(&raw).map_err(|_| "pe-parse-failed")?;
    crate::application_runtime::log_line(format_args!(
        "AluminOS: win64-load-parsed path={path} file_bytes={} image_bytes={} deps={}",
        raw.len(), pe.size_of_image, pe.imports_dlls.len()
    ));
    let image_bytes = ((u64::from(pe.size_of_image) + PAGE_BYTES - 1) / PAGE_BYTES) * PAGE_BYTES;
    if image_bytes == 0 || image_bytes > MAX_FILE_BYTES as u64 {
        return Err("pe-image-size-invalid");
    }
    let image_pages = (image_bytes / PAGE_BYTES) as usize;

    let image_align = if image_bytes >= HUGEPAGE_BYTES { HUGEPAGE_BYTES } else { 65536 };
    let mut image_res = env
        .host
        .reserve_owned(image_bytes, image_align)
        .map_err(|_| "reserve-image-failed")?;
    let huge_pages = match commit_pe_backing_huge(env, &mut image_res, &pe, image_pages) {
        Ok(n) => n,
        Err(err) => {
            if let Ok(retired) = env.host.retire_reserved(image_res) {
                retired.release();
            }
            return Err(err);
        }
    };
    if huge_pages > 0 {
        crate::application_runtime::log_line(format_args!(
            "AluminOS: win64-pe-huge path={path} huge_2m={huge_pages} huge_mb={}",
            huge_pages * 2
        ));
    }
    let load_base = image_res.address();

    let pid = NEXT_PID.fetch_add(1, Ordering::Relaxed);
    let tid = NEXT_TID.fetch_add(1, Ordering::Relaxed);

    let mut peb = Box::new(Peb::init(
        load_base,
        win64_cpu_count() as u32,
    ));
    peb.process_heap = PROCESS_HEAP_HANDLE;
    let peb_va = (&*peb as *const Peb) as u64;
    peb.process_parameters = peb_va + 0x400;

    let stack = native_stack_bounds();
    let (stack_limit, stack_base) = stack.as_ref().map_or((0, 0), |r| (r.start, r.end));
    let mut teb = Box::new(Teb::init(0, peb_va, stack_base, stack_limit, pid, tid));
    let teb_va = (&*teb as *const Teb) as u64;
    teb.self_ptr = teb_va;
    let _sched_teb = SchedTebGuard::register(teb_va);
    let main_rsp_anchor: u64 = 0;
    let _ = crate::derpl_bridge::wth_register(
        tid,
        pid as u32,
        teb_va,
        stack_limit,
        stack_base,
        0,
        false,
    );
    let _ = crate::derpl_bridge::wth_bind_stack(
        tid,
        teb_va,
        stack_limit,
        stack_base,
        (&raw const main_rsp_anchor) as u64,
    );
    teb.home_cpu = crate::arch::runtime::current_cpu_index().map_or(u32::MAX, |c| c as u32);
    let tls_pointers = Box::new([0u64; MAX_TLS_MODULES]);
    teb.tls_pointer = tls_pointers.as_ptr() as u64;

    let exe_dir = path
        .rfind('/')
        .map_or_else(|| String::from("/native/win64"), |i| String::from(&path[..i]));
    let mut stdin_redirect: Option<String> = None;
    let mut extra_env: Vec<(String, String)> = Vec::new();
    let mut filtered_args: Vec<String> = Vec::with_capacity(args.len());
    let mut ai = 0usize;
    while ai < args.len() {
        if let Some(kv) = args[ai].strip_prefix("--env=") {
            if let Some((k, v)) = kv.split_once('=') {
                extra_env.push((String::from(k), String::from(v)));
            }
            ai += 1;
        } else if args[ai] == "<" && ai + 1 < args.len() {
            stdin_redirect = Some(args[ai + 1].clone());
            ai += 2;
        } else if let Some(rest) = args[ai].strip_prefix('<') {
            if !rest.is_empty() {
                stdin_redirect = Some(String::from(rest));
                ai += 1;
            } else {
                filtered_args.push(args[ai].clone());
                ai += 1;
            }
        } else {
            filtered_args.push(args[ai].clone());
            ai += 1;
        }
    }
    let command_line = pe_command_line(path, &filtered_args);
    let mut cmd_line_a = command_line.as_bytes().to_vec();
    cmd_line_a.push(0);
    let mut cmd_line_w: Vec<u16> = command_line.encode_utf16().collect();
    cmd_line_w.push(0);

    let mut env_vars = BTreeMap::new();
    env_vars.insert(String::from("DXVK_LOG_LEVEL"), String::from("error"));
    env_vars.insert(String::from("DXVK_LOG_PATH"), String::from("none"));
    env_vars.insert(String::from("DXVK_STATE_CACHE"), String::from("0"));
    env_vars.insert(String::from("VKD3D_DEBUG"), String::from("err"));
    env_vars.insert(String::from("VKD3D_FEATURE_LEVEL"), String::from("12_1"));
    for (k, v) in extra_env {
        env_vars.insert(k, v);
    }
    env_vars.insert(String::from("USERPROFILE"), String::from(r"C:\home\browser\win64"));
    env_vars.insert(
        String::from("LOCALAPPDATA"),
        String::from(r"C:\home\browser\win64\AppData\Local"),
    );
    env_vars.insert(
        String::from("APPDATA"),
        String::from(r"C:\home\browser\win64\AppData\Roaming"),
    );
    env_vars.insert(String::from("TEMP"), String::from(r"C:\tmp"));
    env_vars.insert(String::from("TMP"), String::from(r"C:\tmp"));

    let proc_state = Win64Process {
        image_base: load_base,
        image_end: load_base + image_bytes,
        pid,
        peb_va,
        launch_source,
        desktop_started: false,
        last_vk_instance: 0,
        vk_instance_refs: 0,
        vk_devices: Vec::new(),
        vk_surfaces: Vec::new(),
        vk_swapchains: Vec::new(),
        windows: UserWindows::default(),
        modules: Vec::new(),
        module_index: ModuleIndex::default(),
        stacks: stack.into_iter().map(|r| (teb_va, r)).collect(),
        module_tls: Vec::new(),
        // Reserve TLS slot 0 for the main executable (MSVC EXE code hardcodes [gs:0x58][0]).
        exe_path: String::from(path),
        exe_dir: exe_dir.clone(),
        std_handles: [CONSOLE_STDIN_HANDLE,CONSOLE_STDOUT_HANDLE,CONSOLE_STDERR_HANDLE],
        error_mode: 0,
        socket_errors: BTreeMap::new(),
        address_strings: BTreeMap::new(),
        affinity_masks: BTreeMap::new(),
        env_vars,
        env_cstrs: BTreeMap::new(),
        tls_template: Vec::new(),
        tls_zero_fill: 0,
        tls_callbacks: Vec::new(),
        veh: VehRegistry::new(),
        seh_dispatch_stacks: BTreeMap::new(),
        regions: Vec::new(),
        va_cache_small: Vec::new(),
        va_cache_small_bytes: 0,
        va_cache_huge: Vec::new(),
        va_cache_huge_bytes: 0,
        va_cache_lazy: Vec::new(),
        va_cache_lazy_committed_bytes: 0,
        heap_blocks: BTreeMap::new(),
        cmd_line_a,
        cmd_line_w,
        _peb: peb,
        _teb: teb,
        child_pebs: Vec::new(),
        tls_pointers,
        tls_blocks: Vec::new(),
        tls_expansion_blocks: Vec::new(),
        worker_tls: BTreeMap::new(),
    };

    {
        let mut active = ACTIVE.lock();
        if active.is_some() {
            drop(active);
            if let Ok(retired) = env.host.retire_reserved(image_res) {
                retired.release();
            }
            proc_state.retire_local_only(env.host);
            return Err("win64-busy");
        }
        *active = Some(proc_state);
    }
    crate::derpl_bridge::wtls_reset();
    fast_file_reset_all();
    mapping_reset_all();
    search_reset_all();
    {
        let mut sync = SYNC_HANDLES.lock();
        sync.primary = pid as u32;
        sync.threads.insert(tid, pid as u32);
    }
    let Ok(primary_exit_ev) = process_exit_event() else {
        reset_sync();
        if let Ok(retired) = env.host.retire_reserved(image_res) { retired.release(); }
        let failed = ACTIVE.lock().take();
        if let Some(p) = failed { p.retire_all(env.host); }
        return Err("win64-sync-capacity");
    };
    crate::win64_multiprocess::init_primary(pid as u32, primary_exit_ev);
    let _ = crate::win64_multiprocess::register_thread(pid as u32, tid);
    flush_stdout_batch(true);
    if let Some(reg_bytes) = read_ext4_file_opt("/native/win64/registry.bin") {
        let _ = crate::win64_registry::restore_snapshot(&reg_bytes);
    }
    let _ = crate::win64_sysinfo_fs::ensure_hosts_file();
    let dpapi_key = read_ext4_file_opt("/native/win64/dpapi.key")
        .and_then(|bytes| <[u8; 32]>::try_from(bytes.as_slice()).ok())
        .or_else(|| {
            let mut key = [0u8; 32];
            crate::arch::entropy::fill(&mut key).ok()?;
            let _ = write_ext4_file_opt("/native/win64/dpapi.key", &key);
            Some(key)
        });
    if let Some(key) = dpapi_key {
        let _ = crate::win64_crypto::install_dpapi_key(key);
    }
    set_current_dir_shared(alloc::format!("C:{}", exe_dir.replace('/', "\\")));
    if let Some(ref stdin_path) = stdin_redirect {
        let h = open_win32_file_with_flags(teb_va, stdin_path, 0x8000_0000, 3, 0,false);
        if h != INVALID_HANDLE_VALUE {
            if let Some(proc_state) = ACTIVE.lock().as_mut() {
                proc_state.std_handles[0] = h;
            }
        }
    }
    install_pf_handler(win64_pf_handler);
    install_seh_handlers(win64_raise_exception_rust, win64_rtl_unwind_ex_rust);

    // Pre-load any statically imported non-builtin DLLs before resolving the EXE's IAT.
    let context = LoaderContext { pid, teb: Some(teb_va) };
    for dep in &pe.imports_dlls {
        if is_ucrt_pe_contract(dep) {
            let _ = load_pe_dll_into_active("ucrtbase.dll", context);
            continue;
        }
        if !is_vulkan_dll(dep) && !is_crt_dll(dep) && lookup_builtin_module(dep).is_none() {
            let _ = load_pe_dll_into_active(dep, context);
        }
    }

    let mut missing_import: Option<String> = None;
    let plan = match prepare_pe_into_owned_res(&pe, load_base, context, &mut missing_import) {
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
            clear_pf_handler();
            clear_seh_handlers();
            let _ = crate::win64_multiprocess::reset_all();
            fast_file_reset_all();
            mapping_reset_all();
            search_reset_all();
            reset_sync();
            while VA_CACHE_SCRUB_IN_FLIGHT.load(Ordering::Acquire) {
                core::hint::spin_loop();
            }
            VA_CACHE_SCRUB_WAKE.store(false, Ordering::Release);
            let finished = ACTIVE.lock().take();
            if let Some(finished) = finished {
                finished.retire_all(env.host);
            }
            return Err("pe-prepare-failed");
        }
    };

    drop(pe);
    drop(raw);

    let tls_callbacks;
    {
        let mut guard = ACTIVE.lock();
        let result = guard.as_mut().ok_or("win64-process-missing").and_then(|p|
            finish_pe_tls_and_protect(p, &plan, env, &mut image_res, image_pages, pid, true)
        );
        let pages;
        (pages, tls_callbacks) = match result {
            Ok(result) => result,
            Err(err) => {
                let finished = guard.take();
                drop(guard);
                if let Ok(retired) = env.host.retire_reserved(image_res) {
                    retired.release();
                }
                clear_pf_handler();
                clear_seh_handlers();
                fast_file_reset_all();
                mapping_reset_all();
                search_reset_all();
                reset_sync();
                if let Some(p) = finished {
                    p.retire_all(env.host);
                }
                return Err(err);
            }
        };
        if let Some(p) = guard.as_mut() {
            p.insert_region(VirtualRegion {
                backing: VirtualBacking::Reservation(image_res),
                allocation_protect: PAGE_READONLY,
                pages,
                dirty_bytes: image_bytes,
                all_backed: false,
                rw_only: false,
                lazy_chunks: None,
            });
            p.module_index.publish_executable(pid, &basename_lower(path), load_base);
            p.modules.push(LoadedModule {
                pid,
                name: basename_lower(path),
                full_path: String::from(path),
                base: load_base,
                end: load_base + image_bytes,
                entry: plan.entry_va,
                pdata_rva: plan.pdata.start as u32,
                pdata_size: plan.pdata.len() as u32,
                attached: true,
                exports: plan.exports,
            });
        }
    }

    attach_tls_callbacks(path, &tls_callbacks, load_base, teb_va);
    let count = ACTIVE.lock().as_ref().map_or(0, |p| p.modules.len());
    let entry = plan.entry_va;
    let home = crate::arch::runtime::current_cpu_index().unwrap_or(0);
    crate::application_runtime::log_line(format_args!(
        "AluminOS: win64-exe-enter path={path} home={home} base={load_base:#x} entry={entry:#x} modules={count}"
    ));
    // SAFETY: entry VA is relocated inside RX PE image; TEB/PEB remain live across the call.
    let exit_code = unsafe { call_win64_with_exit(plan.entry_va, 0, 0, 0, 0, teb_va) };

    // A worker can request ExitProcess before the initial thread returns.
    let exit_code = PRIMARY_EXIT_CODE.compare_exchange(
        u64::MAX, u64::from(exit_code), Ordering::AcqRel, Ordering::Acquire,
    ).err().map_or(exit_code, |first| first as u32);
    PROCESS_EXITING.store(true, Ordering::Release);
    complete_sync_thread(tid, exit_code);
    flush_stdout_batch(true);
    crate::application_runtime::log_line(format_args!(
        "AluminOS: win64-exit-code path={path} exit={exit_code} live_workers={}",
        LIVE_WORKERS.load(Ordering::Acquire)
    ));
    drain_worker_pool();
    wake_all_tids();

    // Wait for any spawned or pooled Win64 worker threads to leave PE code before retiring the image.
    let drain_deadline = Host::now_ns(env.host).saturating_add(5_000_000_000);
    while (LIVE_WORKERS.load(Ordering::Acquire) > 0
        || POOLED_PTHREADS_ALIVE.load(Ordering::Acquire) > 0)
        && Host::now_ns(env.host) < drain_deadline
    {
        drain_worker_pool();
        if let Ok(home) = crate::browser_smp::homes().current() {
            home.yield_now();
        } else {
            core::hint::spin_loop();
        }
    }
    flush_all_win32_files();

    let workers = LIVE_WORKERS.load(Ordering::Acquire);
    if workers != 0 {
        crate::application_runtime::log_line(format_args!(
            "AluminOS: win64-drain-timeout live_workers={workers}"
        ));
        flush_stdout_batch(true);
        return Err("win64-drain-timeout");
    }
    retire_process(env);
    Ok(exit_code)
}

unsafe fn lookup_vk_device_proc(
    inst: *mut c_void,
    device: *mut c_void,
    name: &core::ffi::CStr,
) -> Option<*const c_void> {
    if inst.is_null() {
        return None;
    }
    unsafe {
        if !device.is_null() {
            if let Some(raw_gdpa) =
                aluminos_window_v1_vulkan_proc(inst, c"vkGetDeviceProcAddr".as_ptr())
            {
                let gdpa: unsafe extern "C" fn(*mut c_void, *const c_char) -> *const c_void =
                    core::mem::transmute(raw_gdpa);
                let f = gdpa(device, name.as_ptr());
                if !f.is_null() {
                    return Some(f);
                }
            }
        }
        aluminos_window_v1_vulkan_proc(inst, name.as_ptr()).map(|f| f as *const c_void)
    }
}

type VkDestroyHandle = unsafe extern "C" fn(*mut c_void, *const c_void);

fn retire_process(env: &HostEnv) {
    crate::win64_winsock::reset_process();
    let (desktop_started, primary_pid, leftover_vk_instance, leftover_vk_devices, leftover_vk_surfaces, leftover_vk_swapchains) = {
        let mut guard = ACTIVE.lock();
        if let Some(p) = guard.as_mut() {
            p.vk_instance_refs = 0;
            (
                core::mem::replace(&mut p.desktop_started, false),
                p.pid as u32,
                core::mem::replace(&mut p.last_vk_instance, 0),
                core::mem::take(&mut p.vk_devices),
                core::mem::take(&mut p.vk_surfaces),
                core::mem::take(&mut p.vk_swapchains),
            )
        } else {
            (false, 0, 0, Vec::new(), Vec::new(), Vec::new())
        }
    };
    if desktop_started {
        unsafe {
            // Strict Vulkan teardown order: idle devices -> destroy swapchains ->
            // destroy devices -> destroy surfaces -> destroy instance -> destroy windows.
            let mut instances: Vec<u64> = Vec::new();
            if leftover_vk_instance != 0 {
                instances.push(leftover_vk_instance);
            }
            for &(inst, _, _) in &leftover_vk_devices {
                if inst != 0 && !instances.contains(&inst) { instances.push(inst); }
            }
            for &(inst, _, _) in &leftover_vk_surfaces {
                if inst != 0 && !instances.contains(&inst) { instances.push(inst); }
            }
            let primary_inst = instances.first().copied().unwrap_or(0) as *mut c_void;
            for &(inst_u64, device_u64, _) in &leftover_vk_devices {
                let inst = if inst_u64 != 0 { inst_u64 as *mut c_void } else { primary_inst };
                let device = device_u64 as *mut c_void;
                if let Some(raw) = lookup_vk_device_proc(inst, device, c"vkDeviceWaitIdle") {
                    let wait: unsafe extern "C" fn(*mut c_void) -> i32 = core::mem::transmute(raw);
                    wait(device);
                }
            }
            for &(device_u64, swapchain) in &leftover_vk_swapchains {
                let inst = leftover_vk_devices
                    .iter()
                    .find(|&&(_, d, _)| d == device_u64)
                    .map(|&(i, _, _)| i as *mut c_void)
                    .filter(|p| !p.is_null())
                    .unwrap_or(primary_inst);
                let device = device_u64 as *mut c_void;
                if let Some(raw) = lookup_vk_device_proc(inst, device, c"vkDestroySwapchainKHR") {
                    let destroy: unsafe extern "C" fn(*mut c_void, u64, *const c_void) = core::mem::transmute(raw);
                    destroy(device, swapchain, ptr::null());
                }
            }
            for &(inst_u64, device_u64, _) in &leftover_vk_devices {
                let inst = if inst_u64 != 0 { inst_u64 as *mut c_void } else { primary_inst };
                let device = device_u64 as *mut c_void;
                if let Some(raw) = lookup_vk_device_proc(inst, device, c"vkDestroyDevice") {
                    let destroy: VkDestroyHandle = core::mem::transmute(raw);
                    destroy(device, ptr::null());
                }
            }
            for &(inst_u64, surface, _) in &leftover_vk_surfaces {
                let inst = if inst_u64 != 0 { inst_u64 as *mut c_void } else { primary_inst };
                if !inst.is_null() {
                    if let Some(raw) = aluminos_window_v1_vulkan_proc(inst, c"vkDestroySurfaceKHR".as_ptr()) {
                        let destroy: unsafe extern "C" fn(*mut c_void, u64, *const c_void) = core::mem::transmute(raw);
                        destroy(inst, surface, ptr::null());
                    }
                }
            }
            for inst_u64 in instances {
                let inst = inst_u64 as *mut c_void;
                if let Some(raw_fn) =
                    aluminos_window_v1_vulkan_proc(inst, c"vkDestroyInstance".as_ptr())
                {
                    let native: VkDestroyHandle = core::mem::transmute(raw_fn);
                    native(inst, ptr::null());
                }
            }
        }
    }
    retire_windows(WindowRemoval::Process(primary_pid));
    if desktop_started { crate::desktop_window::aluminos_desktop_sdl_stop(); }
    reset_sysv_thunks();
    crate::win64_crt::reset_crt_state();
    crate::win64_extended::reset_fls();
    crate::derpl_bridge::wtls_reset();
    crate::derpl_bridge::wth_reset();
    reset_dll_dirs();
    crate::win64_sync_once::reset_process_state();
    crate::win64_sysinfo_fs::reset_process_state();
    crate::win64_crypto::reset_process_state();
    crate::win64_desktop_ext::reset_process_state();
    crate::win64_extended::reset_process_state();
    registered_wait::reset();
    crate::win64_sysapi::reset_process_state();
    crate::win64_winhttp::reset_process_state();
    crate::win64_audio::reset_process();
    let _ = crate::win64_registry::flush_snapshot();
    crate::win64_registry::reset_process();
    crate::win64_gdi::reset_process();

    clear_pf_handler();
    clear_seh_handlers();
    let _ = crate::win64_multiprocess::reset_all();
    fast_file_reset_all();
    mapping_reset_all();
    search_reset_all();
    flush_stdout_batch(true);
    set_current_dir_shared(String::from(r"C:\"));
    reset_sync();
    TID_TOKENS.lock().clear();
    for shard in &SRW_WAIT_SHARDS {
        shard.lock().clear();
    }
    for shard in &CV_WAIT_SHARDS {
        shard.lock().clear();
    }
    for shard in &ADDR_WAIT_SHARDS {
        shard.lock().clear();
    }
    INIT_ONCE_WAITERS_MAP.lock().clear();
    CV_WAITERS_UNALIGNED.store(0, Ordering::Release);
    for shard in &ADDR_WAITERS {
        shard.0.store(0, Ordering::Release);
    }
    INIT_ONCE_WAITERS.store(0, Ordering::Release);
    clear_open_read_files();
    WIN32_HAS_MESSAGES.store(false, Ordering::Release);
    WIN64_MOUSE_IN_POINTER.store(false, Ordering::Release);
    SEH_RAISE_LOGGED.store(0, Ordering::Release);
    SEH_RESUME_LOGGED.store(0, Ordering::Release);
    if LIVE_WORKERS.load(Ordering::Acquire) == 0 {
        NEXT_TID.store(1000, Ordering::Release);
    }
    for slot in [
        &VK_CMD_LINE_WIDTH,
        &VK_CMD_DEPTH_BIAS,
        &VK_CMD_BLEND_CONSTANTS,
        &VK_CMD_DEPTH_BOUNDS,
        &VK_CMD_MIN_SAMPLE_SHADING,
        &VK_CMD_EXTRA_PRIM_OVEREST,
        &VK_SET_MEM_PRIORITY,
        &VK_QUEUE_SUBMIT,
        &VK_QUEUE_SUBMIT2,
        &VK_QUEUE_PRESENT_KHR,
        &VK_QUEUE_WAIT_IDLE,
        &VK_QUEUE_BIND_SPARSE,
        &VK_DEVICE_WAIT_IDLE,
    ] {
        slot.store(0, Ordering::Release);
    }
    VK_QUEUE_LOCKED.store(false, Ordering::Release);
    while VA_CACHE_SCRUB_IN_FLIGHT.load(Ordering::Acquire) {
        core::hint::spin_loop();
    }
    VA_CACHE_SCRUB_WAKE.store(false, Ordering::Release);
    let finished = ACTIVE.lock().take();
    if let Some(finished) = finished {
        finished.retire_all(env.host);
    }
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
    ranges: &[(u64, u64)],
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
    if ranges.iter().any(|&(s, e)| ctx.rip >= s && ctx.rip < e) {
        frame.rip = ctx.rip;
    }
    frame.rflags = (frame.rflags & !STATUS_ARITHMETIC_RFLAGS)
        | (u64::from(ctx.eflags) & STATUS_ARITHMETIC_RFLAGS);
}

fn trace_guest_frames(frame: &Win64TrapFrame, pc: u64) {
    if !crate::browser_guest::wait_tracing::enabled() { return; }
    let mut ctx = context_from_trap(frame);
    ctx.rip = pc;
    let tid = current_win64_tid(frame.teb_va);
    walk_guest_frames(frame.teb_va, ctx, |depth, module, offset| {
        crate::application_runtime::log_line(format_args!(
            "AluminOS: win64-frame tid={tid} n={depth} {}+{offset:#x}", module.name
        ));
    });
}

fn walk_guest_frames(teb: u64, mut ctx: aluminos_win64::seh::Win64Context,
                     mut visit: impl FnMut(usize, &LoadedModule, u64)) {
    let Some(guard) = ACTIVE.try_lock() else { return };
    let Some(process) = guard.as_ref() else { return };
    let Some(stack) = process.stacks.get(&teb) else { return };
    let read = |addr: u64| {
        if addr < stack.start || addr.checked_add(8)? > stack.end { return None; }
        crate::win64_extended::get::<u64>(addr)
    };
    for depth in 0..12 {
        let Some(m) = process.modules.iter().find(|m| (m.base..m.end).contains(&ctx.rip)) else { break };
        visit(depth, m, ctx.rip - m.base);
        // SAFETY: the live module reservation spans [base, end) and the
        // ACTIVE guard pins it throughout this read-only unwind.
        let image = unsafe { core::slice::from_raw_parts(m.base as *const u8, (m.end - m.base) as usize) };
        if aluminos_win64::seh::walk_frame(image, m.base, m.pdata_rva, m.pdata_size, &mut ctx, &read).is_none() {
            break;
        }
    }
}

extern "C" fn win64_pf_handler(frame: &mut Win64TrapFrame) -> u64 {
    let Some(env) = HOST_ENV.get() else {
        return 0;
    };
    let is_single_step = frame.error_code == 0x7fff_0001;
    if is_single_step {
        // Clear architectural TF before delivering EXCEPTION_SINGLE_STEP to VEH
        // (matches Windows x64 kernel semantics; VEH may set EFlags.TF to continue stepping).
        frame.rflags &= !0x0100;
    } else if (frame.rflags & 0x200) == 0 {
        // Never attempt Win64 `#PF` handling or lock retries if the fault
        // occurred inside an IRQ-masked kernel critical section.
        return 0;
    }
    let instruction = frame.instruction_exception();
    let is_page_fault = !is_single_step && instruction.is_none();
    let fault_addr = if is_page_fault { frame.fault_addr } else { 0 };
    let write_flag = if (frame.error_code & 2) != 0 { 1u64 } else { 0u64 };
    let exec_flag = (frame.error_code & 16) != 0;

    let (exception_code, handlers, ranges, thread_stack, guest_va) = {
        let Some(mut guard) = ACTIVE.try_lock() else {
            // ACTIVE is currently held (by a peer CPU that may be waiting on a TLB
            // shootdown); return 1 to retry the faulting instruction with IF=1.
            // Replay software traps too. Never resume past an INT3 or INT
            // 29h just because another CPU is updating the loader state.
            if let Some((_, pc)) = instruction {
                if pc >= 1 << 47 { return 0; }
                frame.rip = pc;
            }
            return 1;
        };
        let Some(proc_state) = guard.as_mut() else {
            return 0;
        };
        if let Some((code, pc)) = instruction {
            let Some(module) = proc_state.modules.iter().find(|m| (m.base..m.end).contains(&pc)) else {
                return 0;
            };
            crate::application_runtime::log_line(format_args!(
                "AluminOS: win64-instruction-exception tid={} code={code:#x} at {}+{:#x}",
                current_win64_tid(frame.teb_va), module.name, pc - module.base
            ));
            // INT 29h is noncontinuable and cannot be handled by VEH.
            if code == 0xc000_0409 {
                let stack = proc_state.stacks.get(&frame.teb_va).map(|s| (s.start, s.end));
                drop(guard);
                win64_event(format_args!("fastfail reason={}", frame.rcx as u32));
                trace_guest_frames(frame, pc);
                frame.redirect_to_exit(stack, code, win64_fault_exit_trampoline as *const () as u64);
                return 1;
            }
        }
        if is_page_fault && frame.rip == 0 {
            let caller = frame.rsp.checked_add(8).filter(|&end| {
                frame.rsp != 0 && (proc_state.stacks.get(&frame.teb_va)
                    .is_some_and(|stack| frame.rsp >= stack.start && end <= stack.end)
                    || env.host.normal_physical_extent(aluminos_memory::VirtAddr::new(frame.rsp), 8)
                        .ok().flatten().is_some())
            })
            // SAFETY: the complete interrupted stack word is in a known stack or normal RW mapping.
            .map(|_| unsafe { (frame.rsp as *const u64).read_unaligned() });
            let (name, rva) = caller.and_then(|addr| proc_state.modules.iter()
                .find(|m| (m.base..m.end).contains(&addr))
                .map(|m| (m.name.as_str(), addr - m.base))).unwrap_or(("unknown", 0));
            crate::application_runtime::log_line(format_args!(
                "AluminOS: win64-null-call caller={name}+{rva:#x} rip=0 rsp={:#x} rcx={:#x} rdx={:#x}",
                frame.rsp, frame.rcx, frame.rdx
            ));
        }
        let mut code = if let Some((status, _)) = instruction {
            status
        } else if is_single_step {
            0x8000_0004 // STATUS_SINGLE_STEP
        } else {
            STATUS_ACCESS_VIOLATION
        };
        let guest_pid = read_teb_u64(frame.teb_va, 0x40) as u32;
        let pe_stack = proc_state.stacks.get(&frame.teb_va).is_some_and(|s| s.contains(&frame.rsp));
        let guest_va = frame.rip < (1 << 47) && pe_stack &&
            (proc_state.find_region(frame.rip).is_some()
                || proc_state.modules.iter().any(|m| (m.base..m.end).contains(&frame.rip)));
        if is_page_fault {
            if let Some(region) = proc_state.find_region_mut(fault_addr) {
                let page_idx = ((fault_addr - region.base()) / PAGE_BYTES) as usize;
                let state = region.pages.get(page_idx);
                if state.committed && !state.guard && region.lazy_chunks.is_some() {
                    let chunk_idx = ((fault_addr - region.base()) / LAZY_CHUNK_BYTES) as usize;
                    match commit_lazy_chunk(env, region, chunk_idx, true) {
                        LazyCommit::NewlyCommitted => {
                            PROF_LAZY_FAULTS.fetch_add(1, Ordering::Relaxed);
                            return 1;
                        }
                        LazyCommit::AlreadyCommitted => {
                            let access_ok = match state.access {
                                ReservationAccess::ReadWrite => !exec_flag,
                                ReservationAccess::ReadOnly => write_flag == 0 && !exec_flag,
                                ReservationAccess::ReadExecute => write_flag == 0,
                                ReservationAccess::NoAccess => false,
                            };
                            if access_ok {
                                return 1;
                            }
                        }
                        LazyCommit::Failed => {}
                    }
                }
                // Some JITs request PAGE_EXECUTE_READWRITE at commit and
                // never publish with VirtualProtect. Honor only that request,
                // using a completed TLB shootdown before retrying execution.
                if state.committed && !state.guard && guest_va && guest_pid != 0
                    && state.dynamic_pid == guest_pid && frame.error_code & !0x13 == 0
                    && (exec_flag != (write_flag != 0))
                {
                    let target = if exec_flag { ReservationAccess::ReadExecute } else { ReservationAccess::ReadWrite };
                    if state.access == target { return 1; } // a peer switched this page
                    if region.pages.prepare_update().is_ok()
                        && let VirtualBacking::Reservation(res) = &mut region.backing
                        && env.host.protect_reserved_dynamic(res, page_idx as u64 * PAGE_BYTES,
                            PAGE_BYTES, target, &WIN64_CPU_MASK).is_ok()
                    {
                        region.rw_only = false;
                        region.pages.set_protection(page_idx, 1, true, target, false, guest_pid);
                        if crate::browser_guest::wait_tracing::enabled() {
                            static TRANSITIONS: AtomicU32 = AtomicU32::new(0);
                            if TRANSITIONS.fetch_add(1, Ordering::Relaxed) < 8 {
                                crate::application_runtime::log_line(format_args!(
                                    "AluminOS: win64-dynamic-code pid={guest_pid} access={target:?}"));
                            }
                        }
                        return 1;
                    }
                }
                if crate::browser_guest::wait_tracing::enabled() {
                    crate::application_runtime::log_line(format_args!(
                        "AluminOS: win64-fault-region tid={} base={:#x} page={page_idx} allocation={:#x} requested={:#x} access={:?} committed={} guard={}",
                        current_win64_tid(frame.teb_va), region.base(), region.allocation_protect, state.protection(),
                        state.access, state.committed, state.guard
                    ));
                }
                if state.guard && state.committed {
                    if region.pages.prepare_update().is_err() { return 0; }
                    let base_access = state.access;
                    if let VirtualBacking::Reservation(ref mut res) = region.backing {
                        if env
                            .host
                            .protect_reserved(
                                res,
                                (page_idx as u64) * PAGE_BYTES,
                                PAGE_BYTES,
                                base_access,
                            )
                            .is_err()
                        {
                            return 0;
                        }
                    }
                    region.pages.set_protection(page_idx, 1, true, base_access, false, state.dynamic_pid);
                    code = STATUS_GUARD_PAGE_VIOLATION;
                }
            }
        }
        let handlers: Vec<u64> = proc_state.veh.iter().map(|&(_, va)| va).collect();
        let mut ranges = Vec::with_capacity(1 + proc_state.modules.len());
        ranges.push((proc_state.image_base, proc_state.image_end));
        for m in &proc_state.modules {
            ranges.push((m.base, m.end));
        }
        let thread_stack = proc_state
            .stacks
            .get(&frame.teb_va)
            .map(|s| (s.start, s.end));
        (code, handlers, ranges, thread_stack, guest_va)
    };

    let mut record = ExceptionRecord {
        exception_code,
        exception_flags: 0,
        exception_record: 0,
        exception_address: instruction.map_or(frame.rip, |(_, pc)| pc),
        number_parameters: if is_page_fault { 2 } else { 0 },
        _pad: 0,
        exception_information: [0; 15],
    };
    if is_page_fault {
        record.exception_information[0] = if exec_flag { 8 } else { write_flag };
        record.exception_information[1] = fault_addr;
    }

    let mut ctx = context_from_trap(frame);
    let mut ptrs = ExceptionPointers {
        exception_record: &mut record,
        context_record: &mut ctx,
    };

    for handler_va in handlers {
        if !ranges.iter().any(|&(s, e)| handler_va >= s && handler_va < e) {
            continue;
        }
        // SAFETY: handler_va is inside a loaded PE image; ACTIVE lock released before VEH call.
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
            apply_context_to_trap(frame, &ctx, &ranges);
            return 1;
        }
    }

    // Isolate unhandled faults in Win64 guest code so a crashing app/game
    // terminates cleanly instead of halting the entire operating system.
    let in_guest_code = guest_va || instruction.is_some() || frame.rip == 0 || ranges.iter().any(|&(s, e)| frame.rip >= s && frame.rip < e);
    if !is_single_step && in_guest_code && (frame.rflags & 0x200) != 0 {
        crate::application_runtime::log_line(format_args!(
            "AluminOS: win64-unhandled-exception code={exception_code:#x} rip={:#x} addr={fault_addr:#x} err={:#x} -> terminating app",
            frame.rip, frame.error_code
        ));
        trace_guest_frames(frame, record.exception_address);
        frame.redirect_to_exit(thread_stack, exception_code, win64_fault_exit_trampoline as *const () as u64);
        return 1;
    }
    0
}

win64_fn! {
fn win64_fault_exit_trampoline(code: u32) -> ! {
    win32_exit_process(code)
}
}

fn srw_word(lock_va: u64) -> Option<&'static AtomicU64> {
    if lock_va == 0 || lock_va % 8 != 0 {
        return None;
    }
    // SAFETY: Win64 SRWLOCK is an 8-byte aligned pointer-sized word owned by the
    // guest process; atomic operations match Windows/Wine in-place SRWLOCK ABI.
    Some(unsafe { &*(lock_va as *const AtomicU64) })
}

#[inline]
fn cv_waiter_enter(cv_va: u64) {
    if let Some(word) = srw_word(cv_va) {
        word.fetch_add(1, Ordering::SeqCst);
    } else {
        CV_WAITERS_UNALIGNED.fetch_add(1, Ordering::SeqCst);
    }
}

#[inline]
fn cv_waiter_leave(cv_va: u64) {
    if let Some(word) = srw_word(cv_va) {
        word.fetch_sub(1, Ordering::AcqRel);
    } else {
        CV_WAITERS_UNALIGNED.fetch_sub(1, Ordering::AcqRel);
    }
}

#[inline]
fn cv_has_waiters(cv_va: u64) -> bool {
    if let Some(word) = srw_word(cv_va) {
        word.load(Ordering::SeqCst) != 0
    } else {
        CV_WAITERS_UNALIGNED.load(Ordering::SeqCst) != 0
    }
}

fn srw_release_slow(lock_va: u64, shared: bool) -> Vec<u64> {
    let Some(atom) = srw_word(lock_va) else {
        return Vec::new();
    };
    let mut shard = SRW_WAIT_SHARDS[sync_va_shard(lock_va)].lock();
    if !shared {
        let woken = srw_shard_wake_waiters(&mut shard, lock_va);
        let next = if srw_shard_has_waiters(&shard, lock_va) { SRW_WAITERS } else { 0 };
        atom.store(next, Ordering::Release);
        return woken;
    }
    loop {
        let cur = atom.load(Ordering::Acquire);
        let readers = cur >> 2;
        if readers == 0 {
            return Vec::new();
        }
        if readers > 1 {
            if atom
                .compare_exchange_weak(cur, cur - SRW_SHARED_UNIT, Ordering::Release, Ordering::Relaxed)
                .is_ok()
            {
                return Vec::new();
            }
            continue;
        }
        let next = if srw_shard_has_waiters(&shard, lock_va) { SRW_WAITERS } else { 0 };
        if atom
            .compare_exchange_weak(cur, next, Ordering::Release, Ordering::Relaxed)
            .is_ok()
        {
            let woken = srw_shard_wake_waiters(&mut shard, lock_va);
            if next != 0 && !srw_shard_has_waiters(&shard, lock_va) {
                atom.fetch_and(!SRW_WAITERS, Ordering::Release);
            }
            return woken;
        }
    }
}

const ADAPTIVE_SYNC_SPIN_ITERS: u32 = 0;
const ADAPTIVE_LOCK_PRE_SPIN_ITERS: u32 = 16;

fn srw_acquire_slow(lock_va: u64, exclusive: bool) -> bool {
    let Some(atom) = srw_word(lock_va) else { return false };
    PROF_SRW_SLOW.fetch_add(1, Ordering::Relaxed);
    worker_wait(|tid| {
        let entry = tid_wait_entry(tid);
        loop {
            if worker_exiting(tid) {
                return false;
            }
            for _ in 0..16 {
                let cur = atom.load(Ordering::Relaxed);
                if exclusive && cur == 0 {
                    if atom.compare_exchange(0, SRW_LOCKED, Ordering::Acquire, Ordering::Relaxed).is_ok() {
                        PROF_SYNC_SPIN_HIT.fetch_add(1, Ordering::Relaxed);
                        return true;
                    }
                } else if !exclusive && (cur & SRW_WAITERS) == 0 && (cur == 0 || (cur >> 2) > 0) {
                    let next = if cur == 0 { SRW_LOCKED | SRW_SHARED_UNIT } else { cur + SRW_SHARED_UNIT };
                    if atom.compare_exchange(cur, next, Ordering::Acquire, Ordering::Relaxed).is_ok() {
                        PROF_SYNC_SPIN_HIT.fetch_add(1, Ordering::Relaxed);
                        return true;
                    }
                }
                core::hint::spin_loop();
            }
            let observed_tid = entry.as_ref().map_or(0, |e| e.epoch().load(Ordering::Acquire));
            let mut acquired = false;
            {
                let mut shard = SRW_WAIT_SHARDS[sync_va_shard(lock_va)].lock();
                loop {
                    let cur = atom.load(Ordering::Acquire);
                    let can_take = if exclusive {
                        (cur & SRW_LOCKED) == 0
                    } else {
                        (cur & SRW_LOCKED) == 0 || (cur >> 2) > 0
                    };
                    if can_take {
                        let next = if exclusive {
                            (cur & SRW_WAITERS) | SRW_LOCKED
                        } else {
                            (cur & SRW_WAITERS) | SRW_LOCKED | (((cur >> 2) + 1) << 2)
                        };
                        if atom.compare_exchange(cur, next, Ordering::Acquire, Ordering::Relaxed).is_ok() {
                            srw_shard_unregister(&mut shard, lock_va, tid);
                            if !srw_shard_has_waiters(&shard, lock_va) {
                                atom.fetch_and(!SRW_WAITERS, Ordering::Release);
                            }
                            acquired = true;
                            break;
                        }
                        continue;
                    }
                    srw_shard_register(&mut shard, lock_va, tid, exclusive);
                    let prev = atom.fetch_or(SRW_WAITERS, Ordering::AcqRel);
                    if (prev & SRW_LOCKED) == 0 || (!exclusive && (prev >> 2) > 0) {
                        continue;
                    }
                    break;
                }
            }
            if acquired {
                return true;
            }
            if let (Some(entry), Ok(home)) = (&entry, crate::browser_smp::homes().current()) {
                let _ = win64_home_wait_adaptive(home, tid, entry, observed_tid, None, ADAPTIVE_SYNC_SPIN_ITERS);
            } else if let Ok(home) = crate::browser_smp::homes().current() {
                home.yield_now();
            }
        }
    })
}


#[inline]
fn win64_home_wait_adaptive<T: aluminos_scheduler::Thread>(
    home: &T,
    tid: u64,
    entry: &TidWaitRef,
    observed: u64,
    deadline: Option<u64>,
    spin_iters: u32,
) -> aluminos_scheduler::WaitResult {
    for _ in 0..spin_iters {
        if worker_exiting(tid) || entry.epoch().load(Ordering::Acquire) != observed {
            PROF_SYNC_SPIN_HIT.fetch_add(1, Ordering::Relaxed);
            return aluminos_scheduler::WaitResult::Woken;
        }
        core::hint::spin_loop();
    }
    // Dekker's protocol paired with `wake_tids`: publish `parked = true` with
    // SeqCst before rechecking `epoch` with SeqCst so a concurrent waker can
    // never skip `home.wake` while we proceed into `WaitDomain::park`.
    entry.parked().store(true, Ordering::SeqCst);
    if worker_exiting(tid) || entry.epoch().load(Ordering::SeqCst) != observed {
        entry.parked().store(false, Ordering::Release);
        PROF_SYNC_SPIN_HIT.fetch_add(1, Ordering::Relaxed);
        return aluminos_scheduler::WaitResult::Woken;
    }
    PROF_SYNC_PARK.fetch_add(1, Ordering::Relaxed);
    let res = home.wait(entry.token(), deadline, &mut || {
        // Child cancellation and shutdown both increment the waiter epoch.
        entry.epoch().load(Ordering::Acquire) == observed
    });
    entry.parked().store(false, Ordering::Release);
    res
}

fn wait_objects_impl(handles: &[u64], wait_all: bool, timeout_ms: u32, tid: u64) -> u32 {
    let _detail = if timeout_ms >= 500 {
        Some(WaitDetail::record(tid, handles, timeout_ms))
    } else { None };
    win64_event(format_args!("wait tid={tid} handles={handles:x?} all={wait_all} ms={timeout_ms}"));
    let result = wait_objects_impl_inner(handles, wait_all, timeout_ms, tid);
    win64_event(format_args!("wait-end tid={tid} rc={result:#x}"));
    result
}

struct PrivateAlias {
    pid: u32,
    raw: u64,
}

impl Drop for PrivateAlias {
    fn drop(&mut self) { close_private(self.pid, self.raw); }
}

impl PrivateAlias {
    fn event(pid: u32) -> Result<Self, u32> {
        Ok(Self { pid, raw: private_event(pid)? })
    }

    fn pin(pid: u32, h: u64, completion: bool) -> Result<Self, u32> {
        let mut raw = 0;
        let error = if !completion && crate::win64_multiprocess::is_process_handle_range(h) {
            let event = crate::win64_multiprocess::process_wait_event(h).ok_or(6u32)?;
            let sync = SYNC_HANDLES.lock();
            let owner = *sync.exits.get(&event).ok_or(6u32)?;
            core_api::ws_duplicate_handle(owner, event, pid, SYNCHRONIZE, &mut raw)
        } else {
            let raw_handle = SYNC_HANDLES.lock().alias(pid, h)?.raw;
            core_api::ws_pin_registered(pid, raw_handle, completion, &mut raw)
        };
        if error == 0 { Ok(Self { pid, raw }) } else { Err(error) }
    }
}

fn wait_failure(error: u32) -> u32 {
    win32_set_last_error(error);
    WAIT_FAILED
}

fn wait_objects_impl_inner(handles: &[u64], all: bool, ms: u32, tid: u64) -> u32 {
    if !(1..=64).contains(&handles.len()) { return wait_failure(87); }
    let pid = win32_get_current_process_id();
    let mut snapshot = core_api::WsHandles { items: [0; 64] };
    let mut pins = Vec::new();
    for (&h, slot) in handles.iter().zip(&mut snapshot.items) {
        if crate::win64_multiprocess::is_process_handle_range(h) {
            match PrivateAlias::pin(pid, h, false) {
                Ok(pin) => { *slot = pin.raw; pins.push(pin); }
                Err(error) => return wait_failure(error),
            }
        } else {
            let Ok(a) = SYNC_HANDLES.lock().alias(pid, h) else { return wait_failure(6) };
            *slot = a.raw;
        }
    }
    wait_snapshot(pid, tid, &mut snapshot, handles.len() as u32, all, ms)
}

fn wait_snapshot(pid: u32, tid: u64, handles: &mut core_api::WsHandles, count: u32, all: bool, ms: u32) -> u32 {
    let deadline = (ms != INFINITE).then(|| cp2077::now_ns().saturating_add(u64::from(ms) * 1_000_000));
    let entry = (ms != 0).then(|| tid_wait_entry(tid)).flatten();
    let mut armed = false;
    loop {
        let timer = crate::win64_sync_once::poll_due_timers();
        let observed = entry.as_ref().map_or(0, |e| e.epoch().load(Ordering::Acquire));
        let exiting = worker_exiting(tid);
        let expired = deadline.is_some_and(|d| cp2077::now_ns() >= d);
        let poll = if armed {
            // Cancellation also collects a grant committed just before the deadline.
            core_api::ws_finish_wait(pid, tid, exiting || expired)
        } else if exiting {
            return wait_failure(995);
        } else if expired || ms == 0 {
            core_api::ws_probe_wait(pid, tid, handles, count, all)
        } else {
            core_api::ws_arm_wait(pid, tid, handles, count, all)
        };
        if poll.code == WAIT_FAILED { return wait_failure(poll.error); }
        if poll.code != WAIT_TIMEOUT { return poll.code; }
        if exiting { return wait_failure(995); }
        if expired || ms == 0 { return WAIT_TIMEOUT; }
        armed = true;
        let until = match (deadline, timer) {
            (Some(d), Some(t)) => Some(d.min(t)),
            _ => deadline.or(timer),
        };
        if let (Some(entry), Ok(home)) = (&entry, crate::browser_smp::homes().current()) {
            let _ = win64_home_wait_adaptive(home, tid, entry, observed, until, ADAPTIVE_SYNC_SPIN_ITERS);
        } else if let Ok(home) = crate::browser_smp::homes().current() {
            home.yield_now();
        } else {
            core::hint::spin_loop();
        }
    }
}

pub(crate) fn to_win_path(unix_path: &str) -> String {
    if unix_path.len() >= 2 && unix_path.as_bytes()[1] == b':' {
        return unix_path.replace('/', "\\");
    }
    let mut out = String::with_capacity(unix_path.len() + 2);
    out.push_str("C:");
    if !unix_path.starts_with('/') && !unix_path.starts_with('\\') {
        out.push('\\');
    }
    for ch in unix_path.chars() {
        out.push(if ch == '/' { '\\' } else { ch });
    }
    out
}

const STACK_PATH_CAP: usize = 512;

/// Zero-allocation stack buffer for UTF-8 / normalized ext4 paths up to 512 bytes.
struct StackPath {
    buf: [u8; STACK_PATH_CAP],
    len: usize,
}

impl StackPath {
    #[inline]
    fn new() -> Self {
        Self {
            buf: [0u8; STACK_PATH_CAP],
            len: 0,
        }
    }

    #[inline]
    fn push_byte(&mut self, b: u8) -> bool {
        if self.len >= STACK_PATH_CAP {
            return false;
        }
        self.buf[self.len] = b;
        self.len += 1;
        true
    }

    #[inline]
    fn push_str(&mut self, s: &str) -> bool {
        let bytes = s.as_bytes();
        if self.len.saturating_add(bytes.len()) > STACK_PATH_CAP {
            return false;
        }
        self.buf[self.len..self.len + bytes.len()].copy_from_slice(bytes);
        self.len += bytes.len();
        true
    }

    #[inline]
    fn as_str(&self) -> &str {
        core::str::from_utf8(&self.buf[..self.len]).unwrap_or("")
    }
}

/// Stack-backed path fast path with automatic heap fallback for paths > 512 bytes
/// or non-ASCII UTF-16 sequences.
enum NormPath {
    Stack(StackPath),
    Heap(String),
}

impl NormPath {
    #[inline]
    fn as_str(&self) -> &str {
        match self {
            Self::Stack(s) => s.as_str(),
            Self::Heap(s) => s.as_str(),
        }
    }

    #[inline]
    fn into_string(self) -> String {
        match self {
            Self::Stack(s) => String::from(s.as_str()),
            Self::Heap(s) => s,
        }
    }

    #[inline]
    fn into_arc_str(self) -> Arc<str> {
        match self {
            Self::Stack(s) => Arc::<str>::from(s.as_str()),
            Self::Heap(s) => Arc::<str>::from(s),
        }
    }
}

impl core::ops::Deref for NormPath {
    type Target = str;

    #[inline]
    fn deref(&self) -> &str {
        self.as_str()
    }
}

/// Decodes a UTF-16LE slice strictly (rejecting unpaired surrogates).
/// Uses zero heap allocations for ASCII inputs <= 512 code units.
fn decode_wide_strict_fast(units: &[u16]) -> Option<NormPath> {
    if units.len() <= STACK_PATH_CAP {
        let mut stack = StackPath::new();
        let mut all_ascii = true;
        for &u in units {
            if u < 0x80 {
                stack.buf[stack.len] = u as u8;
                stack.len += 1;
            } else {
                all_ascii = false;
                break;
            }
        }
        if all_ascii {
            return Some(NormPath::Stack(stack));
        }
    }
    let mut out = String::with_capacity(units.len());
    for ch in char::decode_utf16(units.iter().copied()) {
        match ch {
            Ok(c) => out.push(c),
            Err(_) => return None,
        }
    }
    Some(NormPath::Heap(out))
}

/// Decodes a UTF-16LE slice lossily with zero heap allocations for ASCII inputs
/// <= 512 code units.
fn decode_wide_lossy_fast(units: &[u16]) -> NormPath {
    if units.len() <= STACK_PATH_CAP {
        let mut stack = StackPath::new();
        let mut all_ascii = true;
        for &u in units {
            if u < 0x80 {
                stack.buf[stack.len] = u as u8;
                stack.len += 1;
            } else {
                all_ascii = false;
                break;
            }
        }
        if all_ascii {
            return NormPath::Stack(stack);
        }
    }
    NormPath::Heap(String::from_utf16_lossy(units))
}

fn normalize_win_path_with_cwd_fast(raw: &str, cwd: &str) -> NormPath {
    let mut trimmed = raw.trim_matches('\0');
    if let Some(rest) = trimmed.strip_prefix(r"\\?\") {
        trimmed = rest;
    } else if let Some(rest) = trimmed.strip_prefix(r"\??\") {
        trimmed = rest;
    }
    if trimmed.len() >= 2
        && trimmed.as_bytes()[0].is_ascii_alphabetic()
        && trimmed.as_bytes()[1] == b':'
    {
        trimmed = &trimmed[2..];
    }
    let is_abs = trimmed.starts_with('/') || trimmed.starts_with('\\');
    let cwd_clean = if is_abs {
        ""
    } else {
        let mut c = cwd;
        if let Some(rest) = c.strip_prefix(r"\\?\") {
            c = rest;
        }
        if c.len() >= 2 && c.as_bytes()[0].is_ascii_alphabetic() && c.as_bytes()[1] == b':' {
            c = &c[2..];
        }
        if c.is_empty() { "/native/win64" } else { c }
    };
    const MAX_STACK_PARTS: usize = 64;
    let mut stack_parts: [&str; MAX_STACK_PARTS] = [""; MAX_STACK_PARTS];
    let mut depth = 0usize;
    let mut heap_parts: Option<Vec<&str>> = None;
    for source in [cwd_clean, trimmed] {
        for seg in source.split(|c| c == '/' || c == '\\') {
            match seg {
                "" | "." => {}
                ".." => {
                    if let Some(ref mut v) = heap_parts {
                        v.pop();
                    } else if depth > 0 {
                        depth -= 1;
                    }
                }
                other => {
                    if let Some(ref mut v) = heap_parts {
                        v.push(other);
                    } else if depth < MAX_STACK_PARTS {
                        stack_parts[depth] = other;
                        depth += 1;
                    } else {
                        let mut v = Vec::with_capacity(MAX_STACK_PARTS + 8);
                        v.extend_from_slice(&stack_parts);
                        v.push(other);
                        heap_parts = Some(v);
                    }
                }
            }
        }
    }
    let slice: &[&str] = match heap_parts {
        Some(ref v) => v.as_slice(),
        None => &stack_parts[..depth],
    };
    if slice.is_empty() {
        let mut stack = StackPath::new();
        let _ = stack.push_byte(b'/');
        return NormPath::Stack(stack);
    }
    let total_len: usize = slice.iter().map(|s| 1 + s.len()).sum();
    if total_len <= STACK_PATH_CAP {
        let mut stack = StackPath::new();
        let mut ok = true;
        for &seg in slice {
            if !stack.push_byte(b'/') || !stack.push_str(seg) {
                ok = false;
                break;
            }
        }
        if ok {
            return NormPath::Stack(stack);
        }
    }
    let mut out = String::with_capacity(total_len);
    for &seg in slice {
        out.push('/');
        out.push_str(seg);
    }
    NormPath::Heap(out)
}

#[cfg(test)]
fn normalize_win_path_with_cwd(raw: &str, cwd: &str) -> String {
    normalize_win_path_with_cwd_fast(raw, cwd).into_string()
}

fn canonicalize_win_path(raw: &str) -> String {
    let s = raw.replace('/', "\\");
    let (prefix, rest) = if let Some(after) = s.strip_prefix(r"\\?\") {
        if after.len() >= 2 && after.as_bytes()[1] == b':' {
            let p_len = if after.as_bytes().get(2) == Some(&b'\\') { 7 } else { 6 };
            (&s[..p_len], &s[p_len..])
        } else {
            (r"\\?\", after)
        }
    } else if s.len() >= 2 && s.as_bytes()[0].is_ascii_alphabetic() && s.as_bytes()[1] == b':' {
        if s.as_bytes().get(2) == Some(&b'\\') {
            (&s[..3], &s[3..])
        } else {
            (&s[..2], &s[2..])
        }
    } else if let Some(after) = s.strip_prefix(r"\\") {
        (r"\\", after)
    } else if let Some(after) = s.strip_prefix('\\') {
        ("\\", after)
    } else {
        ("", s.as_str())
    };
    let mut segs: Vec<&str> = Vec::new();
    for seg in rest.split('\\') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            if segs.last().is_some_and(|&last| last != "..") {
                segs.pop();
            } else if prefix.is_empty() {
                segs.push("..");
            }
        } else {
            segs.push(seg);
        }
    }
    let mut out = String::from(prefix);
    for (i, seg) in segs.iter().enumerate() {
        if i > 0 || (!out.is_empty() && !out.ends_with('\\') && !out.ends_with(':')) {
            out.push('\\');
        }
        out.push_str(seg);
    }
    if out.is_empty() && !raw.is_empty() {
        out.push('.');
    }
    out
}

fn resolve_full_win_path(raw: &str, current_dir: &str) -> Option<String> {
    if raw.is_empty() {
        return None;
    }
    let s = raw.replace('/', "\\");
    let drive = if current_dir.len() >= 2 && current_dir.as_bytes()[1] == b':' {
        &current_dir[..2]
    } else {
        "C:"
    };
    let joined = if s.starts_with(r"\\") {
        s
    } else if s.len() >= 2 && s.as_bytes()[0].is_ascii_alphabetic() && s.as_bytes()[1] == b':' {
        if s.as_bytes().get(2) == Some(&b'\\') {
            s
        } else {
            let mut base = if current_dir.len() >= 2
                && current_dir.as_bytes()[0].eq_ignore_ascii_case(&s.as_bytes()[0])
                && current_dir.as_bytes()[1] == b':'
            {
                String::from(current_dir)
            } else {
                alloc::format!("{}\\", &s[..2])
            };
            if !s[2..].is_empty() {
                if !base.ends_with('\\') {
                    base.push('\\');
                }
                base.push_str(&s[2..]);
            }
            base
        }
    } else if s.starts_with('\\') {
        alloc::format!("{drive}{s}")
    } else {
        let mut base = if current_dir.is_empty() {
            String::from("C:\\")
        } else {
            current_dir.replace('/', "\\")
        };
        if !base.ends_with('\\') {
            base.push('\\');
        }
        base.push_str(&s);
        base
    };
    let mut res = canonicalize_win_path(&joined);
    if (raw.ends_with('\\') || raw.ends_with('/')) && !res.ends_with('\\') {
        res.push('\\');
    }
    Some(res)
}

fn combine_win_paths(base: &str, more: &str) -> String {
    let a = base.replace('/', "\\");
    let b = more.replace('/', "\\");
    if b.is_empty() {
        return canonicalize_win_path(&a);
    }
    let b_has_drive =
        b.len() >= 2 && b.as_bytes()[0].is_ascii_alphabetic() && b.as_bytes()[1] == b':';
    if b.starts_with(r"\\") || (b_has_drive && b.as_bytes().get(2) == Some(&b'\\')) {
        return canonicalize_win_path(&b);
    }
    if b.starts_with('\\') {
        if a.len() >= 2 && a.as_bytes()[0].is_ascii_alphabetic() && a.as_bytes()[1] == b':' {
            return canonicalize_win_path(&alloc::format!("{}{}", &a[..2], b));
        }
        return canonicalize_win_path(&b);
    }
    if a.is_empty() {
        return canonicalize_win_path(&b);
    }
    let mut joined = a;
    if !joined.ends_with('\\') && !joined.ends_with(':') {
        joined.push('\\');
    }
    joined.push_str(&b);
    canonicalize_win_path(&joined)
}

fn is_abs_win_path(raw: &str) -> bool {
    let mut trimmed = raw.trim_matches('\0');
    if let Some(rest) = trimmed.strip_prefix(r"\\?\") {
        trimmed = rest;
    } else if let Some(rest) = trimmed.strip_prefix(r"\??\") {
        trimmed = rest;
    }
    if trimmed.len() >= 2
        && trimmed.as_bytes()[0].is_ascii_alphabetic()
        && trimmed.as_bytes()[1] == b':'
    {
        trimmed = &trimmed[2..];
    }
    trimmed.starts_with('/') || trimmed.starts_with('\\')
}

fn normalize_win_path_fast(raw: &str) -> NormPath {
    if is_abs_win_path(raw) {
        return normalize_win_path_with_cwd_fast(raw, "");
    }
    with_current_dir(|cwd| normalize_win_path_with_cwd_fast(raw, cwd))
}

fn normalize_win_path(raw: &str) -> String {
    normalize_win_path_fast(raw).into_string()
}

fn cached_stat_from_meta(meta: &aluminos_native_services::Metadata) -> crate::win64_page_cache::CachedStat {
    crate::win64_page_cache::CachedStat {
        kind: if meta.kind == aluminos_native_services::FileKind::Directory {
            crate::win64_page_cache::CachedFileKind::Directory
        } else {
            crate::win64_page_cache::CachedFileKind::Regular
        },
        size: meta.length,
        inode: meta.object as u32,
    }
}

fn resolve_ext4_path_with_stat(
    backend: &Backend,
    normalized: &str,
) -> Option<(Arc<str>, crate::win64_page_cache::CachedStat)> {
    use aluminos_native_services::DirectorySnapshot;
    use crate::win64_page_cache::{StatLookup, fs_meta_generation, lookup_stat, put_stat_not_found, put_stat_present};

    match lookup_stat(normalized) {
        Some(StatLookup::Present { resolved, stat }) => return Some((resolved, stat)),
        Some(StatLookup::NotFound) => return None,
        None => {}
    }

    let meta_gen = fs_meta_generation();
    if let Ok(meta) = backend.path_metadata(normalized.as_bytes(), true) {
        let stat = cached_stat_from_meta(&meta);
        put_stat_present(normalized, normalized, stat, meta_gen);
        return Some((Arc::<str>::from(normalized), stat));
    }

    let mut cur = String::new();
    let mut last_stat = None;
    for seg in normalized.split('/').filter(|s| !s.is_empty()) {
        let exact = if cur.is_empty() {
            alloc::format!("/{seg}")
        } else {
            alloc::format!("{cur}/{seg}")
        };
        match lookup_stat(&exact) {
            Some(StatLookup::Present { resolved, stat }) => {
                cur.clear();
                cur.push_str(&resolved);
                last_stat = Some(stat);
                continue;
            }
            Some(StatLookup::NotFound) => {
                put_stat_not_found(normalized, meta_gen);
                return None;
            }
            None => {}
        }
        if let Ok(meta) = backend.path_metadata(exact.as_bytes(), true) {
            let stat = cached_stat_from_meta(&meta);
            put_stat_present(&exact, &exact, stat, meta_gen);
            cur = exact;
            last_stat = Some(stat);
            continue;
        }
        let parent = if cur.is_empty() { "/" } else { cur.as_str() };
        let mut dir_opts = read_options();
        dir_opts.directory = true;
        let dir = match backend.open(parent.as_bytes(), dir_opts) {
            Ok(d) => d,
            Err(aluminos_native_services::Error::Missing) => {
                put_stat_not_found(normalized, meta_gen);
                return None;
            }
            Err(_) => return None,
        };
        let Ok(listing) = backend.snapshot_directory(&dir) else {
            return None;
        };
        let mut matched: Option<String> = None;
        for index in 0..listing.len() {
            let Some(item) = listing.entry(index) else {
                continue;
            };
            let Ok(name) = core::str::from_utf8(item.name) else {
                continue;
            };
            if name.eq_ignore_ascii_case(seg) {
                matched = Some(String::from(name));
                break;
            }
        }
        let Some(actual) = matched else {
            put_stat_not_found(normalized, meta_gen);
            return None;
        };
        cur.push('/');
        cur.push_str(&actual);
        last_stat = None;
    }

    let final_path: Arc<str> = if cur.is_empty() {
        Arc::<str>::from("/")
    } else {
        Arc::<str>::from(cur)
    };
    let stat = match last_stat {
        Some(s) => s,
        None => match backend.path_metadata(final_path.as_bytes(), true) {
            Ok(meta) => cached_stat_from_meta(&meta),
            Err(aluminos_native_services::Error::Missing) => {
                put_stat_not_found(normalized, meta_gen);
                return None;
            }
            Err(_) => return None,
        },
    };
    put_stat_present(normalized, &final_path, stat, meta_gen);
    Some((final_path, stat))
}

fn resolve_ext4_path(backend: &Backend, normalized: &str) -> Option<Arc<str>> {
    resolve_ext4_path_with_stat(backend, normalized).map(|(p, _)| p)
}

fn resolve_ext4_for_open(backend: &Backend, normalized: &str, create: bool) -> Arc<str> {
    if let Some(existing) = resolve_ext4_path(backend, normalized) {
        return existing;
    }
    if create {
        if let Some((parent, name)) = normalized.rsplit_once('/') {
            let parent_path = if parent.is_empty() { "/" } else { parent };
            if let Some(resolved_parent) = resolve_ext4_path(backend, parent_path) {
                return if &*resolved_parent == "/" {
                    Arc::<str>::from(alloc::format!("/{name}"))
                } else {
                    Arc::<str>::from(alloc::format!("{resolved_parent}/{name}"))
                };
            }
        }
    }
    Arc::<str>::from(normalized)
}

fn ensure_dir_tree(backend: &Backend, dir: &str) -> bool {
    let perms = CreationPermissions::from(NativePermissions {
        read: true,
        write: true,
        execute: true,
    });
    let mut cur = String::new();
    for seg in dir.split('/').filter(|s| !s.is_empty()) {
        cur.push('/');
        cur.push_str(seg);
        if backend.path_metadata(cur.as_bytes(), true).is_err() {
            if backend.create_directory(cur.as_bytes(), perms).is_ok() {
                crate::win64_page_cache::on_dir_created(&cur);
            }
        }
    }
    cur.is_empty()
        || backend
            .path_metadata(cur.as_bytes(), true)
            .is_ok_and(|m| m.kind == aluminos_native_services::FileKind::Directory)
}

fn ensure_parent_dirs(backend: &Backend, path: &str) {
    let Some(parent_end) = path.rfind('/') else {
        return;
    };
    if parent_end == 0 {
        return;
    }
    let _ = ensure_dir_tree(backend, &path[..parent_end]);
}

fn open_win32_file(teb: u64, path_str: &str, access_mask: u32, disp: u32) -> u64 {
    open_win32_file_with_flags(teb, path_str, access_mask, disp, 0,false)
}

fn open_win32_file_with_flags(
    teb: u64,
    path_str: &str,
    access_mask: u32,
    disp: u32,
    flags: u32,
    inherit:bool,
) -> u64 {
    let result = open_win32_file_with_flags_inner(teb, path_str, access_mask, disp, flags,inherit);
    if crate::browser_guest::wait_tracing::enabled() {
        let leaf = path_str.rsplit(['/', '\\']).next().unwrap_or_default();
        let err = if result == INVALID_HANDLE_VALUE { win32_get_last_error() } else { 0 };
        win64_event(format_args!("open tid={} file={leaf:.96?} disp={disp} handle={result:#x} error={err}", current_win64_tid(teb)));
    }
    result
}

fn open_win32_file_with_flags_inner(
    teb: u64,
    path_str: &str,
    access_mask: u32,
    disp: u32,
    flags: u32,
    inherit:bool,
) -> u64 {
    const FILE_ATTRIBUTE_TEMPORARY: u32 = 0x0000_0100;
    const FILE_FLAG_DELETE_ON_CLOSE: u32 = 0x0400_0000;
    if crate::win64_multiprocess::is_named_pipe_path(path_str) {
        let pid = win32_get_current_process_id();
        return match crate::win64_multiprocess::open_named_pipe_client(path_str, pid,access_mask,inherit) {
            Ok(handle) => {
                win32_set_last_error_teb(teb, 0);
                handle
            }
            Err(code) => {
                win32_set_last_error_teb(teb, code);
                INVALID_HANDLE_VALUE
            }
        };
    }
    let trimmed = path_str
        .strip_prefix(r"\\.\")
        .or_else(|| path_str.strip_prefix(r"\\?\"))
        .unwrap_or(path_str);
    if trimmed.eq_ignore_ascii_case("CONOUT$") {
        win32_set_last_error_teb(teb, 0);
        return CONSOLE_STDOUT_HANDLE;
    }
    if trimmed.eq_ignore_ascii_case("CONIN$") {
        win32_set_last_error_teb(teb, 0);
        return CONSOLE_STDIN_HANDLE;
    }
    if trimmed.eq_ignore_ascii_case("NUL") || trimmed.eq_ignore_ascii_case("NUL:") {
        win32_set_last_error_teb(teb, 0);
        return CONSOLE_NULL_HANDLE;
    }
    let delete_on_close = (flags & FILE_FLAG_DELETE_ON_CLOSE) != 0;
    let temporary = (flags & FILE_ATTRIBUTE_TEMPORARY) != 0;
    let grant = FileGrant::open(access_mask);
    let readable = grant.readable();
    let writable = grant.writable();
    let append_only = grant.append_only();
    let create = matches!(disp, 1 | 2 | 4);
    let exclusive = disp == 1;
    let truncate = matches!(disp, 2 | 5);
    let write_mode = writable || create || truncate;
    let initial_norm = normalize_win_path_fast(path_str);
    // Win32 delete-on-close temporary files (e.g. SQLite sorter/temp stores using
    // OPEN_ALWAYS|FILE_ATTRIBUTE_TEMPORARY|FILE_FLAG_DELETE_ON_CLOSE, PostgreSQL
    // temp files, compiler scratch files) live in RAM and vanish on CloseHandle
    // without round-tripping through synchronous disk I/O.
    if delete_on_close && (matches!(disp, 1 | 2) || (disp == 4 && temporary)) {
        let handle = fast_file_insert(grant, WinFileState {
            path: initial_norm.into_arc_str(),
            inode: 0,
            offset: 0,
            is_dir: false,
            size: 0,
            delete_on_close: true,
            has_open_read_file: false,
            disk_reads: 0,
            open_handles: AtomicU32::new(1),
            ram_data: Some(Vec::new()),
            cached_clean: None,
            cached_folio: None,
        })
        .unwrap_or(INVALID_HANDLE_VALUE);
        win32_set_last_error_teb(teb, if handle == INVALID_HANDLE_VALUE { 8 } else { 0 });
        return handle;
    }
    let Ok(backend) = get_backend() else {
        win32_set_last_error_teb(teb, 2);
        return INVALID_HANDLE_VALUE;
    };
    if !write_mode {
        use crate::win64_page_cache::{CachedFileKind, CachedStat, StatLookup};
        match crate::win64_page_cache::lookup_stat(initial_norm.as_str()) {
            Some(StatLookup::NotFound) => {
                win32_set_last_error_teb(teb, 2);
                return INVALID_HANDLE_VALUE;
            }
            Some(StatLookup::Present { resolved, stat }) => {
                let is_dir = stat.kind == CachedFileKind::Directory;
                let size = if is_dir {
                    stat.size
                } else {
                    crate::win64_page_cache::effective_size(&resolved, stat.size)
                };
                let handle = fast_file_insert(grant, WinFileState {
                    path: resolved,
                    inode: stat.inode,
                    offset: 0,
                    is_dir,
                    size,
                    delete_on_close,
                    has_open_read_file: false,
                    disk_reads: 0,
                    open_handles: AtomicU32::new(1),
                    ram_data: None,
                    cached_clean: None,
                    cached_folio: None,
                })
                .unwrap_or(INVALID_HANDLE_VALUE);
                win32_set_last_error_teb(teb, if handle == INVALID_HANDLE_VALUE { 8 } else { 0 });
                return handle;
            }
            None => {}
        }
        let meta_gen = crate::win64_page_cache::fs_meta_generation();
        if let Ok(f) = backend.open(initial_norm.as_bytes(), read_options()) {
            let is_dir = f.opened_is_dir().unwrap_or_else(|| {
                backend
                    .metadata(&f)
                    .is_ok_and(|m| m.kind == aluminos_native_services::FileKind::Directory)
            });
            let disk_size = f
                .opened_size()
                .unwrap_or_else(|| backend.metadata(&f).map_or(0, |m| m.length));
            let opened_inode = f.opened_inode().unwrap_or(0);
            crate::win64_page_cache::put_stat_present(
                initial_norm.as_str(),
                initial_norm.as_str(),
                CachedStat {
                    kind: if is_dir {
                        CachedFileKind::Directory
                    } else {
                        CachedFileKind::Regular
                    },
                    size: disk_size,
                    inode: opened_inode,
                },
                meta_gen,
            );
            let size = if is_dir {
                disk_size
            } else {
                crate::win64_page_cache::effective_size(initial_norm.as_str(), disk_size)
            };
            let path_arc = initial_norm.into_arc_str();
            let handle = fast_file_insert(grant, WinFileState {
                path: Arc::clone(&path_arc),
                inode: opened_inode,
                offset: 0,
                is_dir,
                size,
                delete_on_close,
                has_open_read_file: !is_dir,
                disk_reads: 0,
                open_handles: AtomicU32::new(1),
                ram_data: None,
                cached_clean: None,
                cached_folio: None,
            })
            .unwrap_or(INVALID_HANDLE_VALUE);
            if handle != INVALID_HANDLE_VALUE && !is_dir {
                cache_open_read_file(handle, path_arc, f);
            } else {
                drop(f);
            }
            win32_set_last_error_teb(teb, if handle == INVALID_HANDLE_VALUE { 8 } else { 0 });
            return handle;
        }
        let Some((norm, stat)) = resolve_ext4_path_with_stat(backend, initial_norm.as_str()) else {
            win32_set_last_error_teb(teb, 2);
            return INVALID_HANDLE_VALUE;
        };
        let is_dir = stat.kind == CachedFileKind::Directory;
        let size = if is_dir {
            stat.size
        } else {
            crate::win64_page_cache::effective_size(&norm, stat.size)
        };
        let handle = fast_file_insert(grant, WinFileState {
            path: norm,
            inode: stat.inode,
            offset: 0,
            is_dir,
            size,
            delete_on_close,
            has_open_read_file: false,
            disk_reads: 0,
            open_handles: AtomicU32::new(1),
            ram_data: None,
            cached_clean: None,
            cached_folio: None,
        })
        .unwrap_or(INVALID_HANDLE_VALUE);
        win32_set_last_error_teb(teb, if handle == INVALID_HANDLE_VALUE { 8 } else { 0 });
        return handle;
    }

    let access = if readable {
        FileAccess::ReadWrite
    } else {
        FileAccess::Write
    };
    let norm = resolve_ext4_for_open(backend, initial_norm.as_str(), create);
    // Defer truncation into the OS write-back page cache so overwriting or
    // recreating temp/journal files avoids synchronous JBD2 barriers.
    let options = OpenOptions {
        access,
        create,
        exclusive,
        truncate: false,
        directory: false,
        follow_links: true,
        permissions: CreationPermissions::from(NativePermissions {
            read: true,
            write: true,
            execute: false,
        }),
    };
    let opened = match backend.open(norm.as_bytes(), options) {
        Err(aluminos_native_services::Error::Missing) if create => {
            ensure_parent_dirs(backend, &norm);
            backend.open(norm.as_bytes(), options)
        }
        result => result,
    };
    let file = match opened {
        Ok(f) => f,
        Err(error) => {
            use aluminos_native_services::Error;
            let code = match error {
                Error::Missing => 2,
                Error::NotDirectory => 3,
                Error::AlreadyExists => 80,
                Error::NoSpace => 112,
                Error::ReadOnly => 19,
                Error::Io => 1117,
                _ => 5,
            };
            win32_set_last_error_teb(teb, code);
            return INVALID_HANDLE_VALUE;
        }
    };
    if create {
        crate::win64_page_cache::on_file_created(&norm);
        if norm.contains("benchmark")
            || norm.contains("Benchmark")
            || norm.contains("UserSettings")
            || norm.contains("summary.json")
            || norm.contains("frames.csv")
        {
            crate::application_runtime::log_line(format_args!(
                "AluminOS: win64-create-file path={norm}"
            ));
        }
    }
    let opened_inode = file.opened_inode().unwrap_or(0);
    let disk_size = file
        .opened_size()
        .unwrap_or_else(|| backend.metadata(&file).map_or(0, |m| m.length));
    if truncate {
        if disk_size > 0 || crate::win64_page_cache::read_meta(&norm).logical_size.is_some() {
            crate::win64_page_cache::truncate(&norm, 0);
        }
    }
    let size = crate::win64_page_cache::effective_size(&norm, disk_size);
    evict_open_read_files_for_path(&norm);
    drop(file);
    let handle = fast_file_insert(grant, WinFileState {
        path: norm,
        inode: opened_inode,
        offset: if append_only { size } else { 0 },
        is_dir: false,
        size,
        delete_on_close,
        has_open_read_file: false,
        disk_reads: 0,
        open_handles: AtomicU32::new(1),
        ram_data: None,
        cached_clean: None,
        cached_folio: None,
    })
    .unwrap_or(INVALID_HANDLE_VALUE);
    win32_set_last_error_teb(teb, if handle == INVALID_HANDLE_VALUE { 8 } else { 0 });
    handle
}

fn ensure_desktop_started() -> bool {
    let source = {
        let guard = ACTIVE.lock();
        let Some(p) = guard.as_ref() else {
            return false;
        };
        if p.desktop_started {
            return true;
        }
        p.launch_source
    };
    let ok = crate::desktop_window::aluminos_desktop_sdl_start(5, source);
    if ok {
        if let Some(p) = ACTIVE.lock().as_mut() {
            p.desktop_started = true;
        }
    }
    ok
}

fn lookup_builtin_module(raw: &str) -> Option<(&'static str, u64)> {
    lookup_builtin_module_logical(raw).map(|(dll, h)| (dll, hmod_to_guest(h)))
}

fn lookup_builtin_module_logical(raw: &str) -> Option<(&'static str, u64)> {
    let base = raw
        .rsplit(|c| c == '\\' || c == '/')
        .next()
        .unwrap_or(raw);
    if let Some(entry) = EXTRA_MODULES.iter().find(|(dll, _)| {
        base.eq_ignore_ascii_case(dll) || base.eq_ignore_ascii_case(&dll[..dll.len() - 4])
    }) {
        return Some(*entry);
    }
    let stem = base
        .strip_suffix(".dll")
        .or_else(|| base.strip_suffix(".DLL"))
        .unwrap_or(base);
    if stem.eq_ignore_ascii_case("api-ms-win-core-path-l1-1-0") {
        return Some(("api-ms-win-core-path-l1-1-0.dll", HMOD_PATH));
    }
    let canonical = aluminos_win64::extended_abi::canonical_system_dll(raw);
    if let Some(&entry) = SOFTWARE_GRAPHICS_MODULES.iter()
        .find(|(dll, _)| canonical.eq_ignore_ascii_case(&dll[..dll.len() - 4]))
        && crate::desktop_window::software_output()
    {
        return Some(entry);
    }
    if canonical.eq_ignore_ascii_case("kernel32") {
        Some(("kernel32.dll", HMOD_KERNEL32))
    } else if canonical.eq_ignore_ascii_case("ntdll") {
        Some(("ntdll.dll", HMOD_NTDLL))
    } else if canonical.eq_ignore_ascii_case("user32") {
        Some(("user32.dll", HMOD_USER32))
    } else if canonical.eq_ignore_ascii_case("gdi32") {
        Some(("gdi32.dll", HMOD_GDI32))
    } else if canonical.eq_ignore_ascii_case("winmm") {
        Some(("winmm.dll", HMOD_WINMM))
    } else if canonical.eq_ignore_ascii_case("advapi32") {
        Some(("advapi32.dll", HMOD_ADVAPI32))
    } else if canonical.eq_ignore_ascii_case("bcrypt") {
        Some(("bcrypt.dll", HMOD_BCRYPT))
    } else if canonical.eq_ignore_ascii_case("vulkan-1") {
        Some(("vulkan-1.dll", HMOD_VULKAN1))
    } else if canonical.eq_ignore_ascii_case("setupapi") {
        Some(("setupapi.dll", HMOD_SETUPAPI))
    } else if canonical.eq_ignore_ascii_case("version") {
        Some(("version.dll", HMOD_VERSION))
    } else if canonical.eq_ignore_ascii_case("ucrtbase") {
        Some(("ucrtbase.dll", HMOD_UCRT))
    } else {
        EXTRA_MODULES
            .iter()
            .find(|(dll, _)| canonical.eq_ignore_ascii_case(&dll[..dll.len() - 4]))
            .copied()
    }
}

fn builtin_dll_for_hmod(hmod: u64) -> Option<&'static str> {
    let hmod = hmod_from_guest(hmod);
    match hmod {
        HMOD_KERNEL32 => Some("kernel32.dll"),
        HMOD_NTDLL => Some("ntdll.dll"),
        HMOD_USER32 => Some("user32.dll"),
        HMOD_GDI32 => Some("gdi32.dll"),
        HMOD_WINMM => Some("winmm.dll"),
        HMOD_ADVAPI32 => Some("advapi32.dll"),
        HMOD_BCRYPT => Some("bcrypt.dll"),
        HMOD_VULKAN1 => Some("vulkan-1.dll"),
        HMOD_UCRT => Some("ucrtbase.dll"),
        HMOD_SETUPAPI => Some("setupapi.dll"),
        HMOD_VERSION => Some("version.dll"),
        HMOD_PATH => Some("api-ms-win-core-path-l1-1-0.dll"),
        _ => EXTRA_MODULES.iter().chain(SOFTWARE_GRAPHICS_MODULES).find(|(_, handle)| *handle == hmod).map(|(dll, _)| *dll),
    }
}

fn special_vulkan_addr(special: VulkanSpecial) -> u64 {
    match special {
        VulkanSpecial::GetInstanceProcAddr => win32_vk_get_instance_proc_addr as *const () as u64,
        VulkanSpecial::GetDeviceProcAddr => win32_vk_get_device_proc_addr as *const () as u64,
        VulkanSpecial::CreateDevice => win32_vk_create_device as *const () as u64,
        VulkanSpecial::DestroyDevice => win32_vk_destroy_device as *const () as u64,
        VulkanSpecial::CreateInstance => win32_vk_create_instance as *const () as u64,
        VulkanSpecial::DestroyInstance => win32_vk_destroy_instance as *const () as u64,
        VulkanSpecial::EnumerateInstanceExtensionProperties => {
            win32_vk_enum_instance_exts as *const () as u64
        }
        VulkanSpecial::CreateWin32SurfaceKhr => win32_vk_create_win32_surface as *const () as u64,
        VulkanSpecial::DestroySurfaceKhr => win32_vk_destroy_surface as *const () as u64,
        VulkanSpecial::CreateSwapchainKhr => win32_vk_create_swapchain as *const () as u64,
        VulkanSpecial::DestroySwapchainKhr => win32_vk_destroy_swapchain as *const () as u64,
        VulkanSpecial::GetPhysicalDeviceWin32PresentationSupportKhr => {
            win32_vk_win32_present_support as *const () as u64
        }
        VulkanSpecial::CmdSetLineWidth => win32_vk_cmd_set_line_width as *const () as u64,
        VulkanSpecial::CmdSetDepthBias => win32_vk_cmd_set_depth_bias as *const () as u64,
        VulkanSpecial::CmdSetBlendConstants => win32_vk_cmd_set_blend_constants as *const () as u64,
        VulkanSpecial::CmdSetDepthBounds => win32_vk_cmd_set_depth_bounds as *const () as u64,
        VulkanSpecial::CmdSetMinSampleShading => {
            win32_vk_cmd_set_min_sample_shading as *const () as u64
        }
        VulkanSpecial::CmdSetExtraPrimitiveOverestimationSizeExt => {
            win32_vk_cmd_set_extra_primitive_overestimation_size_ext as *const () as u64
        }
        VulkanSpecial::SetDeviceMemoryPriorityExt => {
            win32_vk_set_device_memory_priority_ext as *const () as u64
        }
        VulkanSpecial::QueueSubmit => win32_vk_queue_submit as *const () as u64,
        VulkanSpecial::QueueSubmit2 => win32_vk_queue_submit2 as *const () as u64,
        VulkanSpecial::QueuePresentKhr => win32_vk_queue_present_khr as *const () as u64,
        VulkanSpecial::QueueWaitIdle => win32_vk_queue_wait_idle as *const () as u64,
        VulkanSpecial::QueueBindSparse => win32_vk_queue_bind_sparse as *const () as u64,
        VulkanSpecial::DeviceWaitIdle => win32_vk_device_wait_idle as *const () as u64,
    }
}

fn call_vk_cmd_f32_1(slot: &AtomicUsize, name: &core::ffi::CStr, cmd: *mut c_void, value: f32) {
    unsafe {
        with_kernel_gs(|_| {
            let mut raw = slot.load(Ordering::Acquire);
            if raw == 0 {
                let instance = ACTIVE
                    .lock()
                    .as_ref()
                    .map_or(0, |p| p.last_vk_instance) as *mut c_void;
                if let Some(found) = aluminos_window_v1_vulkan_proc(instance, name.as_ptr()) {
                    raw = found as usize;
                    slot.store(raw, Ordering::Release);
                }
            }
            if raw != 0 {
                let f: unsafe extern "C" fn(*mut c_void, f32) = core::mem::transmute(raw);
                f(cmd, value);
            }
        });
    }
}

fn resolve_cached_vk_queue_proc(
    slot: &AtomicUsize,
    name: &core::ffi::CStr,
    fallback: Option<&core::ffi::CStr>,
) -> usize {
    let raw = slot.load(Ordering::Acquire);
    if raw != 0 {
        return raw;
    }
    let (inst, dev) = ACTIVE.lock().as_ref().map_or((0, 0), |p| {
        let dev = p.vk_devices.last().map_or(0, |&(_, d, _)| d);
        let inst = p
            .vk_devices
            .last()
            .map(|&(i, _, _)| i)
            .filter(|&i| i != 0)
            .unwrap_or(p.last_vk_instance);
        (inst, dev)
    });
    let found = unsafe {
        lookup_vk_device_proc(inst as *mut c_void, dev as *mut c_void, name).or_else(|| {
            fallback.and_then(|fb| {
                lookup_vk_device_proc(inst as *mut c_void, dev as *mut c_void, fb)
            })
        })
    };
    if let Some(ptr) = found {
        let addr = ptr as usize;
        slot.store(addr, Ordering::Release);
        addr
    } else {
        0
    }
}

fn call_vk_queue_serialized<F: FnOnce(usize) -> i32>(
    slot: &AtomicUsize,
    name: &core::ffi::CStr,
    fallback: Option<&core::ffi::CStr>,
    call: F,
) -> i32 {
    unsafe {
        with_kernel_gs(|_| {
            let raw = resolve_cached_vk_queue_proc(slot, name, fallback);
            if raw == 0 {
                return -3;
            }
            let _guard = VkQueueGuard::lock();
            call(raw)
        })
    }
}

fn resolve_vulkan_proc(instance: *mut c_void, name: &str) -> Option<u64> {
    if let Some(special) = classify_vulkan_proc(name) {
        return Some(special_vulkan_addr(special));
    }
    if instance.is_null() && crate::desktop_window::software_output() {
        return match name {
            "vkEnumerateInstanceLayerProperties" => Some(win32_vk_no_layers as *const () as u64),
            "vkEnumerateInstanceVersion" => Some(win32_vk_loader_version as *const () as u64),
            _=>None,
        };
    }
    if !ensure_desktop_started() {
        return None;
    }
    let mut c_name = Vec::with_capacity(name.len() + 1);
    c_name.extend_from_slice(name.as_bytes());
    c_name.push(0);
    let native = unsafe { aluminos_window_v1_vulkan_proc(instance, c_name.as_ptr().cast()) }?;
    alloc_sysv_int_thunk(native as usize as u64, vulkan_int_arity(name))
}

fn resolve_win32_symbol(dll: &str, name: &str) -> Option<u64> {
    builtin_entry(dll, resolve_native_symbol(dll, name)?)
}

fn resolve_native_symbol(dll: &str, name: &str) -> Option<u64> {
    if is_vulkan_dll(dll) {
        return resolve_vulkan_proc(ptr::null_mut(), name);
    }
    if is_crt_dll(dll) {
        if name == "_beginthreadex" {
            return Some(win32_begin_thread_ex as *const () as u64);
        }
        return crate::win64_crt::resolve_ucrt_symbol(name);
    }
    let canonical = aluminos_win64::extended_abi::canonical_system_dll(dll);
    if (canonical.eq_ignore_ascii_case("dxgi") || canonical.eq_ignore_ascii_case("d3d11"))
        && crate::desktop_window::software_output()
    {
        return aluminos_win64::win64_software_graphics_exports!(native_address, canonical, name);
    }
    if let Some(host) = aluminos_win64::exports::forwarded_library(dll, name) {
        return resolve_native_symbol(host, name);
    }
    if let Some(addr) = crate::win64_gdi::resolve_gdi_symbol(canonical, name) {
        return Some(addr);
    }
    if let Some(addr) = crate::win64_winsock::resolve_winsock_symbol(canonical, name) {
        return Some(addr);
    }
    if name == "SystemFunction036"
        && (canonical.eq_ignore_ascii_case("advapi32")
            || dll.eq_ignore_ascii_case("cryptbase.dll")
            || dll.get(..20).is_some_and(|s| s.eq_ignore_ascii_case("api-ms-win-security-")))
    {
        return Some(win32_system_function_036 as *const () as u64);
    }
    use aluminos_win64::exports::{lookup, Api};
    // The general extension thunks omit child enumeration, activation or access and inheritance.
    let api = lookup(dll, name);
    if api.is_some() {
        let adapter = match name {
            "GetTopWindow" => Some(win32_get_top_window as *const () as u64),
            "SetActiveWindow" => Some(win32_set_active_window as *const () as u64),
            "OpenThread" => Some(win32_open_thread as *const () as u64),
            "OpenEventA" => Some(win32_open_event_a as *const () as u64),
            "CreateEventExA" => Some(win32_create_event_ex_a as *const () as u64),
            "OpenMutexA" => Some(win32_open_mutex_a as *const () as u64),
            "OpenSemaphoreA" => Some(win32_open_semaphore_a as *const () as u64),
            "CreateSemaphoreExA" => Some(win32_create_semaphore_ex_a as *const () as u64),
            "OpenEventW" => Some(win32_open_event_w as *const () as u64),
            "CreateEventExW" => Some(win32_create_event_ex_w as *const () as u64),
            "CreateMutexExW" => Some(win32_create_mutex_ex_w as *const () as u64),
            "OpenMutexW" => Some(win32_open_mutex_w as *const () as u64),
            "OpenSemaphoreW" => Some(win32_open_semaphore_w as *const () as u64),
            "CreateSemaphoreExW" => Some(win32_create_semaphore_ex_w as *const () as u64),
            _ => None,
        };
        if adapter.is_some() { return adapter; }
    }
    let api = match api {
        Some(Api::Core(api)) => api,
        Some(Api::Extended(api)) => return Some(crate::win64_extended::resolve_cp2077_symbol(api)),
        Some(Api::System(api)) => return Some(crate::win64_sysapi::resolve_geekbench_symbol(api)),
        None => return crate::win64_extended::extra_symbol(dll, name)
            .or_else(|| crate::win64_audio::resolve_audio_symbol(dll, name))
            .or_else(|| aluminos_win64::system_abi::unavailable(dll, name)
                .map(crate::win64_sysapi::unavailable_entry)),
    };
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
        Win32Api::GetSystemTimeAsFileTime | Win32Api::GetSystemTimePreciseAsFileTime => {
            win32_get_system_time as *const () as u64
        }
        Win32Api::RtlDllShutdownInProgress => crate::win64_extended::RtlDllShutdownInProgress as *const () as u64,
        Win32Api::SetThreadDescription => crate::win64_extended::SetThreadDescription as *const () as u64,
        Win32Api::GetHandleInformation => win32_get_handle_information as *const () as u64,
        Win32Api::NtQueryTimerResolution => win32_nt_query_timer_resolution as *const () as u64,
        Win32Api::NtSetTimerResolution => win32_nt_set_timer_resolution as *const () as u64,
        Win32Api::NtDelayExecution => win32_nt_delay_execution as *const () as u64,
        Win32Api::NtQueryInformationProcess => {
            win32_nt_query_information_process as *const () as u64
        }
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
        Win32Api::ExitThread => win32_exit_thread as *const () as u64,
        Win32Api::GetExitCodeThread => win32_get_exit_code_thread as *const () as u64,
        Win32Api::ResumeThread => win32_resume_thread as *const () as u64,
        Win32Api::SuspendThread => win32_suspend_thread as *const () as u64,
        Win32Api::CreateEventA => win32_create_event_a as *const () as u64,
        Win32Api::CreateEventW => win32_create_event_w as *const () as u64,
        Win32Api::SetEvent => win32_set_event as *const () as u64,
        Win32Api::ResetEvent => win32_reset_event as *const () as u64,
        Win32Api::PulseEvent => win32_pulse_event as *const () as u64,
        Win32Api::CreateMutexA => win32_create_mutex_a as *const () as u64,
        Win32Api::CreateMutexW => win32_create_mutex_w as *const () as u64,
        Win32Api::ReleaseMutex => win32_release_mutex as *const () as u64,
        Win32Api::CreateSemaphoreA => win32_create_semaphore_a as *const () as u64,
        Win32Api::CreateSemaphoreW => win32_create_semaphore_w as *const () as u64,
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
        Win32Api::FlushFileBuffers => win32_flush_file_buffers as *const () as u64,
        Win32Api::GetSystemInfo | Win32Api::GetNativeSystemInfo => {
            win32_get_system_info as *const () as u64
        }
        Win32Api::GlobalMemoryStatusEx => win32_global_memory_status_ex as *const () as u64,
        Win32Api::GetTickCount => win32_get_tick_count as *const () as u64,
        Win32Api::GetTickCount64 => win32_get_tick_count64 as *const () as u64,
        Win32Api::BCryptGenRandom => win32_bcrypt_gen_random as *const () as u64,
        Win32Api::RtlCaptureContext => capture_context_addr(),
        Win32Api::RtlLookupFunctionEntry => win32_rtl_lookup_function_entry as *const () as u64,
        Win32Api::RtlVirtualUnwind => win32_rtl_virtual_unwind as *const () as u64,
        Win32Api::RtlUnwindEx => rtl_unwind_ex_addr(),
        // M2+M3+M4 kernel32 additions
        Win32Api::CreateFileMappingA => win32_create_file_mapping_a as *const () as u64,
        Win32Api::CreateFileMappingW => win32_create_file_mapping_w as *const () as u64,
        Win32Api::MapViewOfFile => win32_map_view_of_file as *const () as u64,
        Win32Api::UnmapViewOfFile => win32_unmap_view_of_file as *const () as u64,
        Win32Api::FormatMessageA => crate::win64_extended::FormatMessageA as *const () as u64,
        Win32Api::FormatMessageW => crate::win64_extended::FormatMessageW as *const () as u64,
        Win32Api::GetModuleHandleExA => win32_get_module_handle_ex_a as *const () as u64,
        Win32Api::GetModuleHandleExW => win32_get_module_handle_ex_w as *const () as u64,
        Win32Api::GetSystemDirectoryA => win32_get_system_dir_a as *const () as u64,
        Win32Api::GetSystemDirectoryW => win32_get_system_dir_w as *const () as u64,
        Win32Api::MoveFileA => crate::win64_extended::move_file_a as *const () as u64,
        Win32Api::MoveFileW => crate::win64_extended::move_file_w as *const () as u64,
        Win32Api::DeleteFileW => crate::win64_extended::delete_file_w as *const () as u64,
        Win32Api::DeviceIoControl => crate::win64_extended::DeviceIoControl as *const () as u64,
        Win32Api::FindResourceW => crate::win64_extended::FindResourceW as *const () as u64,
        Win32Api::LoadResource => crate::win64_extended::LoadResource as *const () as u64,
        Win32Api::LockResource => crate::win64_extended::LockResource as *const () as u64,
        Win32Api::FreeLibraryAndExitThread => {
            win32_free_library_and_exit_thread as *const () as u64
        }
        Win32Api::GetProcessAffinityMask => win32_get_process_affinity_mask as *const () as u64,
        Win32Api::SetProcessAffinityMask => crate::win64_extended::SetProcessAffinityMask as *const () as u64,
        Win32Api::GetTempFileNameW => crate::win64_sysinfo_fs::GetTempFileNameW as *const () as u64,
        Win32Api::GetTempPathW => win32_get_temp_path_w as *const () as u64,
        Win32Api::GetThreadContext => win32_get_thread_context as *const () as u64,
        Win32Api::SetThreadContext => crate::win64_extended::SetThreadContext as *const () as u64,
        Win32Api::GetThreadPriority => win32_get_thread_priority as *const () as u64,
        Win32Api::SetThreadPriority => win32_set_thread_priority as *const () as u64,
        Win32Api::InitOnceExecuteOnce => win32_init_once_execute_once as *const () as u64,
        Win32Api::LocalFree => crate::win64_extended::GlobalFree as *const () as u64,
        Win32Api::OpenProcess => win32_open_process as *const () as u64,
        Win32Api::ProcessIdToSessionId => win32_process_id_to_session_id as *const () as u64,
        Win32Api::QueryFullProcessImageNameW => {
            win32_query_full_process_image_name_w as *const () as u64
        }
        Win32Api::RaiseException => raise_exception_addr(),
        Win32Api::ReplaceFileA => crate::win64_extended::replace_file_a as *const () as u64,
        Win32Api::VirtualQuery => win32_virtual_query as *const () as u64,
        Win32Api::PathCchCombineEx => win32_path_cch_combine_ex as *const () as u64,
        Win32Api::PathCchRemoveFileSpec => win32_path_cch_remove_file_spec as *const () as u64,
        Win32Api::SetupDiGetClassDevsW => win32_invalid_handle_4 as *const () as u64,
        Win32Api::SetupDiEnumDeviceInterfaces => crate::win64_extended::SetupDiEnumDeviceInterfaces as *const () as u64,
        Win32Api::SetupDiGetDeviceInterfaceDetailW => crate::win64_extended::SetupDiGetDeviceInterfaceDetailW as *const () as u64,
        Win32Api::SetupDiOpenDevRegKey => win32_invalid_handle_6 as *const () as u64,
        Win32Api::GetFileVersionInfoSizeA => crate::win64_sysapi::GetFileVersionInfoSizeA as *const () as u64,
        Win32Api::GetFileVersionInfoA => crate::win64_sysapi::GetFileVersionInfoA as *const () as u64,
        Win32Api::VerQueryValueA => crate::win64_sysapi::VerQueryValueA as *const () as u64,
        Win32Api::VerQueryValueW => crate::win64_sysapi::VerQueryValueW as *const () as u64,
        Win32Api::LoadLibraryA => win32_load_library_a as *const () as u64,
        Win32Api::LoadLibraryW => win32_load_library_w as *const () as u64,
        Win32Api::LoadLibraryExA => win32_load_library_ex_a as *const () as u64,
        Win32Api::LoadLibraryExW => win32_load_library_ex_w as *const () as u64,
        Win32Api::FreeLibrary => crate::win64_extended::FreeLibrary as *const () as u64,
        Win32Api::GetModuleFileNameA => win32_get_module_file_name_a as *const () as u64,
        Win32Api::GetModuleFileNameW => win32_get_module_file_name_w as *const () as u64,
        Win32Api::OutputDebugStringA => win32_output_debug_string_a as *const () as u64,
        Win32Api::OutputDebugStringW => win32_output_debug_string_w as *const () as u64,
        Win32Api::GetEnvironmentVariableA => win32_get_env_a as *const () as u64,
        Win32Api::GetEnvironmentVariableW => win32_get_env_w as *const () as u64,
        Win32Api::SetEnvironmentVariableA => win32_set_env_a as *const () as u64,
        Win32Api::GetCurrentDirectoryA => win32_get_current_dir_a as *const () as u64,
        Win32Api::GetCurrentDirectoryW => win32_get_current_dir_w as *const () as u64,
        Win32Api::SetCurrentDirectoryA => win32_set_current_dir_a as *const () as u64,
        Win32Api::CreateDirectoryA => crate::win64_extended::create_directory_a as *const () as u64,
        Win32Api::CreateDirectoryW => crate::win64_extended::create_directory_w as *const () as u64,
        Win32Api::GetFileAttributesA => win32_get_file_attributes_a as *const () as u64,
        Win32Api::GetFileAttributesW => win32_get_file_attributes_w as *const () as u64,
        Win32Api::FindFirstFileA => crate::win64_sysapi::FindFirstFileA as *const () as u64,
        Win32Api::FindNextFileA => crate::win64_sysapi::FindNextFileA as *const () as u64,
        Win32Api::FindClose => crate::win64_extended::find_close_address(),
        Win32Api::DeleteFileA => crate::win64_extended::delete_file_a as *const () as u64,
        Win32Api::SetEndOfFile => win32_set_end_of_file as *const () as u64,
        Win32Api::MultiByteToWideChar => win32_mb_to_wc as *const () as u64,
        Win32Api::WideCharToMultiByte => win32_wc_to_mb as *const () as u64,
        Win32Api::GetACP => win32_get_acp as *const () as u64,
        Win32Api::GetCPInfo => win32_get_cp_info as *const () as u64,
        Win32Api::IsValidCodePage => crate::win64_extended::IsValidCodePage as *const () as u64,
        Win32Api::IsDebuggerPresent => crate::win64_extended::IsDebuggerPresent as *const () as u64,
        Win32Api::SetUnhandledExceptionFilter => crate::win64_extended::SetUnhandledExceptionFilter as *const () as u64,
        Win32Api::UnhandledExceptionFilter => crate::win64_extended::UnhandledExceptionFilter as *const () as u64,
        Win32Api::GetConsoleMode => win32_get_console_mode as *const () as u64,
        Win32Api::SetConsoleMode => crate::win64_extended::SetConsoleMode as *const () as u64,
        Win32Api::GetFullPathNameA => win32_get_full_path_a as *const () as u64,
        Win32Api::GetFullPathNameW => win32_get_full_path_w as *const () as u64,
        Win32Api::CompareStringW => win32_compare_string_w as *const () as u64,
        Win32Api::LCMapStringW => crate::win64_extended::LCMapStringW as *const () as u64,
        Win32Api::GetStringTypeW => win32_get_string_type_w as *const () as u64,
        Win32Api::HeapCreate => win32_heap_create as *const () as u64,
        Win32Api::HeapDestroy => crate::win64_extended::HeapDestroy as *const () as u64,
        // M2 user32.dll
        Win32Api::RegisterClassA => win32_register_class_a as *const () as u64,
        Win32Api::RegisterClassW => win32_register_class_w as *const () as u64,
        Win32Api::RegisterClassExA => win32_register_class_ex_a as *const () as u64,
        Win32Api::RegisterClassExW => win32_register_class_ex_w as *const () as u64,
        Win32Api::UnregisterClassA => crate::win64_user_gdi_ext::UnregisterClassA as *const () as u64,
        Win32Api::UnregisterClassW => crate::win64_user_gdi_ext::UnregisterClassW as *const () as u64,
        Win32Api::CreateWindowExA => win32_create_window_ex_a as *const () as u64,
        Win32Api::CreateWindowExW => win32_create_window_ex_w as *const () as u64,
        Win32Api::DestroyWindow => win32_destroy_window as *const () as u64,
        Win32Api::ShowWindow => win32_show_window as *const () as u64,
        Win32Api::UpdateWindow => crate::win64_gdi::UpdateWindow as *const () as u64,
        Win32Api::DefWindowProcA | Win32Api::DefWindowProcW => {
            win32_def_window_proc as *const () as u64
        }
        Win32Api::PeekMessageA | Win32Api::PeekMessageW => win32_peek_message as *const () as u64,
        Win32Api::GetMessageA | Win32Api::GetMessageW => win32_get_message as *const () as u64,
        Win32Api::TranslateMessage => win32_translate_message as *const () as u64,
        Win32Api::DispatchMessageA | Win32Api::DispatchMessageW => {
            win32_dispatch_message as *const () as u64
        }
        Win32Api::PostQuitMessage => win32_post_quit_message as *const () as u64,
        Win32Api::PostMessageA | Win32Api::PostMessageW => win32_post_message as *const () as u64,
        Win32Api::GetClientRect => win32_get_client_rect as *const () as u64,
        Win32Api::GetWindowRect => win32_get_window_rect as *const () as u64,
        Win32Api::AdjustWindowRectExForDpi => win32_adjust_window_rect_for_dpi as *const () as u64,
        Win32Api::AdjustWindowRect => win32_adjust_window_rect as *const () as u64,
        Win32Api::AdjustWindowRectEx => win32_adjust_window_rect_ex as *const () as u64,
        Win32Api::SetWindowTextA => win32_set_window_text_a as *const () as u64,
        Win32Api::SetWindowTextW => win32_set_window_text_w as *const () as u64,
        Win32Api::GetWindowLongPtrA | Win32Api::GetWindowLongPtrW => {
            win32_get_window_long_ptr as *const () as u64
        }
        Win32Api::SetWindowLongPtrA | Win32Api::SetWindowLongPtrW => {
            win32_set_window_long_ptr as *const () as u64
        }
        Win32Api::GetSystemMetrics => win32_get_system_metrics as *const () as u64,
        Win32Api::LoadCursorA => crate::win64_extended::LoadCursorA as *const () as u64,
        Win32Api::LoadCursorW => crate::win64_extended::LoadCursorW as *const () as u64,
        Win32Api::LoadIconA => crate::win64_extended::LoadIconA as *const () as u64,
        Win32Api::LoadIconW => crate::win64_extended::LoadIconW as *const () as u64,
        Win32Api::SetCursor => win32_id_ptr as *const () as u64,
        Win32Api::ShowCursor => crate::win64_extended::ShowCursor as *const () as u64,
        Win32Api::GetCursorPos => win32_get_cursor_pos as *const () as u64,
        Win32Api::SetCursorPos => win32_set_cursor_pos as *const () as u64,
        Win32Api::ClipCursor => win32_clip_cursor as *const () as u64,
        Win32Api::ClientToScreen => win32_client_to_screen as *const () as u64,
        Win32Api::ScreenToClient => win32_screen_to_client as *const () as u64,
        Win32Api::GetForegroundWindow | Win32Api::GetActiveWindow => {
            win32_get_foreground_window as *const () as u64
        }
        Win32Api::GetFocus => win32_get_focus as *const () as u64,
        Win32Api::SetFocus => win32_set_focus as *const () as u64,
        Win32Api::SetCapture => win32_set_capture as *const () as u64,
        Win32Api::ReleaseCapture => win32_release_capture as *const () as u64,
        Win32Api::GetKeyState | Win32Api::GetAsyncKeyState => {
            win32_get_key_state as *const () as u64
        }
        Win32Api::RegisterRawInputDevices => win32_register_raw_input_devices as *const () as u64,
        Win32Api::GetRawInputData => win32_get_raw_input_data as *const () as u64,
        Win32Api::MonitorFromWindow => crate::win64_extended::MonitorFromWindow as *const () as u64,
        Win32Api::GetMonitorInfoA => crate::win64_user_gdi_ext::GetMonitorInfoA as *const () as u64,
        Win32Api::GetMonitorInfoW => crate::win64_user_gdi_ext::GetMonitorInfoW as *const () as u64,
        Win32Api::EnumDisplaySettingsA => {
            crate::win64_extended::EnumDisplaySettingsA as *const () as u64
        }
        Win32Api::EnumDisplaySettingsW => win32_enum_display_settings_w as *const () as u64,
        Win32Api::ChangeDisplaySettingsExW => {
            crate::win64_extended::change_display_settings_ex_w as *const () as u64
        }
        Win32Api::DisplayConfigGetDeviceInfo => win32_reg_not_found_1 as *const () as u64,
        Win32Api::EnumDisplayMonitors => win32_enum_display_monitors as *const () as u64,
        Win32Api::GetDisplayConfigBufferSizes => win32_reg_not_found_3 as *const () as u64,
        Win32Api::QueryDisplayConfig => win32_reg_not_found_6 as *const () as u64,
        Win32Api::GetMenu => crate::win64_extended::GetMenu as *const () as u64,
        Win32Api::GetWindowLongW => win32_get_window_long_ptr as *const () as u64,
        Win32Api::SetWindowLongW => win32_set_window_long_ptr as *const () as u64,
        Win32Api::IsWindow => win32_is_window as *const () as u64,
        Win32Api::MonitorFromPoint => crate::win64_extended::MonitorFromPoint as *const () as u64,
        Win32Api::MoveWindow => win32_move_window as *const () as u64,
        Win32Api::OffsetRect => win32_offset_rect as *const () as u64,
        Win32Api::SetRect => win32_set_rect as *const () as u64,
        Win32Api::SetWindowPos => win32_set_window_pos as *const () as u64,
        Win32Api::MessageBoxA => crate::win64_extended::MessageBoxA as *const () as u64,
        Win32Api::MessageBoxW => crate::win64_extended::MessageBoxW as *const () as u64,
        Win32Api::GetDC => crate::win64_extended::GetDC as *const () as u64,
        Win32Api::ReleaseDC => crate::win64_extended::ReleaseDC as *const () as u64,
        Win32Api::SetProcessDPIAware => crate::win64_shell_net::SetProcessDPIAware as *const () as u64,
        Win32Api::SetProcessDpiAwarenessContext => crate::win64_shell_net::SetProcessDpiAwarenessContext as *const () as u64,
        // M2+M3 gdi32.dll
        Win32Api::CreateCompatibleDC => crate::win64_extended::CreateCompatibleDC as *const () as u64,
        Win32Api::DeleteDC => crate::win64_extended::DeleteDC as *const () as u64,
        Win32Api::D3DKMTCloseAdapter
        | Win32Api::D3DKMTCreateDCFromMemory
        | Win32Api::D3DKMTCreateDevice
        | Win32Api::D3DKMTCreateKeyedMutex2
        | Win32Api::D3DKMTDestroyAllocation
        | Win32Api::D3DKMTDestroyDCFromMemory
        | Win32Api::D3DKMTDestroyDevice
        | Win32Api::D3DKMTDestroyKeyedMutex
        | Win32Api::D3DKMTDestroySynchronizationObject
        | Win32Api::D3DKMTEscape
        | Win32Api::D3DKMTOpenAdapterFromLuid
        | Win32Api::D3DKMTOpenKeyedMutex
        | Win32Api::D3DKMTOpenResource2
        | Win32Api::D3DKMTOpenResourceFromNtHandle
        | Win32Api::D3DKMTOpenSyncObjectFromNtHandle
        | Win32Api::D3DKMTOpenSynchronizationObject
        | Win32Api::D3DKMTQueryResourceInfo
        | Win32Api::D3DKMTQueryResourceInfoFromNtHandle
        | Win32Api::D3DKMTShareObjects => win32_d3dkmt_not_impl as *const () as u64,
        Win32Api::GetDeviceCaps => win32_get_device_caps as *const () as u64,
        Win32Api::GetStockObject => crate::win64_extended::GetStockObject as *const () as u64,
        // M2 winmm.dll
        Win32Api::TimeGetTime => win32_get_tick_count as *const () as u64,
        Win32Api::TimeBeginPeriod => crate::win64_gui_compat::TimeBeginPeriod as *const () as u64,
        Win32Api::TimeEndPeriod => crate::win64_gui_compat::TimeEndPeriod as *const () as u64,
        // M2+M3 advapi32.dll
        Win32Api::AllocateLocallyUniqueId => win32_allocate_luid as *const () as u64,
        Win32Api::RegNotifyChangeKeyValue => crate::win64_extended::RegNotifyChangeKeyValue as *const () as u64,
        Win32Api::RegOpenKeyA => crate::win64_registry::RegOpenKeyA as *const () as u64,
        Win32Api::RegOpenKeyExA => crate::win64_registry::RegOpenKeyExA as *const () as u64,
        Win32Api::RegOpenKeyExW => crate::win64_registry::RegOpenKeyExW as *const () as u64,
        Win32Api::RegQueryValueExA => crate::win64_registry::RegQueryValueExA as *const () as u64,
        Win32Api::RegQueryValueExW => crate::win64_registry::RegQueryValueExW as *const () as u64,
        Win32Api::RegCloseKey => crate::win64_registry::RegCloseKey as *const () as u64,
        // M2 vulkan-1.dll direct imports
        Win32Api::VkGetInstanceProcAddr => win32_vk_get_instance_proc_addr as *const () as u64,
        Win32Api::VkGetDeviceProcAddr => win32_vk_get_device_proc_addr as *const () as u64,
        Win32Api::VkCreateInstance => win32_vk_create_instance as *const () as u64,
        Win32Api::VkEnumerateInstanceExtensionProperties => {
            win32_vk_enum_instance_exts as *const () as u64
        }
        Win32Api::VkCreateWin32SurfaceKHR => win32_vk_create_win32_surface as *const () as u64,
        Win32Api::VkGetPhysicalDeviceWin32PresentationSupportKHR => {
            win32_vk_win32_present_support as *const () as u64
        }
    })
}

const EXT4_WRITE_CHUNK: usize = 4 * 1024 * 1024;

const OPEN_READ_SHARDS: usize = 16;
const MAX_CACHED_READ_FILES_PER_SHARD: usize = 16;

struct SharedReadFile(crate::personality_backend::OwnedFile);

// SAFETY: `OwnedFile` routes ext4 channel requests and retirement through
// `NativeSchedulerAccess`, which dynamically resolves the current CPU on every
// call and drop (with IRQ masking around `scheduler_id` checks), so cached
// handles are safe to read and drop from any admitted CPU after migration.
unsafe impl Send for SharedReadFile {}
unsafe impl Sync for SharedReadFile {}

struct CachedReadFile {
    handle: u64,
    path: Arc<str>,
    file: Arc<SharedReadFile>,
}

static OPEN_READ_FILES: [AlignedSpinMutex<Vec<CachedReadFile>>; OPEN_READ_SHARDS] =
    [const { AlignedSpinMutex::new(Vec::new()) }; OPEN_READ_SHARDS];
static OPEN_READ_SHARD_LEN: [AtomicUsize; OPEN_READ_SHARDS] =
    [const { AtomicUsize::new(0) }; OPEN_READ_SHARDS];
static OPEN_READ_TOTAL: AtomicUsize = AtomicUsize::new(0);

#[inline]
fn read_cache_shard(handle: u64) -> usize {
    ((handle >> 2) as usize) & (OPEN_READ_SHARDS - 1)
}

fn update_open_read_shard_len(shard: usize, new_len: usize) {
    let prev = OPEN_READ_SHARD_LEN[shard].swap(new_len, Ordering::AcqRel);
    if new_len > prev {
        OPEN_READ_TOTAL.fetch_add(new_len - prev, Ordering::Release);
    } else if prev > new_len {
        OPEN_READ_TOTAL.fetch_sub(prev - new_len, Ordering::Release);
    }
}

fn cache_open_read_file(handle: u64, path: Arc<str>, file: crate::personality_backend::OwnedFile) {
    let shard = read_cache_shard(handle);
    let entry = CachedReadFile {
        handle,
        path,
        file: Arc::new(SharedReadFile(file)),
    };
    let mut evicted = None;
    {
        let mut cache = OPEN_READ_FILES[shard].lock();
        if let Some(pos) = cache.iter().position(|e| e.handle == handle) {
            evicted = Some(cache.swap_remove(pos));
        } else if cache.len() >= MAX_CACHED_READ_FILES_PER_SHARD {
            evicted = Some(cache.remove(0));
        }
        cache.push(entry);
        update_open_read_shard_len(shard, cache.len());
    }
    drop(evicted);
}

fn get_open_read_file(handle: u64, path: &str) -> Option<Arc<SharedReadFile>> {
    let shard = read_cache_shard(handle);
    if OPEN_READ_SHARD_LEN[shard].load(Ordering::Acquire) == 0 {
        return None;
    }
    let cache = OPEN_READ_FILES[shard].lock();
    cache
        .iter()
        .find(|e| e.handle == handle && &*e.path == path)
        .map(|e| Arc::clone(&e.file))
}

fn evict_open_read_file(handle: u64) {
    if OPEN_READ_TOTAL.load(Ordering::Acquire) == 0 {
        return;
    }
    let shard = read_cache_shard(handle);
    if OPEN_READ_SHARD_LEN[shard].load(Ordering::Acquire) == 0 {
        return;
    }
    let evicted = {
        let mut cache = OPEN_READ_FILES[shard].lock();
        let removed = cache
            .iter()
            .position(|e| e.handle == handle)
            .map(|pos| cache.swap_remove(pos));
        update_open_read_shard_len(shard, cache.len());
        removed
    };
    drop(evicted);
}

fn evict_open_read_files_for_path(path: &str) {
    if OPEN_READ_TOTAL.load(Ordering::Acquire) == 0 {
        return;
    }
    let mut evicted = Vec::new();
    for shard in 0..OPEN_READ_SHARDS {
        if OPEN_READ_SHARD_LEN[shard].load(Ordering::Acquire) == 0 {
            continue;
        }
        let mut cache = OPEN_READ_FILES[shard].lock();
        let mut i = 0;
        while i < cache.len() {
            if &*cache[i].path == path {
                evicted.push(cache.swap_remove(i));
            } else {
                i += 1;
            }
        }
        update_open_read_shard_len(shard, cache.len());
    }
    drop(evicted);
}

fn clear_open_read_files() {
    if OPEN_READ_TOTAL.load(Ordering::Acquire) == 0 {
        return;
    }
    let mut evicted = Vec::new();
    for shard in 0..OPEN_READ_SHARDS {
        if OPEN_READ_SHARD_LEN[shard].load(Ordering::Acquire) == 0 {
            continue;
        }
        let mut cache = OPEN_READ_FILES[shard].lock();
        evicted.append(&mut *cache);
        update_open_read_shard_len(shard, 0);
    }
    drop(evicted);
}

fn apply_page_cache_plan(
    backend: &Backend,
    path: &str,
    plan: &crate::win64_page_cache::FlushPlan,
    sync_durable: bool,
) -> Option<(u64, u32)> {
    evict_open_read_files_for_path(path);
    let options = OpenOptions {
        access: FileAccess::ReadWrite,
        create: false,
        exclusive: false,
        truncate: false,
        directory: false,
        follow_links: true,
        permissions: CreationPermissions::from(NativePermissions {
            read: true,
            write: true,
            execute: false,
        }),
    };
    let Ok(owned) = backend.open(path.as_bytes(), options) else {
        return None;
    };
    let opened_inode = owned.opened_inode().unwrap_or(0);
    let mut disk_size = owned
        .opened_size()
        .unwrap_or_else(|| backend.metadata(&owned).map_or(0, |m| m.length));
    if let Some(trunc_sz) = plan.pre_truncate {
        if trunc_sz != disk_size {
            if backend.truncate_file(&owned, trunc_sz).is_err() {
                return None;
            }
            disk_size = trunc_sz;
        }
    }
    let mut max_end = disk_size;
    for (base_offset, slice) in &plan.runs {
        let mut done = 0usize;
        while done < slice.len() {
            let chunk = (slice.len() - done).min(EXT4_WRITE_CHUNK);
            let pos = aluminos_native_services::WritePosition::At(
                base_offset.saturating_add(done as u64),
            );
            match backend.write(&owned, pos, &slice[done..done + chunk]) {
                Ok(res) if res.bytes > 0 => done += res.bytes,
                _ => return None,
            }
        }
        max_end = max_end.max(base_offset.saturating_add(slice.len() as u64));
    }
    let mut final_disk_size = max_end;
    if let Some(final_sz) = plan.final_size {
        if final_sz > max_end {
            if backend.truncate_file(&owned, final_sz).is_err() {
                return None;
            }
            final_disk_size = final_sz;
        }
    }
    if sync_durable && crate::file_cache::has_any_pending() {
        if backend.sync_file(&owned, false).is_err() {
            return None;
        }
    }
    Some((final_disk_size, opened_inode))
}

fn write_large_direct(path: &str, target_offset: u64, slice: &[u8]) -> bool {
    if !flush_page_cache_path(path, false) {
        return false;
    }
    crate::win64_page_cache::discard(path);
    evict_open_read_files_for_path(path);
    let Ok(backend) = get_backend() else {
        return false;
    };
    let options = OpenOptions {
        access: FileAccess::ReadWrite,
        create: false,
        exclusive: false,
        truncate: false,
        directory: false,
        follow_links: true,
        permissions: CreationPermissions::from(NativePermissions {
            read: true,
            write: true,
            execute: false,
        }),
    };
    let Ok(owned) = backend.open(path.as_bytes(), options) else {
        return false;
    };
    let mut done = 0usize;
    while done < slice.len() {
        let chunk = (slice.len() - done).min(EXT4_WRITE_CHUNK);
        let pos = aluminos_native_services::WritePosition::At(
            target_offset.saturating_add(done as u64),
        );
        match backend.write(&owned, pos, &slice[done..done + chunk]) {
            Ok(res) if res.bytes > 0 => done += res.bytes,
            _ => return false,
        }
    }
    true
}

fn flush_page_cache_path(path: &str, sync_durable: bool) -> bool {
    let Some(plan) = crate::win64_page_cache::take_flush(path) else {
        return true;
    };
    let Ok(backend) = get_backend() else {
        crate::win64_page_cache::restore_failed_flush(path, plan);
        return false;
    };
    crate::win64_page_cache::execute_flush(path, plan, |p| {
        apply_page_cache_plan(backend, path, p, sync_durable)
    })
}

fn flush_page_cache_lru() {
    let victims = crate::win64_page_cache::take_lru_victims();
    if victims.is_empty() {
        return;
    }
    let Ok(backend) = get_backend() else {
        for (path, plan) in victims {
            crate::win64_page_cache::restore_failed_flush(&path, plan);
        }
        return;
    };
    for (path, plan) in victims {
        let _ = crate::win64_page_cache::execute_flush(&path, plan, |p| {
            apply_page_cache_plan(backend, &path, p, false)
        });
    }
}

fn flush_all_page_cache() {
    let entries = crate::win64_page_cache::take_all_dirty();
    if entries.is_empty() {
        return;
    }
    let Ok(backend) = get_backend() else {
        for (path, plan) in entries {
            crate::win64_page_cache::restore_failed_flush(&path, plan);
        }
        return;
    };
    for (path, plan) in entries {
        let _ = crate::win64_page_cache::execute_flush(&path, plan, |p| {
            apply_page_cache_plan(backend, &path, p, false)
        });
    }
}

fn flush_win32_file_handle(handle: u64) -> bool {
    let Some(file_arc) = fast_file_get(handle) else {
        return true;
    };
    let (path, inode) = {
        let f = file_arc.state.lock();
        if f.is_ram_backed() {
            return true;
        }
        (Arc::clone(&f.path), f.inode)
    };
    let had_win64_dirty = crate::win64_page_cache::has_pending_write(&path);
    if had_win64_dirty {
        if !flush_page_cache_path(&path, true) {
            return false;
        }
    }
    // Also flush any dirty folios staged directly in the unified kernel
    // `file_cache` (e.g. >4 MiB `write_large_direct` writes or LRU-evicted
    // Win64 writes awaiting async writeback).
    let needs_native_sync = if inode != 0 {
        let key = crate::file_cache::InodeKey::new(crate::file_cache::ROOT_MOUNT, inode);
        crate::file_cache::is_dirty(key) || crate::file_cache::is_writeback_in_flight(key)
    } else {
        crate::file_cache::has_any_pending()
    };
    if needs_native_sync {
        let Ok(backend) = get_backend() else {
            return false;
        };
        let options = OpenOptions {
            access: FileAccess::ReadWrite,
            create: false,
            exclusive: false,
            truncate: false,
            directory: false,
            follow_links: true,
            permissions: CreationPermissions::from(NativePermissions {
                read: true,
                write: true,
                execute: false,
            }),
        };
        if let Ok(owned) = backend.open(path.as_bytes(), options) {
            if let Some(ino) = owned.opened_inode() {
                if inode == 0 {
                    file_arc.state.lock().inode = ino;
                }
            }
            if backend.sync_file(&owned, false).is_err() {
                return false;
            }
        }
    }
    true
}

fn flush_all_win32_files() {
    // Stage any dirty Win64 page-cache entries into the unified kernel
    // `file_cache` (without synchronous disk barriers) so exited process writes
    // are immediately coherent with native/ext4 readers and async writeback.
    flush_all_page_cache();
    clear_open_read_files();
}

// --- Win32 M0+M1 ABI thunks ---
fn sync_inherit(sec: u64) -> bool {
    sec != 0 && sec.checked_add(16).and_then(crate::win64_extended::get::<u32>).is_some_and(|v| v != 0)
}

fn named_sync(name: u64, wide: bool, kind: SyncKind, create: Option<SyncInitial>, access: u32, inherit: bool) -> u64 {
    crate::win64_extended::kernel(|_| {
        let result = (|| {
            let text = if name == 0 && create.is_some() {
                None
            } else {
                let text = if wide { crate::win64_extended::wide(name) } else { crate::win64_extended::ansi(name) };
                Some(text.filter(|n| !n.is_empty()).ok_or(87u32)?)
            };
            let kind = match kind { SyncKind::Event => 1, SyncKind::Mutex => 2, SyncKind::Semaphore => 3 };
            let pid = win32_get_current_process_id();
            let mut c = core_api::WsCreate {
                pid, kind, access: sync_access(kind, access)?, name: 0, tid: 0,
                initial: 0, maximum: 0, manual: false,
            };
            match create {
                Some(SyncInitial::Event { manual, signaled }) => {
                    c.manual = manual;
                    c.initial = u32::from(signaled);
                }
                Some(SyncInitial::Mutex { owner }) => c.tid = owner.unwrap_or(0),
                Some(SyncInitial::Semaphore { count, max }) => {
                    if max <= 0 || !(0..=max).contains(&count) { return Err(87); }
                    c.initial = count as u32;
                    c.maximum = max as u32;
                }
                None => {}
            }
            let mut sync = SYNC_HANDLES.lock();
            if let Some(text) = text {
                let next = sync.names.len() as u64 + 1;
                c.name = if create.is_some() { *sync.names.entry(text).or_insert(next) }
                    else { *sync.names.get(&text).ok_or(2u32)? };
            }
            sync.publish(c, inherit, create.is_none())
        })();
        let (handle, error) = result.unwrap_or_else(|e| (0, e));
        win32_set_last_error(error);
        handle
    })
}

fn sync_action(h: u64, action: impl FnOnce(u32, u64, &mut core_api::WsWakes) -> u32) -> i32 {
    crate::win64_extended::kernel(|_| {
        let pid = win32_get_current_process_id();
        let mut wakes = new_wakes();
        let alias = SYNC_HANDLES.lock().alias(pid, h);
        let status = alias.map_or_else(|e| e, |a| action(pid, a.raw, &mut wakes));
        deliver_wakes(&wakes);
        if status != 0 { win32_set_last_error(status); }
        i32::from(status == 0)
    })
}

fn snapshot_wait_handles(count: u32, ptr: *const u64, out: &mut [u64; 64]) -> Result<(), u32> {
    if !(1..=64).contains(&count) || ptr.is_null() { return Err(87); }
    let addr = ptr as u64;
    let len = count as usize * 8;
    let teb = current_teb_any();
    if addr.checked_add(len as u64).is_none() { return Err(998); }
    if !crate::win64_heap::contains_range(addr, len)
        && !crate::win64_va_slab::try_query(addr).is_some_and(|slab|
            slab.committed && addr >= slab.region_base && addr + len as u64 <= slab.region_base.saturating_add(slab.region_size))
        && !ACTIVE.lock().as_ref().is_some_and(|p| seh_addr_readable(p, teb, addr, len))
    { return Err(998); }
    for (i, slot) in out[..count as usize].iter_mut().enumerate() {
        *slot = crate::win64_extended::get(addr + i as u64 * 8).ok_or(998u32)?;
    }
    Ok(())
}

win64_fn! {
fn win32_get_std_handle(kind: u32) -> u64 {
    let index = STD_INPUT_HANDLE.wrapping_sub(kind) as usize;
    if index >= 3 { return INVALID_HANDLE_VALUE; }
    let pid = win32_get_current_process_id();
    crate::win64_extended::kernel(|_| {
        if let Some(h) = crate::win64_multiprocess::with_child(pid, |c| c.std_handles[index]) {
            return h;
        }
        ACTIVE.lock().as_ref().map_or(INVALID_HANDLE_VALUE, |p| p.std_handles[index])
    })
}

fn win32_flush_file_buffers(handle: u64) -> i32 {
    crate::win64_extended::kernel(|_| {
        if matches!(
            handle,
            CONSOLE_STDIN_HANDLE | CONSOLE_STDOUT_HANDLE | CONSOLE_STDERR_HANDLE | CONSOLE_NULL_HANDLE
        ) {
            if matches!(handle, CONSOLE_STDOUT_HANDLE | CONSOLE_STDERR_HANDLE) {
                flush_stdout_batch(false);
            }
            return 1;
        }
        i32::from(flush_win32_file_handle(handle))
    })
}

fn win32_write_file(
    handle: u64,
    buffer: *const u8,
    bytes: u32,
    written: *mut u32,
    overlapped: *mut Overlapped,
) -> i32 {
    unsafe {
        with_kernel_gs(|teb| {
            if bytes > 0 && buffer.is_null() {
                return 0;
            }
            if bytes > 0 && LAZY_REGIONS_COUNT.load(Ordering::Relaxed) != 0 {
                if let Some(env) = HOST_ENV.get() {
                    if !ensure_lazy_range_committed(env, buffer as u64, u64::from(bytes)) {
                        win32_set_last_error_teb(teb, 8);
                        return 0;
                    }
                }
            }
            let slice = if bytes == 0 {
                &[]
            } else {
                core::slice::from_raw_parts(buffer, bytes as usize)
            };
            if handle == CONSOLE_STDOUT_HANDLE || handle == CONSOLE_STDERR_HANDLE {
                write_stdout_bytes(slice);
                if !written.is_null() {
                    written.write(bytes);
                }
                return 1;
            }
            if handle == CONSOLE_NULL_HANDLE {
                if !written.is_null() {
                    written.write(bytes);
                }
                return 1;
            }
            if !overlapped.is_null() && crate::win64_multiprocess::is_named_pipe_handle_range(handle) {
                if !written.is_null() { written.write(0); }
                if bytes as usize > aluminos_win64::process::MAX_PIPE_CAPACITY {
                    win32_set_last_error_teb(teb, 8);
                    return 0;
                }
                let mut pipe_buf = Vec::new();
                if pipe_buf.try_reserve_exact(slice.len()).is_err() {
                    win32_set_last_error_teb(teb, 8);
                    return 0;
                }
                pipe_buf.extend_from_slice(slice);
                return match crate::win64_multiprocess::submit_io(
                    handle, overlapped as u64, 0, aluminos_win64::pipe_io::Operation::Write(pipe_buf),
                ) {
                    Ok(n) => {
                        if !written.is_null() { written.write(n as u32); }
                        1
                    }
                    Err(error) => {
                        win32_set_last_error_teb(teb, error);
                        0
                    }
                };
            }
            if let Some(res) = crate::win64_multiprocess::named_pipe_write(handle, slice, |ms| {
                win32_sleep(ms);
            }) {
                return match res {
                    Ok(n) => {
                        if !written.is_null() {
                            written.write(n as u32);
                        }
                        1
                    }
                    Err(code) => {
                        win32_set_last_error_teb(teb, code);
                        0
                    }
                };
            }
            if let Some(res) = crate::win64_sysinfo_fs::pipe_write(handle, slice) {
                return match res {
                    Ok(n) => {
                        if !written.is_null() {
                            written.write(n as u32);
                        }
                        1
                    }
                    Err(code) => {
                        win32_set_last_error_teb(teb, code);
                        0
                    }
                };
            }
            let explicit_offset = if overlapped.is_null() {
                None
            } else {
                Some(file_offset((*overlapped).offset_high, (*overlapped).offset))
            };
            // Stage writes into the shared OS write-back page cache keyed by
            // normalized ext4 path. Reads stay coherent via RAM overlay without
            // flushing; durable writeback runs on FlushFileBuffers, LRU pressure,
            // or clean OS shutdown.
            let Some(file_arc) = fast_file_get(handle) else {
                return 0;
            };
            prof_inc_file_io();
            const LARGE_DIRECT_WRITE_THRESHOLD: usize = 4 * 1024 * 1024;
            enum WriteAction {
                Done,
                LruFlush,
                LargeDirect(Arc<str>, u64, u64),
            }
            let action = {
                let mut f = file_arc.state.lock();
                if !file_arc.grant.writable() {
                    win32_set_last_error_teb(teb, 5);
                    return 0;
                }
                f.cached_clean = None;
                f.cached_folio = None;
                let target_offset = if file_arc.grant.append_only() { f.size } else { explicit_offset.unwrap_or(f.offset) };
                let end_pos = target_offset.saturating_add(slice.len() as u64);
                if f.is_ram_backed() {
                    if f.ram_write(target_offset, slice).is_none() {
                        return 0;
                    }
                    if explicit_offset.is_none() {
                        f.offset = end_pos;
                    }
                    WriteAction::Done
                } else if slice.len() > LARGE_DIRECT_WRITE_THRESHOLD {
                    WriteAction::LargeDirect(Arc::clone(&f.path), target_offset, end_pos)
                } else {
                    let base_size = f.size;
                    // Stage under `file_arc` lock so concurrent `SetEndOfFile` on this
                    // handle cannot reorder truncate before our staged write.
                    match crate::win64_page_cache::try_stage_write(
                        &f.path,
                        target_offset,
                        slice,
                        base_size,
                    ) {
                        Some(over_limit) => {
                            if explicit_offset.is_none() {
                                f.offset = end_pos;
                            }
                            if end_pos > f.size {
                                f.size = end_pos;
                            }
                            if over_limit {
                                WriteAction::LruFlush
                            } else {
                                WriteAction::Done
                            }
                        }
                        None => WriteAction::LargeDirect(Arc::clone(&f.path), target_offset, end_pos),
                    }
                }
            };
            match action {
                WriteAction::Done => {}
                WriteAction::LruFlush => flush_page_cache_lru(),
                WriteAction::LargeDirect(path, target_offset, end_pos) => {
                    if !write_large_direct(&path, target_offset, slice) {
                        return 0;
                    }
                    let mut f = file_arc.state.lock();
                    if explicit_offset.is_none() {
                        f.offset = end_pos;
                    }
                    if end_pos > f.size {
                        f.size = end_pos;
                    }
                }
            }
            if !overlapped.is_null() {
                (*overlapped).internal = 0;
                (*overlapped).internal_high = slice.len() as u64;
            }
            if !written.is_null() {
                written.write(bytes);
            }
            if !overlapped.is_null() && (*overlapped).event != 0 {
                win32_set_event((*overlapped).event);
            }
            1
        })
    }
}

fn win32_set_end_of_file(handle: u64) -> i32 {
    worker_wait(|_| {
        let Some(file_arc) = fast_file_get(handle) else {
            return 0;
        };
        let mut f = file_arc.state.lock();
        if !file_arc.grant.writable() {
            return 0;
        }
        f.cached_clean = None;
        f.cached_folio = None;
        let cur = f.offset;
        if f.is_ram_backed() {
            let ok = f.ram_truncate(cur);
            drop(f);
            if ok {
                crate::win64_sysinfo_fs::notify_file_write(handle);
            }
            return i32::from(ok);
        }
        crate::win64_page_cache::truncate(&f.path, cur);
        f.size = cur;
        drop(f);
        crate::win64_sysinfo_fs::notify_file_write(handle);
        1
    })
}

fn win32_write_console_a(
    handle: u64,
    buffer: *const u8,
    chars: u32,
    written: *mut u32,
    _reserved: u64,
) -> i32 {
    win32_write_file(handle, buffer, chars, written, ptr::null_mut())
}

fn win32_exit_process(code: u32) -> ! {
    // SAFETY: invoked directly from Win64 ExitProcess thunk (or unhandled SEH)
    // with TEB GS active. Child processes exit only themselves; primary requests shutdown.
    unsafe {
        with_kernel_gs(|teb_va| {
            let pid = if teb_va == 0 {
                0
            } else {
                ((teb_va + 0x40) as *const u64).read_volatile() as u32
            };
            crate::application_runtime::log_line(format_args!(
                "AluminOS: win64-exit-process tid={} pid={pid} code={code}", current_win64_tid(teb_va)
            ));
            if crate::win64_multiprocess::is_child_pid(pid) {
                if let Some(ev) = crate::win64_multiprocess::mark_child_exited(pid, code) {
                    let _ = signal_exit(ev);
                    crate::win64_multiprocess::finish_child_cleanup(pid);
                    crate::win64_winsock::retire_process(pid);
                }
            } else {
                let _ = PRIMARY_EXIT_CODE.compare_exchange(
                    u64::MAX, u64::from(code), Ordering::AcqRel, Ordering::Acquire,
                );
                request_shutdown();
            }
        });
        exit_win64_thread(code)
    }
}

fn win32_exit_thread(code: u32) -> ! {
    // SAFETY: invoked directly from Win64 ExitThread thunk with TEB GS active.
    unsafe { exit_win64_thread(code) }
}

fn win32_get_last_error() -> u32 {
    let teb = current_teb_any();
    if teb == 0 { return 0; }
    unsafe { ((teb + 0x68) as *const u32).read_volatile() }
}

fn win32_set_last_error_teb(teb: u64, code: u32) {
    if teb != 0 {
        unsafe { ((teb + 0x68) as *mut u32).write_volatile(code) };
    }
}

fn win32_set_last_error(code: u32) {
    win32_set_last_error_teb(current_teb_any(), code);
}

fn win32_get_current_process_id() -> u32 {
    read_teb_u64(current_teb_any(), 0x40) as u32
}

fn win32_get_current_thread_id() -> u32 {
    let teb = current_teb_any();
    current_win64_tid(teb) as u32
}

fn win32_get_current_process() -> u64 {
    u64::MAX
}

fn win32_get_current_thread() -> u64 {
    u64::MAX - 1
}

fn win32_set_thread_priority(handle: u64, priority: i32) -> i32 {
    crate::win64_extended::kernel(|_| {
        let (class, nice) = aluminos_scheduler::entity::win32_priority_to_class_nice(priority);
        if handle == u64::MAX - 1 {
            let tid = current_win64_tid(current_teb_any());
            if tid != 0 {
                let mut map = WIN32_THREAD_PRIORITIES.lock();
                map.insert(tid, priority);
                WIN32_THREAD_PRIORITIES_COUNT.store(map.len(), Ordering::Release);
            }
            if let Ok(home) = crate::browser_smp::homes().current() {
                home.set_current_priority(class, nice);
            }
        } else if handle != 0 {
            let mut map = WIN32_THREAD_PRIORITIES.lock();
            map.insert(handle, priority);
            WIN32_THREAD_PRIORITIES_COUNT.store(map.len(), Ordering::Release);
        }
        1
    })
}

fn win32_get_thread_priority(handle: u64) -> i32 {
    if WIN32_THREAD_PRIORITIES_COUNT.load(Ordering::Acquire) == 0 {
        return 0;
    }
    crate::win64_extended::kernel(|_| {
        let key = if handle == u64::MAX - 1 {
            current_win64_tid(current_teb_any())
        } else {
            handle
        };
        WIN32_THREAD_PRIORITIES.lock().get(&key).copied().unwrap_or(0)
    })
}

fn win32_tls_alloc() -> u32 {
    unsafe {
        with_kernel_gs(|teb_va| {
            let slot = crate::derpl_bridge::wtls_alloc(tls_pid_from_teb(teb_va));
            if slot == u32::MAX {
                win32_set_last_error_teb(teb_va, 8);
                return u32::MAX;
            }
            if teb_va != 0 {
                if slot < 64 {
                    ((teb_va + 0x1480 + u64::from(slot) * 8) as *mut u64).write_volatile(0);
                } else {
                    let exp = ((teb_va + TEB_TLS_EXPANSION_OFFSET) as *const u64).read_volatile();
                    if exp != 0 {
                        ((exp + u64::from(slot - 64) * 8) as *mut u64).write_volatile(0);
                    }
                }
            }
            slot
        })
    }
}

fn win32_tls_free(slot: u32) -> i32 {
    if (slot as usize) >= crate::derpl_bridge::WTLS_SLOTS {
        return 0;
    }
    unsafe {
        with_kernel_gs(|teb_va| {
            if !crate::derpl_bridge::wtls_free(tls_pid_from_teb(teb_va), slot) {
                return 0;
            }
            if teb_va != 0 {
                if slot < 64 {
                    ((teb_va + 0x1480 + u64::from(slot) * 8) as *mut u64).write_volatile(0);
                } else {
                    let exp = ((teb_va + TEB_TLS_EXPANSION_OFFSET) as *const u64).read_volatile();
                    if exp != 0 {
                        ((exp + u64::from(slot - 64) * 8) as *mut u64).write_volatile(0);
                    }
                }
            }
            1
        })
    }
}

fn win32_tls_get_value(slot: u32) -> u64 {
    let teb = current_teb_raw();
    if teb == 0 {
        return 0;
    }
    unsafe {
        let last_error = (teb + 0x68) as *mut u32;
        let pid = tls_pid_from_teb(teb);
        if !crate::derpl_bridge::wtls_is_allocated(pid, slot) {
            last_error.write_volatile(87);
            return 0;
        }
        last_error.write_volatile(0);
        if slot < 64 {
            ((teb + 0x1480 + u64::from(slot) * 8) as *const u64).read_volatile()
        } else {
            let exp = ((teb + TEB_TLS_EXPANSION_OFFSET) as *const u64).read_volatile();
            if exp == 0 {
                0
            } else {
                ((exp + u64::from(slot - 64) * 8) as *const u64).read_volatile()
            }
        }
    }
}

fn win32_tls_set_value(slot: u32, value: u64) -> i32 {
    let teb = current_teb_raw();
    if teb == 0 || !crate::derpl_bridge::wtls_is_allocated(tls_pid_from_teb(teb), slot) {
        return 0;
    }
    unsafe {
        if slot < 64 {
            ((teb + 0x1480 + u64::from(slot) * 8) as *mut u64).write_volatile(value);
            return 1;
        }
        let exp_slot = (teb + TEB_TLS_EXPANSION_OFFSET) as *mut u64;
        let mut exp = exp_slot.read_volatile();
        if exp == 0 {
            exp = with_kernel_gs(|_| {
                let mut block = Box::new([0u64; 1024]);
                let ptr = block.as_mut_ptr() as u64;
                if let Some(p) = ACTIVE.lock().as_mut() {
                    p.tls_expansion_blocks.push(block);
                    ptr
                } else {
                    0
                }
            });
            if exp == 0 {
                return 0;
            }
            exp_slot.write_volatile(exp);
        }
        ((exp + u64::from(slot - 64) * 8) as *mut u64).write_volatile(value);
    }
    1
}

fn win32_virtual_alloc(address:u64,size:usize,flags:u32,protect:u32)->u64 {
    let make=||virtual_alloc_inner(address,size,flags,protect);
    if !crate::win64_jobs::enabled(){return make();}
    crate::win64_extended::kernel(|_|{
        let Some(account)=crate::win64_jobs::account(win32_get_current_process_id()) else {return make();};
        let reserve=flags&MEM_RESERVE!=0 || address==0;
        let Some((base,len))=aluminos_win64::abi::allocation_range(address,size as u64,reserve) else {return 0;};
        let result=account.lock().virtual_alloc(base,len,reserve,flags&MEM_COMMIT!=0,make);
        if result==0 {
            win32_set_last_error(8);
        }
        result
    })
}
fn virtual_alloc_inner(
    address: u64,
    size: usize,
    alloc_type: u32,
    protect: u32,
) -> u64 {
    unsafe {
        let want_reserve = (alloc_type & MEM_RESERVE) != 0 || address == 0;
        let want_commit = (alloc_type & MEM_COMMIT) != 0;
        let standard_alloc_flags = (alloc_type & !(MEM_RESERVE | MEM_COMMIT | MEM_TOP_DOWN)) == 0;
        if address == 0 && size != 0
            && standard_alloc_flags
            && want_reserve
            && want_commit
            && (protect & PAGE_GUARD) == 0
            && (protect & 0xFF) == PAGE_READWRITE
        {
            if let Some(aligned) = (size as u64).checked_next_multiple_of(PAGE_BYTES)
                && aligned >= crate::win64_va_slab::MIN_VA_SLAB_BYTES
                && aligned <= crate::win64_va_slab::MAX_VA_SLAB_BYTES
            {
                if let Some(cpu) = read_teb_home_cpu(current_teb_raw()) {
                    if let Some(base) = crate::win64_va_slab::alloc_fast(cpu, aligned) {
                        return base;
                    }
                }
            }
        }
        with_kernel_gs(|_| {
            (|| -> u64 {
            let Some(env) = HOST_ENV.get() else { return 0 };
            let Some((base_access, guard)) = access_from_win32(protect) else {
                return 0;
            };
            // Match VirtualProtect on fresh pages. A dynamic code buffer
            // starts writable and non-executable until published as RX.
            let dynamic_pid = if protect & 0xff == PAGE_EXECUTE_READWRITE { win32_get_current_process_id() } else { 0 };
            let base_access = if dynamic_pid != 0 {
                ReservationAccess::ReadWrite
            } else {
                base_access
            };
            if size == 0 {
                return 0;
            }
            let Some((exact, aligned)) = aluminos_win64::abi::allocation_range(address, size as u64, want_reserve) else {
                win32_set_last_error(487);
                return 0;
            };
            let Some(end_address) = address.checked_add(size as u64) else { return 0 };
            let page_count = (aligned / PAGE_BYTES) as usize;

            const MEM_RESET: u32 = 0x0008_0000;
            const MEM_RESET_UNDO: u32 = 0x0100_0000;
            if address != 0 && !want_reserve && !want_commit && (alloc_type & (MEM_RESET | MEM_RESET_UNDO)) != 0 {
                return address & !(PAGE_BYTES - 1);
            }
            if want_reserve {
                let rw_commit = address == 0 && want_commit && dynamic_pid == 0
                    && !guard
                    && base_access == ReservationAccess::ReadWrite;
                if rw_commit
                    && standard_alloc_flags
                    && aligned >= crate::win64_va_slab::MIN_VA_SLAB_BYTES
                    && aligned <= crate::win64_va_slab::MAX_VA_SLAB_BYTES
                {
                    if let Some(cpu) = crate::arch::runtime::current_cpu_index() {
                        if let Some(base) = crate::win64_va_slab::alloc_refill(env.host, env.frames, cpu, aligned) {
                            return base;
                        }
                    }
                }
                PROF_VALLOC.fetch_add(1, Ordering::Relaxed);
                if !want_commit {
                    PROF_VA_RES_ONLY.fetch_add(1, Ordering::Relaxed);
                }
                // Demand-zero lazy commit on #PF for very large (> 256 MiB) RW allocations:
                // avoids eagerly allocating and zeroing hundreds of MiB of untouched virtual
                // arenas (matching standard Windows/Linux demand-zero paging semantics).
                // Reuse cached lazy reservations when available, zeroing only committed chunks
                // outside `ACTIVE.lock()` so repeated arena cycles incur zero shootdowns and
                // zero redundant page faults.
                if rw_commit && aligned >= VA_LAZY_THRESHOLD {
                    let cached_lazy = if let Some(proc_state) = ACTIVE.lock().as_mut() {
                        let max_cap = aligned.saturating_add(aligned / 2);
                        let mut best_clean: Option<(usize, u64)> = None;
                        let mut best_dirty: Option<(usize, u64)> = None;
                        for (idx, item) in proc_state.va_cache_lazy.iter().enumerate().rev() {
                            let cap = item.len();
                            if cap < aligned || cap > max_cap {
                                continue;
                            }
                            if item.dirty_bytes == 0 {
                                if cap == aligned {
                                    best_clean = Some((idx, cap));
                                    break;
                                }
                                if best_clean.is_none_or(|(_, best_cap)| cap < best_cap) {
                                    best_clean = Some((idx, cap));
                                }
                            } else if best_dirty.is_none_or(|(_, best_cap)| cap < best_cap) {
                                best_dirty = Some((idx, cap));
                            }
                        }
                        if let Some((pos, _)) = best_clean.or(best_dirty) {
                            let region = proc_state.va_cache_lazy.swap_remove(pos);
                            let committed = region
                                .lazy_chunks
                                .as_deref()
                                .map_or(0, lazy_committed_bytes);
                            proc_state.va_cache_lazy_committed_bytes = proc_state
                                .va_cache_lazy_committed_bytes
                                .saturating_sub(committed);
                            Some(region)
                        } else {
                            None
                        }
                    } else {
                        None
                    };
                    if let Some(mut region) = cached_lazy {
                        let base = region.base();
                        let rlen = region.len().min(aligned);
                        if region.dirty_bytes > 0
                            && let Some(bits) = region.lazy_chunks.as_deref()
                        {
                            let zeroed = zero_lazy_committed_chunks(base, rlen, bits);
                            PROF_VA_ZERO_BYTES.fetch_add(zeroed, Ordering::Relaxed);
                        }
                        region.dirty_bytes = 0;
                        region.allocation_protect = protect;
                        region.pages.reset_committed_rw(page_count);
                        if let Some(proc_state) = ACTIVE.lock().as_mut() {
                            if proc_state.regions.try_reserve(1).is_ok() {
                                record_lazy_region_bounds(base, region.len());
                                LAZY_REGIONS_COUNT.fetch_add(1, Ordering::Release);
                                PROF_VA_LAZY_HIT.fetch_add(1, Ordering::Relaxed);
                                proc_state.insert_region(region);
                                return base;
                            }
                        }
                        region.backing.release(env.host);
                        return 0;
                    }
                    PROF_VA_MISS_BIG.fetch_add(1, Ordering::Relaxed);
                    let num_chunks = page_count.div_ceil(LAZY_CHUNK_PAGES);
                    let word_count = num_chunks.div_ceil(64);
                    let mut bits = Vec::new();
                    if bits.try_reserve_exact(word_count).is_ok() {
                        bits.resize(word_count, 0u64);
                        if let Ok(mut pages) = PageStateMap::new(page_count, true, ReservationAccess::ReadWrite, false)
                            && pages.prepare_update().is_ok()
                            && let Ok(res) = env.host.reserve_owned(aligned, HUGEPAGE_BYTES)
                        {
                            let base = res.address();
                            if let Some(proc_state) = ACTIVE.lock().as_mut() {
                                if proc_state.regions.try_reserve(1).is_ok() {
                                    record_lazy_region_bounds(base, res.bytes());
                                    LAZY_REGIONS_COUNT.fetch_add(1, Ordering::Release);
                                    proc_state.insert_region(VirtualRegion {
                                        backing: VirtualBacking::Reservation(res),
                                        allocation_protect: protect,
                                        pages,
                                        dirty_bytes: 0,
                                        all_backed: false,
                                        rw_only: true,
                                        lazy_chunks: Some(bits),
                                    });
                                    return base;
                                }
                            }
                            if let Ok(r) = env.host.retire_reserved(res) {
                                r.release();
                            }
                            return 0;
                        }
                    }
                }
                let bucketed = rw_commit && aligned <= VA_CACHE_MAX_REGION;
                let bucket_bytes = if bucketed {
                    va_bucket_bytes(aligned).unwrap_or(aligned)
                } else {
                    aligned
                };
                let use_huge = rw_commit
                    && bucket_bytes >= HUGEPAGE_BYTES
                    && bucket_bytes <= 512 * 1024 * 1024;
                let want_bytes = if use_huge {
                    bucket_bytes.checked_next_multiple_of(HUGEPAGE_BYTES).unwrap_or(bucket_bytes)
                } else {
                    bucket_bytes
                };
                if rw_commit && want_bytes <= VA_CACHE_MAX_REGION {
                    let reused = if let Some(proc_state) = ACTIVE.lock().as_mut() {
                        let (cache, cache_bytes, hit_pos) = if want_bytes >= HUGEPAGE_BYTES {
                            let pos = best_fit_clean_first_cache_pos(&proc_state.va_cache_huge, want_bytes);
                            (&mut proc_state.va_cache_huge, &mut proc_state.va_cache_huge_bytes, pos)
                        } else {
                            let pos = proc_state.va_cache_small.iter().rposition(|r| r.len() == want_bytes);
                            (&mut proc_state.va_cache_small, &mut proc_state.va_cache_small_bytes, pos)
                        };
                        if let Some(pos) = hit_pos {
                            let mut region = cache.swap_remove(pos);
                            *cache_bytes = cache_bytes.saturating_sub(region.len() as usize);
                            let zero_len = aligned.min(region.dirty_bytes) as usize;
                            region.dirty_bytes = region.dirty_bytes.max(aligned);
                            region.allocation_protect = protect;
                            region.pages.reset_committed_rw(page_count);
                            let base = region.base();
                            proc_state.insert_region(region);
                            Some((base, zero_len))
                        } else {
                            None
                        }
                    } else {
                        None
                    };
                    if let Some((base, zero_len)) = reused {
                        PROF_VA_HIT.fetch_add(1, Ordering::Relaxed);
                        if zero_len > 0 {
                            PROF_VA_ZERO_BYTES.fetch_add(zero_len as u64, Ordering::Relaxed);
                            zero_raw_bytes(base, zero_len);
                        }
                        return base;
                    }
                } else if !rw_commit {
                    PROF_VA_MISS_PROT.fetch_add(1, Ordering::Relaxed);
                } else {
                    PROF_VA_MISS_BIG.fetch_add(1, Ordering::Relaxed);
                }
                // Try native 2 MiB huge-page backing (0 PT pages, 1 dTLB entry per 2 MiB)
                // for > 512 KiB committed RW allocations (promoted to 2 MiB+ buckets).
                // Single 2 MiB uses OwnedMapping; multi-2 MiB uses OwnedReservation +
                // commit_owned_huge so every 2 MiB chunk pops from PREZERO_2M_POOL.
                if use_huge {
                    let huge_pages = (want_bytes / PAGE_BYTES) as usize;
                    if let Ok(mut pages_map) = PageStateMap::new(huge_pages, true, ReservationAccess::ReadWrite, false)
                        && pages_map.prepare_update().is_ok()
                    {
                        let huge_backing = if want_bytes == HUGEPAGE_BYTES {
                            env.frames
                                .allocate(HUGEPAGE_PAGES, HUGEPAGE_PAGES)
                                .ok()
                                .and_then(|phys| {
                                    env.host
                                        .map_owned(phys, crate::arch::memory::owned::Layout::Plain)
                                        .ok()
                                })
                                .map(VirtualBacking::Huge)
                        } else {
                            alloc_huge_reservation(env, want_bytes).map(VirtualBacking::Reservation)
                        };
                        if let Some(backing) = huge_backing {
                            pages_map.reset_committed_rw(page_count);
                            let base = backing.address();
                            if let Some(proc_state) = ACTIVE.lock().as_mut() {
                                if proc_state.regions.try_reserve(1).is_ok() {
                                    PROF_VA_HUGE.fetch_add(1, Ordering::Relaxed);
                                    proc_state.insert_region(VirtualRegion {
                                        backing,
                                        allocation_protect: protect,
                                        pages: pages_map,
                                        dirty_bytes: aligned,
                                        all_backed: true,
                                        rw_only: true,
                                        lazy_chunks: None,
                                    });
                                    return base;
                                }
                            }
                            backing.release(env.host);
                            return 0;
                        }
                    }
                }
                // Windows VirtualAlloc guarantees >= 64 KiB granularity; naturally
                // align larger reservations up to 4 MiB so chunked allocators
                // (mozjemalloc, SpiderMonkey, mimalloc) succeed on the first attempt.
                let reserve_bytes = if bucketed { want_bytes } else { aligned };
                let reserve_pages = (reserve_bytes / PAGE_BYTES) as usize;
                let align = if reserve_bytes >= 4 * 1024 * 1024 {
                    4 * 1024 * 1024
                } else if use_huge || reserve_bytes >= HUGEPAGE_BYTES {
                    HUGEPAGE_BYTES
                } else if reserve_bytes >= 1024 * 1024 {
                    1024 * 1024
                } else if reserve_bytes >= 512 * 1024 {
                    512 * 1024
                } else if reserve_bytes >= 256 * 1024 {
                    256 * 1024
                } else if reserve_bytes >= 128 * 1024 {
                    128 * 1024
                } else {
                    64 * 1024
                };
                let Ok(mut pages) = PageStateMap::new(reserve_pages, want_commit,
                    if want_commit { base_access } else { ReservationAccess::NoAccess }, want_commit && guard) else {
                    return 0;
                };
                if want_commit && dynamic_pid != 0 { pages.spans[0].dynamic_pid = dynamic_pid; }
                if bucketed && pages.prepare_update().is_err() {
                    return 0;
                }
                let mut res = if address != 0 {
                    let Ok(res) = env.host.reserve_owned_at(exact, reserve_bytes) else {
                        win32_set_last_error(487); // ERROR_INVALID_ADDRESS
                        return 0;
                    };
                    res
                } else {
                    match env.host.reserve_owned(reserve_bytes, align) {
                        Ok(r) => r,
                        Err(_) => {
                            let _ = reclaim_memory_on_pressure();
                            let Ok(r) = env.host.reserve_owned(reserve_bytes, align) else {
                                let (_, free) = env.frames.memory_budget();
                                crate::application_runtime::log_line(format_args!(
                                    "AluminOS: win64-va-fail stage=reserve bytes={reserve_bytes} align={align} free_mb={}",
                                    free / (1024 * 1024)
                                ));
                                return 0;
                            };
                            r
                        }
                    }
                };
                if want_commit {
                    let res_commit = if use_huge {
                        commit_huge_range(env, &mut res, 0, reserve_pages)
                    } else {
                        commit_pe_backing(env, &mut res, reserve_pages)
                    };
                    if let Err(err) = res_commit {
                        let (_, free) = env.frames.memory_budget();
                        crate::application_runtime::log_line(format_args!(
                            "AluminOS: win64-va-fail stage=commit err={err} bytes={reserve_bytes} free_mb={}",
                            free / (1024 * 1024)
                        ));
                        if let Ok(r) = env.host.retire_reserved(res) {
                            r.release();
                        }
                        return 0;
                    }
                    let effective = if guard {
                        ReservationAccess::NoAccess
                    } else {
                        base_access
                    };
                    if !use_huge && effective != ReservationAccess::ReadWrite
                        && env.host.protect_reserved(&mut res, 0, reserve_bytes, effective).is_err()
                    {
                        if let Ok(r) = env.host.retire_reserved(res) {
                            r.release();
                        }
                        return 0;
                    }
                }
                if bucketed {
                    pages.reset_committed_rw(page_count);
                }
                let base = res.address();
                if let Some(proc_state) = ACTIVE.lock().as_mut() {
                    if proc_state.regions.try_reserve(1).is_err() {
                        if let Ok(r) = env.host.retire_reserved(res) { r.release(); }
                        return 0;
                    }
                    proc_state.insert_region(VirtualRegion {
                        backing: VirtualBacking::Reservation(res),
                        allocation_protect: protect,
                        pages,
                        dirty_bytes: aligned,
                        all_backed: bucketed,
                        rw_only: bucketed,
                        lazy_chunks: None,
                    });
                    base
                } else {
                    if let Ok(r) = env.host.retire_reserved(res) {
                        r.release();
                    }
                    0
                }
            } else if want_commit {
                let page_start = address & !(PAGE_BYTES - 1);
                if crate::win64_va_slab::try_query(page_start).is_some() {
                    if dynamic_pid != 0 || guard || base_access != ReservationAccess::ReadWrite {
                        return 0;
                    }
                    return match crate::win64_va_slab::try_recommit(page_start, aligned) {
                        Some(true) => page_start,
                        _ => 0,
                    };
                }
                let mut lock = ACTIVE.lock();
                let Some(proc_state) = lock.as_mut() else {
                    return 0;
                };
                let Some(region) = proc_state.find_region_mut(page_start)
                else {
                    return 0;
                };
                let first = ((page_start - region.base()) / PAGE_BYTES) as usize;
                let end = ((end_address - region.base()).div_ceil(PAGE_BYTES)) as usize;
                if end > region.pages.total_pages {
                    return 0;
                }
                let effective = if guard { ReservationAccess::NoAccess } else { base_access };
                if matches!(region.backing, VirtualBacking::Huge(_))
                    && effective != ReservationAccess::ReadWrite
                {
                    return 0;
                }
                if region.lazy_chunks.is_some() {
                    let first_chunk = first / LAZY_CHUNK_PAGES;
                    let last_chunk = end.div_ceil(LAZY_CHUNK_PAGES);
                    let allow_huge = effective == ReservationAccess::ReadWrite;
                    for c in first_chunk..last_chunk {
                        if commit_lazy_chunk(env, region, c, allow_huge) == LazyCommit::Failed {
                            return 0;
                        }
                    }
                }
                let mut idx = first;
                while idx < end {
                    let state = region.pages.get(idx);
                    let committed = state.committed;
                    let run_end = state.end().min(end);
                    while idx < run_end {
                        if region.pages.prepare_update().is_err() { return 0; }
                        let offset = idx as u64 * PAGE_BYTES;
                        let count = if committed {
                            run_end - idx
                        } else {
                            let count = if region.all_backed {
                                let n = run_end - idx;
                                let range_end = offset + n as u64 * PAGE_BYTES;
                                if offset < region.dirty_bytes {
                                    let z = region.dirty_bytes.min(range_end) - offset;
                                    ptr::write_bytes((region.base() + offset) as *mut u8, 0, z as usize);
                                }
                                region.dirty_bytes = region.dirty_bytes.max(range_end);
                                n
                            } else {
                                let va = region.base() + offset;
                                match &mut region.backing {
                                    VirtualBacking::Reservation(res) => {
                                        let try_huge = effective == ReservationAccess::ReadWrite
                                            && (va & (HUGEPAGE_BYTES - 1)) == 0
                                            && (run_end - idx) >= HUGEPAGE_PAGES as usize;
                                        let huge_ok = if try_huge {
                                            env.frames
                                                .allocate(HUGEPAGE_PAGES, HUGEPAGE_PAGES)
                                                .ok()
                                                .and_then(|backing| {
                                                    env.host.commit_owned(res, offset, backing).ok()
                                                })
                                                .is_some()
                                        } else {
                                            false
                                        };
                                        if huge_ok {
                                            HUGEPAGE_PAGES as usize
                                        } else {
                                            let Ok(count) = commit_base_chunk(env, res, offset, run_end - idx)
                                                else { return 0 };
                                            count
                                        }
                                    }
                                    VirtualBacking::Huge(m) => {
                                        let n = run_end - idx;
                                        ptr::write_bytes((m.address() + offset) as *mut u8, 0, n * PAGE_BYTES as usize);
                                        n
                                    }
                                }
                            };
                            // commit_owned publishes RW backing. Record it before the
                            // fallible protection change so a retry sees the actual pages.
                            region.pages.set_range(idx, count, true, ReservationAccess::ReadWrite, false);
                            if region.pages.prepare_update().is_err() { return 0; }
                            count
                        };
                        let current_access = if !committed { ReservationAccess::ReadWrite }
                            else if state.guard { ReservationAccess::NoAccess }
                            else { state.access };
                        if current_access != effective {
                            if let VirtualBacking::Reservation(ref mut res) = region.backing {
                                if env.host.protect_reserved(res, offset, count as u64 * PAGE_BYTES, effective).is_err() {
                                    return 0;
                                }
                                if effective != ReservationAccess::ReadWrite {
                                    region.rw_only = false;
                                }
                            }
                        }
                        region.pages.set_protection(idx, count, true, base_access, guard, dynamic_pid);
                        idx += count;
                    }
                }
                page_start
            } else {
                0
            }
            })()
        })
    }
}

fn win32_virtual_free(address:u64,size:usize,flags:u32)->i32 {
    let free=||virtual_free_inner(address,size,flags);
    if !crate::win64_jobs::enabled(){return free();}
    crate::win64_extended::kernel(|_|{
        let Some(account)=crate::win64_jobs::account(win32_get_current_process_id()) else{return free();};
        let release=flags&MEM_RELEASE!=0;
        let (base,len)=if release {(address,0)}else{
            let Some(range)=aluminos_win64::abi::allocation_range(address,size as u64,false) else{return 0;};
            range
        };
        account.lock().virtual_free(base,len,release,free)
    })
}
fn virtual_free_inner(address: u64, size: usize, free_type: u32) -> i32 {
    if (free_type & MEM_RELEASE) != 0 {
        if crate::win64_multiprocess::pipe_range_pinned(address, size.max(PAGE_BYTES as usize)) {
            return 0;
        }
        if let Some(ok) = crate::win64_va_slab::try_free_release(address, size as u64) {
            return i32::from(ok);
        }
    } else if (free_type & MEM_DECOMMIT) != 0 && size > 0 {
        if crate::win64_multiprocess::pipe_range_pinned(address, size) {
            return 0;
        }
        if let Some(ok) = crate::win64_va_slab::try_decommit(address, size as u64) {
            return i32::from(ok);
        }
    }
    unsafe {
        with_kernel_gs(|_| {
            let Some(env) = HOST_ENV.get() else { return 0 };
            let mut lock = ACTIVE.lock();
            let Some(proc_state) = lock.as_mut() else {
                return 0;
            };
            if (free_type & MEM_RELEASE) != 0 {
                PROF_VFREE.fetch_add(1, Ordering::Relaxed);
                let Some(pos) = proc_state
                    .find_region_idx(address)
                    .filter(|&i| proc_state.regions[i].base() == address && address != proc_state.image_base)
                else {
                    return 0;
                };
                let region = proc_state.regions.remove(pos);
                let is_lazy = region.lazy_chunks.is_some();
                if is_lazy {
                    if LAZY_REGIONS_COUNT.fetch_sub(1, Ordering::AcqRel) == 1 {
                        reset_lazy_region_bounds();
                    }
                }
                if is_lazy && region.rw_only {
                    let committed = region
                        .lazy_chunks
                        .as_deref()
                        .map_or(0, lazy_committed_bytes);
                    if committed <= VA_CACHE_LAZY_MAX_COMMITTED_BYTES
                        && va_cache_has_headroom(env, committed as u64)
                    {
                        let mut evicted = Vec::new();
                        while (proc_state.va_cache_lazy.len() >= VA_CACHE_LAZY_MAX_REGIONS
                            || proc_state.va_cache_lazy_committed_bytes + committed
                                > VA_CACHE_LAZY_MAX_COMMITTED_BYTES)
                            && !proc_state.va_cache_lazy.is_empty()
                        {
                            let old = proc_state.va_cache_lazy.remove(0);
                            let old_committed = old
                                .lazy_chunks
                                .as_deref()
                                .map_or(0, lazy_committed_bytes);
                            proc_state.va_cache_lazy_committed_bytes = proc_state
                                .va_cache_lazy_committed_bytes
                                .saturating_sub(old_committed);
                            PROF_VA_EVICT.fetch_add(1, Ordering::Relaxed);
                            evicted.push(old);
                        }
                        let mut region = region;
                        region.dirty_bytes = committed as u64;
                        let notify_scrub = committed > 0;
                        proc_state.va_cache_lazy_committed_bytes += committed;
                        proc_state.va_cache_lazy.push(region);
                        drop(lock);
                        if notify_scrub {
                            notify_va_cache_scrubber();
                        }
                        for old in evicted {
                            old.backing.release(env.host);
                        }
                        return 1;
                    }
                }
                let reusable = region.all_backed
                    && region.rw_only
                    && region.len() <= VA_CACHE_MAX_REGION
                    && va_cache_has_headroom(env, region.len());
                if reusable {
                    let rbytes = region.len() as usize;
                    let (cache, cache_bytes, max_bytes) = if region.len() >= HUGEPAGE_BYTES {
                        (&mut proc_state.va_cache_huge, &mut proc_state.va_cache_huge_bytes, VA_CACHE_HUGE_MAX_BYTES)
                    } else {
                        (&mut proc_state.va_cache_small, &mut proc_state.va_cache_small_bytes, VA_CACHE_SMALL_MAX_BYTES)
                    };
                    let mut evicted = Vec::new();
                    while *cache_bytes + rbytes > max_bytes && !cache.is_empty() {
                        let old = cache.remove(0);
                        *cache_bytes = cache_bytes.saturating_sub(old.len() as usize);
                        PROF_VA_EVICT.fetch_add(1, Ordering::Relaxed);
                        evicted.push(old);
                    }
                    if *cache_bytes + rbytes <= max_bytes {
                        let notify_scrub = region.len() >= HUGEPAGE_BYTES && region.dirty_bytes > 0;
                        *cache_bytes += rbytes;
                        cache.push(region);
                        drop(lock);
                        if notify_scrub {
                            notify_va_cache_scrubber();
                        }
                        for old in evicted {
                            old.backing.release(env.host);
                        }
                        return 1;
                    }
                    drop(lock);
                    for old in evicted {
                        old.backing.release(env.host);
                    }
                } else {
                    drop(lock);
                }
                i32::from(region.backing.release(env.host))
            } else if (free_type & MEM_DECOMMIT) != 0 && size > 0 {
                let page_start = address & !(PAGE_BYTES - 1);
                let Some(end_address) = address.checked_add(size as u64) else { return 0 };
                let Some(region) = proc_state.find_region_mut(page_start)
                else {
                    return 0;
                };
                let first = ((page_start - region.base()) / PAGE_BYTES) as usize;
                let end = (end_address - region.base()).div_ceil(PAGE_BYTES) as usize;
                if end > region.pages.total_pages { return 0; }
                if region.lazy_chunks.is_some() {
                    let first_chunk = first / LAZY_CHUNK_PAGES;
                    let last_chunk = end.div_ceil(LAZY_CHUNK_PAGES);
                    for c in first_chunk..last_chunk {
                        if commit_lazy_chunk(env, region, c, false) == LazyCommit::Failed {
                            return 0;
                        }
                    }
                }
                let mut idx = first;
                while idx < end {
                    let state = region.pages.get(idx);
                    let count = state.end().min(end) - idx;
                    if state.committed {
                        if region.pages.prepare_update().is_err() { return 0; }
                        if region.all_backed {
                            let range_end = (idx + count) as u64 * PAGE_BYTES;
                            region.dirty_bytes = region.dirty_bytes.max(range_end);
                        } else if let VirtualBacking::Reservation(ref mut res) = region.backing {
                            let Ok(retired) = env.host.decommit_owned(res,
                                idx as u64 * PAGE_BYTES, count as u64 * PAGE_BYTES) else { return 0 };
                            retired.release();
                        }
                        region.pages.set_range(idx, count, false, ReservationAccess::NoAccess, false);
                    }
                    idx += count;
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
        if size != 0
            && !old_protect.is_null()
            && let Some(q) = crate::win64_va_slab::try_query(address)
        {
            let covered = q.committed
                && address
                    .checked_add(size as u64)
                    .is_some_and(|end| end <= q.region_base.saturating_add(q.region_size));
            if covered && (new_protect & 0xFF) == PAGE_READWRITE && (new_protect & PAGE_GUARD) == 0 {
                old_protect.write(PAGE_READWRITE);
                return 1;
            }
            win32_set_last_error(87);
            return 0;
        }
        with_kernel_gs(|_| {
            let Some(env) = HOST_ENV.get() else { return 0 };
            let Some((base_access, guard)) = access_from_win32(new_protect) else {
                return 0;
            };
            if size == 0 || old_protect.is_null() {
                return 0;
            }
            let page_start = address & !(PAGE_BYTES - 1);
            let Some(end_address) = address.checked_add(size as u64) else { return 0 };
            let mut lock = ACTIVE.lock();
            let Some(proc_state) = lock.as_mut() else {
                return 0;
            };
            let Some(region) = proc_state.find_region_mut(page_start)
            else {
                return 0;
            };
            let first = ((page_start - region.base()) / PAGE_BYTES) as usize;
            let last = (end_address - region.base()).div_ceil(PAGE_BYTES) as usize;
            if last > region.pages.total_pages || region.pages.intersecting(first, last).any(|s| !s.committed) {
                return 0;
            }
            let old = region.pages.get(first);
            let prev = old.protection();
            let want_rwx = (new_protect & 0xFF) == PAGE_EXECUTE_READWRITE;
            let dynamic_pid = if want_rwx { win32_get_current_process_id() } else { 0 };
            let target = |old| {
                if want_rwx && old != ReservationAccess::ReadExecute {
                    ReservationAccess::ReadWrite
                } else {
                    base_access
                }
            };
            let effective = |old| if guard { ReservationAccess::NoAccess } else { target(old) };
            if region.lazy_chunks.is_some() {
                let first_chunk = first / LAZY_CHUNK_PAGES;
                let last_chunk = last.div_ceil(LAZY_CHUNK_PAGES);
                for c in first_chunk..last_chunk {
                    if commit_lazy_chunk(env, region, c, false) == LazyCommit::Failed {
                        return 0;
                    }
                }
            }
            let mut idx = first;
            let _ = record_win64_cpu();
            while idx < last {
                let old = region.pages.get(idx);
                let old_eff = if old.guard { ReservationAccess::NoAccess } else { old.access };
                let access = effective(old.access);
                let end = old.end().min(last);
                if region.pages.prepare_update().is_err() { return 0; }
                if old_eff != access {
                    match &mut region.backing {
                        VirtualBacking::Reservation(res) => {
                            if env.host.protect_reserved_dynamic(res, idx as u64 * PAGE_BYTES,
                                (end - idx) as u64 * PAGE_BYTES, access, &WIN64_CPU_MASK).is_err()
                            {
                                return 0;
                            }
                            if access != ReservationAccess::ReadWrite {
                                region.rw_only = false;
                            }
                        }
                        VirtualBacking::Huge(_) => {
                            if access != ReservationAccess::ReadWrite {
                                return 0;
                            }
                        }
                    }
                }
                region.pages.set_protection(idx, end - idx, true, target(old.access), guard, dynamic_pid);
                idx = end;
            }
            old_protect.write(prev);
            1
        })
    }
}

fn win32_create_thread(
    sec: u64,
    stack_size: usize,
    start_routine: u64,
    param: u64,
    flags: u32,
    out_tid: *mut u32,
) -> u64 {
    let handle = crate::win64_extended::kernel(|_| spawn_win64_thread(start_routine, param, out_tid, stack_size, flags));
    if handle != 0 && sync_inherit(sec) {
        crate::win64_extended::kernel(|_| { let _ = cp2077::set_mapping_flags(handle, 1, 1); });
    }
    if handle == 0 {
        win32_set_last_error(if start_routine == 0 { 87 } else { 8 });
    }
    handle
}

fn win32_begin_thread_ex(sec: u64, stack_size: u32, entry: u64, arg: u64, flags: u32, tid: *mut u32) -> u64 {
    win32_create_thread(sec, stack_size as usize, entry, arg, flags, tid)
}

fn win32_open_thread(access: u32, inherit: i32, tid: u32) -> u64 {
    crate::win64_extended::kernel(|_| {
        let pid = win32_get_current_process_id();
        match cp2077::open_thread(pid, tid, access) {
            Ok(h) => {
                if inherit != 0 { let _ = cp2077::set_mapping_flags(h, 1, 1); }
                h
            }
            Err(error) => { win32_set_last_error(error); 0 }
        }
    })
}

fn win32_suspend_thread(handle: u64) -> u32 {
    worker_wait(|self_tid| {
        let tid = match resolve_thread_tid_with_access(handle, 2) {
            Ok(tid) => tid,
            Err(err) => {
                win32_set_last_error(err);
                return u32::MAX;
            }
        };
        let mut prev = 0u32;
        let err = crate::derpl_bridge::wth_suspend(tid, &mut prev);
        if err != 0 {
            win32_set_last_error(err);
            return u32::MAX;
        }
        if tid == self_tid {
            let stack_anchor: u64 = 0;
            park_while_suspended(self_tid, (&raw const stack_anchor) as u64);
        } else if !crate::derpl_bridge::wth_snapshot(tid).parked {
            if let Ok(home) = crate::browser_smp::homes().current() {
                home.yield_now();
            }
        }
        prev
    })
}

fn win32_resume_thread(handle: u64) -> u32 {
    worker_wait(|_| {
        let tid = match resolve_thread_tid_with_access(handle, 2) {
            Ok(tid) => tid,
            Err(err) => {
                win32_set_last_error(err);
                return u32::MAX;
            }
        };
        let res = crate::derpl_bridge::wth_resume(tid);
        if res.error != 0 {
            win32_set_last_error(res.error);
            return u32::MAX;
        }
        if res.wake_now {
            win64_event(format_args!("resume tid={tid} handle={handle:#x}"));
            wake_tids(&[tid]);
        }
        res.prev_count
    })
}

fn win32_get_thread_context(handle: u64, ctx_ptr: u64) -> i32 {
    if ctx_ptr == 0 {
        win32_set_last_error(87);
        return 0;
    }
    let stack_anchor: u64 = 0;
    let self_rsp = (&raw const stack_anchor) as u64;
    crate::win64_extended::kernel(|_| {
        let tid = match resolve_thread_tid_with_access(handle, 8) {
            Ok(tid) => tid,
            Err(err) => {
                win32_set_last_error(err);
                return 0;
            }
        };
        let snap = crate::derpl_bridge::wth_snapshot(tid);
        if !snap.live {
            win32_set_last_error(6);
            return 0;
        }
        let flags = crate::win64_extended::get::<u32>(ctx_ptr + 0x30).unwrap_or(0);
        let safe_lo = snap.stack_limit.saturating_add(4096);
        let rsp = if handle == u64::MAX - 1 {
            self_rsp
        } else if snap.saved_rsp >= safe_lo && snap.saved_rsp < snap.stack_base {
            if snap.parked {
                snap.saved_rsp
            } else {
                snap.saved_rsp.saturating_sub(65536).max(safe_lo)
            }
        } else if snap.stack_base > safe_lo {
            snap.stack_base.saturating_sub(256 * 1024).max(safe_lo)
        } else {
            0
        };
        if flags & 0x1 != 0 {
            crate::win64_extended::put(ctx_ptr + 0x38, 0x33u16); // SegCs
            crate::win64_extended::put(ctx_ptr + 0x42, 0x2bu16); // SegSs
            crate::win64_extended::put(ctx_ptr + 0x44, 0x202u32); // EFlags
            crate::win64_extended::put(ctx_ptr + 0x98, rsp); // Rsp
            crate::win64_extended::put(ctx_ptr + 0xf8, snap.saved_rip); // Rip
        }
        if flags & 0x2 != 0 {
            for off in (0x78u64..=0xf0u64).step_by(8) {
                let val = if off == 0x98 || off == 0xa0 { rsp } else { 0u64 };
                crate::win64_extended::put(ctx_ptr + off, val);
            }
        }
        if flags & 0x4 != 0 {
            crate::win64_extended::put(ctx_ptr + 0x3a, 0x2bu16); // SegDs
            crate::win64_extended::put(ctx_ptr + 0x3c, 0x2bu16); // SegEs
            crate::win64_extended::put(ctx_ptr + 0x3e, 0x2bu16); // SegFs
            crate::win64_extended::put(ctx_ptr + 0x40, 0x2bu16); // SegGs
        }
        1
    })
}

fn win32_get_exit_code_thread(handle: u64, out_code: *mut u32) -> i32 {
    crate::win64_extended::kernel(|_| match query_thread(handle) {
        Ok((_, code)) => i32::from(crate::win64_extended::put(out_code as u64, code)),
        Err(error) => { win32_set_last_error(error); 0 }
    })
}

fn win32_create_event_a(sec: u64, manual: i32, initial: i32, name: u64) -> u64 {
    named_sync(name, false, SyncKind::Event, Some(SyncInitial::Event { manual: manual != 0, signaled: initial != 0 }), 0x1000_0000, sync_inherit(sec))
}
fn win32_open_event_a(access: u32, inherit: i32, name: u64) -> u64 {
    named_sync(name, false, SyncKind::Event, None, access, inherit != 0)
}
fn win32_create_event_ex_a(sec: u64, name: u64, flags: u32, access: u32) -> u64 {
    named_sync(name, false, SyncKind::Event, Some(SyncInitial::Event { manual: flags & 1 != 0, signaled: flags & 2 != 0 }), access, sync_inherit(sec))
}
fn win32_create_mutex_a(sec: u64, initial: i32, name: u64) -> u64 {
    named_sync(name, false, SyncKind::Mutex, Some(SyncInitial::Mutex { owner: (initial != 0).then(cp2077::full_tid) }), 0x1000_0000, sync_inherit(sec))
}
fn win32_open_mutex_a(access: u32, inherit: i32, name: u64) -> u64 {
    named_sync(name, false, SyncKind::Mutex, None, access, inherit != 0)
}
fn win32_create_semaphore_a(sec: u64, count: i32, max: i32, name: u64) -> u64 {
    named_sync(name, false, SyncKind::Semaphore, Some(SyncInitial::Semaphore { count, max }), 0x1000_0000, sync_inherit(sec))
}
fn win32_open_semaphore_a(access: u32, inherit: i32, name: u64) -> u64 {
    named_sync(name, false, SyncKind::Semaphore, None, access, inherit != 0)
}
fn win32_create_semaphore_ex_a(sec: u64, count: i32, max: i32, name: u64, _flags: u32, access: u32) -> u64 {
    named_sync(name, false, SyncKind::Semaphore, Some(SyncInitial::Semaphore { count, max }), access, sync_inherit(sec))
}
fn win32_create_event_w(sec: u64, manual: i32, initial: i32, name: u64) -> u64 {
    named_sync(name, true, SyncKind::Event, Some(SyncInitial::Event { manual: manual != 0, signaled: initial != 0 }), 0x1000_0000, sync_inherit(sec))
}
fn win32_open_event_w(access: u32, inherit: i32, name: u64) -> u64 {
    named_sync(name, true, SyncKind::Event, None, access, inherit != 0)
}
fn win32_create_event_ex_w(sec: u64, name: u64, flags: u32, access: u32) -> u64 {
    named_sync(name, true, SyncKind::Event, Some(SyncInitial::Event { manual: flags & 1 != 0, signaled: flags & 2 != 0 }), access, sync_inherit(sec))
}
fn win32_create_mutex_w(sec: u64, initial: i32, name: u64) -> u64 {
    named_sync(name, true, SyncKind::Mutex, Some(SyncInitial::Mutex { owner: (initial != 0).then(cp2077::full_tid) }), 0x1000_0000, sync_inherit(sec))
}
fn win32_create_mutex_ex_w(sec: u64, name: u64, flags: u32, access: u32) -> u64 {
    named_sync(name, true, SyncKind::Mutex, Some(SyncInitial::Mutex { owner: (flags & 1 != 0).then(cp2077::full_tid) }), access, sync_inherit(sec))
}
fn win32_open_mutex_w(access: u32, inherit: i32, name: u64) -> u64 {
    named_sync(name, true, SyncKind::Mutex, None, access, inherit != 0)
}
fn win32_create_semaphore_w(sec: u64, count: i32, max: i32, name: u64) -> u64 {
    named_sync(name, true, SyncKind::Semaphore, Some(SyncInitial::Semaphore { count, max }), 0x1000_0000, sync_inherit(sec))
}
fn win32_open_semaphore_w(access: u32, inherit: i32, name: u64) -> u64 {
    named_sync(name, true, SyncKind::Semaphore, None, access, inherit != 0)
}
fn win32_create_semaphore_ex_w(sec: u64, count: i32, max: i32, name: u64, _flags: u32, access: u32) -> u64 {
    named_sync(name, true, SyncKind::Semaphore, Some(SyncInitial::Semaphore { count, max }), access, sync_inherit(sec))
}

fn win32_set_event(handle: u64) -> i32 {
    sync_action(handle, core_api::ws_set_event)
}
fn win32_reset_event(handle: u64) -> i32 {
    sync_action(handle, |pid, raw, _| core_api::ws_reset_event(pid, raw))
}
fn win32_pulse_event(handle: u64) -> i32 {
    sync_action(handle, core_api::ws_pulse_event)
}
fn win32_release_mutex(handle: u64) -> i32 {
    sync_action(handle, |pid, raw, wakes| core_api::ws_release_mutex(pid, cp2077::full_tid(), raw, wakes))
}
fn win32_release_semaphore(handle: u64, release_count: i32, prev_count: *mut i32) -> i32 {
    if release_count <= 0 { win32_set_last_error(87); return 0; }
    let mut previous = 0;
    let ok = sync_action(handle, |pid, raw, wakes|
        core_api::ws_release_semaphore(pid, raw, release_count as u32, &mut previous, wakes));
    if ok != 0 && !prev_count.is_null() { crate::win64_extended::put(prev_count as u64, previous as i32); }
    ok
}

fn win32_wait_for_single_object(handle: u64, timeout_ms: u32) -> u32 {
    worker_wait(|tid| wait_objects_impl(&[handle], false, timeout_ms, tid))
}

fn win32_wait_for_single_object_ex(handle: u64, timeout_ms: u32, _alertable: i32) -> u32 {
    if _alertable != 0 {
        return crate::win64_sysinfo_fs::alertable_wait(timeout_ms, |ms| {
            win32_wait_for_single_object(handle, ms)
        });
    }
    win32_wait_for_single_object(handle, timeout_ms)
}

fn win32_wait_for_multiple_objects(
    count: u32,
    handles_ptr: *const u64,
    wait_all: i32,
    timeout_ms: u32,
) -> u32 {
    win32_wait_for_multiple_objects_ex(count, handles_ptr, wait_all, timeout_ms, 0)
}

fn win32_wait_for_multiple_objects_ex(
    count: u32, handles_ptr: *const u64, wait_all: i32, timeout_ms: u32, alertable: i32,
) -> u32 {
    let mut snapshot = [0; 64];
    if let Err(e) = crate::win64_extended::kernel(|_| snapshot_wait_handles(count, handles_ptr, &mut snapshot)) {
        return wait_failure(e);
    }
    let wait = |ms| worker_wait(|tid| wait_objects_impl(&snapshot[..count as usize], wait_all != 0, ms, tid));
    if alertable != 0 { crate::win64_sysinfo_fs::alertable_wait(timeout_ms, wait) } else { wait(timeout_ms) }
}

fn win32_get_handle_information(handle: u64, flags: *mut u32) -> i32 {
    if flags.is_null() {
        win32_set_last_error(87); // ERROR_INVALID_PARAMETER
        return 0;
    }
    if crate::win64_multiprocess::is_named_pipe_handle_range(handle) {
        return match crate::win64_extended::kernel(|_|crate::win64_multiprocess::pipe_flags(handle,0,0)){
            Ok(bits)=>i32::from(crate::win64_extended::put(flags as u64,bits)),
            Err(code)=>{win32_set_last_error(code);0}
        };
    }
    let valid = if crate::win64_jobs::is_handle(handle) {
        crate::win64_extended::kernel(|_|crate::win64_jobs::valid(handle))
    } else if crate::win64_security::is_token(handle) {
        crate::win64_extended::kernel(|_| crate::win64_security::valid(handle))
    } else if is_sync_handle(handle) {
        let alias = crate::win64_extended::kernel(|_| SYNC_HANDLES.lock().alias(win32_get_current_process_id(), handle));
        if let Ok(a) = alias { return i32::from(crate::win64_extended::put(flags as u64, u32::from(a.inherit))); }
        false
    } else if is_fast_file_handle(handle) {
        fast_file_contains(handle)
    } else if is_mapping_handle(handle) {
        if let Some(obj) = crate::win64_extended::kernel(|_| mapping_get(handle)) {
            crate::win64_extended::put(flags as u64, u32::from(obj.grant.inherit));
            return 1;
        }
        false
    } else {
        crate::win64_extended::kernel(|_| {
            matches!(handle, CONSOLE_STDIN_HANDLE | CONSOLE_STDOUT_HANDLE | CONSOLE_STDERR_HANDLE | CONSOLE_NULL_HANDLE)
                || crate::win64_multiprocess::is_process_handle(handle)
                || crate::win64_multiprocess::info::valid(handle)
                || crate::win64_sysinfo_fs::is_pipe_handle(handle)
                || crate::win64_sync_once::is_iocp_handle(handle)
        })
    };
    if !valid {
        win32_set_last_error(6); // ERROR_INVALID_HANDLE
        return 0;
    }
    unsafe { flags.write(0) };
    1
}

fn win32_close_handle(handle: u64) -> i32 {
    crate::win64_extended::kernel(|_| {
        if is_fast_file_handle(handle) {
            let Some(file_arc) = fast_file_remove(handle) else {
                return 0;
            };
            let (closed_path, unlink_disk_path, had_open_read_file) = {
                let f = file_arc.state.lock();
                let is_last_handle = f.open_handles.fetch_sub(1, Ordering::AcqRel) == 1;
                if file_arc.grant.writable()
                    && (f.path.contains("summary.json")
                        || f.path.contains("frames.csv")
                        || f.path.contains("UserSettings.json"))
                {
                    crate::application_runtime::log_line(format_args!(
                        "AluminOS: win64-close-file path={}",
                        f.path
                    ));
                }
                let unlink = if is_last_handle && f.delete_on_close && !f.is_ram_backed() {
                    Some(Arc::clone(&f.path))
                } else {
                    None
                };
                (Arc::clone(&f.path), unlink, f.has_open_read_file)
            };
            if had_open_read_file {
                evict_open_read_file(handle);
            }
            if let Some(ref path) = unlink_disk_path {
                crate::win64_page_cache::discard(path);
                evict_open_read_files_for_path(path);
                if let Ok(backend) = get_backend() {
                    let _ = backend.remove(path.as_bytes(), false);
                }
                crate::win64_page_cache::discard(path);
            }
            crate::win64_sysinfo_fs::on_file_handle_close(handle, &closed_path);
            return 1;
        }
        if crate::win64_jobs::is_handle(handle) {
            return i32::from(crate::win64_jobs::close(win32_get_current_process_id(),handle).is_ok());
        }
        if crate::win64_security::is_token(handle) {
            return i32::from(crate::win64_security::close(handle));
        }
        if is_mapping_handle(handle) {
            return i32::from(mapping_remove(win32_get_current_process_id(), handle));
        }
        if matches!(
            handle,
            CONSOLE_STDIN_HANDLE | CONSOLE_STDOUT_HANDLE | CONSOLE_STDERR_HANDLE | CONSOLE_NULL_HANDLE
        ) || (0x3500_0000..0x3800_0000).contains(&handle) {
            return 1;
        }
        if let Some(ok) = crate::win64_multiprocess::info::close(handle) { return i32::from(ok); }
        if crate::win64_multiprocess::close_process_handle(handle) {
            return 1;
        }
        if crate::win64_multiprocess::is_named_pipe_handle_range(handle) {
            return i32::from(crate::win64_multiprocess::named_pipe_close(handle));
        }
        if crate::win64_sysinfo_fs::pipe_close(handle) {
            return 1;
        }
        if crate::win64_sync_once::close_iocp_handle(handle) {
            return 1;
        }
        if let Err(error) = close_sync(win32_get_current_process_id(), handle) {
            win32_set_last_error(error);
            return 0;
        }
        crate::win64_sync_once::cleanup_timer_handle(handle);
        crate::win64_sysinfo_fs::on_file_handle_close(handle, "");
        1
    })
}

fn win32_duplicate_handle(
    src_proc: u64,
    src_handle: u64,
    dst_proc: u64,
    dst_handle: *mut u64,
    access: u32,
    inherit: i32,
    options: u32,
) -> i32 {
    const DUPLICATE_CLOSE_SOURCE: u32 = 0x0000_0001;
    let close_src = (options & DUPLICATE_CLOSE_SOURCE) != 0;
    unsafe {
        with_kernel_gs(|teb_va| {
            if is_sync_handle(src_handle) || src_handle == u64::MAX - 1 {
                let pseudo = src_handle == u64::MAX - 1;
                let mut wakes = new_wakes();
                let mut closed = false;
                let result = (|| {
                    let src = crate::win64_multiprocess::process_target(src_proc, 0x40)?;
                    let dest = crate::win64_multiprocess::process_target(dst_proc, 0x40);
                    let mut sync = SYNC_HANDLES.lock();
                    let rights = (options & 2 == 0).then_some(access);
                    let result = dest.and_then(|dst| {
                        if options & !3 != 0 || dst_handle.is_null() { return Err(87); }
                        if !sync.threads.values().any(|&pid| pid == dst) { return Err(6); }
                        if pseudo {
                            if src != win32_get_current_process_id() { return Err(6); }
                            sync.thread(dst, current_win64_tid(teb_va), rights.unwrap_or(THREAD_ALL), inherit != 0)
                        } else {
                            sync.duplicate(src, src_handle, dst, rights, inherit != 0, false)
                        }
                    });
                    if close_src && !pseudo { closed = sync.close(src, src_handle, &mut wakes).is_ok(); }
                    result
                })();
                deliver_wakes(&wakes);
                if closed { crate::win64_sync_once::cleanup_timer_handle(src_handle); }
                return match result {
                    Ok(h) => { dst_handle.write(h); 1 }
                    Err(e) => { win32_set_last_error_teb(teb_va, e); 0 }
                };
            }
            if crate::win64_jobs::is_handle(src_handle) {
                win32_set_last_error_teb(teb_va,50);
                return 0;
            }
            if crate::win64_multiprocess::is_named_pipe_handle_range(src_handle) {
                return match crate::win64_multiprocess::duplicate_pipe_handles(
                    src_proc, src_handle, dst_proc, access, inherit != 0, options,
                ) {
                    Ok(h) => { if !dst_handle.is_null() { dst_handle.write(h); } 1 }
                    Err(e) => {
                        crate::application_runtime::log_line(format_args!(
                            "AluminOS: win64-dup-pipe-fail src={src_proc:#x} dst={dst_proc:#x} h={src_handle:#x} err={e}"
                        ));
                        win32_set_last_error_teb(teb_va, e);
                        0
                    }
                };
            }
            if is_mapping_handle(src_handle)
                || crate::win64_security::is_token(src_handle)
                || crate::win64_registry::is_registry_handle(src_handle)
            {
                let process = |h| if h == u64::MAX {
                    Some(win32_get_current_process_id())
                } else {
                    crate::win64_multiprocess::process_handle_pid(h)
                };
                let Some(src) = process(src_proc) else { win32_set_last_error_teb(teb_va, 6); return 0; };
                if crate::win64_registry::is_registry_handle(src_handle) {
                    return match crate::win64_registry::duplicate(src, src_handle, process(dst_proc), access, options) {
                        Ok(h) => { if !dst_handle.is_null() { dst_handle.write(h); } 1 }
                        Err(e) => { win32_set_last_error_teb(teb_va, e); 0 }
                    };
                }
                if crate::win64_security::is_token(src_handle) {
                    return match crate::win64_security::duplicate(src, src_handle, process(dst_proc), access, options) {
                        Ok(h) => { if !dst_handle.is_null() { dst_handle.write(h); } 1 }
                        Err(e) => { win32_set_last_error_teb(teb_va, e); 0 }
                    };
                }
                let obj = MAPPING_SHARDS[mapping_shard(src_handle)].lock().get(&(src, src_handle)).cloned();
                if close_src { mapping_remove(src, src_handle); }
                let (Some(mut obj), Some(dst)) = (obj, process(dst_proc)) else {
                    win32_set_last_error_teb(teb_va, 6);
                    return 0;
                };
                let grant = obj.grant.duplicate(access, options & 2 != 0, inherit != 0);
                trace_section(format_args!("dup h={src_handle:#x} src={src} dst={dst} access={access:#x} options={options:#x} inherit={inherit} allowed={}", grant.is_some()));
                let Some(grant) = grant else { win32_set_last_error_teb(teb_va, 5); return 0; };
                obj.grant = grant;
                let new_handle = mapping_insert(dst, obj);
                if !dst_handle.is_null() { dst_handle.write(new_handle); }
                return 1;
            }
            if is_fast_file_handle(src_handle) {
                let dup = if dst_handle.is_null() {
                    Err(87u32)
                } else {
                    fast_file_duplicate(src_handle, access, options & 2 != 0)
                };
                if close_src {
                    win32_close_handle(src_handle);
                }
                return match dup {
                    Ok(h) => { dst_handle.write(h); 1 }
                    Err(e) => { win32_set_last_error_teb(teb_va, e); 0 }
                };
            }
            if dst_handle.is_null() {
                return 0;
            }
            if src_handle == u64::MAX || crate::win64_multiprocess::is_process_handle_range(src_handle) {
                return match crate::win64_multiprocess::duplicate_process_handle(
                    src_proc, src_handle, dst_proc, access, options,
                ) {
                    Ok(h) => { dst_handle.write(h); 1 }
                    Err(e) => { win32_set_last_error_teb(teb_va, e); 0 }
                };
            }
            if let Some(h) = crate::win64_sysinfo_fs::pipe_duplicate(src_handle) {
                if close_src {
                    let _ = crate::win64_sysinfo_fs::pipe_close(src_handle);
                }
                dst_handle.write(h);
                return 1;
            }
            if ACTIVE.lock().as_ref().is_some_and(|p| p.std_handles.contains(&src_handle)) {
                dst_handle.write(src_handle);
                return 1;
            }
            win32_set_last_error_teb(teb_va, 6);
            0
        })
    }
}

fn win32_acquire_srw_exclusive(lock_va: u64) {
    if win32_try_acquire_srw_exclusive(lock_va) != 0 {
        return;
    }
    let _ = srw_acquire_slow(lock_va, true);
}

fn win32_release_srw_exclusive(lock_va: u64) {
    let Some(atom) = srw_word(lock_va) else { return };
    if atom.compare_exchange(SRW_LOCKED, 0, Ordering::Release, Ordering::Relaxed).is_ok() {
        return;
    }
    unsafe {
        with_kernel_gs(|_| {
            let woken = srw_release_slow(lock_va, false);
            if !woken.is_empty() {
                wake_tids(&woken);
            }
        });
    }
}

fn win32_acquire_srw_shared(lock_va: u64) {
    if win32_try_acquire_srw_shared(lock_va) != 0 {
        return;
    }
    let _ = srw_acquire_slow(lock_va, false);
}

fn win32_release_srw_shared(lock_va: u64) {
    let Some(atom) = srw_word(lock_va) else { return };
    let mut cur = atom.load(Ordering::Relaxed);
    while (cur & SRW_WAITERS) == 0 && (cur >> 2) > 0 {
        let next = if (cur >> 2) == 1 { 0 } else { cur - SRW_SHARED_UNIT };
        match atom.compare_exchange_weak(cur, next, Ordering::Release, Ordering::Relaxed) {
            Ok(_) => return,
            Err(observed) => cur = observed,
        }
    }
    unsafe {
        with_kernel_gs(|_| {
            let woken = srw_release_slow(lock_va, true);
            if !woken.is_empty() {
                wake_tids(&woken);
            }
        });
    }
}

fn win32_try_acquire_srw_exclusive(lock_va: u64) -> u8 {
    let Some(atom) = srw_word(lock_va) else { return 0 };
    u8::from(atom.compare_exchange(0, SRW_LOCKED, Ordering::Acquire, Ordering::Relaxed).is_ok())
}

fn win32_try_acquire_srw_shared(lock_va: u64) -> u8 {
    let Some(atom) = srw_word(lock_va) else { return 0 };
    let mut cur = atom.load(Ordering::Relaxed);
    loop {
        if (cur & SRW_WAITERS) != 0 {
            return 0;
        }
        let next = if cur == 0 {
            SRW_LOCKED | SRW_SHARED_UNIT
        } else if (cur >> 2) > 0 {
            cur.checked_add(SRW_SHARED_UNIT).unwrap_or(cur)
        } else {
            return 0;
        };
        match atom.compare_exchange_weak(cur, next, Ordering::Acquire, Ordering::Relaxed) {
            Ok(_) => return 1,
            Err(observed) => cur = observed,
        }
    }
}

fn win32_sleep_cv_srw(cv_va: u64, srw_va: u64, timeout_ms: u32, flags: u32) -> i32 {
    let result = worker_wait(|tid| {
        let shared = (flags & 1) != 0;
        let entry = tid_wait_entry(tid);
        let observed_tid = entry.as_ref().map_or(0, |e| e.epoch().load(Ordering::Acquire));
        cv_waiter_enter(cv_va);
        sharded_register_waiter(&CV_WAIT_SHARDS, cv_va, tid);
        let woken = srw_release_in_kernel(srw_va, shared);
        if !woken.is_empty() {
            wake_tids(&woken);
        }
        let deadline = if timeout_ms == INFINITE {
            None
        } else {
            HOST_ENV
                .get()
                .map(|e| Host::now_ns(e.host).saturating_add(u64::from(timeout_ms) * 1_000_000))
        };
        let spin_iters = if timeout_ms == 0 { 0 } else { ADAPTIVE_SYNC_SPIN_ITERS };
        let timed_out = if let (Some(entry), Ok(home)) = (&entry, crate::browser_smp::homes().current()) {
            win64_home_wait_adaptive(home, tid, entry, observed_tid, deadline, spin_iters)
                == aluminos_scheduler::WaitResult::TimedOut
        } else {
            timeout_ms == 0
        };
        sharded_unregister_waiter(&CV_WAIT_SHARDS, cv_va, tid);
        cv_waiter_leave(cv_va);
        Some(timed_out)
    });
    if let Some(timed_out) = result {
        if flags & 1 != 0 {
            win32_acquire_srw_shared(srw_va);
        } else {
            win32_acquire_srw_exclusive(srw_va);
        }
        if timed_out {
            win32_set_last_error(1460); // ERROR_TIMEOUT
            return 0;
        }
        return 1;
    }
    win32_set_last_error(6); // ERROR_INVALID_HANDLE
    0
}

fn win32_sleep_cv_cs(cv_va: u64, cs: u64, timeout_ms: u32) -> i32 {
    let result = worker_wait(|tid| {
        if cs == 0 || cv_va == 0 {
            return None;
        }
        let env = HOST_ENV.get()?;
        let deadline = (timeout_ms != INFINITE).then(|| {
            Host::now_ns(env.host).saturating_add(u64::from(timeout_ms) * 1_000_000)
        });
        let entry = tid_wait_entry(tid);
        let observed_tid = entry.as_ref().map_or(0, |e| e.epoch().load(Ordering::Acquire));
        // SAFETY: the caller supplies an initialized CS. Only its owner
        // accesses the recursion count while the lock word is held.
        let depth = unsafe {
            let owner = &*((cs + 8) as *const AtomicU64);
            if owner.load(Ordering::Acquire) != tid.max(1) {
                return None;
            }
            let count = (cs + 16) as *mut u32;
            let depth = count.read();
            cv_waiter_enter(cv_va);
            sharded_register_waiter(&CV_WAIT_SHARDS, cv_va, tid);
            count.write(0);
            owner.store(0, Ordering::Release);
            depth
        };
        let cs_woken = srw_release_in_kernel(cs, false);
        if !cs_woken.is_empty() {
            wake_tids(&cs_woken);
        }
        let spin_iters = if timeout_ms == 0 { 0 } else { ADAPTIVE_SYNC_SPIN_ITERS };
        let timed_out = if let (Some(entry), Ok(home)) = (&entry, crate::browser_smp::homes().current()) {
            win64_home_wait_adaptive(home, tid, entry, observed_tid, deadline, spin_iters)
                == aluminos_scheduler::WaitResult::TimedOut
        } else {
            timeout_ms == 0
        };
        sharded_unregister_waiter(&CV_WAIT_SHARDS, cv_va, tid);
        cv_waiter_leave(cv_va);
        Some((depth, !timed_out))
    });
    let Some((depth, signaled)) = result else {
        win32_set_last_error(6); // ERROR_INVALID_HANDLE
        return 0;
    };
    let _ = acquire_cs(cs, depth, true);
    if !signaled {
        win32_set_last_error(1460); // ERROR_TIMEOUT
    }
    i32::from(signaled)
}

fn wake_cv(cv_va: u64, all: bool) {
    if !cv_has_waiters(cv_va) {
        return;
    }
    crate::win64_extended::kernel(|_| {
        let woken = sharded_wake_waiters(&CV_WAIT_SHARDS, cv_va, all);
        if !woken.is_empty() {
            wake_tids(&woken);
        }
    });
}

fn win32_wake_cv_one(cv_va: u64) {
    wake_cv(cv_va, false);
}

fn win32_wake_cv_all(cv_va: u64) {
    wake_cv(cv_va, true);
}

fn win32_wait_on_address(addr: *const u8, compare: *const u8, size: usize, timeout_ms: u32) -> i32 {
    if addr.is_null() || compare.is_null() || !matches!(size, 1 | 2 | 4 | 8) {
        return 1;
    }
    let spins = if timeout_ms == 0 { 1 } else { ADAPTIVE_LOCK_PRE_SPIN_ITERS };
    let still_eq = unsafe {
        let mut eq = true;
        for _ in 0..spins {
            if core::slice::from_raw_parts(addr, size) != core::slice::from_raw_parts(compare, size) {
                eq = false;
                break;
            }
            if spins > 1 {
                core::hint::spin_loop();
            }
        }
        eq
    };
    if !still_eq {
        if spins > 1 {
            PROF_SYNC_SPIN_HIT.fetch_add(1, Ordering::Relaxed);
        }
        return 1;
    }
    let timed_out = worker_wait(|tid| {
        let matches_now = || unsafe {
            core::slice::from_raw_parts(addr, size) == core::slice::from_raw_parts(compare, size)
        };
        if !matches_now() {
            return Some(false);
        }
        let Some(entry) = tid_wait_entry(tid) else {
            return Some(false);
        };
        let va = addr as u64;
        let shard = sync_va_shard(va);
        let slot = ((va ^ (va >> 10) ^ (va >> 20)) as usize) & 1023;
        let deadline = if timeout_ms == INFINITE {
            None
        } else {
            HOST_ENV
                .get()
                .map(|e| Host::now_ns(e.host).saturating_add(u64::from(timeout_ms) * 1_000_000))
        };
        // Publish waiter presence BEFORE observing wait_epoch and rechecking *addr,
        // so a concurrent WakeByAddress cannot bypass wait_wake on ADDR_WAITERS == 0.
        ADDR_WAITERS[shard].0.fetch_add(1, Ordering::SeqCst);
        let observed = entry.epoch().load(Ordering::Acquire);
        let seen_epoch = crate::derpl_bridge::wait_epoch(slot);
        if !matches_now() {
            ADDR_WAITERS[shard].0.fetch_sub(1, Ordering::AcqRel);
            return Some(false);
        }
        let spin_iters = if timeout_ms == 0 { 0 } else { ADAPTIVE_SYNC_SPIN_ITERS };
        let mut expired = false;
        let mut park_cb = || -> u32 {
            if !matches_now() {
                return 2;
            }
            if let Ok(home) = crate::browser_smp::homes().current() {
                if win64_home_wait_adaptive(home, tid, &entry, observed, deadline, spin_iters)
                    == aluminos_scheduler::WaitResult::TimedOut
                {
                    if matches_now() {
                        return 5;
                    }
                }
            }
            if worker_exiting(tid) { 6 } else { 1 }
        };
        let rc = crate::derpl_bridge::wait_park(slot, tid, 0, va, seen_epoch, false, &mut park_cb);
        if rc == 5 {
            expired = true;
        } else if rc == 3 {
            // Slot saturated (>32 waiters in one hash bucket): fall back to overflow shard.
            sharded_register_waiter(&ADDR_WAIT_SHARDS, va, tid);
            if matches_now() {
                if let Ok(home) = crate::browser_smp::homes().current() {
                    if win64_home_wait_adaptive(home, tid, &entry, observed, deadline, spin_iters)
                        == aluminos_scheduler::WaitResult::TimedOut
                    {
                        expired = matches_now();
                    }
                }
            }
            sharded_unregister_waiter(&ADDR_WAIT_SHARDS, va, tid);
        }
        ADDR_WAITERS[shard].0.fetch_sub(1, Ordering::AcqRel);
        Some(expired)
    });
    if timed_out == Some(true) {
        win32_set_last_error(1460); // ERROR_TIMEOUT
        return 0;
    }
    i32::from(timed_out.is_some())
}

fn win32_wake_addr_single(addr: u64) {
    let shard = sync_va_shard(addr);
    if ADDR_WAITERS[shard].0.load(Ordering::SeqCst) == 0 {
        return;
    }
    let slot = ((addr ^ (addr >> 10) ^ (addr >> 20)) as usize) & 1023;
    crate::win64_extended::kernel(|_| {
        let list = crate::derpl_bridge::wait_wake(slot, 0, 0, addr, false);
        let n = list.count.min(list.tids.len());
        if n > 0 {
            wake_tids(&list.tids[..n]);
        }
        let woken = sharded_wake_waiters(&ADDR_WAIT_SHARDS, addr, false);
        wake_tids(&woken);
    });
}

fn win32_wake_addr_all(addr: u64) {
    let shard = sync_va_shard(addr);
    if ADDR_WAITERS[shard].0.load(Ordering::SeqCst) == 0 {
        return;
    }
    let slot = ((addr ^ (addr >> 10) ^ (addr >> 20)) as usize) & 1023;
    crate::win64_extended::kernel(|_| {
        let list = crate::derpl_bridge::wait_wake(slot, 0, 0, addr, true);
        let n = list.count.min(list.tids.len());
        if n > 0 {
            wake_tids(&list.tids[..n]);
        }
        let woken = sharded_wake_waiters(&ADDR_WAIT_SHARDS, addr, true);
        wake_tids(&woken);
    });
}

fn win32_create_file_a(
    name: *const u8,
    access: u32,
    _share: u32,
    _sec: u64,
    disp: u32,
    flags: u32,
    _template: u64,
) -> u64 {
    unsafe {
        with_kernel_gs(|teb| {
            if name.is_null() {
                win32_set_last_error_teb(teb, 87);
                return INVALID_HANDLE_VALUE;
            }
            let mut len = 0usize;
            while len < 1024 && *name.add(len) != 0 {
                len += 1;
            }
            let Ok(path_str) = core::str::from_utf8(core::slice::from_raw_parts(name, len)) else {
                win32_set_last_error_teb(teb, 87);
                return INVALID_HANDLE_VALUE;
            };
            open_win32_file_with_flags(teb, path_str, access, disp, flags, _sec!=0 && crate::win64_extended::get::<u32>(_sec+16)==Some(1))
        })
    }
}

fn win32_create_file_w(
    name: *const u16,
    access: u32,
    _share: u32,
    _sec: u64,
    disp: u32,
    flags: u32,
    _template: u64,
) -> u64 {
    unsafe {
        with_kernel_gs(|teb| {
            if name.is_null() {
                win32_set_last_error_teb(teb, 87);
                return INVALID_HANDLE_VALUE;
            }
            let mut len = 0usize;
            while len < 1024 && *name.add(len) != 0 {
                len += 1;
            }
            let units = core::slice::from_raw_parts(name, len);
            let Some(path_str) = decode_wide_strict_fast(units) else {
                win32_set_last_error_teb(teb, 87);
                return INVALID_HANDLE_VALUE;
            };
            open_win32_file_with_flags(teb, path_str.as_str(), access, disp, flags, _sec!=0 && crate::win64_extended::get::<u32>(_sec+16)==Some(1))
        })
    }
}

fn win32_read_file(
    handle: u64,
    buffer: *mut u8,
    bytes: u32,
    read_out: *mut u32,
    overlapped: *mut Overlapped,
) -> i32 {
    unsafe {
        with_kernel_gs(|teb| {
            if bytes > 0 && buffer.is_null() {
                return 0;
            }
            if bytes > 0 && LAZY_REGIONS_COUNT.load(Ordering::Relaxed) != 0 {
                if let Some(env) = HOST_ENV.get() {
                    if !ensure_lazy_range_committed(env, buffer as u64, u64::from(bytes)) {
                        win32_set_last_error_teb(teb, 8);
                        return 0;
                    }
                }
            }
            if !overlapped.is_null() && crate::win64_multiprocess::is_named_pipe_handle_range(handle) {
                if !read_out.is_null() { read_out.write(0); }
                if bytes as usize > aluminos_win64::process::MAX_PIPE_CAPACITY {
                    win32_set_last_error_teb(teb, 8);
                    return 0;
                }
                return match crate::win64_multiprocess::submit_io(
                    handle, overlapped as u64, buffer as u64, aluminos_win64::pipe_io::Operation::Read(bytes as usize),
                ) {
                    Ok(n) => {
                        if !read_out.is_null() { read_out.write(n as u32); }
                        1
                    }
                    Err(error) => {
                        win32_set_last_error_teb(teb, error);
                        0
                    }
                };
            }
            let dst = if bytes == 0 {
                &mut []
            } else {
                core::slice::from_raw_parts_mut(buffer, bytes as usize)
            };
            if handle == CONSOLE_NULL_HANDLE || handle == CONSOLE_STDIN_HANDLE {
                if handle == CONSOLE_STDIN_HANDLE && STDOUT_BATCH_PENDING.load(Ordering::Acquire) {
                    flush_stdout_batch(false);
                }
                if !read_out.is_null() {
                    read_out.write(0);
                }
                return 1;
            }
            if let Some(res) = crate::win64_multiprocess::named_pipe_read(handle, dst, |ms| {
                win32_sleep(ms);
            }) {
                return match res {
                    Ok(n) => {
                        if !read_out.is_null() {
                            read_out.write(n as u32);
                        }
                        1
                    }
                    Err(code) => {
                        if !read_out.is_null() {
                            read_out.write(if code == 234 { dst.len() as u32 } else { 0 });
                        }
                        win32_set_last_error_teb(teb, code);
                        0
                    }
                };
            }
            if let Some(res) = crate::win64_sysinfo_fs::pipe_read(handle, dst) {
                return match res {
                    Ok(n) => {
                        if !read_out.is_null() {
                            read_out.write(n as u32);
                        }
                        1
                    }
                    Err(code) => {
                        if !read_out.is_null() {
                            read_out.write(if code == 234 { dst.len() as u32 } else { 0 });
                        }
                        win32_set_last_error_teb(teb, code);
                        0
                    }
                };
            }
            // Fast path: serve RAM-backed temp files, per-handle clean cache,
            // sharded global clean cache, or fully covered dirty extents
            // directly from RAM without flushing or issuing ext4 IPC.
            const WHOLE_FILE_READAHEAD_MAX: usize = 2 * 1024 * 1024;
            let Some(file_arc) = fast_file_get(handle) else {
                return 0;
            };
            prof_inc_file_io();
            enum ReadFastPath {
                Done(usize),
                CleanCopy(Arc<Vec<u8>>, usize, usize),
                FolioCopy(crate::file_cache::FolioBytes, usize, usize),
                Lookup(Arc<str>, u64, u32, u32),
            }
            let fast_path = {
                let mut f = file_arc.state.lock();
                if !file_arc.grant.readable() {
                    win32_set_last_error_teb(teb, 5);
                    return 0;
                }
                let req_off = if overlapped.is_null() {
                    f.offset
                } else {
                    file_offset((*overlapped).offset_high, (*overlapped).offset)
                };
                if f.is_ram_backed() {
                    let Some(got) = f.ram_read(req_off, dst) else {
                        return 0;
                    };
                    if overlapped.is_null() {
                        f.offset = req_off.saturating_add(got as u64);
                    }
                    ReadFastPath::Done(got)
                } else if !crate::win64_page_cache::has_pending_write(&f.path)
                    && let Some((ref arc, clean_epoch)) = f.cached_clean
                    && clean_epoch == crate::win64_page_cache::clean_generation()
                {
                    let arc_cloned = Arc::clone(arc);
                    let len = arc_cloned.len();
                    let (start, avail) = if req_off >= len as u64 {
                        (len, 0)
                    } else {
                        let s = req_off as usize;
                        (s, (len - s).min(dst.len()))
                    };
                    if overlapped.is_null() {
                        f.offset = req_off.saturating_add(avail as u64);
                    }
                    ReadFastPath::CleanCopy(arc_cloned, start, avail)
                } else if f.inode != 0
                    && !dst.is_empty()
                    && dst.len() <= crate::file_cache::FOLIO_BYTES
                    && !crate::win64_page_cache::has_pending_write(&f.path)
                    && !crate::file_cache::is_dirty(crate::file_cache::InodeKey::new(
                        crate::file_cache::ROOT_MOUNT,
                        f.inode,
                    ))
                {
                    let key = crate::file_cache::InodeKey::new(
                        crate::file_cache::ROOT_MOUNT,
                        f.inode,
                    );
                    let folio_bytes = crate::file_cache::FOLIO_BYTES as u64;
                    let folio_idx = req_off / folio_bytes;
                    let rel = (req_off - folio_idx * folio_bytes) as usize;
                    let clean_epoch = crate::file_cache::clean_invalidation_epoch_for(key);
                    if rel + dst.len() <= crate::file_cache::FOLIO_BYTES {
                        let hit_folio = if let Some((c_idx, c_epoch, ref fb)) = f.cached_folio
                            && c_idx == folio_idx
                            && c_epoch == clean_epoch
                        {
                            Some(fb.clone())
                        } else if let Some((fb, _)) = crate::file_cache::try_get_clean_folio(key, folio_idx) {
                            if crate::file_cache::clean_invalidation_epoch_for(key) == clean_epoch {
                                f.cached_folio = Some((folio_idx, clean_epoch, fb.clone()));
                            }
                            Some(fb)
                        } else {
                            None
                        };
                        if let Some(fb) = hit_folio {
                            let flen = fb.len();
                            if rel < flen {
                                let avail = (flen - rel).min(dst.len());
                                if avail == dst.len() || flen < crate::file_cache::FOLIO_BYTES {
                                    if overlapped.is_null() {
                                        f.offset = req_off.saturating_add(avail as u64);
                                    }
                                    ReadFastPath::FolioCopy(fb, rel, avail)
                                } else {
                                    let prev_reads = f.disk_reads;
                                    f.disk_reads = f.disk_reads.saturating_add(1);
                                    ReadFastPath::Lookup(Arc::clone(&f.path), req_off, prev_reads, f.inode)
                                }
                            } else if flen < crate::file_cache::FOLIO_BYTES {
                                ReadFastPath::Done(0)
                            } else {
                                let prev_reads = f.disk_reads;
                                f.disk_reads = f.disk_reads.saturating_add(1);
                                ReadFastPath::Lookup(Arc::clone(&f.path), req_off, prev_reads, f.inode)
                            }
                        } else {
                            let prev_reads = f.disk_reads;
                            f.disk_reads = f.disk_reads.saturating_add(1);
                            ReadFastPath::Lookup(Arc::clone(&f.path), req_off, prev_reads, f.inode)
                        }
                    } else if crate::win64_page_cache::try_read_exact(&f.path, req_off, dst) {
                        if overlapped.is_null() {
                            f.offset = req_off.saturating_add(dst.len() as u64);
                        }
                        ReadFastPath::Done(dst.len())
                    } else {
                        let prev_reads = f.disk_reads;
                        f.disk_reads = f.disk_reads.saturating_add(1);
                        ReadFastPath::Lookup(Arc::clone(&f.path), req_off, prev_reads, f.inode)
                    }
                } else if crate::win64_page_cache::try_read_exact(&f.path, req_off, dst) {
                    if overlapped.is_null() {
                        f.offset = req_off.saturating_add(dst.len() as u64);
                    }
                    ReadFastPath::Done(dst.len())
                } else {
                    let prev_reads = f.disk_reads;
                    f.disk_reads = f.disk_reads.saturating_add(1);
                    ReadFastPath::Lookup(Arc::clone(&f.path), req_off, prev_reads, f.inode)
                }
            };
            let (path, offset, prev_disk_reads, file_inode) = match fast_path {
                ReadFastPath::Done(got) => {
                    if !overlapped.is_null() {
                        (*overlapped).internal = 0;
                        (*overlapped).internal_high = got as u64;
                    }
                    if !read_out.is_null() {
                        read_out.write(got as u32);
                    }
                    if !overlapped.is_null() && (*overlapped).event != 0 {
                        win32_set_event((*overlapped).event);
                    }
                    return 1;
                }
                ReadFastPath::CleanCopy(arc, start, avail) => {
                    if avail > 0 {
                        dst[..avail].copy_from_slice(&arc[start..start + avail]);
                    }
                    if !overlapped.is_null() {
                        (*overlapped).internal = 0;
                        (*overlapped).internal_high = avail as u64;
                    }
                    if !read_out.is_null() {
                        read_out.write(avail as u32);
                    }
                    if !overlapped.is_null() && (*overlapped).event != 0 {
                        win32_set_event((*overlapped).event);
                    }
                    return 1;
                }
                ReadFastPath::FolioCopy(fb, start, avail) => {
                    if avail > 0 {
                        dst[..avail].copy_from_slice(&fb.as_slice()[start..start + avail]);
                    }
                    if !overlapped.is_null() {
                        (*overlapped).internal = 0;
                        (*overlapped).internal_high = avail as u64;
                    }
                    if !read_out.is_null() {
                        read_out.write(avail as u32);
                    }
                    if !overlapped.is_null() && (*overlapped).event != 0 {
                        win32_set_event((*overlapped).event);
                    }
                    return 1;
                }
                ReadFastPath::Lookup(path, req_off, prev_reads, inode) => {
                    (path, req_off, prev_reads, inode)
                }
            };
            if let Some((arc, hit_gen)) = crate::win64_page_cache::try_get_clean(&path) {
                let len = arc.len();
                let avail = if offset >= len as u64 {
                    0
                } else {
                    let s = offset as usize;
                    let n = (len - s).min(dst.len());
                    if n > 0 {
                        dst[..n].copy_from_slice(&arc[s..s + n]);
                    }
                    n
                };
                {
                    let mut f = file_arc.state.lock();
                    if overlapped.is_null() {
                        f.offset = offset.saturating_add(avail as u64);
                    }
                    f.cached_clean = Some((arc, hit_gen));
                }
                if !overlapped.is_null() {
                    (*overlapped).internal = 0;
                    (*overlapped).internal_high = avail as u64;
                }
                if !read_out.is_null() {
                    read_out.write(avail as u32);
                }
                if !overlapped.is_null() && (*overlapped).event != 0 {
                    win32_set_event((*overlapped).event);
                }
                return 1;
            }
            let cache_meta = crate::win64_page_cache::read_meta(&path);
            if cache_meta.logical_size.is_some() || cache_meta.disk_valid_limit.is_some() {
                if let Some(got) =
                    crate::win64_page_cache::try_read_dirty_from_clean_base(&path, offset, dst)
                {
                    if overlapped.is_null() {
                        file_arc.state.lock().offset = offset.saturating_add(got as u64);
                    } else {
                        (*overlapped).internal = 0;
                        (*overlapped).internal_high = got as u64;
                    }
                    if !read_out.is_null() {
                        read_out.write(got as u32);
                    }
                    if !overlapped.is_null() && (*overlapped).event != 0 {
                        win32_set_event((*overlapped).event);
                    }
                    return 1;
                }
            }
            let pre_clean_gen = crate::win64_page_cache::clean_generation();
            let fc_key = (file_inode != 0)
                .then(|| crate::file_cache::InodeKey::new(crate::file_cache::ROOT_MOUNT, file_inode));
            if let Some(key) = fc_key
                && cache_meta.logical_size.is_none()
                && cache_meta.disk_valid_limit.is_none()
                && !crate::win64_page_cache::has_pending_write(&path)
                && let Some((arc, _)) = crate::file_cache::try_get_whole_clean(key)
                && !crate::win64_page_cache::has_pending_write(&path)
                && crate::win64_page_cache::clean_generation() == pre_clean_gen
            {
                let len = arc.len();
                let avail = if offset >= len as u64 {
                    0
                } else {
                    let s = offset as usize;
                    let n = (len - s).min(dst.len());
                    if n > 0 {
                        dst[..n].copy_from_slice(&arc[s..s + n]);
                    }
                    n
                };
                crate::win64_page_cache::put_clean_if_gen(&path, Arc::clone(&arc), pre_clean_gen);
                {
                    let mut f = file_arc.state.lock();
                    if overlapped.is_null() {
                        f.offset = offset.saturating_add(avail as u64);
                    }
                    f.cached_clean = Some((arc, pre_clean_gen));
                }
                if !overlapped.is_null() {
                    (*overlapped).internal = 0;
                    (*overlapped).internal_high = avail as u64;
                }
                if !read_out.is_null() {
                    read_out.write(avail as u32);
                }
                if !overlapped.is_null() && (*overlapped).event != 0 {
                    win32_set_event((*overlapped).event);
                }
                return 1;
            }
            if let Some(key) = fc_key
                && cache_meta.logical_size.is_none()
                && cache_meta.disk_valid_limit.is_none()
                && !crate::win64_page_cache::has_pending_write(&path)
            {
                let folio_hit = crate::file_cache::try_read(key, offset, dst);
                if folio_hit.hit
                    && (folio_hit.bytes == dst.len()
                        || folio_hit
                            .logical_size
                            .is_some_and(|sz| offset.saturating_add(folio_hit.bytes as u64) >= sz))
                {
                    let avail = folio_hit.bytes;
                    if overlapped.is_null() {
                        file_arc.state.lock().offset = offset.saturating_add(avail as u64);
                    } else {
                        (*overlapped).internal = 0;
                        (*overlapped).internal_high = avail as u64;
                    }
                    if !read_out.is_null() {
                        read_out.write(avail as u32);
                    }
                    if !overlapped.is_null() && (*overlapped).event != 0 {
                        win32_set_event((*overlapped).event);
                    }
                    return 1;
                }
            }
            prof_inc_file_cache_miss();
            let Ok(backend) = get_backend() else { return 0 };
            let _read_pin = crate::browser_smp::homes().pin_current();
            let cached = get_open_read_file(handle, &path);
            let mut fallback: Option<crate::personality_backend::OwnedFile> = None;
            let owned: &crate::personality_backend::OwnedFile = if let Some(ref entry) = cached {
                &entry.0
            } else {
                let Ok(opened) = backend.open(path.as_bytes(), read_options()) else {
                    return 0;
                };
                if file_inode == 0 {
                    if let Some(ino) = opened.opened_inode() {
                        file_arc.state.lock().inode = ino;
                    }
                }
                fallback = Some(opened);
                fallback.as_ref().unwrap()
            };
            let resolved_inode = if file_inode != 0 {
                file_inode
            } else {
                owned.opened_inode().unwrap_or(0)
            };
            let fc_key_gen = (resolved_inode != 0).then(|| {
                let k = crate::file_cache::InodeKey::new(crate::file_cache::ROOT_MOUNT, resolved_inode);
                (k, crate::file_cache::inode_generation(k))
            });
            let mut newly_cached_clean: Option<(Arc<Vec<u8>>, u64)> = None;
            let got = if cache_meta.logical_size.is_none() && cache_meta.disk_valid_limit.is_none() {
                let disk_size = owned
                    .opened_size()
                    .unwrap_or_else(|| backend.metadata(owned).map_or(0, |m| m.length));
                let should_readahead = disk_size <= WHOLE_FILE_READAHEAD_MAX as u64
                    || (disk_size <= crate::win64_page_cache::CLEAN_FILE_MAX_BYTES as u64
                        && ((offset == 0 && dst.len() as u64 >= disk_size)
                            || prev_disk_reads >= 2));
                let mut readahead_done = None;
                if should_readahead {
                    let full_len = disk_size as usize;
                    let mut full_buf = Vec::new();
                    if full_buf.try_reserve_exact(full_len).is_ok() {
                        full_buf.resize(full_len, 0);
                        let mut total = 0usize;
                        let mut read_err = false;
                        while total < full_len {
                            let chunk = (full_len - total).min(EXT4_READ_CHUNK);
                            match backend.read_at(
                                owned,
                                total as u64,
                                &mut full_buf[total..total + chunk],
                            ) {
                                Ok(0) => break,
                                Ok(n) => total += n,
                                Err(_) => {
                                    read_err = true;
                                    break;
                                }
                            }
                        }
                        if read_err {
                            return 0;
                        }
                        full_buf.truncate(total);
                        let avail = if offset >= total as u64 {
                            0
                        } else {
                            let s = offset as usize;
                            let n = (total - s).min(dst.len());
                            if n > 0 {
                                dst[..n].copy_from_slice(&full_buf[s..s + n]);
                            }
                            n
                        };
                        if total == full_len {
                            let arc = Arc::new(full_buf);
                            if let Some((key, fc_gen)) = fc_key_gen {
                                crate::file_cache::put_whole_clean_if_gen(
                                    key,
                                    Arc::clone(&arc),
                                    fc_gen,
                                );
                            }
                            crate::win64_page_cache::put_clean_if_gen(
                                &path,
                                Arc::clone(&arc),
                                pre_clean_gen,
                            );
                            newly_cached_clean = Some((arc, pre_clean_gen));
                        }
                        readahead_done = Some(avail);
                    }
                }
                if let Some(n) = readahead_done {
                    n
                } else {
                    let mut got = 0usize;
                    while got < dst.len() {
                        let chunk = (dst.len() - got).min(1024 * 1024);
                        match backend.read_at(
                            owned,
                            offset.saturating_add(got as u64),
                            &mut dst[got..got + chunk],
                        ) {
                            Ok(0) => break,
                            Ok(n) => got += n,
                            Err(_) => return 0,
                        }
                    }
                    if let Some(opened) = fallback.take() {
                        cache_open_read_file(handle, Arc::clone(&path), opened);
                        file_arc.state.lock().has_open_read_file = true;
                    }
                    got
                }
            } else {
                let disk_size = owned
                    .opened_size()
                    .unwrap_or_else(|| backend.metadata(owned).map_or(0, |m| m.length));
                let effective_size = cache_meta.logical_size.unwrap_or(disk_size);
                if offset >= effective_size {
                    0
                } else {
                    let want = (effective_size - offset).min(dst.len() as u64) as usize;
                    let disk_valid_end = cache_meta
                        .disk_valid_limit
                        .map_or(disk_size, |l| l.min(disk_size));
                    let disk_to_read = if offset < disk_valid_end {
                        ((disk_valid_end - offset) as usize).min(want)
                    } else {
                        0
                    };
                    let mut disk_got = 0usize;
                    while disk_got < disk_to_read {
                        let chunk = (disk_to_read - disk_got).min(1024 * 1024);
                        match backend.read_at(
                            owned,
                            offset.saturating_add(disk_got as u64),
                            &mut dst[disk_got..disk_got + chunk],
                        ) {
                            Ok(0) => break,
                            Ok(n) => disk_got += n,
                            Err(_) => return 0,
                        }
                    }
                    if disk_got < want {
                        dst[disk_got..want].fill(0);
                    }
                    crate::win64_page_cache::overlay_read(&path, offset, &mut dst[..want]);
                    if let Some(opened) = fallback.take() {
                        cache_open_read_file(handle, Arc::clone(&path), opened);
                        file_arc.state.lock().has_open_read_file = true;
                    }
                    want
                }
            };
            if overlapped.is_null() || newly_cached_clean.is_some() {
                let mut f = file_arc.state.lock();
                if overlapped.is_null() {
                    f.offset = offset.saturating_add(got as u64);
                }
                if let Some(clean) = newly_cached_clean {
                    f.cached_clean = Some(clean);
                }
            }
            if !overlapped.is_null() {
                (*overlapped).internal = 0;
                (*overlapped).internal_high = got as u64;
            }
            if !read_out.is_null() {
                read_out.write(got as u32);
            }
            if !overlapped.is_null() && (*overlapped).event != 0 {
                win32_set_event((*overlapped).event);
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
        with_kernel_gs(|teb| {
            let Some(file_arc) = fast_file_get(handle) else {
                win32_set_last_error_teb(teb, 6); // ERROR_INVALID_HANDLE
                return 0;
            };
            prof_inc_file_io();
            let mut f = file_arc.state.lock();
            let base: i64 = match method {
                0 => 0,
                1 => f.offset as i64,
                2 => {
                    let sz = if f.is_ram_backed() {
                        f.size
                    } else {
                        crate::win64_page_cache::effective_size(&f.path, f.size)
                    };
                    sz as i64
                }
                _ => {
                    win32_set_last_error_teb(teb, 87); // ERROR_INVALID_PARAMETER
                    return 0;
                }
            };
            let Some(target) = base.checked_add(distance) else {
                win32_set_last_error_teb(teb, 131); // ERROR_NEGATIVE_SEEK
                return 0;
            };
            if target < 0 {
                win32_set_last_error_teb(teb, 131); // ERROR_NEGATIVE_SEEK
                return 0;
            }
            f.offset = target as u64;
            if !new_pos.is_null() {
                new_pos.write(target);
            }
            win32_set_last_error_teb(teb, 0);
            1
        })
    }
}

fn win32_set_file_pointer(handle: u64, dist_lo: i32, dist_hi: *mut i32, method: u32) -> u32 {
    let hi = if dist_hi.is_null() {
        None
    } else {
        // SAFETY: caller-provided optional PLONG high word.
        Some(unsafe { dist_hi.read() })
    };
    let dist = aluminos_win64::sync::decode_set_file_pointer_distance(dist_lo, hi);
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
        with_kernel_gs(|teb| {
            if out_size.is_null() {
                win32_set_last_error_teb(teb, 87); // ERROR_INVALID_PARAMETER
                return 0;
            }
            let Some(file_arc) = fast_file_get(handle) else {
                win32_set_last_error_teb(teb, 6); // ERROR_INVALID_HANDLE
                return 0;
            };
            prof_inc_file_io();
            let sz = {
                let f = file_arc.state.lock();
                if f.is_ram_backed() {
                    f.size
                } else {
                    crate::win64_page_cache::effective_size(&f.path, f.size)
                }
            };
            out_size.write(sz as i64);
            win32_set_last_error_teb(teb, 0);
            1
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
    if crate::win64_multiprocess::is_named_pipe_handle_range(handle) {
        return crate::win64_extended::kernel(|_|if crate::win64_multiprocess::is_named_pipe_handle(handle){3}else{win32_set_last_error(6);0});
    }
    if crate::win64_extended::kernel(|_|crate::win64_sysinfo_fs::is_pipe_handle(handle)){return 3;}
    match handle {
        CONSOLE_STDIN_HANDLE | CONSOLE_STDOUT_HANDLE | CONSOLE_STDERR_HANDLE | CONSOLE_NULL_HANDLE => 2,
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
            let cpus = win64_cpu_count() as u32;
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
        out.cast::<[u64; 7]>().write_unaligned(crate::win64_extended::memory_status(64));
        out.add(56).cast::<u64>().write_unaligned(0);
    }
    1
}

fn win32_get_tick_count() -> u32 {
    win32_get_tick_count64() as u32
}

fn win32_get_tick_count64() -> u64 {
    if let Some(ns) = crate::arch::fast_now_ns() {
        return ns / 1_000_000;
    }
    crate::win64_extended::kernel(|_| {
        HOST_ENV
            .get()
            .map_or(0, |env| Host::now_ns(env.host) / 1_000_000)
    })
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

fn win32_system_function_036(buf: *mut u8, len: u32) -> u8 {
    u8::from(win32_bcrypt_gen_random(0, buf, len, 0) == 0)
}

fn win32_qpc(out: *mut i64) -> i32 {
    if out.is_null() {
        return 0;
    }
    // Match Windows 10/11's 10 MHz (100 ns) QPC frequency. Reporting 1 GHz
    // causes tight spin-wait loops that truncate sub-100ns deltas (e.g. DXVK
    // WaitForVBlank's `elapsed_ns / 100`) to lose progress and spin forever.
    if let Some(ns) = crate::arch::fast_now_ns() {
        crate::win64_extended::put(out as u64, (ns / 100) as i64);
        return 1;
    }
    crate::win64_extended::kernel(|_| {
        let Some(env) = HOST_ENV.get() else { return 0 };
        crate::win64_extended::put(out as u64, (Host::now_ns(env.host) / 100) as i64);
        1
    })
}

fn win32_qpf(out: *mut i64) -> i32 {
    if out.is_null() {
        return 0;
    }
    crate::win64_extended::put(out as u64, 10_000_000i64);
    1
}

fn win32_get_system_time(out: *mut u64) {
    if out.is_null() {
        return;
    }
    crate::win64_extended::kernel(|_| {
        let ns = crate::arch::fast_now_ns()
            .unwrap_or_else(|| HOST_ENV.get().map_or(0, |env| Host::now_ns(env.host)));
        crate::win64_extended::put(out as u64, current_system_filetime(ns));
    });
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

fn sleep_until(env: &HostEnv, tid: u64, deadline: u64) {
    if Host::now_ns(env.host) >= deadline {
        return;
    }
    let entry = tid_wait_entry(tid);
    while !worker_exiting(tid) && Host::now_ns(env.host) < deadline {
        if let (Some(entry), Ok(home)) = (&entry, crate::browser_smp::homes().current()) {
            let observed = entry.epoch().load(Ordering::Acquire);
            if win64_home_wait_adaptive(home, tid, entry, observed, Some(deadline), 0)
                == aluminos_scheduler::WaitResult::TimedOut
            {
                break;
            }
        } else if let Ok(home) = crate::browser_smp::homes().current() {
            home.yield_now();
        } else {
            core::hint::spin_loop();
        }
    }
}

fn win32_sleep(ms: u32) {
    worker_wait(|tid| {
        if ms > 0 && STDOUT_BATCH_PENDING.load(Ordering::Acquire) {
            flush_stdout_batch(false);
        }
        let traced = ms >= 100 && crate::browser_guest::wait_tracing::enabled();
        if traced {
            crate::application_runtime::log_line(format_args!("AluminOS: win64-sleep-enter tid={tid} ms={ms}"));
        }
        if ms == 0 {
            if let Ok(home) = crate::browser_smp::homes().current() {
                home.yield_now();
            } else {
                core::hint::spin_loop();
            }
        } else if let Some(env) = HOST_ENV.get() {
            sleep_until(env, tid, Host::now_ns(env.host).saturating_add(u64::from(ms) * 1_000_000));
        }
        if traced {
            crate::application_runtime::log_line(format_args!("AluminOS: win64-sleep-exit tid={tid} ms={ms}"));
        }
    })
}

fn win32_switch_to_thread() -> i32 {
    if !PROCESS_EXITING.load(Ordering::Relaxed) {
        if let Some(cpu) = read_teb_home_cpu(current_teb_raw()) {
            if crate::browser_smp::homes().load_snapshot(cpu).nr_running <= 1 {
                core::hint::spin_loop();
                return 0;
            }
        }
    }
    win32_sleep(0);
    1
}

fn current_module_handle(name: u64, wide: bool, by_address: bool) -> u64 {
    let pid = u64::from(win32_get_current_process_id());
    if by_address {
        if let Some(module) = builtin_image_for(name) { return module; }
        return ACTIVE.lock().as_ref().and_then(|p| {
            p.modules.iter().find(|m| m.pid == pid && (m.base..m.end).contains(&name)).map(|m| m.base)
        }).unwrap_or(0);
    }
    if name == 0 {
        return ACTIVE.lock().as_ref().and_then(|p| p.module_index.executable(pid)).unwrap_or(0);
    }
    let text = if wide { crate::win64_extended::wide(name) }
        else { crate::win64_extended::ansi(name) };
    let Some(text) = text else { return 0; };
    if let Some((_, h)) = lookup_builtin_module(&text) { return h; }
    let lower = canonical_dll_basename(&text);
    let caller = current_teb_any();
    ACTIVE.lock().as_ref().and_then(|p| p.module_index.address(pid, &lower, caller)).unwrap_or(0)
}

fn win32_get_module_handle_a(name: *const u8) -> u64 {
    crate::win64_extended::kernel(|_| current_module_handle(name as u64, false, false))
}

fn win32_get_module_handle_w(name: *const u16) -> u64 {
    crate::win64_extended::kernel(|_| current_module_handle(name as u64, true, false))
}

fn win32_get_proc_address(module: u64, name: *const u8) -> u64 {
    unsafe {
        with_kernel_gs(|teb_va| {
            if name.is_null() {
                return 0;
            }
            if (name as usize) < 0x10000 {
                let ord = name as usize as u16;
                if let Some(dll) = builtin_dll_for_hmod(module) {
                    return resolve_win32_ordinal(dll, ord).unwrap_or_else(|| {
                        crate::application_runtime::log_line(format_args!(
                            "AluminOS: win64-gpa-miss dll={dll} ordinal={ord}"
                        ));
                        win32_set_last_error_teb(teb_va, 127);
                        0
                    });
                }
                return resolve_loaded_module_export(module, ImportSymbol::Ordinal(ord), LoaderContext::current(teb_va), 0)
                    .unwrap_or(0);
            }
            let Some(sym) = read_ansi_string(name, 256) else {
                return 0;
            };
            if let Some(dll) = builtin_dll_for_hmod(module) {
                let mut res = resolve_win32_symbol(dll, &sym).unwrap_or(0);
                if res == 0 {
                    let pid = u64::from(win32_get_current_process_id());
                    let lower = canonical_dll_basename(dll);
                    let loaded_base = ACTIVE
                        .lock()
                        .as_ref()
                        .and_then(|p| p.module_index.address(pid, &lower, teb_va));
                    if let Some(base) = loaded_base {
                        res = resolve_loaded_module_export(
                            base,
                            ImportSymbol::Name(&sym),
                            LoaderContext::current(teb_va),
                            0,
                        )
                        .unwrap_or(0);
                    }
                }
                if res == 0 { win32_set_last_error_teb(teb_va, 127); }
                if res == 0 && !sym.starts_with("wine_") {
                    static GPA_MISS_LOG_COUNT: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
                    if GPA_MISS_LOG_COUNT.fetch_add(1, core::sync::atomic::Ordering::Relaxed) < 64 {
                        crate::application_runtime::log_line(format_args!(
                            "AluminOS: win64-gpa-miss dll={dll} sym={sym}"
                        ));
                    }
                }
                return res;
            }
            if let Some(va) =
                resolve_loaded_module_export(module, ImportSymbol::Name(&sym), LoaderContext::current(teb_va), 0)
            {
                return va;
            }
            let res = resolve_win32_symbol("kernel32.dll", &sym)
                .or_else(|| resolve_win32_symbol("ntdll.dll", &sym))
                .or_else(|| resolve_win32_symbol("user32.dll", &sym))
                .or_else(|| resolve_win32_symbol("bcrypt.dll", &sym))
                .unwrap_or(0);
            if res == 0 && !sym.starts_with("wine_") {
                crate::application_runtime::log_line(format_args!(
                    "AluminOS: win64-gpa-miss mod={module:#x} sym={sym}"
                ));
            }
            res
        })
    }
}

fn win32_get_process_heap() -> u64 {
    PROCESS_HEAP_HANDLE
}
}

fn mapped_heap_bytes(size: usize) -> Option<usize> {
    let bytes = size.checked_next_multiple_of(PAGE_BYTES as usize)?;
    (bytes != 0 && bytes <= 1024 * 1024 * 1024).then_some(bytes)
}

fn alloc_mapped_heap_block(env: &HostEnv, size: usize) -> Option<(HeapBlock, bool)> {
    let bytes = mapped_heap_bytes(size)?;
    // Use the 2 MiB huge-page VA slab for 256..512 KiB blocks (0 PT pages,
    // per-CPU lock-free recycling, pre-zeroed 2 MiB frames).
    if (bytes as u64) <= crate::win64_va_slab::MAX_VA_SLAB_BYTES {
        if let Some(cpu) = crate::arch::runtime::current_cpu_index() {
            if let Some(ptr) =
                crate::win64_va_slab::alloc_heap(env.host, env.frames, cpu, bytes as u64)
            {
                return Some((
                    HeapBlock {
                        ptr,
                        size,
                        capacity: bytes,
                        backing: HeapBacking::Slab,
                    },
                    false,
                ));
            }
        }
    }
    let bucket = if bytes <= HEAP_LARGE_CACHE_MAX_BLOCK {
        va_bucket_bytes(bytes as u64).map_or(bytes, |b| b as usize)
    } else {
        bytes
    };
    if bucket <= HEAP_LARGE_CPU_MAX_BLOCK {
        if let Some(cpu) = crate::arch::runtime::current_cpu_index().filter(|&c| c < 64) {
            let local_hit = {
                let mut cache = HEAP_LARGE_CPU_CACHE[cpu].lock();
                if let Some(pos) = best_fit_cache_pos(&cache.0, bucket as u64, |b| b.capacity as u64) {
                    let mut b = cache.0.swap_remove(pos);
                    cache.1 = cache.1.saturating_sub(b.capacity);
                    b.size = size;
                    Some(b)
                } else {
                    None
                }
            };
            if let Some(block) = local_hit {
                return Some((block, true));
            }
        }
    }
    let cached = {
        let mut cache = HEAP_LARGE_CACHE.lock();
        if let Some(pos) = best_fit_cache_pos(&cache.0, bucket as u64, |b| b.capacity as u64) {
            let mut b = cache.0.swap_remove(pos);
            cache.1 = cache.1.saturating_sub(b.capacity);
            b.size = size;
            Some(b)
        } else {
            None
        }
    };
    if let Some(block) = cached {
        return Some((block, true));
    }
    // Use native 2 MiB huge pages for > 512 KiB blocks (0 PT pages, 1 dTLB entry per 2 MiB).
    // Single 2 MiB uses map_owned; multi-2 MiB uses alloc_huge_reservation so every 2 MiB
    // chunk pops from PREZERO_2M_POOL without synchronous zeroing or multi-2M contiguity.
    if bucket >= HUGEPAGE_BYTES as usize {
        if let Some(huge_bytes) = bucket.checked_next_multiple_of(HUGEPAGE_BYTES as usize) {
            if huge_bytes == HUGEPAGE_BYTES as usize {
                if let Ok(pages) = env.frames.allocate(HUGEPAGE_PAGES, HUGEPAGE_PAGES) {
                    if let Ok(mapping) = env
                        .host
                        .map_owned(pages, crate::arch::memory::owned::Layout::Plain)
                    {
                        let ptr = mapping.address();
                        return Some((
                            HeapBlock {
                                ptr,
                                size,
                                capacity: huge_bytes,
                                backing: HeapBacking::Huge(mapping),
                            },
                            false,
                        ));
                    }
                }
            } else if let Some(res) = alloc_huge_reservation(env, huge_bytes as u64) {
                let ptr = res.address();
                return Some((
                    HeapBlock {
                        ptr,
                        size,
                        capacity: huge_bytes,
                        backing: HeapBacking::Mapped(res),
                    },
                    false,
                ));
            }
        }
    }
    let mut res = match env.host.reserve_owned(bucket as u64, PAGE_BYTES) {
        Ok(res) => res,
        Err(_) => {
            let _ = reclaim_memory_on_pressure();
            env.host.reserve_owned(bucket as u64, PAGE_BYTES).ok()?
        }
    };
    // The frame owner zeroes every page before publication.
    if commit_pe_backing(env, &mut res, bucket / PAGE_BYTES as usize).is_err() {
        if let Ok(retired) = env.host.retire_reserved(res) {
            retired.release();
        }
        return None;
    }
    Some((
        HeapBlock {
            ptr: res.address(),
            size,
            capacity: bucket,
            backing: HeapBacking::Mapped(res),
        },
        false,
    ))
}

win64_fn! {
fn win32_heap_alloc(heap:u64,flags:u32,size:usize)->u64 {
    let make=||heap_alloc_inner(heap,flags,size);
    if !crate::win64_jobs::enabled(){return make();}
    crate::win64_extended::kernel(|_|{
        let Some(account)=crate::win64_jobs::account(win32_get_current_process_id()) else{return make();};
        let Some(bytes)=size.max(1).checked_next_multiple_of(16) else{return 0;};
        account.lock().allocate(bytes as u64,make,aluminos_win64::commit::Block::Heap)
    })
}
fn heap_alloc_inner(_heap: u64, flags: u32, size: usize) -> u64 {
    let alloc_size = size.max(1);
    let zero = flags & 0x08 != 0;
    unsafe {
        if alloc_size <= crate::win64_heap::MAX_SLAB_PAYLOAD {
            let teb = current_teb_raw();
            if let Some(addr) = crate::win64_heap::alloc_teb_fast(teb, alloc_size, zero) {
                return addr;
            }
        }
        with_kernel_gs(|teb| {
            PROF_HEAP_SLOW.fetch_add(1, Ordering::Relaxed);
            let Some(env) = HOST_ENV.get() else { return 0 };
            if alloc_size <= crate::win64_heap::MAX_SLAB_PAYLOAD {
                if let Some(addr) = crate::win64_heap::alloc_with_teb(env.host, env.frames, teb, alloc_size, zero) {
                    return addr;
                }
            }
            if alloc_size < WIN32_HEAP_MMAP_THRESHOLD {
                if let Some(total) = alloc_size.checked_add(16)
                    && let Ok(layout) = AllocLayout::from_size_align(total, 16)
                {
                    let raw = if zero {
                        alloc::alloc::alloc_zeroed(layout)
                    } else {
                        alloc::alloc::alloc(layout)
                    };
                    if !raw.is_null() {
                        (raw as *mut FastHeapHeader).write(FastHeapHeader {
                            magic: FAST_HEAP_MAGIC,
                            size: alloc_size,
                        });
                        return (raw as u64).wrapping_add(16);
                    }
                }
            }
            PROF_HEAP_LARGE.fetch_add(1, Ordering::Relaxed);
            let Some((block, from_cache)) = alloc_mapped_heap_block(env, alloc_size) else {
                crate::application_runtime::log_line(format_args!(
                    "AluminOS: win64-heap-alloc-fail size={size} flags={flags:#x}"
                ));
                return 0;
            };
            let addr = block.ptr;
            if zero && from_cache {
                ptr::write_bytes(addr as *mut u8, 0, alloc_size);
            }
            HEAP_LARGE[heap_large_shard(addr)].lock().insert(addr, block);
            HEAP_LARGE_COUNT.fetch_add(1, Ordering::Release);
            addr
        })
    }
}

fn win32_heap_realloc(heap: u64, flags: u32, old_ptr: u64, new_size: usize) -> u64 {
    if old_ptr == 0 {
        return win32_heap_alloc(heap, flags, new_size);
    }
    let zero = flags & 0x08 != 0;
    let limited=crate::win64_jobs::enabled() && crate::win64_extended::kernel(|_|{
        crate::win64_jobs::account(win32_get_current_process_id()).is_some()
    });
    if !limited && (old_ptr & 15) == 0 {
        let teb = current_teb_raw();
        if let Some(res) = crate::win64_heap::realloc_teb_fast(teb, old_ptr, new_size, zero) {
            return res;
        }
        if let Some(same) = crate::win64_heap::try_realloc_in_place(old_ptr, new_size.max(1), zero) {
            return same;
        }
    }
    PROF_HEAP_REALLOC.fetch_add(1, Ordering::Relaxed);
    let old_size = win32_heap_size(heap, 0, old_ptr);
    if old_size == usize::MAX
        || crate::win64_multiprocess::pipe_range_pinned(old_ptr, old_size)
        || crate::win64_winsock::range_pinned(old_ptr, old_size)
    {
        return 0;
    }
    let fresh = win32_heap_alloc(heap, flags, new_size);
    if fresh == 0 {
        return 0;
    }
    let copy_len = old_size.min(new_size);
    if copy_len > 0 {
        unsafe { ptr::copy_nonoverlapping(old_ptr as *const u8, fresh as *mut u8, copy_len) };
    }
    win32_heap_free(heap, 0, old_ptr);
    fresh
}

fn win32_heap_free(heap:u64,flags:u32,address:u64)->i32{
    let free=||heap_free_inner(heap,flags,address);
    if !crate::win64_jobs::enabled(){return free();}
    crate::win64_extended::kernel(|_|{
        let Some(account)=crate::win64_jobs::account(win32_get_current_process_id()) else{return free();};
        let mut ledger=account.lock();
        let ok=free();
        if ok!=0 {ledger.remove(aluminos_win64::commit::Block::Heap(address));}
        ok
    })
}
fn heap_free_inner(_heap: u64, _flags: u32, ptr_val: u64) -> i32 {
    if ptr_val == 0 {
        return 1;
    }
    unsafe {
        if (ptr_val & 15) == 0 {
            let teb = current_teb_raw();
            if crate::win64_heap::free_teb_fast(teb, ptr_val) {
                return 1;
            }
        }
        with_kernel_gs(|teb| {
            if (ptr_val & 15) == 0 && crate::win64_heap::free_teb_fast(teb, ptr_val) {
                return 1;
            }
            if crate::derpl_bridge::wh_chunk_lookup(ptr_val) != 0 {
                return 0;
            }
            let Some(env) = HOST_ENV.get() else { return 0 };
            if (ptr_val & 4095) == 0 && HEAP_LARGE_COUNT.load(Ordering::Acquire) > 0 {
                let mut shard = HEAP_LARGE[heap_large_shard(ptr_val)].lock();
                if let Some(b) = shard.get(&ptr_val)
                    && (crate::win64_multiprocess::pipe_range_pinned(ptr_val, b.capacity)
                        || crate::win64_winsock::range_pinned(ptr_val, b.capacity))
                {
                    return 0;
                }
                if let Some(b) = shard.remove(&ptr_val) {
                    drop(shard);
                    PROF_HEAP_LARGE_FREE.fetch_add(1, Ordering::Relaxed);
                    HEAP_LARGE_COUNT.fetch_sub(1, Ordering::Release);
                    if !matches!(b.backing, HeapBacking::Slab)
                        && b.capacity <= HEAP_LARGE_CACHE_MAX_BLOCK
                        && va_cache_has_headroom(env, b.capacity as u64)
                    {
                        if b.capacity <= HEAP_LARGE_CPU_MAX_BLOCK {
                            if let Some(cpu) = crate::arch::runtime::current_cpu_index().filter(|&c| c < 64) {
                                let mut local = HEAP_LARGE_CPU_CACHE[cpu].lock();
                                if local.1 + b.capacity <= HEAP_LARGE_CPU_MAX_BYTES {
                                    local.1 += b.capacity;
                                    local.0.push(b);
                                    return 1;
                                }
                            }
                        }
                        let mut evicted = Vec::new();
                        {
                            let mut cache = HEAP_LARGE_CACHE.lock();
                            while cache.1 + b.capacity > HEAP_LARGE_CACHE_MAX_BYTES && !cache.0.is_empty() {
                                let old = cache.0.remove(0);
                                cache.1 = cache.1.saturating_sub(old.capacity);
                                evicted.push(old);
                            }
                            if cache.1 + b.capacity <= HEAP_LARGE_CACHE_MAX_BYTES {
                                cache.1 += b.capacity;
                                cache.0.push(b);
                                drop(cache);
                                for old in evicted {
                                    old.release(env.host);
                                }
                                return 1;
                            }
                        }
                        for old in evicted {
                            old.release(env.host);
                        }
                    }
                    b.release(env.host);
                    return 1;
                }
            }
            if ptr_val >= 16 && (ptr_val & 15) == 0 {
                let hdr_ptr = (ptr_val - 16) as *mut FastHeapHeader;
                let hdr = hdr_ptr.read();
                if hdr.magic == FAST_HEAP_MAGIC {
                    if crate::win64_multiprocess::pipe_range_pinned(ptr_val, hdr.size)
                        || crate::win64_winsock::range_pinned(ptr_val, hdr.size)
                    {
                        return 0;
                    }
                    (*hdr_ptr).magic = 0;
                    if let Some(total) = hdr.size.checked_add(16)
                        && let Ok(layout) = AllocLayout::from_size_align(total, 16)
                    {
                        alloc::alloc::dealloc(hdr_ptr as *mut u8, layout);
                        return 1;
                    }
                }
            }
            let block = ACTIVE
                .lock()
                .as_mut()
                .and_then(|p| p.heap_blocks.remove(&ptr_val));
            if let Some(b) = block {
                b.release(env.host);
                1
            } else {
                0
            }
        })
    }
}

fn win32_heap_size(_heap: u64, _flags: u32, ptr_val: u64) -> usize {
    if ptr_val == 0 {
        return usize::MAX;
    }
    if (ptr_val & 15) == 0 {
        if let Some(sz) = crate::win64_heap::size(ptr_val) {
            return sz;
        }
    }
    if crate::derpl_bridge::wh_chunk_lookup(ptr_val) != 0 {
        return usize::MAX;
    }
    unsafe {
        with_kernel_gs(|_| {
            if (ptr_val & 4095) == 0 && HEAP_LARGE_COUNT.load(Ordering::Acquire) > 0 {
                if let Some(b) = HEAP_LARGE[heap_large_shard(ptr_val)].lock().get(&ptr_val) {
                    return b.size;
                }
            }
            if ptr_val >= 16 && (ptr_val & 15) == 0 {
                let hdr = ((ptr_val - 16) as *const FastHeapHeader).read();
                if hdr.magic == FAST_HEAP_MAGIC {
                    return hdr.size;
                }
            }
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
        with_kernel_gs(|teb_va| {
            let pid = if teb_va == 0 { 0 } else { ((teb_va + 0x40) as *const u64).read_volatile() as u32 };
            if let Some(ptr) = crate::win64_multiprocess::with_child(pid, |c| c.cmd_line_a.as_ptr()) {
                return ptr;
            }
            ACTIVE
                .lock()
                .as_ref()
                .map_or(ptr::null(), |p| p.cmd_line_a.as_ptr())
        })
    }
}

fn win32_get_command_line_w() -> *const u16 {
    unsafe {
        with_kernel_gs(|teb_va| {
            let pid = if teb_va == 0 { 0 } else { ((teb_va + 0x40) as *const u64).read_volatile() as u32 };
            if let Some(ptr) = crate::win64_multiprocess::with_child(pid, |c| c.cmd_line_w.as_ptr()) {
                return ptr;
            }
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
        zero_raw_bytes(cs as u64, 40);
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

fn acquire_cs(cs: u64, depth: u32, blocking: bool) -> bool {
    let Some(lock) = srw_word(cs) else {
        return false;
    };
    let tid = current_win64_tid(current_teb_raw()).max(1);
    // SAFETY: caller supplies an initialized 8-byte-aligned CRITICAL_SECTION
    // (lock word at +0, owner tid at +8, recursion count at +16).
    unsafe {
        let owner = &*((cs + 8) as *const AtomicU64);
        let count = (cs + 16) as *mut u32;
        if owner.load(Ordering::Acquire) == tid {
            count.write(count.read().saturating_add(depth));
            return true;
        }
        if lock
            .compare_exchange(0, SRW_LOCKED, Ordering::Acquire, Ordering::Relaxed)
            .is_ok()
        {
            owner.store(tid, Ordering::Release);
            count.write(depth);
            return true;
        }
        if !blocking {
            return false;
        }
        if !srw_acquire_slow(cs, true) {
            return false;
        }
        owner.store(tid, Ordering::Release);
        count.write(depth);
        true
    }
}

fn win32_enter_cs(cs: u64) {
    acquire_cs(cs, 1, true);
}

fn win32_try_enter_cs(cs: u64) -> i32 {
    i32::from(acquire_cs(cs, 1, false))
}

fn win32_leave_cs(cs: u64) {
    let Some(lock) = srw_word(cs) else {
        return;
    };
    // SAFETY: caller owns this initialized CRITICAL_SECTION.
    unsafe {
        let count_ptr = (cs + 16) as *mut u32;
        let c = count_ptr.read();
        if c > 1 {
            count_ptr.write(c - 1);
            return;
        }
        count_ptr.write(0);
        let owner_ptr = (cs + 8) as *const AtomicU64;
        (*owner_ptr).store(0, Ordering::Release);
        if lock
            .compare_exchange(SRW_LOCKED, 0, Ordering::Release, Ordering::Relaxed)
            .is_ok()
        {
            return;
        }
        with_kernel_gs(|_| {
            let woken = srw_release_slow(cs, false);
            if !woken.is_empty() {
                wake_tids(&woken);
            }
        });
    }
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
    i32::from(crate::arch::win64::processor_feature_present(feature))
}

fn win32_reg_not_found_6(_a: u64, _b: u64, _c: u64, _d: u64, _e: u64, _f: u64) -> u32 {
    2
}

// --- M2 kernel32 additions ---
fn win32_load_library_a(name: *const u8) -> u64 {
    win32_load_library_ex_a(name, 0, 0)
}

fn win32_load_library_w(name: *const u16) -> u64 {
    win32_load_library_ex_w(name, 0, 0)
}

fn win32_load_library_ex_a(name: *const u8, _file: u64, flags: u32) -> u64 {
    unsafe {
        with_kernel_gs(|teb_va| {
            let Some(s) = read_ansi_string(name, 260) else {
                return 0;
            };
            if let Some((_, hmod)) = lookup_builtin_module(&s) {
                return hmod;
            }
            load_pe_dll_into_active_ex(&s, LoaderContext::current(teb_va), flags).unwrap_or_else(|| {
                win64_event(format_args!("load-miss tid={} dll={}", current_win64_tid(teb_va), canonical_dll_basename(&s)));
                0
            })
        })
    }
}

fn win32_load_library_ex_w(name: *const u16, _file: u64, flags: u32) -> u64 {
    unsafe {
        with_kernel_gs(|teb_va| {
            let Some(s) = read_wide_string(name, 260) else {
                return 0;
            };
            if let Some((_, hmod)) = lookup_builtin_module(&s) {
                return hmod;
            }
            load_pe_dll_into_active_ex(&s, LoaderContext::current(teb_va), flags).unwrap_or_else(|| {
                win64_event(format_args!("load-miss tid={} dll={}", current_win64_tid(teb_va), canonical_dll_basename(&s)));
                0
            })
        })
    }
}

fn win32_get_module_file_name_a(hmod: u64, buf: *mut u8, size: u32) -> u32 {
    unsafe {
        with_kernel_gs(|teb_va| {
            if buf.is_null() || size == 0 {
                return 0;
            }
            let pid = if teb_va == 0 { 0 } else { ((teb_va + 0x40) as *const u64).read_volatile() as u32 };
            let child_exe = crate::win64_multiprocess::with_child(pid, |c| to_win_path(&c.exe_path));
            let path = if hmod == 0 {
                child_exe.unwrap_or_else(|| {
                    ACTIVE.lock().as_ref().map(|p| to_win_path(&p.exe_path)).unwrap_or_default()
                })
            } else {
                ACTIVE
                    .lock()
                    .as_ref()
                    .and_then(|p| p.modules.iter().find(|m| m.base == hmod).map(|m| to_win_path(&m.full_path)))
                    .or_else(|| builtin_dll_for_hmod(hmod).map(|dll| alloc::format!("C:\\Windows\\System32\\{dll}")))
                    .or(child_exe)
                    .unwrap_or_else(|| {
                        ACTIVE.lock().as_ref().map(|p| to_win_path(&p.exe_path)).unwrap_or_default()
                    })
            };
            let n = path.len().min((size as usize).saturating_sub(1));
            ptr::copy_nonoverlapping(path.as_ptr(), buf, n);
            buf.add(n).write(0);
            n as u32
        })
    }
}

fn win32_get_module_file_name_w(hmod: u64, buf: *mut u16, size: u32) -> u32 {
    unsafe {
        with_kernel_gs(|teb_va| {
            if buf.is_null() || size == 0 {
                return 0;
            }
            let pid = if teb_va == 0 { 0 } else { ((teb_va + 0x40) as *const u64).read_volatile() as u32 };
            let child_exe = crate::win64_multiprocess::with_child(pid, |c| to_win_path(&c.exe_path));
            let path = if hmod == 0 {
                child_exe.unwrap_or_else(|| {
                    ACTIVE.lock().as_ref().map(|p| to_win_path(&p.exe_path)).unwrap_or_default()
                })
            } else {
                ACTIVE
                    .lock()
                    .as_ref()
                    .and_then(|p| p.modules.iter().find(|m| m.base == hmod).map(|m| to_win_path(&m.full_path)))
                    .or_else(|| builtin_dll_for_hmod(hmod).map(|dll| alloc::format!("C:\\Windows\\System32\\{dll}")))
                    .or(child_exe)
                    .unwrap_or_else(|| {
                        ACTIVE.lock().as_ref().map(|p| to_win_path(&p.exe_path)).unwrap_or_default()
                    })
            };
            let wide: Vec<u16> = path.encode_utf16().collect();
            let n = wide.len().min((size as usize).saturating_sub(1));
            ptr::copy_nonoverlapping(wide.as_ptr(), buf, n);
            buf.add(n).write(0);
            n as u32
        })
    }
}

fn win32_output_debug_string_a(s: *const u8) {
    unsafe {
        with_kernel_gs(|_| {
            if let Some(msg) = read_ansi_string(s, 512) {
                crate::application_runtime::log_line(format_args!(
                    "AluminOS: win64-dbg {}",
                    msg.trim_end()
                ));
            }
        });
    }
}

fn win32_output_debug_string_w(s: *const u16) {
    unsafe {
        with_kernel_gs(|_| {
            if let Some(msg) = read_wide_string(s, 512) {
                crate::application_runtime::log_line(format_args!(
                    "AluminOS: win64-dbg {}",
                    msg.trim_end()
                ));
            }
        });
    }
}

fn win32_get_env_a(name: *const u8, buf: *mut u8, size: u32) -> u32 {
    unsafe {
        with_kernel_gs(|teb| {
            let Some(key) = read_ansi_string(name, 256) else {
                win32_set_last_error_teb(teb, 203); // ERROR_ENVVAR_NOT_FOUND
                return 0;
            };
            let Some(val) = lookup_process_env(&key) else {
                win32_set_last_error_teb(teb, 203); // ERROR_ENVVAR_NOT_FOUND
                return 0;
            };
            win32_set_last_error_teb(teb, 0);
            if buf.is_null() || (size as usize) <= val.len() {
                return (val.len() + 1) as u32;
            }
            ptr::copy_nonoverlapping(val.as_ptr(), buf, val.len());
            buf.add(val.len()).write(0);
            val.len() as u32
        })
    }
}

fn win32_get_env_w(name: *const u16, buf: *mut u16, size: u32) -> u32 {
    unsafe {
        with_kernel_gs(|teb| {
            let Some(key) = read_wide_string(name, 256) else {
                win32_set_last_error_teb(teb, 203); // ERROR_ENVVAR_NOT_FOUND
                return 0;
            };
            let Some(wide): Option<Vec<u16>> =
                lookup_process_env(&key).map(|v| v.encode_utf16().collect())
            else {
                win32_set_last_error_teb(teb, 203); // ERROR_ENVVAR_NOT_FOUND
                return 0;
            };
            win32_set_last_error_teb(teb, 0);
            if buf.is_null() || (size as usize) <= wide.len() {
                return (wide.len() + 1) as u32;
            }
            ptr::copy_nonoverlapping(wide.as_ptr(), buf, wide.len());
            buf.add(wide.len()).write(0);
            wide.len() as u32
        })
    }
}

fn win32_set_env_a(name: *const u8, val: *const u8) -> i32 {
    unsafe {
        with_kernel_gs(|_| {
            let Some(key) = read_ansi_string(name, 256) else {
                return 0;
            };
            let value = if val.is_null() {
                None
            } else {
                read_ansi_string(val, 4096)
            };
            i32::from(update_process_env(key, value))
        })
    }
}

fn win32_get_current_dir_a(size: u32, buf: *mut u8) -> u32 {
    unsafe {
        with_kernel_gs(|_| {
            let dir = get_current_dir();
            if buf.is_null() || (size as usize) <= dir.len() {
                return (dir.len() + 1) as u32;
            }
            ptr::copy_nonoverlapping(dir.as_ptr(), buf, dir.len());
            buf.add(dir.len()).write(0);
            dir.len() as u32
        })
    }
}

fn win32_get_current_dir_w(size: u32, buf: *mut u16) -> u32 {
    unsafe {
        with_kernel_gs(|_| {
            let dir = get_current_dir();
            let wide: Vec<u16> = dir.encode_utf16().collect();
            if buf.is_null() || (size as usize) <= wide.len() {
                return (wide.len() + 1) as u32;
            }
            ptr::copy_nonoverlapping(wide.as_ptr(), buf, wide.len());
            buf.add(wide.len()).write(0);
            wide.len() as u32
        })
    }
}

fn win32_set_current_dir_a(path: *const u8) -> i32 {
    unsafe {
        with_kernel_gs(|_| {
            let Some(s) = read_ansi_string(path, 512) else {
                return 0;
            };
            set_current_dir_shared(to_win_path(&s));
            1
        })
    }
}

fn win32_get_file_attributes_a(path: *const u8) -> u32 {
    unsafe {
        with_kernel_gs(|teb| {
            if path.is_null() {
                win32_set_last_error_teb(teb, 87);
                return u32::MAX;
            }
            let mut len = 0usize;
            while len < STACK_PATH_CAP && *path.add(len) != 0 {
                len += 1;
            }
            let bytes = core::slice::from_raw_parts(path, len);
            if let Ok(s) = core::str::from_utf8(bytes) {
                file_attributes_common(teb, s)
            } else {
                let owned = String::from_utf8_lossy(bytes);
                file_attributes_common(teb, &owned)
            }
        })
    }
}

fn win32_get_file_attributes_w(path: *const u16) -> u32 {
    unsafe {
        with_kernel_gs(|teb| {
            if path.is_null() {
                win32_set_last_error_teb(teb, 87);
                return u32::MAX;
            }
            let mut len = 0usize;
            while len < STACK_PATH_CAP && path.add(len).read_unaligned() != 0 {
                len += 1;
            }
            let decoded = if path.is_aligned() {
                decode_wide_lossy_fast(core::slice::from_raw_parts(path, len))
            } else {
                let mut stack_units = [0u16; STACK_PATH_CAP];
                for (i, slot) in stack_units[..len].iter_mut().enumerate() {
                    *slot = path.add(i).read_unaligned();
                }
                decode_wide_lossy_fast(&stack_units[..len])
            };
            file_attributes_common(teb, decoded.as_str())
        })
    }
}

fn win32_mb_to_wc(
    _cp: u32,
    _flags: u32,
    src: *const u8,
    src_len: i32,
    dst: *mut u16,
    dst_len: i32,
) -> i32 {
    unsafe {
        with_kernel_gs(|_| {
            if src.is_null() {
                return 0;
            }
            let bytes: Vec<u8> = if src_len < 0 {
                let mut v = Vec::new();
                let mut i = 0usize;
                while i < 65536 {
                    let b = *src.add(i);
                    v.push(b);
                    if b == 0 {
                        break;
                    }
                    i += 1;
                }
                v
            } else {
                core::slice::from_raw_parts(src, (src_len as usize).min(65536)).to_vec()
            };
            let s = String::from_utf8_lossy(&bytes);
            let wide: Vec<u16> = s.encode_utf16().collect();
            if dst.is_null() || dst_len == 0 {
                return wide.len() as i32;
            }
            let n = wide.len().min(dst_len.max(0) as usize);
            ptr::copy_nonoverlapping(wide.as_ptr(), dst, n);
            n as i32
        })
    }
}

fn win32_wc_to_mb(
    _cp: u32,
    _flags: u32,
    src: *const u16,
    src_len: i32,
    dst: *mut u8,
    dst_len: i32,
    _def_char: u64,
    _used_def: u64,
) -> i32 {
    unsafe {
        with_kernel_gs(|_| {
            if src.is_null() {
                return 0;
            }
            let units: Vec<u16> = if src_len < 0 {
                let mut v = Vec::new();
                let mut i = 0usize;
                while i < 65536 {
                    let u = *src.add(i);
                    v.push(u);
                    if u == 0 {
                        break;
                    }
                    i += 1;
                }
                v
            } else {
                core::slice::from_raw_parts(src, (src_len as usize).min(65536)).to_vec()
            };
            let s = String::from_utf16_lossy(&units);
            let bytes = s.as_bytes();
            if dst.is_null() || dst_len == 0 {
                return bytes.len() as i32;
            }
            let n = bytes.len().min(dst_len.max(0) as usize);
            ptr::copy_nonoverlapping(bytes.as_ptr(), dst, n);
            n as i32
        })
    }
}

fn win32_get_acp() -> u32 {
    65001
}

fn win32_get_cp_info(_cp: u32, info: *mut u8) -> i32 {
    if !info.is_null() {
        unsafe {
            ptr::write_bytes(info, 0, 20);
            (info as *mut u32).write(4);
            info.add(4).write(b'?');
        }
    }
    1
}

fn win32_get_console_mode(h: u64, out: *mut u32) -> i32 {
    if !matches!(
        h,
        CONSOLE_STDIN_HANDLE | CONSOLE_STDOUT_HANDLE | CONSOLE_STDERR_HANDLE
    ) {
        win32_set_last_error(6); // ERROR_INVALID_HANDLE
        return 0;
    }
    if !out.is_null() {
        unsafe { out.write(0) };
    }
    1
}

fn win32_get_full_path_a(name: *const u8, len: u32, buf: *mut u8, file_part: *mut *mut u8) -> u32 {
    unsafe {
        with_kernel_gs(|teb| {
            let Some(raw) = read_ansi_string(name, 4096) else {
                win32_set_last_error_teb(teb, 87);
                return 0;
            };
            let cwd = get_current_dir();
            let Some(s) = resolve_full_win_path(&raw, &cwd) else {
                win32_set_last_error_teb(teb, 123);
                return 0;
            };
            if buf.is_null() || (len as usize) <= s.len() {
                return (s.len() + 1) as u32;
            }
            ptr::copy_nonoverlapping(s.as_ptr(), buf, s.len());
            buf.add(s.len()).write(0);
            if !file_part.is_null() {
                if s.ends_with('\\') {
                    file_part.write(ptr::null_mut());
                } else {
                    let off = s.rfind('\\').map_or(0, |i| i + 1);
                    file_part.write(buf.add(off));
                }
            }
            s.len() as u32
        })
    }
}

fn win32_get_full_path_w(
    name: *const u16,
    len: u32,
    buf: *mut u16,
    file_part: *mut *mut u16,
) -> u32 {
    unsafe {
        with_kernel_gs(|teb| {
            let Some(raw) = read_wide_string(name, 4096) else {
                win32_set_last_error_teb(teb, 87);
                return 0;
            };
            let cwd = get_current_dir();
            let Some(s) = resolve_full_win_path(&raw, &cwd) else {
                win32_set_last_error_teb(teb, 123);
                return 0;
            };
            let wide: Vec<u16> = s.encode_utf16().collect();
            if buf.is_null() || (len as usize) <= wide.len() {
                return (wide.len() + 1) as u32;
            }
            ptr::copy_nonoverlapping(wide.as_ptr(), buf, wide.len());
            buf.add(wide.len()).write(0);
            if !file_part.is_null() {
                if s.ends_with('\\') {
                    file_part.write(ptr::null_mut());
                } else {
                    let off = s
                        .rfind('\\')
                        .map_or(0, |i| s[..=i].encode_utf16().count());
                    file_part.write(buf.add(off));
                }
            }
            wide.len() as u32
        })
    }
}

fn win32_compare_string_w(
    _locale: u32,
    _flags: u32,
    s1: *const u16,
    c1: i32,
    s2: *const u16,
    c2: i32,
) -> i32 {
    unsafe {
        with_kernel_gs(|_| {
            let a = read_wide_counted(s1, c1);
            let b = read_wide_counted(s2, c2);
            match a.cmp(&b) {
                core::cmp::Ordering::Less => 1,
                core::cmp::Ordering::Equal => 2,
                core::cmp::Ordering::Greater => 3,
            }
        })
    }
}

fn win32_char_type(info: u32, ch: u16) -> u16 {
    match info {
        1 => {
            // CT_CTYPE1
            if ch > 0x7F {
                return if ch == 0xFFFF { 0 } else { 0x0200 };
            }
            let b = ch as u8;
            let mut flags = 0x0200u16; // C1_DEFINED
            if b.is_ascii_uppercase() {
                flags |= 0x0001 | 0x0100; // C1_UPPER | C1_ALPHA
            }
            if b.is_ascii_lowercase() {
                flags |= 0x0002 | 0x0100; // C1_LOWER | C1_ALPHA
            }
            if b.is_ascii_digit() {
                flags |= 0x0004; // C1_DIGIT
            }
            if matches!(b, b' ' | b'\t' | b'\n' | 0x0B | 0x0C | b'\r') {
                flags |= 0x0008; // C1_SPACE
            }
            if matches!(b, b' ' | b'\t') {
                flags |= 0x0040; // C1_BLANK
            }
            if b.is_ascii_punctuation() {
                flags |= 0x0010; // C1_PUNCT
            }
            if b.is_ascii_control() {
                flags |= 0x0020; // C1_CNTRL
            }
            if b.is_ascii_hexdigit() {
                flags |= 0x0080; // C1_XDIGIT
            }
            flags
        }
        2 => {
            // CT_CTYPE2
            if ch <= 0x7F {
                let b = ch as u8;
                if b.is_ascii_alphabetic() { 1 }
                else if b.is_ascii_digit() { 2 }
                else if b.is_ascii_whitespace() { 8 }
                else { 11 }
            } else {
                1
            }
        }
        4 => {
            // CT_CTYPE3
            if ch <= 0x7F && (ch as u8).is_ascii_alphabetic() { 0x8000 } else { 0 }
        }
        _ => 0,
    }
}

fn win32_get_string_type_w(info: u32, src: *const u16, count: i32, out: *mut u16) -> i32 {
    if src.is_null() || out.is_null() || count == 0 {
        return 0;
    }
    let len = unsafe {
        if count < 0 {
            let mut n = 0usize;
            while n < 65536 {
                let ch = *src.add(n);
                *out.add(n) = win32_char_type(info, ch);
                n += 1;
                if ch == 0 {
                    break;
                }
            }
            n
        } else {
            let n = (count as usize).min(65536);
            for i in 0..n {
                *out.add(i) = win32_char_type(info, *src.add(i));
            }
            n
        }
    };
    i32::from(len > 0)
}

fn win32_heap_create(_opts: u32, _init: usize, _max: usize) -> u64 {
    PROCESS_HEAP_HANDLE
}

// --- M2 user32 / gdi32 thunks ---
fn win32_register_class_a(wc: *const u8) -> u16 {
    unsafe {
        with_kernel_gs(|_| {
            if wc.is_null() {
                cp2077::error(87);
                return 0;
            }
            let style = (wc as *const u32).read();
            let wnd_proc = (wc.add(0x08) as *const u64).read();
            let instance = (wc.add(0x18) as *const u64).read();
            let name_ptr = (wc.add(0x40) as *const *const u8).read();
            let Some(name) = read_ansi_string(name_ptr, 256) else {
                cp2077::error(87);
                return 0;
            };
            cp2077::register_class(&name, wnd_proc, instance, style)
        })
    }
}

fn win32_register_class_w(wc: *const u8) -> u16 {
    unsafe {
        with_kernel_gs(|_| {
            if wc.is_null() {
                cp2077::error(87);
                return 0;
            }
            let style = (wc as *const u32).read();
            let wnd_proc = (wc.add(0x08) as *const u64).read();
            let instance = (wc.add(0x18) as *const u64).read();
            let name_ptr = (wc.add(0x40) as *const *const u16).read();
            let Some(name) = read_wide_string(name_ptr, 256) else {
                cp2077::error(87);
                return 0;
            };
            cp2077::register_class(&name, wnd_proc, instance, style)
        })
    }
}

fn win32_register_class_ex_a(wc: *const u8) -> u16 {
    unsafe {
        with_kernel_gs(|_| {
            if wc.is_null() {
                cp2077::error(87);
                return 0;
            }
            let style = (wc.add(0x04) as *const u32).read();
            let wnd_proc = (wc.add(0x08) as *const u64).read();
            let instance = (wc.add(0x18) as *const u64).read();
            let name_ptr = (wc.add(0x40) as *const *const u8).read();
            let Some(name) = read_ansi_string(name_ptr, 256) else {
                cp2077::error(87);
                return 0;
            };
            cp2077::register_class(&name, wnd_proc, instance, style)
        })
    }
}

fn win32_register_class_ex_w(wc: *const u8) -> u16 {
    unsafe {
        with_kernel_gs(|_| {
            if wc.is_null() {
                cp2077::error(87);
                return 0;
            }
            let style = (wc.add(0x04) as *const u32).read();
            let wnd_proc = (wc.add(0x08) as *const u64).read();
            let instance = (wc.add(0x18) as *const u64).read();
            let name_ptr = (wc.add(0x40) as *const *const u16).read();
            let Some(name) = read_wide_string(name_ptr, 256) else {
                cp2077::error(87);
                return 0;
            };
            cp2077::register_class(&name, wnd_proc, instance, style)
        })
    }
}

fn win32_create_window_ex_a(
    ex_style: u32,
    class_arg: u64,
    title_ptr: *const u8,
    style: u32,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    parent: u64,
    menu: u64,
    instance: u64,
    param: u64,
) -> u64 {
    unsafe {
        with_kernel_gs(|teb| {
            let class_name = if class_arg >= 0x10000 {
                read_ansi_string(class_arg as *const u8, 256)
            } else {
                None
            };
            let title = read_ansi_string(title_ptr, 256).unwrap_or_default();
            create_win32_window_common(
                ex_style,
                class_arg,
                class_name.as_deref(),
                &title,
                title_ptr as u64,
                style,
                x,
                y,
                width,
                height,
                current_win64_tid(teb),
                teb,
                parent,
                menu,
                instance,
                param,
            )
        })
    }
}

fn win32_create_window_ex_w(
    ex_style: u32,
    class_arg: u64,
    title_ptr: *const u16,
    style: u32,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    parent: u64,
    menu: u64,
    instance: u64,
    param: u64,
) -> u64 {
    unsafe {
        with_kernel_gs(|teb| {
            let class_name = if class_arg >= 0x10000 {
                read_wide_string(class_arg as *const u16, 256)
            } else {
                None
            };
            let title = read_wide_string(title_ptr, 256).unwrap_or_default();
            create_win32_window_common(
                ex_style,
                class_arg,
                class_name.as_deref(),
                &title,
                title_ptr as u64,
                style,
                x,
                y,
                width,
                height,
                current_win64_tid(teb),
                teb,
                parent,
                menu,
                instance,
                param,
            )
        })
    }
}

fn win32_destroy_window(hwnd: u64) -> i32 {
    crate::win64_extended::kernel(|_| i32::from(remove_window(hwnd)))
}

fn win32_show_window(hwnd: u64, cmd: i32) -> i32 {
    crate::win64_extended::kernel(|teb| {
        let visible = cmd != 0;
        let (old, id, activated) = {
            let mut guard = ACTIVE.lock();
            let Some(p) = guard.as_mut() else { return 0 };
            let Some(w) = p.windows.get_mut(hwnd) else { return 0 };
            let id = root_native(hwnd);
            let activate = visible && id != 0 && !matches!(cmd, 4 | 7 | 8);
            if !core_api::ww_set_visible(hwnd, visible, activate) { return 0; }
            let old = w.set_visible(visible);
            if activate && old != visible {
                let focus = p.windows.keyboard_target(hwnd);
                let _ = p.windows.post_message(WinMsg {
                    hwnd,
                    message: WM_ACTIVATEAPP,
                    wparam: 1,
                    ..WinMsg::default()
                });
                let _ = p.windows.post_message(WinMsg {
                    hwnd,
                    message: WM_ACTIVATE,
                    wparam: 1,
                    ..WinMsg::default()
                });
                let _ = p.windows.post_message(WinMsg {
                    hwnd: focus,
                    message: WM_SETFOCUS,
                    ..WinMsg::default()
                });
            }
            (old, id, activate && old != visible)
        };
        if activated {
            win32_msg_wake();
        }
        if old != visible {
            if id != 0 { sync_window_presentation(hwnd, id, true); }
            sync_subsurfaces_for(hwnd);
            window_changed(teb, hwnd, true, false, visible);
        }
        i32::from(old)
    })
}

fn win32_def_window_proc(hwnd: u64, msg: u32, wparam: u64, lparam: u64) -> i64 {
    use aluminos_win64::window::{HTCAPTION, HTCLIENT, SC_MOVE, WM_NCCALCSIZE, WM_NCHITTEST, WM_NCLBUTTONDOWN, WM_SYSCOMMAND};
    if msg == WM_NCCREATE {
        return 1;
    }
    if msg == WM_NCCALCSIZE && lparam != 0 {
        crate::win64_extended::kernel(|_| {
            let frame = ACTIVE
                .lock()
                .as_ref()
                .and_then(|p| p.windows.get(hwnd).map(|w| w.default_frame(96)));
            if let (Some(frame), Some(mut r)) = (frame, crate::win64_extended::get::<WinRect>(lparam)) {
                r.left = r.left.saturating_sub(frame.left);
                r.top = r.top.saturating_sub(frame.top);
                r.right = r.right.saturating_sub(frame.right);
                r.bottom = r.bottom.saturating_sub(frame.bottom);
                crate::win64_extended::put(lparam, r);
            }
        });
        return 0;
    }
    if msg == WM_NCHITTEST {
        return HTCLIENT;
    }
    if (msg == WM_NCLBUTTONDOWN && wparam == HTCAPTION as u64)
        || (msg == WM_SYSCOMMAND && (wparam & 0xFFF0) == SC_MOVE)
    {
        crate::win64_extended::kernel(|_| {
            let nid = ACTIVE
                .lock()
                .as_ref()
                .and_then(|p| p.windows.get(hwnd).map(|_| root_native(hwnd)))
                .unwrap_or(0);
            if nid != 0 {
                crate::native_application::begin_window_move(nid);
            }
        });
        return 0;
    }
    if msg == aluminos_win64::window::WM_PAINT {
        crate::win64_extended::kernel(|_| cp2077::validate(hwnd, None));
    }
    if msg == WM_CLOSE {
        win32_destroy_window(hwnd);
    }
    0
}

fn win32_peek_message(
    out_msg: *mut WinMsg,
    hwnd_filter: u64,
    min: u32,
    max: u32,
    remove: u32,
) -> i32 {
    ensure_user_queue();
    if worker_exiting(current_win64_tid(current_teb_raw())) {
        win32_exit_thread(0);
    }
    if !WIN32_HAS_MESSAGES.load(Ordering::Acquire)
        && !crate::desktop_window::has_pending_input()
        && !crate::win64_user_gdi_ext::has_active_timers()
    {
        return 0;
    }
    crate::win64_extended::kernel(|teb| {
        trace_pump(|a| a.polls += 1);
        let caller_tid = if teb != 0 {
            crate::win64_extended::get::<u64>(teb + 72).unwrap_or(0)
        } else {
            0
        };
        drain_native_input();
        let msg = ACTIVE
            .lock()
            .as_mut()
            .and_then(|p| {
                let m = p
                    .windows
                    .peek_message_for_thread(caller_tid, hwnd_filter, min, max, remove);
                if p.windows.is_message_queue_empty() {
                    WIN32_HAS_MESSAGES.store(false, Ordering::Release);
                }
                m
            })
            .or_else(|| cp2077::peek_synthesized_timer(caller_tid, hwnd_filter, min, max, (remove & 1) != 0));
        if let Some(m) = msg {
            if !out_msg.is_null() {
                crate::win64_extended::put(out_msg as u64, scale_msg_to_thread(m, teb));
            }
            1
        } else {
            0
        }
    })
}

fn win32_get_message(out_msg: *mut WinMsg, hwnd_filter: u64, min: u32, max: u32) -> i32 {
    ensure_user_queue();
    if worker_exiting(current_win64_tid(current_teb_raw())) {
        win32_exit_thread(0);
    }
    let res = crate::win64_extended::kernel(|teb| {
        trace_pump(|a| a.waits += 1);
        let caller_tid = if teb != 0 {
            crate::win64_extended::get::<u64>(teb + 72).unwrap_or(0)
        } else {
            0
        };
        loop {
            let observed = WIN32_MSG_EPOCH.load(Ordering::Acquire);
            drain_native_input();
            let msg = ACTIVE
                .lock()
                .as_mut()
                .and_then(|p| {
                    let m = p
                        .windows
                        .peek_message_for_thread(caller_tid, hwnd_filter, min, max, 1);
                    if p.windows.is_message_queue_empty() {
                        WIN32_HAS_MESSAGES.store(false, Ordering::Release);
                    }
                    m
                })
                .or_else(|| cp2077::peek_synthesized_timer(caller_tid, hwnd_filter, min, max, true));
            if let Some(m) = msg {
                if !out_msg.is_null() {
                    crate::win64_extended::put(out_msg as u64, scale_msg_to_thread(m, teb));
                }
                return Some(if m.message == aluminos_win64::window::WM_QUIT {
                    0
                } else {
                    1
                });
            }
            if worker_exiting(caller_tid) {
                return None;
            }
            let tok = WIN32_MSG_WAIT.try_call_once(aluminos_scheduler::WaitToken::new).ok();
            let deadline = HOST_ENV
                .get()
                .map(|e| Host::now_ns(e.host).saturating_add(4_000_000));
            if let (Some(tok), Ok(home)) = (tok, crate::browser_smp::homes().current()) {
                let _trace = crate::browser_guest::wait_tracing::enter_wait("win64",
                    caller_tid,
                    core::panic::Location::caller(),
                );
                let _ = home.wait(tok, deadline, &mut || {
                    !worker_exiting(caller_tid)
                        && WIN32_MSG_EPOCH.load(Ordering::Acquire) == observed
                        && !crate::desktop_window::has_pending_input()
                });
            } else if let Ok(home) = crate::browser_smp::homes().current() {
                home.yield_now();
            } else {
                core::hint::spin_loop();
            }
        }
    });
    res.unwrap_or_else(|| win32_exit_thread(0))
}

fn win32_dispatch_message(msg_ptr: *const WinMsg) -> i64 {
    unsafe {
        with_kernel_gs(|teb_va| {
            if msg_ptr.is_null() {
                return 0;
            }
            let msg = msg_ptr.read();
            trace_pump(|a| {
                a.dispatched += 1;
                a.last = msg.message;
                a.target = msg.hwnd;
                a.callback = if msg.message == 0x0113 { msg.lparam } else { 0 };
            });
            if msg.message == 0x0113 && msg.lparam != 0 {
                // WM_TIMER with TIMERPROC callback.
                let tick = HOST_ENV
                    .get()
                    .map(|e| Host::now_ns(e.host) / 1_000_000)
                    .unwrap_or(0);
                return call_win64_callback(
                    msg.lparam,
                    msg.hwnd,
                    u64::from(msg.message),
                    msg.wparam,
                    tick,
                    teb_va,
                ) as i64;
            }
            let (wnd_proc, csd_drag) = {
                let guard = ACTIVE.lock();
                let Some(p) = guard.as_ref() else { return 0 };
                let proc = p.windows.get(msg.hwnd).map(|w| w.wnd_proc).unwrap_or(0);
                let drag = if msg.message == WM_LBUTTONDOWN {
                    let mut cur = msg.hwnd;
                    let mut found = None;
                    while cur != 0 {
                        let Some(w) = p.windows.get(cur) else { break };
                        let native = root_native(cur);
                        if native != 0 {
                            if w.uses_client_decorations() && w.wnd_proc != 0 {
                                found = Some((cur, w.wnd_proc, native));
                            }
                            break;
                        }
                        cur = core_api::ww_info(cur).parent;
                    }
                    found
                } else {
                    None
                };
                (proc, drag)
            };
            if let Some((top_hwnd, top_proc, native_id)) = csd_drag {
                let screen_lp = ((msg.pt.y as u16 as u64) << 16) | (msg.pt.x as u16 as u64);
                let hit = call_wndproc(
                    top_proc,
                    top_hwnd,
                    aluminos_win64::window::WM_NCHITTEST,
                    0,
                    screen_lp,
                    teb_va,
                ) as i64;
                if cp2077::wndproc(top_hwnd) != top_proc || cp2077::wndproc(msg.hwnd) != wnd_proc { return 0; }
                if hit == aluminos_win64::window::HTCAPTION {
                    WIN64_INPUT_LBTN_HTCAP.fetch_add(1, Ordering::Relaxed);
                    crate::native_application::begin_window_move(native_id);
                    return call_wndproc(
                        top_proc,
                        top_hwnd,
                        aluminos_win64::window::WM_NCLBUTTONDOWN,
                        aluminos_win64::window::HTCAPTION as u64,
                        screen_lp,
                        teb_va,
                    ) as i64;
                }
            }
            if msg.message == WM_LBUTTONDOWN {
                WIN64_INPUT_LBTN_DISP.fetch_add(1, Ordering::Relaxed);
            }
            if wnd_proc != 0 {
                call_wndproc(
                    wnd_proc,
                    msg.hwnd,
                    msg.message,
                    msg.wparam,
                    msg.lparam,
                    teb_va,
                ) as i64
            } else {
                0
            }
        })
    }
}

fn win32_post_quit_message(code: i32) {
    ensure_user_queue();
    crate::win64_extended::kernel(|teb| {
        let caller_tid = if teb != 0 {
            crate::win64_extended::get::<u64>(teb + 72).unwrap_or(0)
        } else {
            0
        };
        {
            let mut active = ACTIVE.lock();
            let Some(p) = active.as_mut() else { return };
            let msg = WinMsg { message: aluminos_win64::window::WM_QUIT, wparam: code as u64, ..WinMsg::default() };
            match p.windows.post(caller_tid, msg) {
                Ok(()) => {}
                Err(1816) => {
                    // PostQuitMessage cannot fail even when the ordinary FIFO is full.
                    p.windows.quit.insert(caller_tid, code);
                    *p.windows.unseen.entry(caller_tid).or_default() |= 0x108;
                }
                Err(_) => return,
            }
        }
        win32_msg_wake();
    });
}

fn win32_post_message(hwnd: u64, message: u32, wparam: u64, lparam: u64) -> i32 {
    ensure_user_queue();
    crate::win64_extended::kernel(|teb| {
        trace_pump(|a| a.sent += 1);
        let caller_tid = if teb != 0 {
            crate::win64_extended::get::<u64>(teb + 72).unwrap_or(0)
        } else {
            0
        };
        if let Some(p) = ACTIVE.lock().as_mut() {
            let msg = WinMsg {
                hwnd,
                message,
                wparam,
                lparam,
                ..WinMsg::default()
            };
            let tid = if hwnd == 0 { caller_tid } else { core_api::ww_info(hwnd).tid };
            if tid == 0 { win32_set_last_error_teb(teb, 1400); return 0; }
            if let Err(error) = p.windows.post(tid, msg) {
                win32_set_last_error_teb(teb, error);
                return 0;
            }
        } else {
            return 0;
        }
        win32_msg_wake();
        1
    })
}

fn win32_get_client_rect(hwnd:u64, out:u64) -> i32 {
    if hwnd == DESKTOP_WINDOW { return win32_get_window_rect(hwnd, out); }
    crate::win64_extended::kernel(|teb| {
        let rect = ACTIVE.lock().as_ref().and_then(|p| p.windows.get(hwnd).map(|w| w.client_rect()));
        i32::from(rect.is_some_and(|r| crate::win64_extended::put(out, scale_rect_to_thread(r, teb))))
    })
}

fn win32_get_window_rect(hwnd:u64,out:u64)->i32 {
    crate::win64_extended::kernel(|teb| {
        let rect = if hwnd == DESKTOP_WINDOW {
            let (w, h) = physical_output_size();
            Some(WinRect { left: 0, top: 0, right: w as i32, bottom: h as i32 })
        } else {
            ACTIVE.lock().as_ref().and_then(|p|p.windows.screen_rect(hwnd))
        };
        i32::from(rect.is_some_and(|r| crate::win64_extended::put(out, scale_rect_to_thread(r, teb))))
    })
}

fn win32_client_to_screen(hwnd:u64,ptr:u64)->i32 {
    crate::win64_extended::kernel(|_|i32::from(cp2077::translate(hwnd,0,ptr,1).is_some()))
}
fn win32_screen_to_client(hwnd:u64,ptr:u64)->i32 {
    crate::win64_extended::kernel(|_|i32::from(cp2077::translate(0,hwnd,ptr,1).is_some()))
}

fn win32_adjust_window_rect(rect:u64,style:u32,menu:i32)->i32 {
    win32_adjust_window_rect_for_dpi(rect,style,menu,0,96)
}
fn win32_adjust_window_rect_ex(rect:u64,style:u32,menu:i32,ex:u32)->i32 {
    win32_adjust_window_rect_for_dpi(rect,style,menu,ex,96)
}
fn win32_adjust_window_rect_for_dpi(rect:u64,style:u32,menu:i32,ex:u32,dpi:u32)->i32 {
    let Some(result)=crate::win64_extended::get::<WinRect>(rect)
        .and_then(|r|aluminos_win64::window::adjust_rect(r,style,menu!=0,ex,dpi)) else {
        win32_set_last_error(87);
        return 0;
    };
    i32::from(crate::win64_extended::put(rect,result))
}

fn win32_set_window_text_a(hwnd: u64, title: *const u8) -> i32 {
    unsafe {
        with_kernel_gs(|_| {
            let Some(s) = read_ansi_string(title, 256) else {
                return 0;
            };
            set_window_title_common(hwnd, s)
        })
    }
}

fn win32_set_window_text_w(hwnd: u64, title: *const u16) -> i32 {
    unsafe {
        with_kernel_gs(|_| {
            let Some(s) = read_wide_string(title, 256) else {
                return 0;
            };
            set_window_title_common(hwnd, s)
        })
    }
}

fn win32_get_window_long_ptr(hwnd: u64, index: i32) -> i64 {
    unsafe {
        with_kernel_gs(|_| {
            let guard = ACTIVE.lock();
            let Some(w) = guard.as_ref().and_then(|p| p.windows.get(hwnd)) else {
                return 0;
            };
            match index {
                -4 => w.wnd_proc as i64,
                -8 => guard.as_ref().and_then(|p| p.windows.parent_or_owner(hwnd)).unwrap_or(0) as i64,
                -16 => i64::from(w.style),
                -20 => i64::from(w.ex_style),
                -21 => w.user_data as i64,
                _ => 0,
            }
        })
    }
}

fn win32_set_window_long_ptr(hwnd: u64, index: i32, value: i64) -> i64 {
    unsafe {
        with_kernel_gs(|_| {
            let (prev, presentation) = {
                let mut guard = ACTIVE.lock();
                let Some(p) = guard.as_mut() else { return 0 };
                if index == -8 {
                    let owner = value as u64;
                    if core_api::ww_info(hwnd).parent != 0 || !p.windows.valid_link(hwnd, owner)
                        || matches!(owner, DESKTOP_WINDOW | HWND_MESSAGE) { return 0; }
                    return p.windows.get_mut(hwnd).map_or(0, |w| core::mem::replace(&mut w.parent, owner) as i64);
                }
                let Some(w) = p.windows.get_mut(hwnd) else { return 0 };
                match index {
                    -4 => (core::mem::replace(&mut w.wnd_proc, value as u64) as i64, None),
                    -16 => {
                        let new_style = value as u32;
                        let old = core::mem::replace(&mut w.style, new_style);
                        publish_bounds(w);
                        if (old ^ new_style) & 0x1000_0000 != 0 { core_api::ww_set_visible(hwnd, w.visible(), false); }
                        let update = (old != new_style)
                            .then_some((root_native(hwnd), (old ^ new_style) & 0x1000_0000 != 0));
                        (i64::from(old), update)
                    }
                    -20 => {
                        let old = core::mem::replace(&mut w.ex_style, value as u32);
                        publish_bounds(w);
                        (i64::from(old), Some((root_native(hwnd), false)))
                    }
                    -21 => (core::mem::replace(&mut w.user_data, value as u64) as i64, None),
                    _ => (0, None),
                }
            };
            if let Some((native_id, changed)) = presentation {
                if changed { win32_msg_wake(); }
                if native_id != 0 {
                    sync_window_presentation(hwnd, native_id, changed);
                }
                if changed {
                    sync_subsurfaces_for(hwnd);
                }
            }
            prev
        })
    }
}

fn win32_get_system_metrics(index:i32)->i32 {
    crate::win64_extended::kernel(|teb| aluminos_win64::window::metric(index, 96, thread_output_size(teb)))
}

fn win32_get_cursor_pos(out: *mut WinPoint) -> i32 {
    WIN64_INPUT_CURSOR_CALLS.fetch_add(1, Ordering::Relaxed);
    unsafe {
        with_kernel_gs(|teb| {
            if out.is_null() {
                return 0;
            }
            let pt = ACTIVE
                .lock()
                .as_ref()
                .map_or(WinPoint::default(), |p| p.windows.input.cursor_pos);
            out.write(WinPoint {
                x: scale_physical_to_thread(pt.x, teb),
                y: scale_physical_to_thread(pt.y, teb),
            });
            1
        })
    }
}

fn win32_set_cursor_pos(x: i32, y: i32) -> i32 {
    unsafe {
        with_kernel_gs(|teb| {
            if let Some(p) = ACTIVE.lock().as_mut() {
                p.windows.input.cursor_pos = WinPoint {
                    x: scale_thread_to_physical(x, teb),
                    y: scale_thread_to_physical(y, teb),
                };
            }
            1
        })
    }
}

fn win32_translate_message(msg_ptr: u64) -> i32 {
    crate::win64_extended::kernel(|_| {
        let Some(msg) = crate::win64_extended::get::<WinMsg>(msg_ptr) else {
            return 0;
        };
        if msg.message != WM_KEYDOWN {
            return 0;
        }
        let vk = (msg.wparam & 0xFF) as u8;
        let mut guard = ACTIVE.lock();
        let Some(p) = guard.as_mut() else {
            return 0;
        };
        let shift = p.windows.input.is_key_down(0x10);
        let caps = p.windows.input.is_key_toggled(0x14);
        let Some(ch) = vk_to_unicode_char(vk, shift, caps) else {
            return 0;
        };
        let posted = p.windows.post_message(WinMsg {
            hwnd: msg.hwnd,
            message: WM_CHAR,
            wparam: u64::from(ch),
            lparam: msg.lparam,
            time: msg.time,
            pt: msg.pt,
            ..WinMsg::default()
        });
        drop(guard);
        if posted { win32_msg_wake(); }
        i32::from(posted)
    })
}

fn win32_clip_cursor(rect_ptr: u64) -> i32 {
    crate::win64_extended::kernel(|_| {
        // Only treat a tiny lock rectangle (e.g. 1x1 FPS mouse lock) as
        // relative-pointer capture. Full-window CursorLockMode.Confined rects
        // keep absolute cursor positioning so UI hover/clicks work normally.
        let enable = if rect_ptr == 0 {
            false
        } else if let Some(r) = crate::win64_extended::get::<WinRect>(rect_ptr) {
            let w = r.right.saturating_sub(r.left).abs();
            let h = r.bottom.saturating_sub(r.top).abs();
            w <= 4 && h <= 4
        } else {
            false
        };
        let native_id = {
            let mut guard = ACTIVE.lock();
            let Some(p) = guard.as_mut() else { return 0 };
            p.windows.input.relative_mouse = enable;
            let input = core_api::ww_input();
            let hwnd = if input.foreground != 0 { input.foreground } else { input.focus };
            p.windows.presentation_id(hwnd).or_else(|| p.windows.top_level()
                .map(root_native).find(|&id| id != 0)).unwrap_or(0)
        };
        if native_id != 0 {
            // SAFETY: native_id is a live desktop window owned by this process.
            let _ = unsafe { aluminos_window_v1_relative(native_id, i32::from(enable)) };
        }
        1
    })
}

fn win32_register_raw_input_devices(devices_ptr: u64, count: u32, cb_size: u32) -> i32 {
    crate::win64_extended::kernel(|_| {
        if devices_ptr == 0 || cb_size < 16 || count > 64 {
            return 0;
        }
        WIN64_INPUT_REG_CALLS.fetch_add(1, Ordering::Relaxed);
        let mut posted = false;
        {
            let mut guard = ACTIVE.lock();
            let Some(p) = guard.as_mut() else { return 0 };
            let stride = u64::from(cb_size);
            let default_hwnd = {
                let wi = core_api::ww_input();
                if wi.foreground != 0 {
                    wi.foreground
                } else {
                    p.windows.top_level().next().unwrap_or(0)
                }
            };
            for i in 0..u64::from(count) {
                let base = devices_ptr.wrapping_add(i * stride);
                let Some(usage_page) = crate::win64_extended::get::<u16>(base) else {
                    return 0;
                };
                let Some(usage) = crate::win64_extended::get::<u16>(base + 2) else {
                    return 0;
                };
                let Some(flags) = crate::win64_extended::get::<u32>(base + 4) else {
                    return 0;
                };
                let Some(hwnd_target) = crate::win64_extended::get::<u64>(base + 8) else {
                    return 0;
                };
                WIN64_INPUT_REG_FLAGS.store(flags, Ordering::Relaxed);
                let enable = (flags & RIDEV_REMOVE) == 0;
                let notify = enable && (flags & RIDEV_DEVNOTIFY) != 0;
                let target = if hwnd_target != 0 { hwnd_target } else { default_hwnd };
                if usage_page == 1 && usage == 2 {
                    p.windows.input.raw_mouse_enabled = enable;
                    p.windows.input.raw_mouse_target = if enable { hwnd_target } else { 0 };
                    if notify && target != 0 {
                        posted |= p.windows.post_message(WinMsg {
                            hwnd: target,
                            message: WM_INPUT_DEVICE_CHANGE,
                            wparam: GIDC_ARRIVAL,
                            lparam: 0x1001,
                            ..WinMsg::default()
                        });
                    }
                } else if usage_page == 1 && usage == 6 {
                    p.windows.input.raw_keyboard_enabled = enable;
                    p.windows.input.raw_keyboard_target = if enable { hwnd_target } else { 0 };
                    if notify && target != 0 {
                        posted |= p.windows.post_message(WinMsg {
                            hwnd: target,
                            message: WM_INPUT_DEVICE_CHANGE,
                            wparam: GIDC_ARRIVAL,
                            lparam: 0x1002,
                            ..WinMsg::default()
                        });
                    }
                }
            }
        }
        if posted {
            win32_msg_wake();
        }
        1
    })
}

fn win32_get_raw_input_data(
    h_raw_input: u64,
    ui_command: u32,
    p_data: u64,
    pcb_size: u64,
    cb_size_header: u32,
) -> u32 {
    WIN64_INPUT_RAW_DATA_CALLS.fetch_add(1, Ordering::Relaxed);
    crate::win64_extended::kernel(|_| {
        if pcb_size == 0 || cb_size_header != 24 {
            return u32::MAX;
        }
        let header_only = match ui_command {
            RID_INPUT => false,
            RID_HEADER => true,
            _ => return u32::MAX,
        };
        let pkt = {
            let guard = ACTIVE.lock();
            let Some(p) = guard.as_ref() else {
                return u32::MAX;
            };
            let Some(pkt) = p.windows.input.get_raw_input(h_raw_input) else {
                return u32::MAX;
            };
            pkt
        };
        let (bytes, needed) = pkt.encode(header_only);
        if p_data == 0 {
            crate::win64_extended::put(pcb_size, needed as u32);
            return 0;
        }
        let cap = crate::win64_extended::get::<u32>(pcb_size).unwrap_or(0) as usize;
        if cap < needed {
            crate::win64_extended::put(pcb_size, needed as u32);
            return u32::MAX;
        }
        if !crate::win64_extended::copy(p_data, &bytes[..needed]) {
            return u32::MAX;
        }
        crate::win64_extended::put(pcb_size, needed as u32);
        needed as u32
    })
}

fn win32_get_top_window(parent: u64) -> u64 {
    crate::win64_extended::kernel(|_| cp2077::find_window(parent, 0, 0, 0, true))
}

fn win32_set_active_window(hwnd: u64) -> u64 {
    crate::win64_extended::kernel(|_| {
        let _guard = ACTIVE.lock();
        let old = core_api::ww_input().foreground;
        if core_api::ww_set_foreground(hwnd) { old } else { 0 }
    })
}

fn win32_get_foreground_window() -> u64 {
    crate::win64_extended::kernel(|_| ACTIVE.lock().as_ref().map_or(0, |_| core_api::ww_input().foreground))
}

fn win32_get_focus() -> u64 {
    crate::win64_extended::kernel(|_| ACTIVE.lock().as_ref().map_or(0, |_| core_api::ww_input().focus))
}

fn win32_set_capture(hwnd: u64) -> u64 {
    crate::win64_extended::kernel(|_| {
        let _guard = ACTIVE.lock();
        let old = core_api::ww_input().capture;
        if core_api::ww_set_capture(hwnd) { old } else { 0 }
    })
}

fn win32_release_capture() -> i32 {
    win32_set_capture(0);
    1
}

fn win32_set_focus(hwnd: u64) -> u64 {
    crate::win64_extended::kernel(|_| {
        let _guard = ACTIVE.lock();
        let old = core_api::ww_input().focus;
        if core_api::ww_set_focus(hwnd) { old } else { 0 }
    })
}

fn win32_get_key_state(vk: i32) -> i16 {
    unsafe {
        with_kernel_gs(|_| {
            let Ok(code) = u8::try_from(vk) else { return 0 };
            let down = ACTIVE
                .lock()
                .as_ref()
                .is_some_and(|p| p.windows.input.is_key_down(code));
            if down { -32768i16 } else { 0 }
        })
    }
}

fn win32_get_device_caps(_hdc: u64, index: i32) -> i32 {
    unsafe {
        with_kernel_gs(|_| {
            let (w, h) = primary_output_size();
            match index {
                8 => w as i32,   // HORZRES
                10 => h as i32,  // VERTRES
                12 => 32,        // BITSPIXEL
                88 | 90 => effective_process_dpi() as i32, // LOGPIXELSX / LOGPIXELSY
                116 => 60,       // VREFRESH
                _ => 0,
            }
        })
    }
}

fn win32_no_factory(iid: u64, out: u64) -> u32 {
    if !crate::win64_extended::put(out, 0u64) || iid == 0 {
        return 0x80070057;
    }
    DXGI_ERROR_UNSUPPORTED
}

fn win32_no_factory2(_flags: u32, iid: u64, out: u64) -> u32 {
    win32_no_factory(iid, out)
}

fn win32_no_device(
    _adapter: u64, _driver: u32, _software: u64, _flags: u32,
    _levels: u64, _count: u32, _version: u32,
    device: u64, level: u64, context: u64,
) -> u32 {
    crate::win64_extended::put(device, 0u64);
    crate::win64_extended::put(level, 0u32);
    crate::win64_extended::put(context, 0u64);
    DXGI_ERROR_UNSUPPORTED
}

fn win32_no_swap_chain(
    adapter: u64, driver: u32, software: u64, flags: u32,
    levels: u64, count: u32, version: u32, _desc: u64, chain: u64,
    device: u64, level: u64, context: u64,
) -> u32 {
    crate::win64_extended::put(chain, 0u64);
    win32_no_device(adapter, driver, software, flags, levels, count, version, device, level, context)
}

// --- M2 vulkan-1.dll direct pass-through thunks ---
fn win32_vk_get_instance_proc_addr(instance: *mut c_void, name: *const c_char) -> u64 {
    unsafe {
        with_kernel_gs(|_| {
            let Some(sym) = read_ansi_string(name.cast(), 256) else {
                return 0;
            };
            resolve_vulkan_proc(instance, &sym).unwrap_or(0)
        })
    }
}

fn win32_vk_get_device_proc_addr(device: *mut c_void, name: *const c_char) -> u64 {
    unsafe {
        with_kernel_gs(|_| {
            let Some(sym) = read_ansi_string(name.cast(), 256) else {
                return 0;
            };
            if let Some(special) = classify_vulkan_proc(&sym) {
                return special_vulkan_addr(special);
            }
            if !ensure_desktop_started() {
                return 0;
            }
            let instance = ACTIVE
                .lock()
                .as_ref()
                .map_or(0, |p| p.last_vk_instance) as *mut c_void;
            let Some(raw_gdpa) =
                aluminos_window_v1_vulkan_proc(instance, c"vkGetDeviceProcAddr".as_ptr())
            else {
                return 0;
            };
            let native_gdpa: unsafe extern "C" fn(*mut c_void, *const c_char) -> *const c_void =
                core::mem::transmute(raw_gdpa);
            let mut c_name = Vec::with_capacity(sym.len() + 1);
            c_name.extend_from_slice(sym.as_bytes());
            c_name.push(0);
            let native = native_gdpa(device, c_name.as_ptr().cast()) as u64;
            if native == 0 {
                return 0;
            }
            alloc_sysv_int_thunk(native, vulkan_int_arity(&sym)).unwrap_or(0)
        })
    }
}

fn win32_vk_no_layers(count:u64, _properties:u64) -> i32 {
    if count==0 || !crate::win64_extended::put(count,0u32) {return -3;}
    0
}

fn win32_vk_loader_version(out:u64) -> i32 {
    if out==0 || !crate::win64_extended::put(out,1u32<<22) {return -3;}
    0
}

fn win32_vk_enum_instance_exts(
    layer_name: *const c_char,
    p_count: *mut u32,
    p_props: *mut VkExtensionProperties,
) -> i32 {
    unsafe {
        with_kernel_gs(|_| {
            if p_count.is_null() { return -3; }
            if crate::desktop_window::software_output() {
                if !layer_name.is_null() { return -6; }
                p_count.write(0);
                return 0;
            }
            if !ensure_desktop_started() {
                return -3; // VK_ERROR_INITIALIZATION_FAILED
            }
            let Some(raw_fn) = aluminos_window_v1_vulkan_proc(
                ptr::null_mut(),
                c"vkEnumerateInstanceExtensionProperties".as_ptr(),
            ) else {
                return -3;
            };
            let native: unsafe extern "C" fn(
                *const c_char,
                *mut u32,
                *mut VkExtensionProperties,
            ) -> i32 = core::mem::transmute(raw_fn);
            if !layer_name.is_null() {
                return native(layer_name, p_count, p_props);
            }
            let mut native_count = 0u32;
            let rc = native(ptr::null(), &mut native_count, ptr::null_mut());
            if rc != 0 {
                return rc;
            }
            let mut all: Vec<VkExtensionProperties> = (0..native_count)
                .map(|_| make_extension_properties("", 0))
                .collect();
            if native_count > 0 {
                let rc2 = native(ptr::null(), &mut native_count, all.as_mut_ptr());
                if rc2 != 0 && rc2 != 5 {
                    return rc2;
                }
                all.truncate(native_count as usize);
            }
            let has_win32 = all.iter().any(|e| {
                let end = e.extension_name.iter().position(|&b| b == 0).unwrap_or(256);
                &e.extension_name[..end] == VK_KHR_WIN32_SURFACE_NAME.as_bytes()
            });
            if !has_win32 {
                all.push(make_extension_properties(VK_KHR_WIN32_SURFACE_NAME, 6));
            }
            if p_props.is_null() {
                p_count.write(all.len() as u32);
                return 0;
            }
            let cap = p_count.read() as usize;
            let copy_len = cap.min(all.len());
            ptr::copy_nonoverlapping(all.as_ptr(), p_props, copy_len);
            p_count.write(copy_len as u32);
            if cap < all.len() { 5 } else { 0 }
        })
    }
}

fn win32_vk_create_instance(
    info_ptr: *const VkInstanceCreateInfoRaw,
    _allocator: *const c_void,
    p_instance: *mut *mut c_void,
) -> i32 {
    unsafe {
        with_kernel_gs(|_| {
            if crate::desktop_window::software_output() {return -9;} // VK_ERROR_INCOMPATIBLE_DRIVER
            if info_ptr.is_null() || p_instance.is_null() || !ensure_desktop_started() {
                return -3;
            }
            if let Some((existing, refs)) = ACTIVE.lock().as_mut().and_then(|p| {
                if p.last_vk_instance != 0 {
                    p.vk_instance_refs = p.vk_instance_refs.saturating_add(1);
                    Some((p.last_vk_instance, p.vk_instance_refs))
                } else {
                    None
                }
            }) {
                p_instance.write(existing as *mut c_void);
                crate::application_runtime::log_line(format_args!(
                    "AluminOS: win64-vk-create-instance reused inst={existing:#x} refs={refs}"
                ));
                return 0;
            }
            let Some(raw_fn) =
                aluminos_window_v1_vulkan_proc(ptr::null_mut(), c"vkCreateInstance".as_ptr())
            else {
                return -3;
            };
            let native: unsafe extern "C" fn(
                *const VkInstanceCreateInfoRaw,
                *const c_void,
                *mut *mut c_void,
            ) -> i32 = core::mem::transmute(raw_fn);
            let orig = info_ptr.read();
            let mut req_owned: Vec<String> = Vec::new();
            if orig.enabled_extension_count > 0 && !orig.pp_enabled_extension_names.is_null() {
                for i in 0..(orig.enabled_extension_count as usize).min(256) {
                    let p = *orig.pp_enabled_extension_names.add(i);
                    if let Some(s) = read_ansi_string(p.cast(), 256) {
                        req_owned.push(s);
                    }
                }
            }
            let mut avail_inst_owned: Vec<String> = Vec::new();
            if let Some(raw_enum) = aluminos_window_v1_vulkan_proc(
                ptr::null_mut(),
                c"vkEnumerateInstanceExtensionProperties".as_ptr(),
            ) {
                let enum_fn: unsafe extern "C" fn(*const c_char, *mut u32, *mut VkExtensionProperties) -> i32 =
                    core::mem::transmute(raw_enum);
                let mut count = 0u32;
                if enum_fn(ptr::null(), &mut count, ptr::null_mut()) == 0 && count > 0 {
                    let mut props: Vec<VkExtensionProperties> = (0..count)
                        .map(|_| make_extension_properties("", 0))
                        .collect();
                    let rc_e = enum_fn(ptr::null(), &mut count, props.as_mut_ptr());
                    if rc_e == 0 || rc_e == 5 {
                        for prop in props.iter().take(count as usize) {
                            let end = prop.extension_name.iter().position(|&b| b == 0).unwrap_or(256);
                            if let Ok(s) = core::str::from_utf8(&prop.extension_name[..end]) {
                                avail_inst_owned.push(String::from(s));
                            }
                        }
                    }
                }
            }
            let req_refs: Vec<&str> = req_owned.iter().map(String::as_str).collect();
            let avail_refs: Vec<&str> = avail_inst_owned.iter().map(String::as_str).collect();
            let rewritten = merge_shared_instance_extensions(&req_refs, &avail_refs);
            let mut c_strings: Vec<Vec<u8>> = Vec::with_capacity(rewritten.len());
            for name in &rewritten {
                let mut b = Vec::with_capacity(name.len() + 1);
                b.extend_from_slice(name.as_bytes());
                b.push(0);
                c_strings.push(b);
            }
            let ptrs: Vec<*const c_char> =
                c_strings.iter().map(|b| b.as_ptr().cast()).collect();
            let mut patched = orig;
            let cur_pid = win32_get_current_process_id();
            let exe_basename = crate::win64_multiprocess::with_child(cur_pid, |c| {
                String::from(c.exe_path.rsplit('/').next().unwrap_or(c.exe_path.as_str()))
            })
            .unwrap_or_else(|| {
                ACTIVE
                    .lock()
                    .as_ref()
                    .map(|p| {
                        String::from(
                            p.exe_path
                                .rsplit('/')
                                .next()
                                .unwrap_or(p.exe_path.as_str()),
                        )
                    })
                    .unwrap_or_default()
            });
            let mut app_name_cstr: Vec<u8> = Vec::new();
            #[repr(C)]
            #[derive(Clone, Copy)]
            struct VkApplicationInfoRaw {
                s_type: u32,
                _pad0: u32,
                p_next: u64,
                p_application_name: *const c_char,
                application_version: u32,
                _pad1: u32,
                p_engine_name: *const c_char,
                engine_version: u32,
                api_version: u32,
            }
            let mut synth_app_info = VkApplicationInfoRaw {
                s_type: 0,
                _pad0: 0,
                p_next: 0,
                p_application_name: ptr::null(),
                application_version: 0,
                _pad1: 0,
                p_engine_name: ptr::null(),
                engine_version: 0,
                api_version: (1u32 << 22) | (3u32 << 12),
            };
            let mut logged_app = String::new();
            if !exe_basename.is_empty() {
                app_name_cstr.extend_from_slice(exe_basename.as_bytes());
                app_name_cstr.push(0);
                if orig.p_application_info == 0 {
                    synth_app_info.p_application_name = app_name_cstr.as_ptr().cast();
                    patched.p_application_info = &synth_app_info as *const _ as u64;
                    logged_app = exe_basename.clone();
                } else {
                    let orig_app = *(orig.p_application_info as *const VkApplicationInfoRaw);
                    let vk13 = (1u32 << 22) | (3u32 << 12);
                    let need_ver = orig_app.api_version < vk13;
                    if orig_app.p_application_name.is_null() || need_ver {
                        synth_app_info = orig_app;
                        if synth_app_info.p_application_name.is_null() {
                            synth_app_info.p_application_name = app_name_cstr.as_ptr().cast();
                            logged_app = exe_basename.clone();
                        } else if let Some(s) = read_ansi_string(orig_app.p_application_name.cast(), 128) {
                            logged_app = s;
                        }
                        if need_ver {
                            synth_app_info.api_version = vk13;
                        }
                        patched.p_application_info = &synth_app_info as *const _ as u64;
                    } else if let Some(s) = read_ansi_string(orig_app.p_application_name.cast(), 128) {
                        logged_app = s;
                    }
                }
            }
            patched.enabled_extension_count = ptrs.len() as u32;
            patched.pp_enabled_extension_names = if ptrs.is_empty() {
                ptr::null()
            } else {
                ptrs.as_ptr()
            };
            // Strip Win64 VkAllocationCallbacks* before crossing to SysV Vulkan ICD.
            let rc = native(&patched, ptr::null(), p_instance);
            crate::application_runtime::log_line(format_args!(
                "AluminOS: win64-vk-create-instance rc={rc} app={logged_app:?} exts={rewritten:?}"
            ));
            if rc == 0 {
                let inst = p_instance.read() as u64;
                if let Some(p) = ACTIVE.lock().as_mut() {
                    p.last_vk_instance = inst;
                    p.vk_instance_refs = 1;
                }
            }
            rc
        })
    }
}

fn win32_vk_create_device(
    physical: *mut c_void,
    info: *const c_void,
    _allocator: *const c_void,
    p_device: *mut *mut c_void,
) -> i32 {
    unsafe {
        with_kernel_gs(|_| {
            let instance = ACTIVE.lock().as_ref().map_or(0, |p| p.last_vk_instance) as *mut c_void;
            if instance.is_null() || physical.is_null() || info.is_null() || p_device.is_null() {
                return -3;
            }
            if let Some((existing, refs)) = ACTIVE.lock().as_mut().and_then(|p| {
                p.vk_devices
                    .iter_mut()
                    .find(|(inst, _, _)| *inst == instance as u64)
                    .map(|(_, dev, refs)| {
                        *refs = refs.saturating_add(1);
                        (*dev, *refs)
                    })
            }) {
                p_device.write(existing as *mut c_void);
                crate::application_runtime::log_line(format_args!(
                    "AluminOS: win64-vk-create-device reused dev={existing:#x} refs={refs}"
                ));
                return 0;
            }
            let Some(raw) = aluminos_window_v1_vulkan_proc(instance, c"vkCreateDevice".as_ptr()) else {
                return -3;
            };
            let create: unsafe extern "C" fn(*mut c_void, *const c_void, *const c_void, *mut *mut c_void) -> i32 =
                core::mem::transmute(raw);

            // Build a superset VkDeviceCreateInfo enabling all ICD-supported DXVK &
            // vkd3d-proton extensions and Vulkan 1.0..1.3 + extension features so the
            // single shared app-owner VkDevice works for both D3D11 (Steam CEF) and
            // D3D12 (Unity/UE5 games via vkd3d-proton) without missing device procs.
            #[repr(C)]
            #[derive(Clone, Copy)]
            struct VkDeviceCreateInfoRaw {
                s_type: u32,
                _pad0: u32,
                p_next: *const c_void,
                flags: u32,
                queue_create_info_count: u32,
                p_queue_create_infos: *const c_void,
                enabled_layer_count: u32,
                _pad1: u32,
                pp_enabled_layer_names: *const *const c_char,
                enabled_extension_count: u32,
                _pad2: u32,
                pp_enabled_extension_names: *const *const c_char,
                p_enabled_features: *const c_void,
            }
            #[repr(C)]
            struct VkFeatureBlock<const N: usize> {
                s_type: u32,
                _pad: u32,
                p_next: *mut c_void,
                flags: [u32; N],
            }

            let orig = *(info as *const VkDeviceCreateInfoRaw);
            let mut req_owned: Vec<String> = Vec::new();
            if orig.enabled_extension_count > 0 && !orig.pp_enabled_extension_names.is_null() {
                for i in 0..(orig.enabled_extension_count as usize).min(512) {
                    let p = *orig.pp_enabled_extension_names.add(i);
                    if let Some(s) = read_ansi_string(p.cast(), 256) {
                        req_owned.push(s);
                    }
                }
            }
            let mut avail_owned: Vec<String> = Vec::new();
            if let Some(raw_enum) = aluminos_window_v1_vulkan_proc(
                instance,
                c"vkEnumerateDeviceExtensionProperties".as_ptr(),
            ) {
                let enum_fn: unsafe extern "C" fn(*mut c_void, *const c_char, *mut u32, *mut VkExtensionProperties) -> i32 =
                    core::mem::transmute(raw_enum);
                let mut count = 0u32;
                if enum_fn(physical, ptr::null(), &mut count, ptr::null_mut()) == 0 && count > 0 {
                    let mut props: Vec<VkExtensionProperties> = (0..count)
                        .map(|_| make_extension_properties("", 0))
                        .collect();
                    let rc_e = enum_fn(physical, ptr::null(), &mut count, props.as_mut_ptr());
                    if rc_e == 0 || rc_e == 5 {
                        for prop in props.iter().take(count as usize) {
                            let end = prop.extension_name.iter().position(|&b| b == 0).unwrap_or(256);
                            if let Ok(s) = core::str::from_utf8(&prop.extension_name[..end]) {
                                avail_owned.push(String::from(s));
                            }
                        }
                    }
                }
            }
            let req_refs: Vec<&str> = req_owned.iter().map(String::as_str).collect();
            let avail_refs: Vec<&str> = avail_owned.iter().map(String::as_str).collect();
            let merged_exts = merge_shared_device_extensions(&req_refs, &avail_refs);
            let mut ext_cstrs: Vec<Vec<u8>> = Vec::with_capacity(merged_exts.len());
            for name in &merged_exts {
                let mut b = Vec::with_capacity(name.len() + 1);
                b.extend_from_slice(name.as_bytes());
                b.push(0);
                ext_cstrs.push(b);
            }
            let ext_ptrs: Vec<*const c_char> = ext_cstrs.iter().map(|b| b.as_ptr().cast()).collect();

            let mut rc = -3i32;
            let mut used_superset = false;
            if let Some(raw_feat2) = aluminos_window_v1_vulkan_proc(
                instance,
                c"vkGetPhysicalDeviceFeatures2".as_ptr(),
            ) && !ext_ptrs.is_empty()
            {
                let get_feat2: unsafe extern "C" fn(*mut c_void, *mut c_void) =
                    core::mem::transmute(raw_feat2);
                let mut feat2 = VkFeatureBlock::<64> {
                    s_type: 1000059000, // VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_FEATURES_2
                    _pad: 0,
                    p_next: ptr::null_mut(),
                    flags: [0; 64],
                };
                let mut vk11 = VkFeatureBlock::<16> {
                    s_type: 49, // VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_1_FEATURES
                    _pad: 0,
                    p_next: ptr::null_mut(),
                    flags: [0; 16],
                };
                let mut vk12 = VkFeatureBlock::<64> {
                    s_type: 51, // VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_2_FEATURES
                    _pad: 0,
                    p_next: ptr::null_mut(),
                    flags: [0; 64],
                };
                let mut vk13 = VkFeatureBlock::<32> {
                    s_type: 53, // VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_3_FEATURES
                    _pad: 0,
                    p_next: ptr::null_mut(),
                    flags: [0; 32],
                };
                let mut ext_blocks: Vec<VkFeatureBlock<40>> = Vec::new();
                for &(ext_name, s_type) in SHARED_DEVICE_FEATURE_EXTS {
                    if merged_exts.iter().any(|e| e == ext_name) {
                        ext_blocks.push(VkFeatureBlock {
                            s_type,
                            _pad: 0,
                            p_next: ptr::null_mut(),
                            flags: [0; 40],
                        });
                    }
                }
                let mut head: *mut c_void = ptr::null_mut();
                for block in ext_blocks.iter_mut().rev() {
                    block.p_next = head;
                    head = block as *mut _ as *mut c_void;
                }
                vk13.p_next = head;
                vk12.p_next = &mut vk13 as *mut _ as *mut c_void;
                vk11.p_next = &mut vk12 as *mut _ as *mut c_void;
                feat2.p_next = &mut vk11 as *mut _ as *mut c_void;
                get_feat2(physical, &mut feat2 as *mut _ as *mut c_void);

                let superset_info = VkDeviceCreateInfoRaw {
                    s_type: orig.s_type,
                    _pad0: 0,
                    p_next: &feat2 as *const _ as *const c_void,
                    flags: orig.flags,
                    queue_create_info_count: orig.queue_create_info_count,
                    p_queue_create_infos: orig.p_queue_create_infos,
                    enabled_layer_count: orig.enabled_layer_count,
                    _pad1: 0,
                    pp_enabled_layer_names: orig.pp_enabled_layer_names,
                    enabled_extension_count: ext_ptrs.len() as u32,
                    _pad2: 0,
                    pp_enabled_extension_names: ext_ptrs.as_ptr(),
                    p_enabled_features: ptr::null(),
                };
                rc = create(
                    physical,
                    &superset_info as *const _ as *const c_void,
                    ptr::null(),
                    p_device,
                );
                used_superset = rc == 0;
                if rc != 0 {
                    crate::application_runtime::log_line(format_args!(
                        "AluminOS: win64-vk-create-device superset-fallback rc={rc} exts={}",
                        ext_ptrs.len()
                    ));
                }
            }
            if !used_superset {
                rc = create(physical, info, ptr::null(), p_device);
            }
            let dev = if rc == 0 { p_device.read() as u64 } else { 0 };
            crate::application_runtime::log_line(format_args!(
                "AluminOS: win64-vk-create-device rc={rc} dev={dev:#x} pid={} exts={} superset={used_superset}",
                win32_get_current_process_id(),
                if used_superset { ext_ptrs.len() } else { orig.enabled_extension_count as usize },
            ));
            if rc == 0 {
                if let Some(p) = ACTIVE.lock().as_mut() {
                    p.vk_devices.push((instance as u64, dev, 1));
                }
            }
            rc
        })
    }
}

fn win32_vk_destroy_device(device: *mut c_void, _allocator: *const c_void) {
    unsafe {
        with_kernel_gs(|_| {
            if device.is_null() {
                return;
            }
            let (instance, should_destroy) = {
                let mut guard = ACTIVE.lock();
                if let Some(p) = guard.as_mut() {
                    if let Some(pos) = p.vk_devices.iter().position(|&(_, d, _)| d == device as u64) {
                        let inst = p.vk_devices[pos].0;
                        let inst = if inst != 0 { inst } else { p.last_vk_instance };
                        if p.vk_devices[pos].2 > 1 {
                            p.vk_devices[pos].2 -= 1;
                            (inst as *mut c_void, false)
                        } else {
                            p.vk_devices.remove(pos);
                            (inst as *mut c_void, true)
                        }
                    } else {
                        (p.last_vk_instance as *mut c_void, true)
                    }
                } else {
                    (ptr::null_mut(), false)
                }
            };
            if !should_destroy {
                return;
            }
            if let Some(raw) = aluminos_window_v1_vulkan_proc(instance, c"vkDestroyDevice".as_ptr()) {
                let destroy: VkDestroyHandle = core::mem::transmute(raw);
                destroy(device, ptr::null());
            }
        })
    }
}

fn win32_vk_destroy_instance(instance: *mut c_void, _allocator: *const c_void) {
    unsafe {
        with_kernel_gs(|_| {
            if instance.is_null() {
                return;
            }
            let should_destroy = {
                let mut guard = ACTIVE.lock();
                if let Some(p) = guard.as_mut() {
                    if p.last_vk_instance == instance as u64 {
                        if p.vk_instance_refs > 1 {
                            p.vk_instance_refs -= 1;
                            false
                        } else {
                            p.vk_instance_refs = 0;
                            p.last_vk_instance = 0;
                            true
                        }
                    } else {
                        true
                    }
                } else {
                    true
                }
            };
            if !should_destroy {
                return;
            }
            if let Some(raw_fn) =
                aluminos_window_v1_vulkan_proc(instance, c"vkDestroyInstance".as_ptr())
            {
                let native: VkDestroyHandle = core::mem::transmute(raw_fn);
                native(instance, ptr::null());
            }
        })
    }
}

fn win32_vk_create_win32_surface(
    instance: *mut c_void,
    info_ptr: *const VkWin32SurfaceCreateInfoKHR,
    _allocator: *const c_void,
    p_surface: *mut u64,
) -> i32 {
    unsafe {
        with_kernel_gs(|_| {
            if info_ptr.is_null() || p_surface.is_null() || !ensure_desktop_started() {
                return -3;
            }
            let info = info_ptr.read();
            let mut native_id = ACTIVE.lock().as_ref()
                .and_then(|p| p.windows.presentation_id(info.hwnd)).unwrap_or(0);
            if native_id == 0 {
                let sub = ACTIVE
                    .lock()
                    .as_ref()
                    .and_then(|p| p.windows.subsurface_layout(info.hwnd));
                if let Some((parent_nid, clipped, (own_w, own_h), visible)) = sub {
                    let mut geom = Geometry {
                        x: 0,
                        y: 0,
                        width: own_w.max(1),
                        height: own_h.max(1),
                    };
                    let created = aluminos_window_v1_create(c"subsurface".as_ptr(), &mut geom);
                    if created != 0 {
                        let rect = aluminos_scene::Rect {
                            x: clipped.left,
                            y: clipped.top,
                            width: clipped.right.saturating_sub(clipped.left).max(0) as u32,
                            height: clipped.bottom.saturating_sub(clipped.top).max(0) as u32,
                        };
                        crate::desktop_window::set_subsurface(created, parent_nid, rect, visible);
                        let discard = {
                            let guard = ACTIVE.lock();
                            if let Some(p) = guard.as_ref() {
                                if let Some(id) = p.windows.presentation_id(info.hwnd) {
                                    native_id = id;
                                } else if p.windows.subsurface_layout(info.hwnd) == sub
                                    && core_api::ww_bind_native(info.hwnd, created)
                                {
                                    native_id = created;
                                }
                            }
                            native_id != created && core_api::ww_hwnd_for_native(created) == 0
                        };
                        if discard { aluminos_window_v1_destroy(created); }
                    }
                }
            }
            if native_id == 0 {
                crate::application_runtime::log_line(format_args!(
                    "AluminOS: win64-vk-surface hwnd={:#x} native_id=0 rc=-1000000000",
                    info.hwnd
                ));
                return -1000000000; // VK_ERROR_SURFACE_LOST_KHR
            }
            let rc = aluminos_window_v1_vulkan_surface(native_id, instance, ptr::null(), p_surface);
            if rc == 0 {
                let surface = p_surface.read();
                if let Some(p) = ACTIVE.lock().as_mut() {
                    p.vk_surfaces.push((instance as u64, surface, native_id));
                }
            }
            crate::application_runtime::log_line(format_args!(
                "AluminOS: win64-vk-surface hwnd={:#x} native_id={native_id} rc={rc} surface={:#x}",
                info.hwnd,
                p_surface.read()
            ));
            rc
        })
    }
}

fn win32_vk_destroy_surface(instance: *mut c_void, surface: u64, _allocator: *const c_void) {
    unsafe {
        with_kernel_gs(|_| {
            if surface == 0 {
                return;
            }
            let inst = if !instance.is_null() {
                instance
            } else {
                ACTIVE
                    .lock()
                    .as_ref()
                    .map_or(0, |p| {
                        p.vk_surfaces
                            .iter()
                            .find(|&&(_, s, _)| s == surface)
                            .map(|&(i, _, _)| i)
                            .filter(|&i| i != 0)
                            .unwrap_or(p.last_vk_instance)
                    }) as *mut c_void
            };
            if let Some(p) = ACTIVE.lock().as_mut() {
                p.vk_surfaces.retain(|&(_, s, _)| s != surface);
            }
            if !inst.is_null() {
                if let Some(raw) = aluminos_window_v1_vulkan_proc(inst, c"vkDestroySurfaceKHR".as_ptr()) {
                    let destroy: unsafe extern "C" fn(*mut c_void, u64, *const c_void) =
                        core::mem::transmute(raw);
                    destroy(inst, surface, ptr::null());
                }
            }
        })
    }
}

fn win32_vk_create_swapchain(
    device: *mut c_void,
    info: *const c_void,
    _allocator: *const c_void,
    p_swapchain: *mut u64,
) -> i32 {
    unsafe {
        with_kernel_gs(|_| {
            if device.is_null() || info.is_null() || p_swapchain.is_null() {
                return -3;
            }
            let inst = ACTIVE
                .lock()
                .as_ref()
                .map_or(0, |p| {
                    p.vk_devices
                        .iter()
                        .find(|&&(_, d, _)| d == device as u64)
                        .map(|&(i, _, _)| i)
                        .filter(|&i| i != 0)
                        .unwrap_or(p.last_vk_instance)
                }) as *mut c_void;
            let Some(raw) = lookup_vk_device_proc(inst, device, c"vkCreateSwapchainKHR") else {
                return -3;
            };
            let create: unsafe extern "C" fn(*mut c_void, *const c_void, *const c_void, *mut u64) -> i32 =
                core::mem::transmute(raw);
            let rc = create(device, info, ptr::null(), p_swapchain);
            if rc == 0 {
                let sc = p_swapchain.read();
                if let Some(p) = ACTIVE.lock().as_mut() {
                    p.vk_swapchains.push((device as u64, sc));
                }
            }
            rc
        })
    }
}

fn win32_vk_destroy_swapchain(device: *mut c_void, swapchain: u64, _allocator: *const c_void) {
    unsafe {
        with_kernel_gs(|_| {
            if device.is_null() || swapchain == 0 {
                return;
            }
            let inst = ACTIVE
                .lock()
                .as_ref()
                .map_or(0, |p| {
                    p.vk_devices
                        .iter()
                        .find(|&&(_, d, _)| d == device as u64)
                        .map(|&(i, _, _)| i)
                        .filter(|&i| i != 0)
                        .unwrap_or(p.last_vk_instance)
                }) as *mut c_void;
            if let Some(p) = ACTIVE.lock().as_mut() {
                p.vk_swapchains.retain(|&(_, sc)| sc != swapchain);
            }
            if let Some(raw) = lookup_vk_device_proc(inst, device, c"vkDestroySwapchainKHR") {
                let destroy: unsafe extern "C" fn(*mut c_void, u64, *const c_void) =
                    core::mem::transmute(raw);
                destroy(device, swapchain, ptr::null());
            }
        })
    }
}

fn win32_vk_win32_present_support(physical_device: *mut c_void, queue_family: u32) -> u32 {
    unsafe {
        with_kernel_gs(|_| {
            if !ensure_desktop_started() {
                return 0;
            }
            let instance = ACTIVE
                .lock()
                .as_ref()
                .map_or(0, |p| p.last_vk_instance) as *mut c_void;
            aluminos_window_v1_vulkan_support(instance, physical_device, queue_family)
        })
    }
}

fn win32_vk_cmd_set_line_width(cmd: *mut c_void, width: f32) {
    call_vk_cmd_f32_1(&VK_CMD_LINE_WIDTH, c"vkCmdSetLineWidth", cmd, width);
}

fn win32_vk_cmd_set_depth_bias(cmd: *mut c_void, constant: f32, clamp: f32, slope: f32) {
    unsafe {
        with_kernel_gs(|_| {
            let mut raw = VK_CMD_DEPTH_BIAS.load(Ordering::Acquire);
            if raw == 0 {
                let instance = ACTIVE.lock().as_ref().map_or(0, |p| p.last_vk_instance) as *mut c_void;
                if let Some(found) = aluminos_window_v1_vulkan_proc(instance, c"vkCmdSetDepthBias".as_ptr()) {
                    raw = found as usize;
                    VK_CMD_DEPTH_BIAS.store(raw, Ordering::Release);
                }
            }
            if raw != 0 {
                let f: unsafe extern "C" fn(*mut c_void, f32, f32, f32) = core::mem::transmute(raw);
                f(cmd, constant, clamp, slope);
            }
        });
    }
}

fn win32_vk_cmd_set_blend_constants(cmd: *mut c_void, constants: *const [f32; 4]) {
    unsafe {
        with_kernel_gs(|_| {
            let mut raw = VK_CMD_BLEND_CONSTANTS.load(Ordering::Acquire);
            if raw == 0 {
                let instance = ACTIVE.lock().as_ref().map_or(0, |p| p.last_vk_instance) as *mut c_void;
                if let Some(found) = aluminos_window_v1_vulkan_proc(instance, c"vkCmdSetBlendConstants".as_ptr()) {
                    raw = found as usize;
                    VK_CMD_BLEND_CONSTANTS.store(raw, Ordering::Release);
                }
            }
            if raw != 0 {
                let f: unsafe extern "C" fn(*mut c_void, *const [f32; 4]) = core::mem::transmute(raw);
                f(cmd, constants);
            }
        });
    }
}

fn win32_vk_cmd_set_depth_bounds(cmd: *mut c_void, min_bounds: f32, max_bounds: f32) {
    unsafe {
        with_kernel_gs(|_| {
            let mut raw = VK_CMD_DEPTH_BOUNDS.load(Ordering::Acquire);
            if raw == 0 {
                let instance = ACTIVE.lock().as_ref().map_or(0, |p| p.last_vk_instance) as *mut c_void;
                if let Some(found) = aluminos_window_v1_vulkan_proc(instance, c"vkCmdSetDepthBounds".as_ptr()) {
                    raw = found as usize;
                    VK_CMD_DEPTH_BOUNDS.store(raw, Ordering::Release);
                }
            }
            if raw != 0 {
                let f: unsafe extern "C" fn(*mut c_void, f32, f32) = core::mem::transmute(raw);
                f(cmd, min_bounds, max_bounds);
            }
        });
    }
}

fn win32_vk_cmd_set_min_sample_shading(cmd: *mut c_void, min_shading: f32) {
    call_vk_cmd_f32_1(&VK_CMD_MIN_SAMPLE_SHADING, c"vkCmdSetMinSampleShading", cmd, min_shading);
}

fn win32_vk_cmd_set_extra_primitive_overestimation_size_ext(cmd: *mut c_void, size: f32) {
    call_vk_cmd_f32_1(&VK_CMD_EXTRA_PRIM_OVEREST, c"vkCmdSetExtraPrimitiveOverestimationSizeEXT", cmd, size);
}

fn win32_vk_set_device_memory_priority_ext(
    device: *mut c_void,
    memory: *mut c_void,
    priority: f32,
) {
    unsafe {
        with_kernel_gs(|_| {
            let mut raw = VK_SET_MEM_PRIORITY.load(Ordering::Acquire);
            if raw == 0 {
                let instance = ACTIVE.lock().as_ref().map_or(0, |p| p.last_vk_instance) as *mut c_void;
                if let Some(found) = aluminos_window_v1_vulkan_proc(instance, c"vkSetDeviceMemoryPriorityEXT".as_ptr()) {
                    raw = found as usize;
                    VK_SET_MEM_PRIORITY.store(raw, Ordering::Release);
                }
            }
            if raw != 0 {
                let f: unsafe extern "C" fn(*mut c_void, *mut c_void, f32) = core::mem::transmute(raw);
                f(device, memory, priority);
            }
        });
    }
}

fn win32_vk_queue_submit(
    queue: *mut c_void,
    submit_count: u32,
    p_submits: *const c_void,
    fence: u64,
) -> i32 {
    call_vk_queue_serialized(&VK_QUEUE_SUBMIT, c"vkQueueSubmit", None, |raw| unsafe {
        let f: unsafe extern "C" fn(*mut c_void, u32, *const c_void, u64) -> i32 =
            core::mem::transmute(raw);
        f(queue, submit_count, p_submits, fence)
    })
}

fn win32_vk_queue_submit2(
    queue: *mut c_void,
    submit_count: u32,
    p_submits: *const c_void,
    fence: u64,
) -> i32 {
    call_vk_queue_serialized(
        &VK_QUEUE_SUBMIT2,
        c"vkQueueSubmit2",
        Some(c"vkQueueSubmit2KHR"),
        |raw| unsafe {
            let f: unsafe extern "C" fn(*mut c_void, u32, *const c_void, u64) -> i32 =
                core::mem::transmute(raw);
            f(queue, submit_count, p_submits, fence)
        },
    )
}

fn win32_vk_queue_present_khr(queue: *mut c_void, p_present_info: *const c_void) -> i32 {
    call_vk_queue_serialized(&VK_QUEUE_PRESENT_KHR, c"vkQueuePresentKHR", None, |raw| unsafe {
        let f: unsafe extern "C" fn(*mut c_void, *const c_void) -> i32 =
            core::mem::transmute(raw);
        f(queue, p_present_info)
    })
}

fn win32_vk_queue_wait_idle(queue: *mut c_void) -> i32 {
    call_vk_queue_serialized(&VK_QUEUE_WAIT_IDLE, c"vkQueueWaitIdle", None, |raw| unsafe {
        let f: unsafe extern "C" fn(*mut c_void) -> i32 = core::mem::transmute(raw);
        f(queue)
    })
}

fn win32_vk_queue_bind_sparse(
    queue: *mut c_void,
    bind_info_count: u32,
    p_bind_info: *const c_void,
    fence: u64,
) -> i32 {
    call_vk_queue_serialized(&VK_QUEUE_BIND_SPARSE, c"vkQueueBindSparse", None, |raw| unsafe {
        let f: unsafe extern "C" fn(*mut c_void, u32, *const c_void, u64) -> i32 =
            core::mem::transmute(raw);
        f(queue, bind_info_count, p_bind_info, fence)
    })
}

fn win32_vk_device_wait_idle(device: *mut c_void) -> i32 {
    call_vk_queue_serialized(&VK_DEVICE_WAIT_IDLE, c"vkDeviceWaitIdle", None, |raw| unsafe {
        let f: unsafe extern "C" fn(*mut c_void) -> i32 = core::mem::transmute(raw);
        f(device)
    })
}

// --- M3+M4 Win32 thunks (DXVK 3.2 & VKD3D-Proton 3.1) ---
fn win32_nt_query_timer_resolution(
    min_res: *mut u32,
    max_res: *mut u32,
    cur_res: *mut u32,
) -> u32 {
    unsafe {
        if !min_res.is_null() {
            min_res.write(156_250);
        }
        if !max_res.is_null() {
            max_res.write(5_000);
        }
        if !cur_res.is_null() {
            cur_res.write(5_000);
        }
    }
    0
}

fn win32_nt_set_timer_resolution(desired: u32, _set_res: u8, actual: *mut u32) -> u32 {
    unsafe {
        if !actual.is_null() {
            actual.write(desired.clamp(5_000, 156_250));
        }
    }
    0
}

fn win32_nt_delay_execution(_alertable: u8, interval: *const i64) -> u32 {
    let raw = unsafe {
        if interval.is_null() {
            0
        } else {
            interval.read()
        }
    };
    worker_wait(|tid| {
        if let Some(env) = HOST_ENV.get() {
            let now = Host::now_ns(env.host);
            let now_ft = current_system_filetime(now);
            sleep_until(env, tid, nt_delay_deadline(now, now_ft, raw));
        }
    });
    0
}

fn nt_delay_deadline(now: u64, now_filetime: u64, interval: i64) -> u64 {
    if interval < 0 {
        now.saturating_add(interval.unsigned_abs().saturating_mul(100))
    } else {
        let delta_ticks = (interval as u64).saturating_sub(now_filetime);
        now.saturating_add(delta_ticks.saturating_mul(100))
    }
}

fn win32_invalid_handle_4(_a: u64, _b: u64, _c: u64, _d: u64) -> u64 {
    INVALID_HANDLE_VALUE
}

fn win32_invalid_handle_6(_a: u64, _b: u64, _c: u64, _d: u64, _e: u64, _f: u64) -> u64 {
    INVALID_HANDLE_VALUE
}

fn win32_reg_not_found_1(_a: u64) -> u32 {
    2
}

fn win32_reg_not_found_3(_a: u64, _b: u64, _c: u64) -> u32 {
    2
}

fn win32_d3dkmt_not_impl(_p: u64) -> i32 {
    0xC000_0002u32 as i32 // STATUS_NOT_IMPLEMENTED
}

fn win32_allocate_luid(out: *mut u64) -> i32 {
    if out.is_null() {
        return 0;
    }
    let val = allocate_luid();
    unsafe { out.write(val) };
    1
}

fn module_handle_ex(flags: u32, name_or_addr: u64, out_mod: *mut u64, wide: bool) -> i32 {
    if out_mod.is_null() || flags & !7 != 0 || flags & 3 == 3 {
        win32_set_last_error(87);
        return 0;
    }
    let module = crate::win64_extended::kernel(|_| current_module_handle(name_or_addr, wide, flags & 4 != 0));
    crate::win64_extended::put(out_mod as u64, module);
    if module == 0 { win32_set_last_error(126); }
    i32::from(module != 0)
}

fn win32_get_module_handle_ex_a(flags: u32, name_or_addr: u64, out_mod: *mut u64) -> i32 {
    module_handle_ex(flags, name_or_addr, out_mod, false)
}

fn win32_get_module_handle_ex_w(flags: u32, name_or_addr: u64, out_mod: *mut u64) -> i32 {
    module_handle_ex(flags, name_or_addr, out_mod, true)
}

fn win32_get_system_dir_a(buf: *mut u8, size: u32) -> u32 {
    let dir = b"C:\\Windows\\System32";
    if !buf.is_null() && (size as usize) > dir.len() {
        unsafe {
            ptr::copy_nonoverlapping(dir.as_ptr(), buf, dir.len());
            buf.add(dir.len()).write(0);
        }
        return dir.len() as u32;
    }
    (dir.len() + 1) as u32
}

fn win32_get_system_dir_w(buf: *mut u16, size: u32) -> u32 {
    let dir = b"C:\\Windows\\System32";
    if !buf.is_null() && (size as usize) > dir.len() {
        unsafe {
            for (i, &b) in dir.iter().enumerate() {
                buf.add(i).write(u16::from(b));
            }
            buf.add(dir.len()).write(0);
        }
        return dir.len() as u32;
    }
    (dir.len() + 1) as u32
}

fn win32_get_temp_path_w(size: u32, buf: *mut u16) -> u32 {
    let dir = b"C:\\tmp\\";
    if !buf.is_null() && (size as usize) > dir.len() {
        unsafe {
            for (i, &b) in dir.iter().enumerate() {
                buf.add(i).write(u16::from(b));
            }
            buf.add(dir.len()).write(0);
        }
        return dir.len() as u32;
    }
    (dir.len() + 1) as u32
}

fn win32_free_library_and_exit_thread(_hmod: u64, code: u32) -> ! {
    unsafe { exit_win64_thread(code) }
}

fn win32_get_process_affinity_mask(_proc: u64, proc_mask: *mut u64, sys_mask: *mut u64) -> i32 {
    unsafe {
        with_kernel_gs(|_| {
            let cpus = win64_cpu_count().clamp(1, 63);
            let mask = (1u64 << cpus) - 1;
            if !proc_mask.is_null() {
                proc_mask.write(mask);
            }
            if !sys_mask.is_null() {
                sys_mask.write(mask);
            }
            1
        })
    }
}

fn win32_init_once_execute_once(
    init_once: *mut AtomicU64,
    init_fn: u64,
    param: u64,
    context: *mut u64,
) -> i32 {
    if init_once.is_null() {
        return 0;
    }
    unsafe {
        with_kernel_gs(|teb_va| {
            let slot = &*init_once;
            loop {
                let state = slot.load(Ordering::Acquire);
                if (state & 3) == 2 {
                    if !context.is_null() {
                        context.write(state & !3);
                    }
                    return 1;
                }
                if (state & 3) == 0 {
                    if slot
                        .compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire)
                        .is_ok()
                    {
                        let mut ctx_val = 0u64;
                        let ok = if init_fn != 0 {
                            call_win64_callback(
                                init_fn,
                                init_once as u64,
                                param,
                                (&mut ctx_val as *mut u64) as u64,
                                0,
                                teb_va,
                            ) != 0
                        } else {
                            true
                        };
                        if ok {
                            slot.store((ctx_val & !3) | 2, Ordering::SeqCst);
                            if INIT_ONCE_WAITERS.load(Ordering::SeqCst) != 0 {
                                let woken = map_wake_waiters(&INIT_ONCE_WAITERS_MAP, init_once as u64, true);
                                wake_tids(&woken);
                            }
                            if !context.is_null() {
                                context.write(ctx_val);
                            }
                            return 1;
                        } else {
                            slot.store(0, Ordering::SeqCst);
                            if INIT_ONCE_WAITERS.load(Ordering::SeqCst) != 0 {
                                let woken = map_wake_waiters(&INIT_ONCE_WAITERS_MAP, init_once as u64, true);
                                wake_tids(&woken);
                            }
                            return 0;
                        }
                    }
                } else {
                    let mut changed = false;
                    for _ in 0..16 {
                        if (slot.load(Ordering::Acquire) & 3) != 1 {
                            changed = true;
                            break;
                        }
                        core::hint::spin_loop();
                    }
                    if changed {
                        continue;
                    }
                    let tid = current_win64_tid(teb_va);
                    if worker_exiting(tid) {
                        return 0;
                    }
                    let key = init_once as u64;
                    if let (Some(entry), Ok(home)) = (tid_wait_entry(tid), crate::browser_smp::homes().current()) {
                        let observed = entry.epoch().load(Ordering::Acquire);
                        INIT_ONCE_WAITERS.fetch_add(1, Ordering::SeqCst);
                        map_register_waiter(&INIT_ONCE_WAITERS_MAP, key, tid);
                        if (slot.load(Ordering::SeqCst) & 3) == 1 {
                            let _trace = crate::browser_guest::wait_tracing::enter_wait("win64",
                                tid,
                                core::panic::Location::caller(),
                            );
                            let _ = win64_home_wait_adaptive(home, tid, &entry, observed, None, ADAPTIVE_SYNC_SPIN_ITERS);
                        }
                        map_unregister_waiter(&INIT_ONCE_WAITERS_MAP, key, tid);
                        INIT_ONCE_WAITERS.fetch_sub(1, Ordering::AcqRel);
                    } else if let Ok(home) = crate::browser_smp::homes().current() {
                        home.yield_now();
                    } else {
                        core::hint::spin_loop();
                    }
                }
            }
        })
    }
}

fn win32_open_process(access: u32, _inherit: i32, pid: u32) -> u64 {
    crate::win64_extended::kernel(|_| {
        if let Some(h) = crate::win64_multiprocess::open_process(pid, access) {
            return h;
        }
        win32_set_last_error(87); // ERROR_INVALID_PARAMETER
        0
    })
}

fn win32_process_id_to_session_id(_pid: u32, out: *mut u32) -> i32 {
    if !out.is_null() {
        unsafe { out.write(1) };
    }
    1
}

fn win32_query_full_process_image_name_w(handle: u64, flags: u32, buf: u64, size: u64) -> i32 {
    crate::win64_multiprocess::info::query_image(handle, flags, buf, size, true) as i32
}

fn win32_nt_query_information_process(handle: u64, class: u32, out: u64, len: u32, returned: u64) -> u32 {
    crate::win64_multiprocess::info::nt_query(handle, class, out, len, returned)
}

fn win32_rtl_lookup_function_entry(control_pc: u64, image_base_out: u64, _history_table: u64) -> u64 {
    seh_exec(SehOp::LookupFunctionEntry {
        pc: control_pc,
        image_base_out,
    })
}

fn win32_rtl_virtual_unwind(
    handler_type: u32,
    image_base: u64,
    control_pc: u64,
    func_entry: u64,
    ctx_ptr: u64,
    handler_data_out: u64,
    establisher_out: u64,
    ctx_ptrs: u64,
) -> u64 {
    seh_exec(SehOp::VirtualUnwind {
        handler_type,
        image_base,
        control_pc,
        func_entry,
        ctx_ptr,
        handler_data_out,
        establisher_out,
        ctx_ptrs,
    })
}


fn win32_virtual_query(addr: u64, out_buf: *mut u8, len: usize) -> usize {
    // Address walkers can spend their entire lifetime outside blocking calls.
    // Only leave a guest frame, never a nested query made with kernel GS.
    if worker_exiting(current_win64_tid(current_teb_raw())) {
        win32_exit_thread(0);
    }
    if out_buf.is_null() || len < 48 {
        return 0;
    }
    unsafe {
        if let Some(q) = crate::win64_va_slab::try_query(addr) {
            let (state, protect) = if q.committed {
                (MEM_COMMIT, PAGE_READWRITE)
            } else {
                (MEM_RESERVE, 0)
            };
            ptr::write_bytes(out_buf, 0, 48);
            (out_buf as *mut u64).write(q.region_base);
            (out_buf.add(8) as *mut u64).write(q.alloc_base);
            (out_buf.add(16) as *mut u32).write(PAGE_READWRITE);
            (out_buf.add(24) as *mut u64).write(q.region_size);
            (out_buf.add(32) as *mut u32).write(state);
            (out_buf.add(36) as *mut u32).write(protect);
            (out_buf.add(40) as *mut u32).write(0x20000); // MEM_PRIVATE
            return 48;
        }
        with_kernel_gs(|teb| {
            if teb != 0 {
                let stack_base = ((teb + 8) as *const u64).read();
                let stack_limit = ((teb + 16) as *const u64).read();
                if stack_limit != 0 && stack_base > stack_limit && addr >= stack_limit && addr < stack_base {
                    let base = addr & !(PAGE_BYTES - 1);
                    let region_size = stack_base.saturating_sub(base).max(PAGE_BYTES);
                    ptr::write_bytes(out_buf, 0, 48);
                    (out_buf as *mut u64).write(base);
                    (out_buf.add(8) as *mut u64).write(stack_limit);
                    (out_buf.add(16) as *mut u32).write(PAGE_READWRITE);
                    (out_buf.add(24) as *mut u64).write(region_size);
                    (out_buf.add(32) as *mut u32).write(MEM_COMMIT);
                    (out_buf.add(36) as *mut u32).write(PAGE_READWRITE);
                    (out_buf.add(40) as *mut u32).write(0x20000); // MEM_PRIVATE
                    return 48;
                }
            }
            let guard = ACTIVE.lock();
            let Some(p) = guard.as_ref() else { return 0 };
            // The reservation index is ordered by base. A caller walking
            // the address space needs both the containing and next region.
            let pos = p.regions.partition_point(|region| region.base() <= addr);
            if crate::browser_guest::wait_tracing::enabled() {
                let n = TRACE_QUERIES.fetch_add(1, Ordering::Relaxed) + 1;
                if n.is_power_of_two() {
                    crate::application_runtime::log_line(format_args!(
                        "AluminOS: win64-query tid={} count={n} addr={addr:#x} regions={}",
                        current_win64_tid(teb), p.regions.len()
                    ));
                }
            }
            if let Some(region) = pos.checked_sub(1).map(|i| &p.regions[i]).filter(|r| r.contains(addr)) {
                let base = addr & !(PAGE_BYTES - 1);
                let alloc_base = region.base();
                let start_idx = ((base - alloc_base) / PAGE_BYTES) as usize;
                let state = region.pages.get(start_idx);
                let run_pages = state.end() - start_idx;
                let prot = state.protection();
                let image = p.modules.iter().any(|m| m.base == alloc_base);
                ptr::write_bytes(out_buf, 0, 48);
                (out_buf as *mut u64).write(base);
                (out_buf.add(8) as *mut u64).write(alloc_base);
                (out_buf.add(16) as *mut u32).write(region.allocation_protect);
                (out_buf.add(24) as *mut u64).write((run_pages as u64) * PAGE_BYTES);
                (out_buf.add(32) as *mut u32).write(if state.committed { MEM_COMMIT } else { MEM_RESERVE });
                (out_buf.add(36) as *mut u32).write(if state.committed { prot } else { 0 });
                (out_buf.add(40) as *mut u32).write(if image { 0x100_0000 } else { 0x20000 });
                return 48;
            }
            let base = addr & !(PAGE_BYTES - 1);
            if let Some((view_base, aligned_len, prot)) = mapped_view_query(addr) {
                let region_size = view_base
                    .saturating_add(aligned_len)
                    .saturating_sub(base)
                    .max(PAGE_BYTES);
                ptr::write_bytes(out_buf, 0, 48);
                (out_buf as *mut u64).write(base);
                (out_buf.add(8) as *mut u64).write(view_base);
                (out_buf.add(16) as *mut u32).write(prot);
                (out_buf.add(24) as *mut u64).write(region_size);
                (out_buf.add(32) as *mut u32).write(MEM_COMMIT);
                (out_buf.add(36) as *mut u32).write(prot);
                (out_buf.add(40) as *mut u32).write(0x40000); // MEM_MAPPED
                return 48;
            }
            let stub_base = BUILTIN_HMOD_BASE.load(Ordering::Acquire);
            if let Some(module) = builtin_image_for(base) {
                let (end, protection) = match base - module {
                    rva if rva < builtin::TEXT => (builtin::TEXT, PAGE_READONLY),
                    rva if rva < builtin::DATA => (builtin::DATA, PAGE_EXECUTE_READ),
                    _ => (builtin::IMAGE_SIZE, PAGE_READWRITE),
                };
                ptr::write_bytes(out_buf, 0, 48);
                (out_buf as *mut u64).write(base);
                (out_buf.add(8) as *mut u64).write(module);
                (out_buf.add(16) as *mut u32).write(PAGE_EXECUTE_READ);
                (out_buf.add(24) as *mut u64).write(module + end - base);
                (out_buf.add(32) as *mut u32).write(MEM_COMMIT);
                (out_buf.add(36) as *mut u32).write(protection);
                (out_buf.add(40) as *mut u32).write(0x100_0000); // MEM_IMAGE
                return 48;
            }
            for m in &p.modules {
                if addr >= m.base && addr < m.end {
                    let region_size = m.end.saturating_sub(base).max(PAGE_BYTES);
                    ptr::write_bytes(out_buf, 0, 48);
                    (out_buf as *mut u64).write(base);
                    (out_buf.add(8) as *mut u64).write(m.base);
                    (out_buf.add(16) as *mut u32).write(PAGE_EXECUTE_READ);
                    (out_buf.add(24) as *mut u64).write(region_size);
                    (out_buf.add(32) as *mut u32).write(MEM_COMMIT);
                    (out_buf.add(36) as *mut u32).write(PAGE_EXECUTE_READ);
                    (out_buf.add(40) as *mut u32).write(0x100_0000); // MEM_IMAGE
                    return 48;
                }
            }
            let end = aluminos_win64::abi::USER_VA_END;
            if base < end {
                let mut next = p.regions.get(pos).map_or(end, |r| r.base().min(end));
                if stub_base != 0 && base <= stub_base {
                    next = next.min(stub_base);
                }
                for m in &p.modules {
                    if m.base > base && m.base < next {
                        next = m.base;
                    }
                }
                let free_size = next.saturating_sub(base).max(PAGE_BYTES);
                ptr::write_bytes(out_buf, 0, 48);
                (out_buf as *mut u64).write(base);
                (out_buf.add(24) as *mut u64).write(free_size);
                (out_buf.add(32) as *mut u32).write(0x10000); // MEM_FREE
                (out_buf.add(36) as *mut u32).write(PAGE_NOACCESS);
                return 48;
            }
            win32_set_last_error_teb(teb, 87);
            0
        })
    }
}

fn win32_create_file_mapping_a(
    file: u64,
    sec: u64,
    protect: u32,
    max_high: u32,
    max_low: u32,
    name: *const u8,
) -> u64 {
    create_file_mapping_impl(file, sec, protect, max_high, max_low, name as u64, 0)
}

fn win32_create_file_mapping_w(
    file: u64,
    sec: u64,
    protect: u32,
    max_high: u32,
    max_low: u32,
    name: *const u16,
) -> u64 {
    create_file_mapping_impl(file, sec, protect, max_high, max_low, name as u64, 1)
}

fn create_file_mapping_impl(
    file: u64,
    sec: u64,
    protect: u32,
    max_high: u32,
    max_low: u32,
    name_ptr: u64,
    is_wide: u32,
) -> u64 {
    unsafe {
        with_kernel_gs(|teb| {
            let inherit = sec != 0 && crate::win64_extended::get::<u32>(sec + 16).unwrap_or(0) != 0;
            let grant = MappingGrant::create(protect, inherit);
            let mapping_name = if name_ptr == 0 {
                None
            } else if is_wide != 0 {
                read_wide_string(name_ptr as *const u16, 512).filter(|s| !s.is_empty())
            } else {
                read_ansi_string(name_ptr as *const u8, 512).filter(|s| !s.is_empty())
            };
            if mapping_name.is_some() {
                win64_event(format_args!("create-section tid={} bytes={} protect={protect:#x}",
                    current_win64_tid(teb), file_offset(max_high, max_low)));
            }
            if let Some(ref wanted) = mapping_name {
                if let Some(mut obj) = mapping_find_by_name(wanted) {
                    let Some(opened) = obj.grant.open(0xf001f, inherit) else {
                        win32_set_last_error_teb(teb, 5);
                        return 0;
                    };
                    obj.grant = opened;
                    let existing = mapping_insert(win32_get_current_process_id(), obj);
                    win32_set_last_error_teb(teb, 183); // ERROR_ALREADY_EXISTS
                    return existing;
                }
            }
            let maximum = file_offset(max_high, max_low);
            let is_readonly_prot = matches!(protect & 0xFF, PAGE_READONLY | PAGE_EXECUTE_READ);
            enum MapBacking {
                Disk {
                    path: Arc<str>,
                    inode: u32,
                    file_size: u64,
                    cached_clean: Option<(Arc<Vec<u8>>, u64)>,
                },
                Ram(Vec<u8>),
            }
            let backing = if file == INVALID_HANDLE_VALUE {
                None
            } else {
                let Some(file_arc) = fast_file_get(file) else {
                    return 0;
                };
                let f = file_arc.state.lock();
                let writes_back = matches!(protect & 0xff, PAGE_READWRITE | PAGE_EXECUTE_READWRITE);
                if !file_arc.grant.readable() || (writes_back && (!file_arc.grant.writable() || file_arc.grant.append_only())) {
                    win32_set_last_error_teb(teb, 5);
                    return 0;
                }
                if let Some(ref ram) = f.ram_data {
                    Some(MapBacking::Ram(ram.clone()))
                } else {
                    let eff_sz = crate::win64_page_cache::effective_size(&f.path, f.size);
                    let cached = f.cached_clean.as_ref().map(|(a, g)| (Arc::clone(a), *g));
                    Some(MapBacking::Disk {
                        path: Arc::clone(&f.path),
                        inode: f.inode,
                        file_size: eff_sz,
                        cached_clean: cached,
                    })
                }
            };
            let size = if maximum == 0 {
                match backing.as_ref() {
                    Some(MapBacking::Disk { file_size, .. }) => *file_size,
                    Some(MapBacking::Ram(buf)) => buf.len() as u64,
                    None => 0,
                }
            } else {
                maximum
            };
            let is_disk_backing = matches!(backing.as_ref(), Some(MapBacking::Disk { .. }));
            let max_allowed = if is_disk_backing {
                MAX_FILE_MAPPING_BYTES
            } else {
                MAX_FILE_BYTES as u64
            };
            if size == 0 || size > max_allowed {
                return 0;
            }
            let writable_backing = if matches!(protect & 0xff, PAGE_READWRITE | PAGE_EXECUTE_READWRITE) {
                match backing.as_ref() {
                    Some(MapBacking::Disk { path, file_size, .. }) => {
                        Some((Arc::clone(path), *file_size))
                    }
                    _ => None,
                }
            } else {
                None
            };
            let mapping_data = match backing {
                Some(MapBacking::Disk {
                    path,
                    inode,
                    file_size,
                    cached_clean,
                }) => {
                    let pre_clean_gen = crate::win64_page_cache::clean_generation();
                    let fc_key = (inode != 0).then(|| {
                        crate::file_cache::InodeKey::new(crate::file_cache::ROOT_MOUNT, inode)
                    });
                    let dirty_meta = crate::win64_page_cache::read_meta(&path);
                    let is_dirty = dirty_meta.logical_size.is_some()
                        || dirty_meta.disk_valid_limit.is_some()
                        || crate::win64_page_cache::has_pending_write(&path);
                    let clean_arc = if is_dirty || size > crate::win64_page_cache::CLEAN_FILE_MAX_BYTES as u64 {
                        None
                    } else if !crate::win64_page_cache::has_dirty_files()
                        && let Some((arc, clean_epoch)) = cached_clean
                        && clean_epoch == pre_clean_gen
                    {
                        Some(arc)
                    } else if let Some((arc, _)) = crate::win64_page_cache::try_get_clean(&path) {
                        Some(arc)
                    } else if let Some(key) = fc_key
                        && let Some((arc, _)) = crate::file_cache::try_get_whole_clean(key)
                        && !crate::win64_page_cache::has_pending_write(&path)
                        && crate::win64_page_cache::clean_generation() == pre_clean_gen
                    {
                        crate::win64_page_cache::put_clean_if_gen(
                            &path,
                            Arc::clone(&arc),
                            pre_clean_gen,
                        );
                        Some(arc)
                    } else {
                        None
                    };
                    if let Some(arc) = clean_arc {
                        let size = size as usize;
                        if is_readonly_prot && size <= arc.len() {
                            MappingData::ReadOnly {
                                bytes: arc,
                                len: size,
                            }
                        } else {
                            let Ok(mut data) = Ext4FileBuf::zeroed(size) else {
                                return 0;
                            };
                            let end = arc.len().min(size);
                            data[..end].copy_from_slice(&arc[..end]);
                            MappingData::Writable(Arc::new(spin::Mutex::new(data)))
                        }
                    } else if size > crate::win64_page_cache::CLEAN_FILE_MAX_BYTES as u64 {
                        // O(1) lazy disk-backed mapping for large files (multi-GB UE5 .pak/.ucas):
                        // zero eager RAM allocation; MapViewOfFile reads only the mapped window.
                        MappingData::FileBacked {
                            path,
                            inode,
                            file_size,
                            max_size: size,
                            readonly: is_readonly_prot,
                        }
                    } else if is_dirty {
                        let size = size as usize;
                        // Serve coherent mapping of a dirty file from RAM/overlay
                        // without forcing a synchronous NVMe flush.
                        let Ok(mut data) = Ext4FileBuf::zeroed(size) else {
                            return 0;
                        };
                        let end = file_size.min(size as u64) as usize;
                        if end > 0
                            && !crate::win64_page_cache::try_read_exact(&path, 0, &mut data[..end])
                            && crate::win64_page_cache::try_read_dirty_from_clean_base(
                                &path,
                                0,
                                &mut data[..end],
                            )
                            .is_none()
                        {
                            let Ok(backend) = get_backend() else { return 0 };
                            let _read_pin = crate::browser_smp::homes().pin_current();
                            let cached = get_open_read_file(file, &path);
                            let fallback;
                            let owned: &crate::personality_backend::OwnedFile =
                                if let Some(ref entry) = cached {
                                    &entry.0
                                } else {
                                    let Ok(opened) = backend.open(path.as_bytes(), read_options())
                                    else {
                                        return 0;
                                    };
                                    fallback = opened;
                                    &fallback
                                };
                            let disk_size = owned.opened_size().unwrap_or_else(|| {
                                backend.metadata(owned).map_or(0, |m| m.length)
                            });
                            let disk_valid_end = dirty_meta
                                .disk_valid_limit
                                .map_or(disk_size, |l| l.min(disk_size))
                                .min(end as u64) as usize;
                            if disk_valid_end > 0
                                && read_ext4_exact(&mut data[..disk_valid_end], |offset, dst| {
                                    backend
                                        .read_at(owned, offset, dst)
                                        .map_err(|_| "ext4-read-failed")
                                })
                                .is_err()
                            {
                                return 0;
                            }
                            crate::win64_page_cache::overlay_read(&path, 0, &mut data[..end]);
                        }
                        MappingData::Writable(Arc::new(spin::Mutex::new(data)))
                    } else {
                        let size = size as usize;
                        let Ok(backend) = get_backend() else { return 0 };
                        let _read_pin = crate::browser_smp::homes().pin_current();
                        let fc_key_gen = fc_key.map(|k| (k, crate::file_cache::inode_generation(k)));
                        let cached = get_open_read_file(file, &path);
                        let fallback;
                        let owned: &crate::personality_backend::OwnedFile =
                            if let Some(ref entry) = cached {
                                &entry.0
                            } else {
                                let Ok(opened) = backend.open(path.as_bytes(), read_options())
                                else {
                                    return 0;
                                };
                                fallback = opened;
                                &fallback
                            };
                        let disk_len = file_size as usize;
                        if is_readonly_prot
                            && disk_len <= crate::win64_page_cache::CLEAN_FILE_MAX_BYTES
                            && size <= disk_len
                        {
                            let mut buf = Vec::new();
                            if buf.try_reserve_exact(disk_len).is_ok() {
                                buf.resize(disk_len, 0);
                                if read_ext4_exact(&mut buf, |offset, dst| {
                                    backend
                                        .read_at(owned, offset, dst)
                                        .map_err(|_| "ext4-read-failed")
                                })
                                .is_err()
                                {
                                    return 0;
                                }
                                let arc = Arc::new(buf);
                                if let Some((key, fc_gen)) = fc_key_gen {
                                    crate::file_cache::put_whole_clean_if_gen(
                                        key,
                                        Arc::clone(&arc),
                                        fc_gen,
                                    );
                                }
                                crate::win64_page_cache::put_clean_if_gen(
                                    &path,
                                    Arc::clone(&arc),
                                    pre_clean_gen,
                                );
                                MappingData::ReadOnly {
                                    bytes: arc,
                                    len: size,
                                }
                            } else {
                                let Ok(mut data) = Ext4FileBuf::zeroed(size) else {
                                    return 0;
                                };
                                let end = file_size.min(size as u64) as usize;
                                if read_ext4_exact(&mut data[..end], |offset, dst| {
                                    backend
                                        .read_at(owned, offset, dst)
                                        .map_err(|_| "ext4-read-failed")
                                })
                                .is_err()
                                {
                                    return 0;
                                }
                                MappingData::Writable(Arc::new(spin::Mutex::new(data)))
                            }
                        } else {
                            let Ok(mut data) = Ext4FileBuf::zeroed(size) else {
                                return 0;
                            };
                            let end = file_size.min(size as u64) as usize;
                            if read_ext4_exact(&mut data[..end], |offset, dst| {
                                backend
                                    .read_at(owned, offset, dst)
                                    .map_err(|_| "ext4-read-failed")
                            })
                            .is_err()
                            {
                                return 0;
                            }
                            if end == disk_len
                                && disk_len <= crate::win64_page_cache::CLEAN_FILE_MAX_BYTES
                            {
                                let mut cache_copy = Vec::new();
                                if cache_copy.try_reserve_exact(disk_len).is_ok() {
                                    cache_copy.extend_from_slice(&data[..disk_len]);
                                    let arc = Arc::new(cache_copy);
                                    if let Some((key, fc_gen)) = fc_key_gen {
                                        crate::file_cache::put_whole_clean_if_gen(
                                            key,
                                            Arc::clone(&arc),
                                            fc_gen,
                                        );
                                    }
                                    crate::win64_page_cache::put_clean_if_gen(
                                        &path,
                                        arc,
                                        pre_clean_gen,
                                    );
                                }
                            }
                            MappingData::Writable(Arc::new(spin::Mutex::new(data)))
                        }
                    }
                }
                Some(MapBacking::Ram(buf)) => {
                    let size = size as usize;
                    let Ok(mut data) = Ext4FileBuf::zeroed(size) else {
                        return 0;
                    };
                    let end = buf.len().min(size);
                    data[..end].copy_from_slice(&buf[..end]);
                    MappingData::Writable(Arc::new(spin::Mutex::new(data)))
                }
                None => {
                    let Some(section) = section::Section::allocate(size as usize) else {
                        win32_set_last_error_teb(teb, 8);
                        return 0;
                    };
                    MappingData::Anonymous(section)
                }
            };
            let handle = mapping_insert(win32_get_current_process_id(), FileMappingObj {
                grant,
                name: mapping_name,
                data: mapping_data,
                writable_backing,
            });
            win32_set_last_error_teb(teb, 0);
            handle
        })
    }
}

fn win32_map_view_of_file(
    handle: u64,
    access: u32,
    off_hi: u32,
    off_lo: u32,
    bytes: usize,
) -> u64 {
    unsafe {
        with_kernel_gs(|teb| {
            let Some(obj) = mapping_get(handle) else {
                win32_set_last_error_teb(teb, 6);
                return 0;
            };
            let Some(view) = obj.grant.view(access) else {
                trace_section(format_args!("map-denied h={handle:#x} access={access:#x} {:?}", obj.grant));
                win32_set_last_error_teb(teb, 5);
                return 0;
            };
            let offset = file_offset(off_hi, off_lo);
            match obj.data {
                MappingData::Anonymous(section) => {
                    match section.map(offset, bytes, view) {
                        Ok(addr) => addr,
                        Err(error) => {
                            win32_set_last_error_teb(teb, error);
                            0
                        }
                    }
                }
                MappingData::ReadOnly {
                    bytes: ref arc,
                    len,
                } => {
                    let Some(range) = mapping_view_range(len, offset, bytes) else {
                        return 0;
                    };
                    if view == SectionView::Copy {
                        let view_len = range.len();
                        let Ok(mut priv_buf) = Ext4FileBuf::zeroed(view_len) else {
                            return 0;
                        };
                        priv_buf.copy_from_slice(&arc[range]);
                        let addr = priv_buf.as_mut_ptr() as u64;
                        if !crate::win64_jobs::view(addr,view_len){return 0;}
                        mapped_view_insert(addr, MappingData::Writable(Arc::new(spin::Mutex::new(priv_buf))), None);
                        addr
                    } else {
                        let view_len = range.len();
                        let addr = arc[range].as_ptr() as u64;
                        mapped_view_insert(
                            addr,
                            MappingData::ReadOnly {
                                bytes: Arc::clone(arc),
                                len: view_len,
                            },
                            None,
                        );
                        addr
                    }
                }
                MappingData::Writable(ref buf) => {
                    let (addr, view_len) = {
                        let mut guard = buf.lock();
                        let Some(range) = mapping_view_range(guard.len(), offset, bytes) else {
                            return 0;
                        };
                        if view == SectionView::Copy {
                            let Ok(mut private) = Ext4FileBuf::zeroed(range.len()) else { return 0; };
                            private.copy_from_slice(&guard[range]);
                            drop(guard);
                            let addr = private.as_mut_ptr() as u64;
                            if !crate::win64_jobs::view(addr,private.len()){return 0;}
                            mapped_view_insert(addr, MappingData::Writable(Arc::new(spin::Mutex::new(private))), None);
                            return addr;
                        }
                        let vlen = range.len();
                        (guard[range].as_mut_ptr() as u64, vlen)
                    };
                    let view_backing = if view == SectionView::Write {
                        obj.writable_backing.as_ref().map(|(path, file_size)| MappedViewBacking {
                            path: Arc::clone(path),
                            file_offset: offset,
                            buf_offset: offset as usize,
                            view_len,
                            file_size: *file_size,
                        })
                    } else {
                        None
                    };
                    if obj.name.is_some() {
                        trace_section(format_args!("shared h={handle:#x} addr={addr:#x} len={view_len} access={access:#x}"));
                    }
                    mapped_view_insert(addr, MappingData::Writable(Arc::clone(buf)), view_backing);
                    addr
                }
                MappingData::FileBacked {
                    ref path,
                    inode,
                    file_size,
                    max_size,
                    readonly,
                } => {
                    if offset >= max_size {
                        return 0;
                    }
                    let rem = max_size - offset;
                    let view_len_u64 = if bytes == 0 { rem } else { bytes as u64 };
                    if view_len_u64 == 0
                        || view_len_u64 > rem
                        || view_len_u64 > MAX_FILE_BYTES as u64
                    {
                        return 0;
                    }
                    let view_len = view_len_u64 as usize;
                    let Ok(mut data) = Ext4FileBuf::zeroed(view_len) else {
                        return 0;
                    };
                    let dirty_meta = crate::win64_page_cache::read_meta(path);
                    let logical_size = dirty_meta.logical_size.unwrap_or(file_size).max(file_size);
                    let read_len = logical_size.saturating_sub(offset).min(view_len_u64) as usize;
                    if read_len > 0 {
                        let cached_ok = crate::win64_page_cache::try_read_exact(
                            path,
                            offset,
                            &mut data[..read_len],
                        );
                        if !cached_ok {
                            let Ok(backend) = get_backend() else { return 0 };
                            let _read_pin = crate::browser_smp::homes().pin_current();
                            let Ok(owned) = backend.open(path.as_bytes(), read_options()) else {
                                return 0;
                            };
                            let disk_size = owned.opened_size().unwrap_or_else(|| {
                                backend.metadata(&owned).map_or(0, |m| m.length)
                            });
                            let disk_valid_end = dirty_meta
                                .disk_valid_limit
                                .map_or(disk_size, |l| l.min(disk_size));
                            let disk_read_len = disk_valid_end
                                .saturating_sub(offset)
                                .min(read_len as u64) as usize;
                            let fc_key = (inode != 0).then(|| {
                                crate::file_cache::InodeKey::new(crate::file_cache::ROOT_MOUNT, inode)
                            });
                            if disk_read_len > 0 {
                                // Fast path: copy any already-cached clean 64 KiB folios first,
                                // falling back to direct ext4 reads only on misses.
                                let mut pos = 0usize;
                                while pos < disk_read_len {
                                    let cur_off = offset + pos as u64;
                                    let folio_idx = cur_off / crate::file_cache::FOLIO_BYTES as u64;
                                    let folio_off = (cur_off % crate::file_cache::FOLIO_BYTES as u64) as usize;
                                    let step = (crate::file_cache::FOLIO_BYTES - folio_off)
                                        .min(disk_read_len - pos);
                                    if let Some(key) = fc_key
                                        && let Some((folio, _)) =
                                            crate::file_cache::try_get_clean_folio(key, folio_idx)
                                        && folio_off + step <= folio.len()
                                    {
                                        data[pos..pos + step]
                                            .copy_from_slice(&folio[folio_off..folio_off + step]);
                                        pos += step;
                                        continue;
                                    }
                                    // Batch consecutive misses up to EXT4_READ_CHUNK.
                                    let miss_start = pos;
                                    let miss_end = (pos + EXT4_READ_CHUNK).min(disk_read_len);
                                    if read_ext4_exact(
                                        &mut data[miss_start..miss_end],
                                        |rel, dst| {
                                            backend
                                                .read_at(&owned, offset + miss_start as u64 + rel, dst)
                                                .map_err(|_| "ext4-read-failed")
                                        },
                                    )
                                    .is_err()
                                    {
                                        return 0;
                                    }
                                    pos = miss_end;
                                }
                            }
                            crate::win64_page_cache::overlay_read(
                                path,
                                offset,
                                &mut data[..read_len],
                            );
                        }
                    }
                    let addr = data.as_mut_ptr() as u64;
                    if view==SectionView::Copy && !crate::win64_jobs::view(addr,view_len){return 0;}
                    let view_backing =
                        if !readonly && view == SectionView::Write {
                            Some(MappedViewBacking {
                                path: Arc::clone(path),
                                file_offset: offset,
                                buf_offset: 0,
                                view_len,
                                file_size,
                            })
                        } else {
                            None
                        };
                    mapped_view_insert(
                        addr,
                        MappingData::Writable(Arc::new(spin::Mutex::new(data))),
                        view_backing,
                    );
                    addr
                }
            }
        })
    }
}

fn win32_unmap_view_of_file(base: u64) -> i32 {
    crate::win64_extended::kernel(|_| {
        let pid = win32_get_current_process_id();
        if !mapped_view_remove(pid, base) {
            win32_set_last_error(487);
            return 0;
        }
        if let Some(account) = crate::win64_jobs::account(pid) {
            account.lock().remove(aluminos_win64::commit::Block::View(base));
        }
        1
    })
}

fn win32_path_cch_combine_ex(
    out: *mut u16,
    out_cch: usize,
    base: *const u16,
    more: *const u16,
    _flags: u32,
) -> i32 {
    if out.is_null() || out_cch == 0 {
        return -2147024809; // E_INVALIDARG
    }
    unsafe {
        with_kernel_gs(|_| {
            let a = read_wide_string(base, 4096).unwrap_or_default();
            let b = read_wide_string(more, 4096).unwrap_or_default();
            let combined = combine_win_paths(&a, &b);
            let wide: Vec<u16> = combined.encode_utf16().collect();
            if wide.len() >= out_cch {
                out.write(0);
                return 0x8007_007au32 as i32; // STRSAFE_E_INSUFFICIENT_BUFFER
            }
            ptr::copy_nonoverlapping(wide.as_ptr(), out, wide.len());
            out.add(wide.len()).write(0);
            0
        })
    }
}

fn win32_path_cch_remove_file_spec(path: *mut u16, cch: usize) -> i32 {
    if path.is_null() || cch == 0 {
        return 1; // S_FALSE
    }
    unsafe {
        with_kernel_gs(|_| {
            let mut len = 0usize;
            while len < cch && *path.add(len) != 0 {
                len += 1;
            }
            let mut cut = len;
            while cut > 0 {
                cut -= 1;
                let ch = *path.add(cut);
                if ch == b'\\' as u16 || ch == b'/' as u16 {
                    path.add(cut).write(0);
                    return 0; // S_OK
                }
            }
            1
        })
    }
}

fn win32_enum_display_monitors(_hdc: u64, _clip: u64, callback: u64, data: u64) -> i32 {
    if callback == 0 {
        return 0;
    }
    unsafe {
        with_kernel_gs(|teb_va| {
            let (w, h) = thread_output_size(teb_va);
            let mut rect = WinRect {
                left: 0,
                top: 0,
                right: w as i32,
                bottom: h as i32,
            };
            call_win64_callback(callback, 1, 0, (&mut rect as *mut WinRect) as u64, data, teb_va);
            1
        })
    }
}

fn win32_enum_display_settings_w(_dev: *const u16, mode_num: u32, devmode: *mut u8) -> i32 {
    if devmode.is_null() {
        return 0;
    }
    unsafe {
        with_kernel_gs(|_| {
            let Some((w, h)) = aluminos_win64::window::display_mode_for_index(
                physical_output_size(),
                primary_output_size(),
                mode_num,
            ) else {
                return 0;
            };
            // DEVMODEW layout on Win64: dmSize @ 68 (u16), dmFields @ 72 (u32),
            // dmBitsPerPel @ 168 (u32), dmPelsWidth @ 172 (u32), dmPelsHeight @ 176 (u32),
            // dmDisplayFrequency @ 184 (u32).
            ptr::write_bytes(devmode, 0, 220);
            (devmode.add(68) as *mut u16).write(220);
            (devmode.add(72) as *mut u32).write(0x005C_0000);
            (devmode.add(168) as *mut u32).write(32);
            (devmode.add(172) as *mut u32).write(w);
            (devmode.add(176) as *mut u32).write(h);
            (devmode.add(184) as *mut u32).write(60);
            1
        })
    }
}

fn win32_is_window(hwnd: u64) -> i32 {
    if hwnd == DESKTOP_WINDOW { return 1; }
    unsafe {
        with_kernel_gs(|_| {
            i32::from(
                ACTIVE
                    .lock()
                    .as_ref()
                    .is_some_and(|p| p.windows.get(hwnd).is_some()),
            )
        })
    }
}

fn win32_move_window(hwnd: u64, x: i32, y: i32, width: i32, height: i32, repaint: i32) -> i32 {
    let flags = 0x0014 | if repaint == 0 { 0x0008 } else { 0 }; // NOACTIVATE | NOZORDER
    let ok = win32_set_window_pos(hwnd, 0, x, y, width, height, flags);
    if ok != 0 && repaint != 0 { crate::win64_gdi::UpdateWindow(hwnd); }
    ok
}

fn win32_offset_rect(rect: *mut WinRect, dx: i32, dy: i32) -> i32 {
    if rect.is_null() {
        return 0;
    }
    unsafe {
        let mut r = rect.read();
        r.left = r.left.saturating_add(dx);
        r.right = r.right.saturating_add(dx);
        r.top = r.top.saturating_add(dy);
        r.bottom = r.bottom.saturating_add(dy);
        rect.write(r);
    }
    1
}

fn win32_set_rect(rect: *mut WinRect, left: i32, top: i32, right: i32, bottom: i32) -> i32 {
    if rect.is_null() {
        return 0;
    }
    unsafe {
        rect.write(WinRect {
            left,
            top,
            right,
            bottom,
        });
    }
    1
}

fn win32_set_window_pos(
    hwnd: u64,
    _insert_after: u64,
    x: i32,
    y: i32,
    cx: i32,
    cy: i32,
    flags: u32,
) -> i32 {
    unsafe {
        with_kernel_gs(|teb| {
            let sx = scale_thread_to_physical(x, teb);
            let sy = scale_thread_to_physical(y, teb);
            let scx = scale_thread_to_physical(cx, teb);
            let scy = scale_thread_to_physical(cy, teb);
            let sync = if let Some(p) = ACTIVE.lock().as_mut() {
                if (flags & 0x0004) == 0 {
                    // !SWP_NOZORDER
                    if !p.windows.set_z_order(hwnd, _insert_after) { return 0; }
                }
                if let Some(w) = p.windows.get_mut(hwnd) {
                    let old_pos = (w.x, w.y);
                    let old_size = (w.width, w.height);
                    if (flags & 0x0002) == 0 {
                        // !SWP_NOMOVE
                        w.x = sx;
                        w.y = sy;
                    }
                    if (flags & 0x0001) == 0 && scx > 0 && scy > 0 {
                        // !SWP_NOSIZE
                        w.width = scx as u32;
                        w.height = scy as u32;
                    }
                    let was_visible = w.visible();
                    if flags & 0x0080 != 0 { w.set_visible(false); }
                    else if flags & 0x0040 != 0 { w.set_visible(true); }
                    let moved = old_pos != (w.x, w.y);
                    let resized = old_size != (w.width, w.height);
                    let vis_changed = was_visible != w.visible();
                    if !publish_bounds(w) { return 0; }
                    if vis_changed { core_api::ww_set_visible(hwnd, w.visible(), false); }
                    let mut wp_flags = flags & !0x0003;
                    if !resized { wp_flags |= 0x0001; }
                    if !moved { wp_flags |= 0x0002; }
                    if vis_changed { wp_flags |= 0x8000; }
                    Some((
                        root_native(hwnd),
                        vis_changed,
                        resized,
                        moved,
                        (w.x, w.y, w.width as i32, w.height as i32, wp_flags, w.wnd_proc, w.owner_tid),
                        native_client_geometry(w),
                    ))
                } else {
                    None
                }
            } else {
                None
            };
            if let Some((native_id, changed, resized, moved, (wx, wy, ww, wh, wp_flags, wnd_proc, owner), geom)) = sync {
                if native_id != 0 && (resized || (flags & 0x0020) != 0) {
                    probe_nc_calcsize(teb, hwnd);
                    if root_native(hwnd) != native_id || cp2077::wndproc(hwnd) != wnd_proc { return 0; }
                }
                if native_id != 0 && geom.width > 0 && geom.height > 0 {
                    sync_window_presentation(hwnd, native_id, changed);
                }
                if changed || resized || moved {
                    sync_subsurfaces_for(hwnd);
                }
                if (changed || resized || moved) && wnd_proc != 0 && teb != 0 && current_win64_tid(teb) == owner {
                    #[repr(C)]
                    #[derive(Clone, Copy)]
                    struct WindowPos {
                        hwnd: u64,
                        insert_after: u64,
                        x: i32,
                        y: i32,
                        cx: i32,
                        cy: i32,
                        flags: u32,
                        _pad: u32,
                    }
                    let wp = cp2077::alloc(core::mem::size_of::<WindowPos>(), false);
                    if wp != 0 {
                        let _ = crate::win64_extended::put(
                            wp,
                            WindowPos {
                                hwnd,
                                insert_after: _insert_after,
                                x: wx,
                                y: wy,
                                cx: ww,
                                cy: wh,
                                flags: wp_flags,
                                _pad: 0,
                            },
                        );
                        call_wndproc(wnd_proc, hwnd, 0x0047, 0, wp, teb);
                        let _ = cp2077::free(wp);
                    }
                }
                if changed || resized {
                    window_changed(teb, hwnd, changed, resized, flags & 8 == 0);
                }
                1
            } else {
                0
            }
        })
    }
}
}

#[repr(C)]
#[derive(Clone, Copy)]
struct VkInstanceCreateInfoRaw {
    s_type: u32,
    _pad0: u32,
    p_next: u64,
    flags: u32,
    _pad1: u32,
    p_application_info: u64,
    enabled_layer_count: u32,
    _pad2: u32,
    pp_enabled_layer_names: *const *const c_char,
    enabled_extension_count: u32,
    _pad3: u32,
    pp_enabled_extension_names: *const *const c_char,
}

unsafe fn read_ansi_string(ptr: *const u8, max_len: usize) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    unsafe {
        let mut len = 0usize;
        while len < max_len && *ptr.add(len) != 0 {
            len += 1;
        }
        let bytes = core::slice::from_raw_parts(ptr, len);
        Some(String::from_utf8_lossy(bytes).into_owned())
    }
}

unsafe fn read_wide_string(ptr: *const u16, max_len: usize) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    unsafe {
        let mut len = 0usize;
        while len < max_len && ptr.add(len).read_unaligned() != 0 {
            len += 1;
        }
        if !ptr.is_aligned() {
            let units: Vec<_> = (0..len).map(|i| ptr.add(i).read_unaligned()).collect();
            return Some(String::from_utf16_lossy(&units));
        }
        let units = core::slice::from_raw_parts(ptr, len);
        Some(String::from_utf16_lossy(units))
    }
}

unsafe fn read_wide_counted(ptr: *const u16, count: i32) -> String {
    if ptr.is_null() {
        return String::new();
    }
    unsafe {
        if count < 0 {
            read_wide_string(ptr, 4096).unwrap_or_default()
        } else {
            let len = (count as usize).min(4096);
            if !ptr.is_aligned() {
                let units: Vec<_> = (0..len).map(|i| ptr.add(i).read_unaligned()).collect();
                return String::from_utf16_lossy(&units);
            }
            let slice = core::slice::from_raw_parts(ptr, len);
            String::from_utf16_lossy(slice)
        }
    }
}

fn file_attributes_common(teb: u64, raw: &str) -> u32 {
    use crate::win64_page_cache::{CachedFileKind, StatMetaLookup};
    let norm = normalize_win_path_fast(raw);
    match crate::win64_page_cache::lookup_stat_meta(norm.as_str()) {
        Some(StatMetaLookup::Present(stat)) => {
            return if stat.kind == CachedFileKind::Directory {
                0x10 // FILE_ATTRIBUTE_DIRECTORY
            } else {
                0x80 // FILE_ATTRIBUTE_NORMAL
            };
        }
        Some(StatMetaLookup::NotFound) => {
            win32_set_last_error_teb(teb, 2);
            return u32::MAX;
        }
        None => {}
    }
    let Ok(backend) = get_backend() else {
        win32_set_last_error_teb(teb, 2);
        return u32::MAX;
    };
    let Some((_, stat)) = resolve_ext4_path_with_stat(backend, norm.as_str()) else {
        win32_set_last_error_teb(teb, 2);
        return u32::MAX;
    };
    if stat.kind == CachedFileKind::Directory {
        0x10 // FILE_ATTRIBUTE_DIRECTORY
    } else {
        0x80 // FILE_ATTRIBUTE_NORMAL
    }
}

fn physical_output_size() -> (u32, u32) {
    let mut out = NativeOutput {
        geometry: Geometry::default(),
        refresh: 0,
    };
    if unsafe { aluminos_window_v1_output(0, &mut out) } != 0
        && out.geometry.width > 0
        && out.geometry.height > 0
    {
        (out.geometry.width, out.geometry.height)
    } else {
        (1920, 1080)
    }
}

pub(crate) fn primary_output_size() -> (u32, u32) {
    let packed = DISPLAY_MODE_OVERRIDE.load(Ordering::Acquire);
    if packed != 0 {
        let w = (packed >> 32) as u32;
        let h = packed as u32;
        if w > 0 && h > 0 {
            return (w, h);
        }
    }
    physical_output_size()
}

#[repr(C)]
struct Win32CreateStruct {
    lp_create_params: u64,
    h_instance: u64,
    h_menu: u64,
    hwnd_parent: u64,
    cy: i32,
    cx: i32,
    y: i32,
    x: i32,
    style: i32,
    _pad0: u32,
    lpsz_name: u64,
    lpsz_class: u64,
    dw_ex_style: u32,
    _pad1: u32,
}
const _: () = {
    assert!(core::mem::size_of::<Win32CreateStruct>() == 80);
    assert!(core::mem::offset_of!(Win32CreateStruct, lp_create_params) == 0x00);
    assert!(core::mem::offset_of!(Win32CreateStruct, h_instance) == 0x08);
    assert!(core::mem::offset_of!(Win32CreateStruct, cy) == 0x20);
    assert!(core::mem::offset_of!(Win32CreateStruct, lpsz_name) == 0x38);
    assert!(core::mem::offset_of!(Win32CreateStruct, dw_ex_style) == 0x48);
};

// Called with kernel GS and without the process or GDI locks.
fn remove_window(hwnd: u64) -> bool {
    retire_windows(WindowRemoval::Handle(hwnd))
}

enum WindowRemoval {
    Handle(u64),
    Thread(u64),
    Process(u32),
}

fn retire_windows(removal: WindowRemoval) -> bool {
    let (removed_hwnds, nids) = {
        let mut guard = ACTIVE.lock();
        let Some(p) = guard.as_mut() else { return false };
        let windows = &mut p.windows;
        match removal {
            WindowRemoval::Handle(h) => { core_api::ww_destroy_window(h); }
            WindowRemoval::Thread(tid) => {
                core_api::ww_retire_thread(tid);
                windows.payloads.retain(|_, (owner, _)| *owner != tid);
                windows.unseen.remove(&tid);
                windows.quit.remove(&tid);
            }
            WindowRemoval::Process(pid) => {
                core_api::ww_retire_process(pid);
                windows.input.retire_process_classes(pid);
                if pid == p.pid as u32 {
                    windows.payloads.clear();
                    windows.unseen.clear();
                    windows.quit.clear();
                }
            }
        }
        let mut removed = Vec::new();
        windows.records.retain_mut(|w| {
            if core_api::ww_info(w.hwnd).hwnd == 0 {
                removed.push(w.hwnd);
                return false;
            }
            if w.parent != 0 && core_api::ww_info(w.parent).hwnd == 0 { w.parent = 0; }
            true
        });
        for &h in &removed { windows.updates.remove(&h); }
        // A retired subtree may have messages on a surviving peer's FIFO.
        let mut affected: Vec<_> = windows.payloads.values().filter_map(|(tid, m)|
            removed.contains(&m.hwnd).then_some(*tid)).collect();
        affected.sort_unstable();
        affected.dedup();
        for tid in affected {
            while windows.select(tid, true, |m| removed.contains(&m.lparam)).is_some() {}
        }
        WIN32_HAS_MESSAGES.store(!windows.is_message_queue_empty(), Ordering::Release);
        let mut nids = Vec::new();
        loop {
            let nid = core_api::ww_pop_retired_native();
            if nid == 0 { break; }
            nids.push(nid);
        }
        (removed, nids)
    };
    let changed = !removed_hwnds.is_empty();
    for h in removed_hwnds {
        crate::win64_user_gdi_ext::retire_timers(Some(h), 0);
        crate::win64_gdi::forget_window(h);
    }
    for nid in nids {
        unsafe { aluminos_window_v1_destroy(nid) };
    }
    changed
}

// USER callbacks can re-enter and destroy or resize the window. Never hold
// the application lock across one and re-read the target after a callback.
fn window_changed(teb: u64, hwnd: u64, show: bool, size: bool, repaint: bool) {
    use aluminos_win64::window::WM_SHOWWINDOW;
    for msg in [WM_SHOWWINDOW, WM_SIZE] {
        if (msg == WM_SHOWWINDOW && !show) || (msg == WM_SIZE && !size) { continue; }
        let (proc, owner, wparam, lparam) = {
            let guard = ACTIVE.lock();
            let Some(w) = guard.as_ref().and_then(|p| p.windows.get(hwnd)) else { return };
            if w.wnd_proc == 0 { return; }
            let (wp, lp) = if msg == WM_SHOWWINDOW {
                (u64::from(w.visible()), 0)
            } else {
                let r = w.client_rect();
                (0, u64::from(r.right as u16) | (u64::from(r.bottom as u16) << 16))
            };
            (w.wnd_proc, w.owner_tid, wp, lp)
        };
        if teb != 0 && current_win64_tid(teb) == owner {
            call_wndproc(proc, hwnd, msg, wparam, lparam, teb);
        } else {
            win32_post_message(hwnd, msg, wparam, lparam);
        }
    }
    if repaint && cp2077::window_visible(hwnd) { cp2077::invalidate(hwnd, None, true); }
}

pub(crate) fn thread_dpi_unaware_scale(teb: u64) -> Option<u32> {
    let local = if teb != 0 {
        crate::win64_extended::get::<i32>(teb + aluminos_win64::teb::TEB_DPI_CONTEXT).unwrap_or(0)
    } else {
        0
    };
    let ctx = aluminos_win64::teb::effective_dpi_context(
        local,
        crate::win64_shell_net::process_dpi_context(),
    );
    let dpi = crate::desktop_window::desktop_dpi();
    (dpi > 96 && aluminos_win64::teb::dpi_awareness(ctx) == Some(0)).then_some(dpi)
}

pub(crate) fn scale_thread_to_physical(v: i32, teb: u64) -> i32 {
    match thread_dpi_unaware_scale(teb) {
        Some(dpi) => (i64::from(v) * i64::from(dpi) / 96) as i32,
        None => v,
    }
}

pub(crate) fn scale_physical_to_thread(v: i32, teb: u64) -> i32 {
    match thread_dpi_unaware_scale(teb) {
        Some(dpi) => (i64::from(v) * 96 / i64::from(dpi)) as i32,
        None => v,
    }
}

fn scale_rect_to_thread(r: WinRect, teb: u64) -> WinRect {
    WinRect {
        left: scale_physical_to_thread(r.left, teb),
        top: scale_physical_to_thread(r.top, teb),
        right: scale_physical_to_thread(r.right, teb),
        bottom: scale_physical_to_thread(r.bottom, teb),
    }
}

fn scale_msg_to_thread(mut m: WinMsg, teb: u64) -> WinMsg {
    if thread_dpi_unaware_scale(teb).is_none() {
        return m;
    }
    m.pt = WinPoint {
        x: scale_physical_to_thread(m.pt.x, teb),
        y: scale_physical_to_thread(m.pt.y, teb),
    };
    let is_mouse_lparam = matches!(
        m.message,
        WM_MOUSEMOVE
            | WM_LBUTTONDOWN
            | WM_LBUTTONUP
            | WM_RBUTTONDOWN
            | WM_RBUTTONUP
            | WM_MBUTTONDOWN
            | WM_MBUTTONUP
            | WM_XBUTTONDOWN
            | WM_XBUTTONUP
            | WM_MOUSEWHEEL
            | WM_MOUSEHWHEEL
            | WM_POINTERUPDATE
            | WM_POINTERDOWN
            | WM_POINTERUP
            | 0x0084 // WM_NCHITTEST
            | 0x00A1 // WM_NCLBUTTONDOWN
    );
    if is_mouse_lparam {
        let x = (m.lparam as u16) as i16 as i32;
        let y = ((m.lparam >> 16) as u16) as i16 as i32;
        let sx = scale_physical_to_thread(x, teb) as i16 as u16;
        let sy = scale_physical_to_thread(y, teb) as i16 as u16;
        m.lparam = (u64::from(sy) << 16) | u64::from(sx);
    }
    m
}

pub(crate) fn thread_output_size(teb: u64) -> (u32, u32) {
    let (w, h) = primary_output_size();
    match thread_dpi_unaware_scale(teb) {
        Some(dpi) => ((w * 96 / dpi).max(1), (h * 96 / dpi).max(1)),
        None => (w, h),
    }
}

pub(crate) fn call_wndproc(
    wnd_proc: u64,
    hwnd: u64,
    msg: u32,
    wparam: u64,
    lparam: u64,
    teb: u64,
) -> u64 {
    if wnd_proc == 0 || teb == 0 {
        return 0;
    }
    let prev = crate::win64_extended::get::<i32>(teb + aluminos_win64::teb::TEB_DPI_CONTEXT).unwrap_or(0);
    let win_ctx = ACTIVE.lock().as_ref().and_then(|p| p.windows.get(hwnd).map(|w| w.dpi_context));
    if let Some(ctx) = win_ctx && ctx != 0 {
        let _ = crate::win64_extended::put(teb + aluminos_win64::teb::TEB_DPI_CONTEXT, ctx);
    }
    let result = crate::win64_extended::callback(wnd_proc, [hwnd, u64::from(msg), wparam, lparam], teb);
    if win_ctx.is_some() {
        let _ = crate::win64_extended::put(teb + aluminos_win64::teb::TEB_DPI_CONTEXT, prev);
    }
    result
}

pub(crate) fn effective_process_dpi() -> u32 {
    let ctx = crate::win64_shell_net::process_dpi_context();
    if aluminos_win64::teb::dpi_awareness(ctx).unwrap_or(0) == 0 {
        96
    } else {
        crate::desktop_window::desktop_dpi()
    }
}

pub(crate) fn window_effective_dpi(hwnd: u64) -> u32 {
    let ctx = ACTIVE
        .lock()
        .as_ref()
        .and_then(|p| p.windows.get(hwnd).map(|w| w.dpi_context))
        .unwrap_or_else(crate::win64_shell_net::process_dpi_context);
    if aluminos_win64::teb::dpi_awareness(ctx).unwrap_or(0) == 0 {
        96
    } else {
        crate::desktop_window::desktop_dpi()
    }
}

pub(crate) fn set_dwm_frame_extended(hwnd: u64, extended: bool) {
    let native_id = {
        let mut guard = ACTIVE.lock();
        let Some(w) = guard.as_mut().and_then(|p| p.windows.get_mut(hwnd)) else { return };
        w.dwm_extended = extended;
        publish_bounds(w);
        root_native(hwnd)
    };
    if native_id != 0 {
        sync_window_presentation(hwnd, native_id, false);
    }
}

pub(crate) fn window_screen_rect(hwnd: u64) -> Option<WinRect> {
    ACTIVE.lock().as_ref()?.windows.screen_rect(hwnd)
}

fn probe_nc_calcsize(teb: u64, hwnd: u64) {
    if teb == 0 {
        return;
    }
    let (wnd_proc, owner, proposed) = {
        let guard = ACTIVE.lock();
        let Some(w) = guard.as_ref().and_then(|p| p.windows.get(hwnd)) else { return };
        if root_native(hwnd) == 0 || w.wnd_proc == 0 || w.width == 0 || w.height == 0 {
            return;
        }
        let proposed = WinRect {
            left: w.x,
            top: w.y,
            right: w.x.saturating_add(w.width as i32),
            bottom: w.y.saturating_add(w.height as i32),
        };
        (w.wnd_proc, w.owner_tid, proposed)
    };
    if current_win64_tid(teb) != owner {
        return;
    }
    let params = cp2077::alloc(64, true);
    if params == 0 {
        return;
    }
    crate::win64_extended::put(params, [proposed, proposed, proposed]);
    crate::win64_extended::put(params + 48, 0u64);
    crate::win64_extended::callback(
        wnd_proc,
        [hwnd, u64::from(aluminos_win64::window::WM_NCCALCSIZE), 1, params],
        teb,
    );
    let returned = crate::win64_extended::get::<WinRect>(params).unwrap_or(proposed);
    cp2077::free(params);
    let native_id = {
        let mut guard = ACTIVE.lock();
        let Some(w) = guard.as_mut().and_then(|p| p.windows.get_mut(hwnd)) else { return };
        if (w.x, w.y) != (proposed.left, proposed.top)
            || w.x.saturating_add(w.width as i32) != proposed.right
            || w.y.saturating_add(w.height as i32) != proposed.bottom
            || returned.left < proposed.left || returned.top < proposed.top
            || returned.right > proposed.right || returned.bottom > proposed.bottom
            || returned.right < returned.left || returned.bottom < returned.top { return; }
        w.apply_nc_calcsize(proposed, returned);
        publish_bounds(w);
        root_native(hwnd)
    };
    if native_id != 0 {
        sync_window_presentation(hwnd, native_id, false);
    }
}

fn native_client_geometry(w: &aluminos_win64::window::WindowState) -> Geometry {
    let client = w.client_rect();
    let width = if client.right > 0 { client.right as u32 } else { w.width };
    let height = if client.bottom > 0 { client.bottom as u32 } else { w.height };
    Geometry { x: w.x, y: w.y, width, height }
}

fn set_native_geometry(id: u64, geom: &mut Geometry) {
    unsafe { aluminos_window_v1_geometry(id, geom) };
}

fn sync_subsurfaces_for(hwnd: u64) {
    let updates: Vec<(u64, u64, aluminos_scene::Rect, (u32, u32), bool)> = {
        let guard = ACTIVE.lock();
        let Some(p) = guard.as_ref() else { return };
        p.windows.records.iter().filter_map(|w| {
                let sub = w.hwnd;
                let info = core_api::ww_info(sub);
                if info.parent == 0 || info.native == 0 || (sub != hwnd && !p.windows.is_child(hwnd, sub)) {
                    return None;
                }
                let sub_nid = info.native;
                let (parent_nid, clipped, own, visible) = p.windows.subsurface_layout(sub)?;
                let rect = aluminos_scene::Rect {
                    x: clipped.left,
                    y: clipped.top,
                    width: clipped.right.saturating_sub(clipped.left).max(0) as u32,
                    height: clipped.bottom.saturating_sub(clipped.top).max(0) as u32,
                };
                Some((sub_nid, parent_nid, rect, own, visible))
            })
            .collect()
    };
    for (sub_nid, parent_nid, rect, (own_w, own_h), visible) in updates {
        let mut geom = Geometry {
            x: 0,
            y: 0,
            width: own_w.max(1),
            height: own_h.max(1),
        };
        set_native_geometry(sub_nid, &mut geom);
        crate::desktop_window::set_subsurface(sub_nid, parent_nid, rect, visible);
    }
}

fn sync_window_presentation(hwnd: u64, id: u64, visibility_changed: bool) {
    let output = primary_output_size();
    let (visible, fullscreen, csd, mut geom) = {
        let guard = ACTIVE.lock();
        let Some(w) = guard.as_ref().and_then(|p| p.windows.get(hwnd)) else { return };
        (w.visible(), w.borderless_fullscreen(output), w.uses_client_decorations(), native_client_geometry(w))
    };
    crate::native_application::set_client_decorated(id, csd);
    if geom.width > 0 && geom.height > 0 {
        set_native_geometry(id, &mut geom);
        if geom.x.unsigned_abs() <= 100_000 && geom.y.unsigned_abs() <= 100_000 {
            crate::desktop_window::set_position(id, geom.x, geom.y);
        }
    }
    if visibility_changed {
        unsafe { aluminos_window_v1_visible(id, i32::from(visible)) };
        crate::desktop_window::set_visible(id, visible);
        if !visible {
            return;
        }
    }
    if visible {
        crate::native_application::set_scaled_fullscreen(id, fullscreen);
        if visibility_changed {
            crate::win64_gdi::present_window_surface(hwnd);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn create_win32_window_common(
    ex_style: u32,
    class_arg: u64,
    class_name: Option<&str>,
    title: &str,
    title_ptr: u64,
    style: u32,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    owner_tid: u64,
    teb: u64,
    parent: u64,
    menu: u64,
    instance: u64,
    param: u64,
) -> u64 {
    let ww = if width == CW_USEDEFAULT || width <= 0 {
        1280u32
    } else {
        width as u32
    };
    let wh = if height == CW_USEDEFAULT || height <= 0 {
        720u32
    } else {
        height as u32
    };
    let is_child_or_msg = style & 0x4000_0000 != 0 || parent == HWND_MESSAGE;
    let structural = if is_child_or_msg { parent } else { 0 };
    let owner = if is_child_or_msg || parent == DESKTOP_WINDOW { 0 } else { parent };
    let pid = win32_get_current_process_id();
    ensure_user_queue();
    let (out_w, out_h) = primary_output_size();
    let wx = if x == CW_USEDEFAULT || (!is_child_or_msg && x.unsigned_abs() > 100_000) {
        (out_w.saturating_sub(ww) / 2) as i32
    } else {
        x
    };
    let wy = if y == CW_USEDEFAULT || (!is_child_or_msg && y.unsigned_abs() > 100_000) {
        (out_h.saturating_sub(wh) / 2) as i32
    } else {
        y
    };
    let mut native_id = 0u64;
    if !is_child_or_msg && ensure_desktop_started() {
        let mut geom = Geometry {
            x: wx,
            y: wy,
            width: ww,
            height: wh,
        };
        let mut c_title = Vec::with_capacity(title.len() + 1);
        c_title.extend_from_slice(title.as_bytes());
        c_title.push(0);
        native_id = unsafe { aluminos_window_v1_create(c_title.as_ptr().cast(), &mut geom) };
    }
    let local = if teb == 0 { 0 } else {
        crate::win64_extended::get::<i32>(teb + aluminos_win64::teb::TEB_DPI_CONTEXT).unwrap_or(0)
    };
    let dpi_context = aluminos_win64::teb::effective_dpi_context(
        local, crate::win64_multiprocess::dpi_context(win32_get_current_process_id()),
    );
    let created = (|| {
        let mut guard = ACTIVE.lock();
        let p = guard.as_mut()?;
        if !core_api::ww_has_queue(pid, owner_tid) || !p.windows.valid_link(0, owner) { return None; }
        let class_id = class_name.map_or(ClassId::Atom(class_arg as u16), ClassId::Name);
        let (class_name, class_atom, wnd_proc) = p.windows.class(pid, class_id)?;
        p.windows.records.try_reserve(1).ok()?;
        let mut w = WindowState {
            owner_pid: pid, owner_tid, hwnd: 0, parent: owner, native_id: 0,
            has_menu: menu != 0 && !is_child_or_msg, class_name, class_atom, wnd_proc,
            title: title.into(), x: wx, y: wy, width: ww, height: wh, style, ex_style, user_data: 0,
            dpi_context, client_decorated: style & 0x4000_0000 == 0 && style & 0x00c0_0000 != 0x00c0_0000,
            dwm_extended: false, nc_probed: false, nc_frame: None,
        };
        let hwnd = core_api::ww_create_window(pid, owner_tid, structural, native_id, window_bounds(&w), w.visible());
        if hwnd == 0 { return None; }
        w.hwnd = hwnd;
        publish_bounds(&w);
        p.windows.records.insert(0, w);
        Some((hwnd, wnd_proc))
    })();
    let Some((hwnd, wnd_proc)) = created else {
        crate::application_runtime::log_line(format_args!(
            "AluminOS: win64-window-create-fail class={class_name:?} atom={class_arg:#x} style={style:#x} parent={parent:#x}"
        ));
        if native_id != 0 && core_api::ww_hwnd_for_native(native_id) == 0 {
            unsafe { aluminos_window_v1_destroy(native_id) };
        }
        return 0;
    };
    if native_id != 0 {
        sync_window_presentation(hwnd, native_id, true);
    }
    crate::application_runtime::log_line(format_args!(
        "AluminOS: win64-window-create tid={owner_tid} hwnd={hwnd:#x} native_id={native_id} w={ww} h={wh} style={style:#x} wndproc={wnd_proc:#x} param={param:#x}"
    ));
    if wnd_proc != 0 && teb != 0 {
        let cs = Win32CreateStruct {
            lp_create_params: param,
            h_instance: instance,
            h_menu: menu,
            hwnd_parent: parent,
            cy: wh as i32,
            cx: ww as i32,
            y: wy,
            x: wx,
            style: style as i32,
            _pad0: 0,
            lpsz_name: title_ptr,
            lpsz_class: class_arg,
            dw_ex_style: ex_style,
            _pad1: 0,
        };
        let cs_ptr = &cs as *const Win32CreateStruct as u64;
        let ok = unsafe {
            let nc = call_win64_callback(wnd_proc, hwnd, u64::from(WM_NCCREATE), 0, cs_ptr, teb) as i64;
            let current = cp2077::wndproc(hwnd);
            if nc == 0 || current == 0 {
                false
            } else {
                let cr = call_win64_callback(current, hwnd, u64::from(WM_CREATE), 0, cs_ptr, teb) as i64;
                cr != -1 && core_api::ww_info(hwnd).hwnd != 0
            }
        };
        if !ok {
            remove_window(hwnd);
            return 0;
        }
        if native_id != 0 {
            probe_nc_calcsize(teb, hwnd);
        }
        let visible = cp2077::window_visible(hwnd);
        window_changed(teb, hwnd, visible, true, visible);
    }
    ACTIVE.lock().as_ref().map_or(0, |_| core_api::ww_info(hwnd).hwnd)
}

#[repr(align(64))]
struct AlignedAtomicU64(AtomicU64);

const PROF_CPU_SLOTS: usize = 64;
static PROF_FILE_IO_CPU: [AlignedAtomicU64; PROF_CPU_SLOTS] =
    [const { AlignedAtomicU64(AtomicU64::new(0)) }; PROF_CPU_SLOTS];
static PROF_FILE_CACHE_MISS_CPU: [AlignedAtomicU64; PROF_CPU_SLOTS] =
    [const { AlignedAtomicU64(AtomicU64::new(0)) }; PROF_CPU_SLOTS];

#[inline]
fn prof_cpu_slot() -> usize {
    read_teb_home_cpu(current_teb_raw())
        .unwrap_or_else(|| crate::arch::runtime::current_cpu_index().unwrap_or(0))
        % PROF_CPU_SLOTS
}

#[inline]
fn prof_inc_file_io() {
    PROF_FILE_IO_CPU[prof_cpu_slot()].0.fetch_add(1, Ordering::Relaxed);
}

#[inline]
fn prof_inc_file_cache_miss() {
    PROF_FILE_CACHE_MISS_CPU[prof_cpu_slot()].0.fetch_add(1, Ordering::Relaxed);
}

fn prof_load_file_io() -> u64 {
    PROF_FILE_IO_CPU.iter().map(|c| c.0.load(Ordering::Relaxed)).sum()
}

fn prof_load_file_cache_miss() -> u64 {
    PROF_FILE_CACHE_MISS_CPU.iter().map(|c| c.0.load(Ordering::Relaxed)).sum()
}

static SEH_RAISE_LOGGED: AtomicUsize = AtomicUsize::new(0);
static SEH_RESUME_LOGGED: AtomicUsize = AtomicUsize::new(0);
static PROF_HEAP_LARGE: AtomicU64 = AtomicU64::new(0);
static PROF_HEAP_SLOW: AtomicU64 = AtomicU64::new(0);
static PROF_HEAP_REALLOC: AtomicU64 = AtomicU64::new(0);
static PROF_SRW_SLOW: AtomicU64 = AtomicU64::new(0);
static PROF_HEAP_LARGE_FREE: AtomicU64 = AtomicU64::new(0);
static PROF_VALLOC: AtomicU64 = AtomicU64::new(0);
static PROF_VFREE: AtomicU64 = AtomicU64::new(0);
static PROF_VA_HIT: AtomicU64 = AtomicU64::new(0);
static PROF_VA_HUGE: AtomicU64 = AtomicU64::new(0);
static PROF_VA_RES_ONLY: AtomicU64 = AtomicU64::new(0);
static PROF_VA_MISS_PROT: AtomicU64 = AtomicU64::new(0);
static PROF_VA_MISS_BIG: AtomicU64 = AtomicU64::new(0);
static PROF_VA_EVICT: AtomicU64 = AtomicU64::new(0);
static PROF_LAZY_FAULTS: AtomicU64 = AtomicU64::new(0);
static PROF_VA_LAZY_HIT: AtomicU64 = AtomicU64::new(0);
static PROF_VA_ZERO_BYTES: AtomicU64 = AtomicU64::new(0);
static PROF_SYNC_SPIN_HIT: AtomicU64 = AtomicU64::new(0);
static PROF_SYNC_PARK: AtomicU64 = AtomicU64::new(0);
static PROF_THREADS: AtomicU64 = AtomicU64::new(0);

static TRACE_QUERIES: AtomicU64 = AtomicU64::new(0);

fn prof_reset() {
    TRACE_QUERIES.store(0, Ordering::Relaxed);
    PROF_HEAP_LARGE.store(0, Ordering::Relaxed);
    PROF_HEAP_SLOW.store(0, Ordering::Relaxed);
    PROF_HEAP_REALLOC.store(0, Ordering::Relaxed);
    for slot in &PROF_FILE_IO_CPU {
        slot.0.store(0, Ordering::Relaxed);
    }
    for slot in &PROF_FILE_CACHE_MISS_CPU {
        slot.0.store(0, Ordering::Relaxed);
    }
    PROF_SRW_SLOW.store(0, Ordering::Relaxed);
    PROF_HEAP_LARGE_FREE.store(0, Ordering::Relaxed);
    PROF_VALLOC.store(0, Ordering::Relaxed);
    PROF_VFREE.store(0, Ordering::Relaxed);
    PROF_VA_HIT.store(0, Ordering::Relaxed);
    PROF_VA_HUGE.store(0, Ordering::Relaxed);
    PROF_VA_RES_ONLY.store(0, Ordering::Relaxed);
    PROF_VA_MISS_PROT.store(0, Ordering::Relaxed);
    PROF_VA_MISS_BIG.store(0, Ordering::Relaxed);
    PROF_VA_EVICT.store(0, Ordering::Relaxed);
    PROF_LAZY_FAULTS.store(0, Ordering::Relaxed);
    PROF_VA_LAZY_HIT.store(0, Ordering::Relaxed);
    PROF_VA_ZERO_BYTES.store(0, Ordering::Relaxed);
    PROF_SYNC_SPIN_HIT.store(0, Ordering::Relaxed);
    PROF_SYNC_PARK.store(0, Ordering::Relaxed);
    PROF_THREADS.store(0, Ordering::Relaxed);
}

enum SehOp {
    LookupFunctionEntry {
        pc: u64,
        image_base_out: u64,
    },
    VirtualUnwind {
        handler_type: u32,
        image_base: u64,
        control_pc: u64,
        func_entry: u64,
        ctx_ptr: u64,
        handler_data_out: u64,
        establisher_out: u64,
        ctx_ptrs: u64,
    },
    RaiseException {
        code: u32,
        flags: u32,
        num_args: u32,
        args: u64,
        ctx_ptr: *mut u8,
    },
    RtlUnwindEx {
        target_frame: u64,
        target_ip: u64,
        exc_rec: u64,
        ret_val: u64,
        ctx_record: u64,
        captured_ctx: *mut u8,
    },
}

extern "C" fn win64_raise_exception_rust(
    code: u32,
    flags: u32,
    num_args: u32,
    args: u64,
    ctx_ptr: *mut u8,
) {
    let _ = seh_exec(SehOp::RaiseException {
        code,
        flags,
        num_args,
        args,
        ctx_ptr,
    });
}

extern "C" fn win64_rtl_unwind_ex_rust(
    target_frame: u64,
    target_ip: u64,
    exc_rec: u64,
    ret_val: u64,
    ctx_record: u64,
    captured_ctx: *mut u8,
) {
    let _ = seh_exec(SehOp::RtlUnwindEx {
        target_frame,
        target_ip,
        exc_rec,
        ret_val,
        ctx_record,
        captured_ctx,
    });
}

fn seh_addr_readable(p: &Win64Process, teb: u64, addr: u64, len: usize) -> bool {
    let Some(end) = addr.checked_add(len as u64) else {
        return false;
    };
    if addr == 0 || len == 0 {
        return false;
    }
    if p.stacks
        .get(&teb)
        .is_some_and(|s| addr >= s.start && end <= s.end)
    {
        return true;
    }
    if let Some(r) = p.find_region(addr) {
        if !r.contains(end - 1) {
            return false;
        }
        let first = ((addr - r.base()) / PAGE_BYTES) as usize;
        let last = ((end - 1 - r.base()) / PAGE_BYTES) as usize;
        return r
            .pages
            .intersecting(first, last + 1)
            .all(|s| s.committed && !s.guard && s.access != ReservationAccess::NoAccess);
    }
    HOST_ENV.get().is_some_and(|e| {
        e.host
            .normal_physical_extent(aluminos_memory::VirtAddr::new(addr), len as u64)
            .ok()
            .flatten()
            .is_some()
    })
}

fn seh_exec(op: SehOp) -> u64 {
    unsafe {
        let find_module = |pc: u64| -> Option<(u64, u64, u32, u32)> {
            with_kernel_gs(|_| {
                let guard = ACTIVE.lock();
                guard
                    .as_ref()?
                    .modules
                    .iter()
                    .find(|m| pc >= m.base && pc < m.end)
                    .map(|m| (m.base, m.end, m.pdata_rva, m.pdata_size))
            })
        };
        let find_module_by_base = |base: u64| -> Option<(u64, u64)> {
            with_kernel_gs(|_| {
                let guard = ACTIVE.lock();
                guard
                    .as_ref()?
                    .modules
                    .iter()
                    .find(|m| m.base == base || (base >= m.base && base < m.end))
                    .map(|m| (m.base, m.end))
            })
        };
        let lookup_entry = |pc: u64, image_base_out: u64| -> u64 {
            let Some((base, end, pdata_rva, pdata_size)) = find_module(pc) else {
                if image_base_out != 0 {
                    (image_base_out as *mut u64).write_unaligned(0);
                }
                return 0;
            };
            if image_base_out != 0 {
                (image_base_out as *mut u64).write_unaligned(base);
            }
            if pdata_size < 12 {
                return 0;
            }
            let Some(pdata_va) = base.checked_add(u64::from(pdata_rva)) else {
                return 0;
            };
            if pdata_va.checked_add(u64::from(pdata_size)).is_none_or(|e| e > end) {
                return 0;
            }
            let pdata = core::slice::from_raw_parts(pdata_va as *const u8, pdata_size as usize);
            let rva = (pc - base) as u32;
            lookup_runtime_function_index(pdata, rva)
                .map_or(0, |(idx, _)| pdata_va + (idx as u64) * 12)
        };
        let current_stack = || -> Option<core::ops::Range<u64>> {
            with_kernel_gs(|teb| ACTIVE.lock().as_ref().and_then(|p| p.stacks.get(&teb).cloned()))
        };
        let read_u64_checked = |stack: &Option<core::ops::Range<u64>>, addr: u64| -> Option<u64> {
            let end = addr.checked_add(8)?;
            if let Some(s) = stack {
                if addr >= s.start && end <= s.end {
                    return Some((addr as *const u64).read_unaligned());
                }
            }
            let ok = with_kernel_gs(|teb| {
                let guard = ACTIVE.lock();
                guard
                    .as_ref()
                    .is_some_and(|p| seh_addr_readable(p, teb, addr, 8))
            });
            ok.then(|| (addr as *const u64).read_unaligned())
        };
        let virtual_unwind_inner = |stack: &Option<core::ops::Range<u64>>,
                                    handler_type: u32,
                                    image_base: u64,
                                    control_pc: u64,
                                    func_entry: u64,
                                    ctx: &mut Win64Context,
                                    handler_data_out: u64,
                                    establisher_out: u64,
                                    ctx_ptrs: u64|
         -> Option<(u64, u64, u64)> {
            if func_entry == 0 || image_base == 0 {
                return None;
            }
            let (base, end) = find_module_by_base(image_base)
                .or_else(|| find_module(control_pc).map(|(b, e, _, _)| (b, e)))?;
            let image = core::slice::from_raw_parts(base as *const u8, (end - base) as usize);
            let func = (func_entry as *const RuntimeFunction).read_unaligned();
            let old_rip = ctx.rip;
            ctx.rip = control_pc;
            let step = match virtual_unwind_detailed(image, base, &func, ctx, &|a| {
                read_u64_checked(stack, a)
            }) {
                Ok(step) => step,
                Err(_) => {
                    ctx.rip = old_rip;
                    return None;
                }
            };
            if establisher_out != 0 {
                (establisher_out as *mut u64).write_unaligned(step.establisher_frame);
            }
            if ctx_ptrs != 0 {
                for i in 0..16usize {
                    if step.saved_xmm[i] != 0 {
                        ((ctx_ptrs + (i as u64) * 8) as *mut u64)
                            .write_unaligned(step.saved_xmm[i]);
                    }
                    if step.saved_int[i] != 0 {
                        ((ctx_ptrs + 128 + (i as u64) * 8) as *mut u64)
                            .write_unaligned(step.saved_int[i]);
                    }
                }
            }
            let want = (handler_type as u8) & (UNW_FLAG_EHANDLER | UNW_FLAG_UHANDLER);
            let (handler_va, handler_data_va) = if !step.in_prolog && (step.flags & want) != 0 {
                if let Some(hrva) = step.handler_rva {
                    (
                        base + u64::from(hrva),
                        step.handler_data_rva.map_or(0, |r| base + u64::from(r)),
                    )
                } else {
                    (0, 0)
                }
            } else {
                (0, 0)
            };
            if handler_data_out != 0 {
                (handler_data_out as *mut u64).write_unaligned(handler_data_va);
            }
            Some((handler_va, handler_data_va, step.establisher_frame))
        };

        match op {
            SehOp::LookupFunctionEntry { pc, image_base_out } => lookup_entry(pc, image_base_out),
            SehOp::VirtualUnwind {
                handler_type,
                image_base,
                control_pc,
                func_entry,
                ctx_ptr,
                handler_data_out,
                establisher_out,
                ctx_ptrs,
            } => {
                if ctx_ptr == 0 {
                    return 0;
                }
                let stack = current_stack();
                let ctx = &mut *(ctx_ptr as *mut Win64Context);
                virtual_unwind_inner(
                    &stack,
                    handler_type,
                    image_base,
                    control_pc,
                    func_entry,
                    ctx,
                    handler_data_out,
                    establisher_out,
                    ctx_ptrs,
                )
                .map_or(0, |(handler, _, _)| handler)
            }
            SehOp::RaiseException {
                code,
                flags,
                num_args,
                args,
                ctx_ptr,
            } => {
                let last_error = win32_get_last_error();
                let mut original_ctx = (*(ctx_ptr as *const Win64Context)).clone();
                // MS_VC_EXCEPTION (SetThreadName): log thread name and return cleanly.
                if code == 0x406d_1388 {
                    with_kernel_gs(|teb| {
                        let guard = ACTIVE.lock();
                        let Some(p) = guard.as_ref() else { return };
                        let word = |addr| {
                            seh_addr_readable(p, teb, addr, 8)
                                .then(|| (addr as *const u64).read_unaligned())
                        };
                        if num_args >= 3 && args != 0 {
                            if let (Some(name_ptr), Some(tid)) =
                                (word(args.wrapping_add(8)), word(args.wrapping_add(16)))
                            {
                                let mut buf = [0u8; 64];
                                let mut len = 0usize;
                                while len < buf.len()
                                    && seh_addr_readable(p, teb, name_ptr.wrapping_add(len as u64), 1)
                                {
                                    let b = (name_ptr.wrapping_add(len as u64) as *const u8)
                                        .read_unaligned();
                                    if b == 0 {
                                        break;
                                    }
                                    buf[len] = if b.is_ascii_graphic() || b == b' ' {
                                        b
                                    } else {
                                        b'?'
                                    };
                                    len += 1;
                                }
                                let name = core::str::from_utf8(&buf[..len]).unwrap_or("?");
                                crate::application_runtime::log_line(format_args!(
                                    "AluminOS: win64-thread-name tid={} name={name}",
                                    tid as u32
                                ));
                            }
                        }
                    });
                    return 0;
                }

                let mut exc_rec = ExceptionRecord {
                    exception_code: code,
                    exception_flags: flags & EXCEPTION_NONCONTINUABLE,
                    exception_record: 0,
                    exception_address: original_ctx.rip,
                    number_parameters: num_args.min(15),
                    _pad: 0,
                    exception_information: [0; 15],
                };
                if args != 0 && exc_rec.number_parameters > 0 {
                    with_kernel_gs(|teb| {
                        let guard = ACTIVE.lock();
                        let Some(p) = guard.as_ref() else { return };
                        for i in 0..exc_rec.number_parameters as usize {
                            let addr = args.wrapping_add((i as u64) * 8);
                            if seh_addr_readable(p, teb, addr, 8) {
                                exc_rec.exception_information[i] =
                                    (addr as *const u64).read_unaligned();
                            }
                        }
                    });
                }

                let stack = current_stack();
                // Log exception with caller and first non-CRT origin frame (rate-limited after 16).
                let raise_seq = SEH_RAISE_LOGGED.fetch_add(1, Ordering::Relaxed) + 1;
                if raise_seq <= 16 || raise_seq % 256 == 0 {
                    let mut probe = original_ctx.clone();
                    let mut origin_pc = original_ctx.rip;
                    for _ in 0..4 {
                        let mut ib = 0u64;
                        let fe = lookup_entry(probe.rip, &mut ib as *mut u64 as u64);
                        if fe == 0 {
                            break;
                        }
                        if virtual_unwind_inner(&stack, 0, ib, probe.rip, fe, &mut probe, 0, 0, 0)
                            .is_none()
                        {
                            break;
                        }
                        let is_crt = with_kernel_gs(|_| {
                            ACTIVE.lock().as_ref().is_some_and(|p| {
                                p.modules
                                    .iter()
                                    .find(|m| probe.rip >= m.base && probe.rip < m.end)
                                    .is_some_and(|m| {
                                        ["vcruntime140.dll", "vcruntime140_1.dll", "ucrtbase.dll"]
                                            .iter()
                                            .any(|c| m.name.eq_ignore_ascii_case(c))
                                    })
                            })
                        });
                        if !is_crt {
                            origin_pc = probe.rip;
                            break;
                        }
                    }
                    with_kernel_gs(|teb| {
                        let guard = ACTIVE.lock();
                        let Some(p) = guard.as_ref() else { return };
                        let fmt_pc = |pc: u64| -> (&str, u64) {
                            p.modules
                                .iter()
                                .find(|m| pc >= m.base && pc < m.end)
                                .map_or(("unknown", 0), |m| (m.name.as_str(), pc - m.base))
                        };
                        let (cname, crva) = fmt_pc(original_ctx.rip);
                        let (oname, orva) = fmt_pc(origin_pc);
                        crate::application_runtime::log_line(format_args!(
                            "AluminOS: win64-raise-exception n={raise_seq} code={code:#x} flags={flags:#x} args={num_args} last_error={last_error} caller={cname}+{crva:#x} rip={:#x} origin={oname}+{orva:#x}",
                            original_ctx.rip
                        ));
                        if code == 0x2047_4343 && exc_rec.number_parameters >= 1 {
                            let exc = exc_rec.exception_information[0];
                            let word = |addr| {
                                seh_addr_readable(p, teb, addr, 8)
                                    .then(|| (addr as *const u64).read_unaligned())
                            };
                            if word(exc) == Some(0x474e_5543_432b_2b00) {
                                if let Some(name) = exc
                                    .checked_sub(0x50)
                                    .and_then(word)
                                    .and_then(|ty| ty.checked_add(8))
                                    .and_then(word)
                                {
                                    let has_type = |expected: &[u8]| {
                                        seh_addr_readable(p, teb, name, expected.len())
                                            && core::slice::from_raw_parts(
                                                name as *const u8,
                                                expected.len(),
                                            ) == expected
                                    };
                                    if let Some(object) = exc.checked_add(0x40) {
                                        if has_type(b"St12system_error\0") {
                                            if let Some(addr) = object
                                                .checked_add(16)
                                                .filter(|a| seh_addr_readable(p, teb, *a, 4))
                                            {
                                                let value = (addr as *const i32).read_unaligned();
                                                crate::application_runtime::log_line(format_args!(
                                                    "AluminOS: win64-cxx-exc std::system_error code={value} last_error={last_error}"
                                                ));
                                            }
                                        } else if has_type(b"N4dxvk9DxvkErrorE\0") {
                                            if let (Some(data), Some(len)) =
                                                (word(object), object.checked_add(8).and_then(word))
                                            {
                                                if (1..512).contains(&len)
                                                    && seh_addr_readable(p, teb, data, len as usize)
                                                {
                                                    let bytes = core::slice::from_raw_parts(
                                                        data as *const u8,
                                                        len as usize,
                                                    );
                                                    if let Ok(message) = core::str::from_utf8(bytes)
                                                    {
                                                        crate::application_runtime::log_line(
                                                            format_args!(
                                                                "AluminOS: win64-cxx-exc (+0x40): {message}"
                                                            ),
                                                        );
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    });
                }

                // Push saved RaiseException context so RtlUnwindEx can bridge across this kernel frame.
                with_kernel_gs(|teb| {
                    if let Some(p) = ACTIVE.lock().as_mut() {
                        p.seh_dispatch_stacks
                            .entry(teb)
                            .or_default()
                            .push(original_ctx.clone());
                    }
                });

                // 1st-pass x64 SEH / C++ exception dispatch.
                let mut unwind_ctx = original_ctx.clone();
                for _ in 0..256 {
                    let control_pc = unwind_ctx.rip;
                    if control_pc == 0 {
                        break;
                    }
                    let mut image_base = 0u64;
                    let func_entry = lookup_entry(control_pc, &mut image_base as *mut u64 as u64);
                    if func_entry != 0 {
                        let Some((handler, handler_data, establisher_frame)) = virtual_unwind_inner(
                            &stack,
                            u32::from(UNW_FLAG_EHANDLER),
                            image_base,
                            control_pc,
                            func_entry,
                            &mut unwind_ctx,
                            0,
                            0,
                            0,
                        ) else {
                            break;
                        };
                        if handler != 0 {
                            let mut disp = DispatcherContext {
                                control_pc,
                                image_base,
                                function_entry: func_entry,
                                establisher_frame,
                                target_ip: 0,
                                context_record: &mut original_ctx as *mut Win64Context as u64,
                                language_handler: handler,
                                handler_data,
                                history_table: 0,
                                scope_index: 0,
                                fill0: 0,
                            };
                            let disposition = aluminos_win64_call_seh_handler(
                                handler,
                                &mut exc_rec as *mut ExceptionRecord as u64,
                                establisher_frame,
                                &mut original_ctx as *mut Win64Context as u64,
                                &mut disp as *mut DispatcherContext as u64,
                            );
                            if disposition == DISPOSITION_CONTINUE_EXECUTION
                                && (exc_rec.exception_flags & EXCEPTION_NONCONTINUABLE) == 0
                            {
                                with_kernel_gs(|teb| {
                                    if let Some(p) = ACTIVE.lock().as_mut() {
                                        if let Some(s) = p.seh_dispatch_stacks.get_mut(&teb) {
                                            s.pop();
                                        }
                                    }
                                });
                                aluminos_win64_restore_context(
                                    &original_ctx as *const Win64Context as *const u8,
                                );
                            }
                            if disposition == DISPOSITION_COLLIDED_UNWIND && disp.context_record != 0
                            {
                                unwind_ctx = (*(disp.context_record as *const Win64Context)).clone();
                            }
                        }
                    } else if find_module(control_pc).is_some() {
                        let Some(next_rip) = read_u64_checked(&stack, unwind_ctx.rsp) else {
                            break;
                        };
                        unwind_ctx.rip = next_rip;
                        unwind_ctx.rsp = unwind_ctx.rsp.wrapping_add(8);
                    } else {
                        // A cleanup handler can raise another exception. Search
                        // through the host boundary without consuming its frame.
                        let parent = with_kernel_gs(|teb| {
                            let guard = ACTIVE.lock();
                            let saved = guard.as_ref()?.seh_dispatch_stacks.get(&teb)?;
                            aluminos_win64::seh::dispatch_parent(saved, unwind_ctx.rsp, stack.as_ref()?).cloned()
                        });
                        let Some(saved) = parent else { break; };
                        unwind_ctx = saved;
                    }
                }

                with_kernel_gs(|teb| {
                    if let Some(p) = ACTIVE.lock().as_mut() {
                        if let Some(s) = p.seh_dispatch_stacks.get_mut(&teb) {
                            s.pop();
                        }
                    }
                    crate::application_runtime::log_line(format_args!(
                        "AluminOS: win64-seh-unhandled code={code:#x} rip={:#x}",
                        original_ctx.rip
                    ));
                });
                // Terminate only this Win64 process cleanly instead of returning
                // into MinGW/MSVC `ud2` and crashing the whole OS.
                win32_exit_process(code)
            }
            SehOp::RtlUnwindEx {
                target_frame,
                target_ip,
                exc_rec,
                ret_val,
                ctx_record,
                captured_ctx,
            } => {
                let mut ctx = (*(captured_ctx as *const Win64Context)).clone();
                let mut local_rec = ExceptionRecord {
                    exception_code: STATUS_UNWIND,
                    exception_flags: 0,
                    exception_record: 0,
                    exception_address: target_ip,
                    number_parameters: 0,
                    _pad: 0,
                    exception_information: [0; 15],
                };
                let rec_ptr: *mut ExceptionRecord = if exc_rec != 0 {
                    exc_rec as *mut ExceptionRecord
                } else {
                    &mut local_rec as *mut ExceptionRecord
                };
                (*rec_ptr).exception_flags |= EXCEPTION_UNWINDING;
                if target_frame == 0 {
                    (*rec_ptr).exception_flags |= EXCEPTION_EXIT_UNWIND;
                }
                let stack = current_stack();
                let mut cur_target_ip = target_ip;
                let mut reached = false;

                for _ in 0..256 {
                    let control_pc = ctx.rip;
                    if control_pc == 0 {
                        break;
                    }
                    let mut image_base = 0u64;
                    let func_entry =
                        lookup_entry(control_pc, &mut image_base as *mut u64 as u64);
                    // Bridge across our Rust kernel RaiseException frame back to saved PE context.
                    if func_entry == 0 && find_module(control_pc).is_none() {
                        let bridged = with_kernel_gs(|teb| {
                            let mut guard = ACTIVE.lock();
                            let s = guard.as_mut()?.seh_dispatch_stacks.get_mut(&teb)?;
                            while let Some(top) = s.last() {
                                if top.rsp > ctx.rsp {
                                    return s.pop();
                                }
                                s.pop();
                            }
                            None
                        });
                        if let Some(saved) = bridged {
                            ctx = saved;
                            continue;
                        }
                        break;
                    }
                    if func_entry == 0 {
                        let Some(next_rip) = read_u64_checked(&stack, ctx.rsp) else {
                            break;
                        };
                        ctx.rip = next_rip;
                        ctx.rsp = ctx.rsp.wrapping_add(8);
                        continue;
                    }
                    let mut next_ctx = ctx.clone();
                    let Some((mut handler, handler_data, mut establisher_frame)) =
                        virtual_unwind_inner(
                            &stack,
                            u32::from(UNW_FLAG_UHANDLER),
                            image_base,
                            control_pc,
                            func_entry,
                            &mut next_ctx,
                            0,
                            0,
                            0,
                        )
                    else {
                        break;
                    };
                    if target_frame != 0 && establisher_frame > target_frame {
                        with_kernel_gs(|_| {
                            crate::application_runtime::log_line(format_args!(
                                "AluminOS: win64-seh-overshoot target={target_frame:#x} est={establisher_frame:#x} rip={control_pc:#x}"
                            ));
                        });
                        break;
                    }
                    let is_target = target_frame != 0 && establisher_frame == target_frame;
                    if is_target {
                        (*rec_ptr).exception_flags |= EXCEPTION_TARGET_UNWIND;
                    }
                    if handler != 0 {
                        if ctx_record != 0 {
                            (ctx_record as *mut Win64Context).write_unaligned(ctx.clone());
                        }
                        let ctx_arg_ptr = if ctx_record != 0 {
                            ctx_record
                        } else {
                            &mut ctx as *mut Win64Context as u64
                        };
                        let mut disp = DispatcherContext {
                            control_pc,
                            image_base,
                            function_entry: func_entry,
                            establisher_frame,
                            target_ip: cur_target_ip,
                            context_record: ctx_arg_ptr,
                            language_handler: handler,
                            handler_data,
                            history_table: 0,
                            scope_index: 0,
                            fill0: 0,
                        };
                        for _ in 0..32 {
                            // Save the frame being cleaned up, not just the
                            // initial throw site. A second dispatch can target
                            // this frame from inside the personality handler.
                            let depth = with_kernel_gs(|teb| {
                                let mut guard = ACTIVE.lock();
                                let saved = guard.as_mut()?.seh_dispatch_stacks.entry(teb).or_default();
                                let depth = saved.len();
                                saved.push(ctx.clone());
                                Some(depth)
                            });
                            let disposition = aluminos_win64_call_seh_handler(
                                handler,
                                rec_ptr as u64,
                                establisher_frame,
                                ctx_arg_ptr,
                                &mut disp as *mut DispatcherContext as u64,
                            );
                            if let Some(depth) = depth {
                                with_kernel_gs(|teb| {
                                    if let Some(saved) = ACTIVE.lock().as_mut()
                                        .and_then(|p| p.seh_dispatch_stacks.get_mut(&teb)) {
                                        saved.truncate(depth);
                                    }
                                });
                            }
                            cur_target_ip = disp.target_ip;
                            if ctx_record != 0 {
                                ctx = (ctx_record as *const Win64Context).read_unaligned();
                            }
                            if disposition == DISPOSITION_COLLIDED_UNWIND {
                                establisher_frame = disp.establisher_frame;
                                handler = disp.language_handler;
                                if disp.context_record != 0 {
                                    next_ctx = (disp.context_record as *const Win64Context)
                                        .read_unaligned();
                                }
                                (*rec_ptr).exception_flags |= EXCEPTION_COLLIDED_UNWIND;
                                if handler == 0 {
                                    break;
                                }
                                continue;
                            }
                            break;
                        }
                    }
                    if is_target {
                        reached = true;
                        break;
                    }
                    ctx = next_ctx;
                }

                // RtlRestoreContext semantics (including STATUS_UNWIND_CONSOLIDATE & STATUS_LONGJUMP).
                ctx.rax = ret_val;
                ctx.rip = cur_target_ip;
                let exc_code = (*rec_ptr).exception_code;
                if exc_code == STATUS_UNWIND_CONSOLIDATE && (*rec_ptr).number_parameters >= 1 {
                    let cb = (*rec_ptr).exception_information[0];
                    if cb != 0 {
                        ctx.rip = aluminos_win64_call_consolidate(cb, rec_ptr as u64);
                    }
                } else if exc_code == STATUS_LONGJUMP && (*rec_ptr).number_parameters >= 1 {
                    let jb = (*rec_ptr).exception_information[0];
                    if jb != 0 {
                        let rd = |off: u64| ((jb + off) as *const u64).read_unaligned();
                        ctx.rbx = rd(0x08);
                        ctx.rsp = rd(0x10);
                        ctx.rbp = rd(0x18);
                        ctx.rsi = rd(0x20);
                        ctx.rdi = rd(0x28);
                        ctx.r12 = rd(0x30);
                        ctx.r13 = rd(0x38);
                        ctx.r14 = rd(0x40);
                        ctx.r15 = rd(0x48);
                        ctx.rip = rd(0x50);
                        ctx.mxcsr = ((jb + 0x58) as *const u32).read_unaligned();
                        let xmms = [
                            &mut ctx.xmm6,
                            &mut ctx.xmm7,
                            &mut ctx.xmm8,
                            &mut ctx.xmm9,
                            &mut ctx.xmm10,
                            &mut ctx.xmm11,
                            &mut ctx.xmm12,
                            &mut ctx.xmm13,
                            &mut ctx.xmm14,
                            &mut ctx.xmm15,
                        ];
                        for (i, slot) in xmms.into_iter().enumerate() {
                            let off = 0x60 + (i as u64) * 16;
                            *slot = [rd(off), rd(off + 8)];
                        }
                    }
                }
                if ctx_record != 0 {
                    (ctx_record as *mut Win64Context).write_unaligned(ctx.clone());
                }
                with_kernel_gs(|teb| {
                    if let Some(p) = ACTIVE.lock().as_mut() {
                        if let Some(s) = p.seh_dispatch_stacks.get_mut(&teb) {
                            while s.last().is_some_and(|c| c.rsp < ctx.rsp) {
                                s.pop();
                            }
                        }
                    }
                    if SEH_RESUME_LOGGED.fetch_add(1, Ordering::Relaxed) < 16 {
                        crate::application_runtime::log_line(format_args!(
                            "AluminOS: win64-seh-resume code={exc_code:#x} reached={reached} target={target_frame:#x} rip={:#x} rsp={:#x}",
                            ctx.rip, ctx.rsp
                        ));
                    }
                });
                if ctx.rip != 0 {
                    aluminos_win64_restore_context(&ctx as *const Win64Context as *const u8);
                }
                0
            }
        }
    }
}

fn set_window_title_common(hwnd: u64, title: String) -> i32 {
    let native_id = {
        let mut guard = ACTIVE.lock();
        let Some(w) = guard.as_mut().and_then(|p| p.windows.get_mut(hwnd)) else {
            return 0;
        };
        w.title = title.clone();
        root_native(hwnd)
    };
    if native_id != 0 {
        let mut c_title = Vec::with_capacity(title.len() + 1);
        c_title.extend_from_slice(title.as_bytes());
        c_title.push(0);
        unsafe { aluminos_window_v1_title(native_id, c_title.as_ptr().cast()) };
    }
    1
}

fn drain_native_input() {
    if !crate::desktop_window::has_pending_input() {
        return;
    }
    let ep = crate::desktop_window::input_epoch();
    let desktop_started = ACTIVE.lock().as_ref().is_some_and(|p| p.desktop_started);
    if !desktop_started {
        return;
    }
    let mut ev = NativeInput::default();
    let mut posted = false;
    let mut drained = false;
    let caller = cp2077::full_tid();
    for _ in 0..64 {
        // One wheel sample can produce four messages. Leave the remaining
        // samples in the provider until this pump has room for another batch.
        if ACTIVE.lock().as_ref().is_none_or(|p| p.windows.payloads.values()
            .filter(|(tid, _)| *tid == caller).nth(12).is_some()) { break; }
        let rc = unsafe { aluminos_window_v1_poll(&mut ev) };
        if rc <= 0 {
            drained = true;
            break;
        }
        let mut guard = ACTIVE.lock();
        let Some(p) = guard.as_mut() else { break };
        let hwnd = core_api::ww_hwnd_for_native(ev.window);
        if hwnd == 0 { continue; }
        let time = (ev.time / 1_000_000) as u32;
        match ev.kind {
            1 => {
                let hwnd = p.windows.keyboard_target(hwnd);
                let down = ev.flags != 0;
                let (vk, scancode, extended) = hid_scancode_to_win32(ev.code);
                if vk == 0 {
                    continue;
                }
                let was_down = p.windows.input.is_key_down(vk);
                p.windows.input.set_key(vk, down);
                let message = if down { WM_KEYDOWN } else { WM_KEYUP };
                let lparam = key_lparam(scancode, extended, down, was_down);
                let pt = p.windows.input.cursor_pos;
                posted |= p.windows.post_message(WinMsg {
                    hwnd,
                    message,
                    wparam: u64::from(vk),
                    lparam,
                    time,
                    pt,
                    ..WinMsg::default()
                });
                if p.windows.input.raw_keyboard_enabled {
                    let ri_flags = u16::from(!down) | if extended { 2 } else { 0 };
                    let h = p.windows.input.push_raw_input(RawInputPacket::Keyboard {
                        make_code: u16::from(scancode),
                        flags: ri_flags,
                        vkey: u16::from(vk),
                        message,
                    });
                    let raw_hwnd = if p.windows.input.raw_keyboard_target != 0 {
                        p.windows.input.raw_keyboard_target
                    } else {
                        hwnd
                    };
                    posted |= p.windows.post_message(WinMsg {
                        hwnd: raw_hwnd,
                        message: WM_INPUT,
                        wparam: 0,
                        lparam: h,
                        time,
                        pt,
                        ..WinMsg::default()
                    });
                }
            }
            2 => {
                if ev.flags != 0 {
                    // Relative mouse delta (ev.x = dx, ev.y = dy) while captured.
                    let dx = ev.x as i32;
                    let dy = ev.y as i32;
                    p.windows.input.push_raw_mouse_delta(dx, dy);
                    let pt = p.windows.input.cursor_pos;
                    if p.windows.input.raw_mouse_enabled {
                        let h = p.windows.input.push_raw_input(RawInputPacket::Mouse {
                            dx,
                            dy,
                            button_flags: 0,
                            button_data: 0,
                        });
                        let raw_hwnd = if p.windows.input.raw_mouse_target != 0 {
                            p.windows.input.raw_mouse_target
                        } else {
                            hwnd
                        };
                        posted |= p.windows.post_message(WinMsg {
                            hwnd: raw_hwnd,
                            message: WM_INPUT,
                            wparam: 0,
                            lparam: h,
                            time,
                            pt,
                            ..WinMsg::default()
                        });
                    }
                    let x = pt.x.saturating_add(dx);
                    let y = pt.y.saturating_add(dy);
                    p.windows.input.cursor_pos = WinPoint { x, y };
                    let lparam = ((y as u16 as u64) << 16) | (x as u16 as u64);
                    let wparam = p.windows.input.mouse_wparam_modifiers();
                    posted |= p.windows.post_message(WinMsg {
                        hwnd,
                        message: WM_MOUSEMOVE,
                        wparam,
                        lparam,
                        time,
                        pt: WinPoint { x, y },
                        ..WinMsg::default()
                    });
                } else {
                    let x = ev.x as i32;
                    let y = ev.y as i32;
                    let pt = p.windows.pointer_position(hwnd, x, y);
                    let dx = pt.x.saturating_sub(p.windows.input.cursor_pos.x);
                    let dy = pt.y.saturating_sub(p.windows.input.cursor_pos.y);
                    p.windows.input.cursor_pos = pt;
                    let (hwnd, WinPoint { x, y }) = p.windows.pointer_target(hwnd, pt);
                    let lparam = ((y as u16 as u64) << 16) | (x as u16 as u64);
                    let wparam = p.windows.input.mouse_wparam_modifiers();
                    if WIN64_MOUSE_IN_POINTER.load(Ordering::Acquire) {
                        let ptr_lp = ((pt.y as u16 as u64) << 16) | (pt.x as u16 as u64);
                        posted |= p.windows.post_message(WinMsg {
                            hwnd,
                            message: WM_POINTERUPDATE,
                            wparam: pointer_message_wparam(&p.windows.input),
                            lparam: ptr_lp,
                            time,
                            pt,
                            ..WinMsg::default()
                        });
                    }
                    posted |= p.windows.post_message(WinMsg {
                        hwnd,
                        message: WM_MOUSEMOVE,
                        wparam,
                        lparam,
                        time,
                        pt,
                        ..WinMsg::default()
                    });
                    if p.windows.input.raw_mouse_enabled && (dx != 0 || dy != 0) {
                        let h = p.windows.input.push_raw_input(RawInputPacket::Mouse {
                            dx,
                            dy,
                            button_flags: 0,
                            button_data: 0,
                        });
                        let raw_hwnd = if p.windows.input.raw_mouse_target != 0 {
                            p.windows.input.raw_mouse_target
                        } else {
                            hwnd
                        };
                        posted |= p.windows.post_message(WinMsg {
                            hwnd: raw_hwnd,
                            message: WM_INPUT,
                            wparam: 0,
                            lparam: h,
                            time,
                            pt,
                            ..WinMsg::default()
                        });
                    }
                }
            }
            3 => {
                let down = ev.flags != 0;
                let (message, vk, ri_flag, xbtn) = match (ev.code, down) {
                    (1, true) => (WM_LBUTTONDOWN, 0x01u8, RI_MOUSE_LEFT_BUTTON_DOWN, 0u64),
                    (1, false) => (WM_LBUTTONUP, 0x01u8, RI_MOUSE_LEFT_BUTTON_UP, 0u64),
                    (2, true) => (WM_MBUTTONDOWN, 0x04u8, RI_MOUSE_MIDDLE_BUTTON_DOWN, 0u64),
                    (2, false) => (WM_MBUTTONUP, 0x04u8, RI_MOUSE_MIDDLE_BUTTON_UP, 0u64),
                    (3, true) => (WM_RBUTTONDOWN, 0x02u8, RI_MOUSE_RIGHT_BUTTON_DOWN, 0u64),
                    (3, false) => (WM_RBUTTONUP, 0x02u8, RI_MOUSE_RIGHT_BUTTON_UP, 0u64),
                    (4, true) => (WM_XBUTTONDOWN, 0x05u8, RI_MOUSE_BUTTON_4_DOWN, 1u64),
                    (4, false) => (WM_XBUTTONUP, 0x05u8, RI_MOUSE_BUTTON_4_UP, 1u64),
                    (5, true) => (WM_XBUTTONDOWN, 0x06u8, RI_MOUSE_BUTTON_5_DOWN, 2u64),
                    (5, false) => (WM_XBUTTONUP, 0x06u8, RI_MOUSE_BUTTON_5_UP, 2u64),
                    _ => continue,
                };
                p.windows.input.set_key(vk, down);
                let (x, y) = (ev.x as i32, ev.y as i32);
                let pt = p.windows.pointer_position(hwnd, x, y);
                p.windows.input.cursor_pos = pt;
                let (hwnd, WinPoint { x, y }) = p.windows.pointer_target(hwnd, pt);
                let lparam = ((y as u16 as u64) << 16) | (x as u16 as u64);
                let wparam = p.windows.input.mouse_wparam_modifiers() | (xbtn << 16);
                if WIN64_MOUSE_IN_POINTER.load(Ordering::Acquire) {
                    let ptr_lp = ((pt.y as u16 as u64) << 16) | (pt.x as u16 as u64);
                    posted |= p.windows.post_message(WinMsg {
                        hwnd,
                        message: if down { WM_POINTERDOWN } else { WM_POINTERUP },
                        wparam: pointer_message_wparam(&p.windows.input),
                        lparam: ptr_lp,
                        time,
                        pt,
                        ..WinMsg::default()
                    });
                }
                posted |= p.windows.post_message(WinMsg {
                    hwnd,
                    message,
                    wparam,
                    lparam,
                    time,
                    pt,
                    ..WinMsg::default()
                });
                if p.windows.input.raw_mouse_enabled {
                    let h = p.windows.input.push_raw_input(RawInputPacket::Mouse {
                        dx: 0,
                        dy: 0,
                        button_flags: ri_flag,
                        button_data: 0,
                    });
                    let raw_hwnd = if p.windows.input.raw_mouse_target != 0 {
                        p.windows.input.raw_mouse_target
                    } else {
                        hwnd
                    };
                    posted |= p.windows.post_message(WinMsg {
                        hwnd: raw_hwnd,
                        message: WM_INPUT,
                        wparam: 0,
                        lparam: h,
                        time,
                        pt,
                        ..WinMsg::default()
                    });
                }
            }
            4 => {
                let pt = p.windows.input.cursor_pos;
                let lparam = ((pt.y as u16 as u64) << 16) | (pt.x as u16 as u64);
                let mk = p.windows.input.mouse_wparam_modifiers();
                let dy = (ev.y * 120.0) as i32;
                let dx = (ev.x * 120.0) as i32;
                if dy != 0 {
                    let delta = dy.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16 as u16;
                    posted |= p.windows.post_message(WinMsg {
                        hwnd,
                        message: WM_MOUSEWHEEL,
                        wparam: (u64::from(delta) << 16) | mk,
                        lparam,
                        time,
                        pt,
                        ..WinMsg::default()
                    });
                    if p.windows.input.raw_mouse_enabled {
                        let h = p.windows.input.push_raw_input(RawInputPacket::Mouse {
                            dx: 0,
                            dy: 0,
                            button_flags: RI_MOUSE_WHEEL,
                            button_data: delta,
                        });
                        posted |= p.windows.post_message(WinMsg {
                            hwnd,
                            message: WM_INPUT,
                            wparam: 0,
                            lparam: h,
                            time,
                            pt,
                            ..WinMsg::default()
                        });
                    }
                }
                if dx != 0 {
                    let delta = dx.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16 as u16;
                    posted |= p.windows.post_message(WinMsg {
                        hwnd,
                        message: WM_MOUSEHWHEEL,
                        wparam: (u64::from(delta) << 16) | mk,
                        lparam,
                        time,
                        pt,
                        ..WinMsg::default()
                    });
                    if p.windows.input.raw_mouse_enabled {
                        let h = p.windows.input.push_raw_input(RawInputPacket::Mouse {
                            dx: 0,
                            dy: 0,
                            button_flags: RI_MOUSE_HWHEEL,
                            button_data: delta,
                        });
                        posted |= p.windows.post_message(WinMsg {
                            hwnd,
                            message: WM_INPUT,
                            wparam: 0,
                            lparam: h,
                            time,
                            pt,
                            ..WinMsg::default()
                        });
                    }
                }
            }
            5 => {
                let active = ev.flags != 0;
                let focus = p.windows.keyboard_target(hwnd);
                if active {
                    core_api::ww_set_foreground(hwnd);
                    core_api::ww_set_focus(focus);
                } else if core_api::ww_input().foreground == hwnd {
                    core_api::ww_set_foreground(0);
                    core_api::ww_set_focus(0);
                }
                posted |= p.windows.post_message(WinMsg {
                    hwnd,
                    message: WM_ACTIVATEAPP,
                    wparam: u64::from(active),
                    time,
                    ..WinMsg::default()
                });
                posted |= p.windows.post_message(WinMsg {
                    hwnd,
                    message: WM_ACTIVATE,
                    wparam: u64::from(active),
                    time,
                    ..WinMsg::default()
                });
                posted |= p.windows.post_message(WinMsg {
                    hwnd: focus,
                    message: if active { WM_SETFOCUS } else { WM_KILLFOCUS },
                    time,
                    ..WinMsg::default()
                });
            }
            6 => {
                posted |= p.windows.post_message(WinMsg {
                    hwnd,
                    message: WM_CLOSE,
                    time,
                    ..WinMsg::default()
                });
            }
            7 => {
                if let Some(w) = p.windows.get_mut(hwnd) {
                    if ev.geometry.width > i32::MAX as u32 || ev.geometry.height > i32::MAX as u32 { continue; }
                    w.width = ev.geometry.width;
                    w.height = ev.geometry.height;
                    publish_bounds(w);
                }
                let lparam = ((ev.geometry.height as u64 & 0xFFFF) << 16)
                    | (ev.geometry.width as u64 & 0xFFFF);
                posted |= p.windows.post_message(WinMsg {
                    hwnd,
                    message: WM_SIZE,
                    lparam,
                    time,
                    ..WinMsg::default()
                });
            }
            _ => {}
        }
    }
    if posted {
        win32_msg_wake();
    }
    if drained {
        crate::desktop_window::mark_input_drained(ep);
    }
}

// Called by the additional Win64 entry points. Process-state accessors run
// inside their caller's kernel GS scope. ABI delegates manage GS themselves.
pub(crate) mod cp2077 {
    use super::*;

    pub fn alloc(size: usize, zero: bool) -> u64 {
        win32_heap_alloc(PROCESS_HEAP_HANDLE, if zero { 8 } else { 0 }, size)
    }
    pub fn realloc(ptr: u64, size: usize, flags: u32) -> u64 {
        win32_heap_realloc(PROCESS_HEAP_HANDLE, flags, ptr, size)
    }
    pub fn heap_size(ptr: u64) -> usize {
        win32_heap_size(PROCESS_HEAP_HANDLE, 0, ptr)
    }
    pub fn free(address: u64) -> bool {
        address == 0 || win32_heap_free(PROCESS_HEAP_HANDLE, 0, address) != 0
    }
    pub fn last_error() -> u32 {
        win32_get_last_error()
    }
    pub fn security_sync_id(handle: u64) -> Option<u64> {
        SYNC_HANDLES.lock().alias(pid(), handle).ok().map(|a| a.identity)
    }
    pub fn close_handle(handle: u64) -> bool {
        win32_close_handle(handle) != 0
    }
    pub fn duplicate_handle(
        src_proc: u64,
        src_handle: u64,
        dst_proc: u64,
        dst_handle: *mut u64,
        access: u32,
        inherit: i32,
        options: u32,
    ) -> bool {
        win32_duplicate_handle(src_proc, src_handle, dst_proc, dst_handle, access, inherit, options) != 0
    }
    pub fn unmap_view_of_file(base: u64) -> bool {
        win32_unmap_view_of_file(base) != 0
    }
    pub fn acquire_srw_exclusive(lock_va: u64) {
        win32_acquire_srw_exclusive(lock_va)
    }
    pub fn release_srw_exclusive(lock_va: u64) {
        win32_release_srw_exclusive(lock_va)
    }
    pub fn acquire_srw_shared(lock_va: u64) {
        win32_acquire_srw_shared(lock_va)
    }
    pub fn release_srw_shared(lock_va: u64) {
        win32_release_srw_shared(lock_va)
    }
    pub fn sleep_cv_srw(cv_va: u64, srw_va: u64, timeout_ms: u32, flags: u32) -> bool {
        win32_sleep_cv_srw(cv_va, srw_va, timeout_ms, flags) != 0
    }
    pub fn wake_cv_all(cv_va: u64) {
        win32_wake_cv_all(cv_va)
    }
    pub fn open_file_win(teb: u64, win_path: &str, access: u32, disp: u32) -> u64 {
        open_win32_file(teb, win_path, access, disp)
    }
    pub fn process_heap() -> u64 {
        PROCESS_HEAP_HANDLE
    }
    pub fn error(value: u32) {
        win32_set_last_error(value);
    }
    pub fn pid() -> u32 {
        win32_get_current_process_id()
    }
    pub fn image_base() -> u64 {
        let pid = win32_get_current_process_id();
        if let Some(base) = crate::win64_multiprocess::with_child(pid, |c| c.image_base) {
            return base;
        }
        ACTIVE.lock().as_ref().map_or(0, |p| p.image_base)
    }
    pub fn tid() -> u32 {
        win32_get_current_thread_id()
    }
    pub fn full_tid() -> u64 {
        current_win64_tid(current_teb_any())
    }
    pub fn exit_if_cancelled() {
        if worker_exiting(current_win64_tid(current_teb_raw())) {
            win32_exit_thread(0);
        }
    }
    pub fn callback_teb() -> u64 { current_teb_any() }
    pub fn teb_va() -> u64 {
        current_teb_raw()
    }
    pub fn exit(code: u32) -> ! {
        win32_exit_process(code)
    }
    pub fn sleep(ms: u32) {
        win32_sleep(ms)
    }
    pub fn rtl_unwind_address() -> u64 {
        rtl_unwind_addr()
    }
    pub fn event_w(sec: u64, name: u64, flags: u32) -> u64 {
        win32_create_event_w(sec, (flags & 1) as i32, ((flags >> 1) & 1) as i32, name)
    }
    pub fn semaphore_w(sec: u64, initial: i32, max: i32, name: u64) -> u64 {
        win32_create_semaphore_w(sec, initial, max, name)
    }
    pub fn open_sync(name: u64, wide: bool, kind: SyncKind) -> u64 {
        named_sync(name, wide, kind, None, 0x1000_0000, false)
    }
    pub fn event(sec: u64, name: u64, flags: u32) -> u64 {
        win32_create_event_a(sec, (flags & 1) as i32, ((flags >> 1) & 1) as i32, name)
    }
    pub fn semaphore(sec: u64, initial: i32, max: i32, name: u64) -> u64 {
        win32_create_semaphore_a(sec, initial, max, name)
    }
    pub fn set_event(handle: u64) -> bool {
        if signal_exit(handle) { return true; }
        win32_set_event(handle) != 0
    }
    pub fn set_event_for_pid(owner: u32, handle: u64) -> bool {
        if signal_exit(handle) { return true; }
        crate::win64_extended::kernel(|_| {
            let mut wakes = new_wakes();
            let alias = SYNC_HANDLES.lock().alias(owner, handle);
            let status = alias.map_or_else(|e| e, |a| core_api::ws_set_event(owner, a.raw, &mut wakes));
            deliver_wakes(&wakes);
            status == 0
        })
    }
    pub fn duplicate_sync_for_pid(owner: u32, handle: u64) -> Option<u64> {
        crate::win64_extended::kernel(|_| {
            SYNC_HANDLES
                .lock()
                .duplicate(owner, handle, owner, None, false, false)
                .ok()
        })
    }
    pub fn set_window_long_ptr(hwnd: u64, index: i32, value: i64) -> i64 {
        win32_set_window_long_ptr(hwnd, index, value)
    }
    pub fn reset_event(handle: u64) -> bool {
        win32_reset_event(handle) != 0
    }
    pub fn wait_for_multiple_objects(
        count: u32,
        handles_va: u64,
        wait_all: bool,
        timeout_ms: u32,
    ) -> u32 {
        win32_wait_for_multiple_objects(count, handles_va as *const u64, i32::from(wait_all), timeout_ms)
    }
    pub fn open_file_mapping(name: &str, access: u32, inherit: bool) -> Result<u64, u32> {
        let mut obj = mapping_find_by_name(name).ok_or(2u32)?;
        obj.grant = obj.grant.open(access, inherit).ok_or(5u32)?;
        Ok(mapping_insert(win32_get_current_process_id(), obj))
    }
    pub fn set_mapping_flags(handle: u64, mask: u32, flags: u32) -> Option<Result<(), u32>> {
        let pid = win32_get_current_process_id();
        if is_sync_handle(handle) {
            let mut sync = SYNC_HANDLES.lock();
            let Some(alias) = sync.aliases.get_mut(&(pid, handle)) else { return Some(Err(6)) };
            if mask & !1 != 0 { return Some(Err(50)); }
            if mask & 1 != 0 { alias.inherit = flags & 1 != 0; }
            return Some(Ok(()));
        }
        if !is_mapping_handle(handle) { return None; }
        let mut shard = MAPPING_SHARDS[mapping_shard(handle)].lock();
        let Some(obj) = shard.get_mut(&(pid, handle)) else { return Some(Err(6)); };
        if mask & !1 != 0 { return Some(Err(50)); }
        if mask & 1 != 0 { obj.grant.inherit = flags & 1 != 0; }
        Some(Ok(()))
    }
    pub fn spawn_child_process(
        identity: Option<aluminos_win64::security::Token>,
        app: Option<&str>,
        cmd: Option<&str>,
        cwd: Option<&str>,
        env_override: Option<BTreeMap<String, String>>,
        std_handles: Option<[u64; 3]>,
        flags: u32,
        inherit: bool,
        handles: Option<&[u64]>,
        deny_children:bool,
        jobs:&[u64],
    ) -> Result<(u64, u64, u32, u32), u32> {
        spawn_child_process_impl(identity, app, cmd, cwd, env_override, std_handles, inherit, handles, deny_children, jobs, flags)
    }
    pub fn map_view_of_file(handle: u64, access: u32, off_hi: u32, off_lo: u32, bytes: usize) -> u64 {
        win32_map_view_of_file(handle, access, off_hi, off_lo, bytes)
    }
    pub fn virtual_alloc(addr: u64, size: usize, alloc_type: u32, protect: u32) -> u64 {
        win32_virtual_alloc(addr, size, alloc_type, protect)
    }
    pub fn virtual_free(addr: u64, size: usize, free_type: u32) -> i32 {
        win32_virtual_free(addr, size, free_type)
    }
    pub fn virtual_protect(addr: u64, size: usize, new_protect: u32, old_protect: *mut u32) -> i32 {
        win32_virtual_protect(addr, size, new_protect, old_protect)
    }
    pub fn object_basic_info(handle: u64) -> Option<(u32, u32, u32)> {
        if let Some(file) = fast_file_get(handle) {
            let count = file.state.lock().open_handles.load(Ordering::Acquire);
            return Some((0, file.grant.access(), count));
        }
        let obj = mapping_get(handle)?;
        Some((if obj.grant.inherit { 2 } else { 0 }, obj.grant.access(), 1))
    }
    pub fn section_size(handle: u64) -> Result<u64, i32> {
        let obj = mapping_get(handle);
        trace_section(format_args!("query h={handle:#x} grant={:?}", obj.as_ref().map(|m| m.grant)));
        let obj = obj.ok_or(0xc0000008u32 as i32)?;
        if !obj.grant.can_query() { return Err(0xc0000022u32 as i32); }
        Ok(obj.data.len() as u64)
    }
    pub fn virtual_query(addr: u64, out: u64, len: usize) -> usize {
        win32_virtual_query(addr, out as *mut u8, len)
    }
    pub fn is_overlapped_writable(pid: u32, addr: u64, len: usize) -> bool {
        if !crate::win64_multiprocess::is_process_alive(pid) || addr < 0x10000 || len == 0 {
            return false;
        }
        let Some(end) = addr.checked_add(len as u64) else {
            return false;
        };
        if let Some(q) = crate::win64_va_slab::try_query(addr) {
            return q.committed && end <= q.region_base.saturating_add(q.region_size);
        }
        if crate::win64_heap::contains_range(addr, len) {
            return true;
        }
        if let Some(stack) = native_stack_bounds()
            && addr >= stack.start
            && end <= stack.end
        {
            return true;
        }
        {
            let guard = ACTIVE.lock();
            let Some(p) = guard.as_ref() else {
                return false;
            };
            let pos = p.regions.partition_point(|r| r.base() <= addr);
            if let Some(region) = pos.checked_sub(1).map(|i| &p.regions[i]).filter(|r| r.contains(addr)) {
                let mut page = addr & !(PAGE_BYTES - 1);
                while page < end {
                    if !region.contains(page) {
                        return false;
                    }
                    let idx = ((page - region.base()) / PAGE_BYTES) as usize;
                    let state = region.pages.get(idx);
                    // Check actual hardware PTE writability, not logical Win32
                    // protection: W^X keeps dynamic-code (PAGE_EXECUTE_READWRITE)
                    // pages RX in hardware until faulted, so kernel writes would #PF.
                    let writable = state.access == ReservationAccess::ReadWrite && !state.guard;
                    if !state.committed || !writable {
                        return false;
                    }
                    let Some(next) = page.checked_add(PAGE_BYTES) else {
                        break;
                    };
                    page = next;
                }
                return true;
            }
            if p.stacks.values().any(|s| addr >= s.start && end <= s.end) {
                return true;
            }
            if let Some(m) = p.modules.iter().find(|m| addr >= m.base && end <= m.end) {
                return pe_range_writable(m.base, addr, end);
            }
            if builtin_image_for(addr & !(PAGE_BYTES - 1)).is_some() {
                return false;
            }
        }
        if HEAP_LARGE_COUNT.load(Ordering::Acquire) > 0 {
            for shard in &HEAP_LARGE {
                let map = shard.lock();
                if let Some((&base, block)) = map.range(..=addr).next_back()
                    && end <= base.saturating_add(block.capacity as u64)
                {
                    return true;
                }
            }
        }
        // Any address in the Win64 reservation/image/heap VA band that is absent
        // from va_slab, win64_heap, HEAP_LARGE, stacks, modules, and ACTIVE.regions
        // has been unmapped (VirtualFree or child retirement) and must not be
        // dereferenced from kernel mode.
        addr < 0x0000_0c00_0000_0000
    }
    #[allow(dead_code)]
    pub fn close_sync_handle(handle: u64) {
        let owner = SYNC_HANDLES.lock().exits.remove(&handle);
        if let Some(owner) = owner { close_private(owner, handle); }
        else { let _ = close_sync(pid(), handle); }
    }
    pub fn close_sync_handle_for_pid(owner: u32, handle: u64) {
        let exit_owner = SYNC_HANDLES.lock().exits.remove(&handle);
        if let Some(exit_owner) = exit_owner { close_private(exit_owner, handle); }
        else { let _ = close_sync(owner, handle); }
    }
    pub fn physical_output_size() -> (u32, u32) {
        super::physical_output_size()
    }
    pub fn wait_single(handle: u64, timeout_ms: u32) -> u32 {
        win32_wait_for_single_object(handle, timeout_ms)
    }
    pub(super) fn peek_synthesized_timer(
        caller_tid: u64,
        hwnd_filter: u64,
        min: u32,
        max: u32,
        remove: bool,
    ) -> Option<WinMsg> {
        if !crate::win64_user_gdi_ext::has_active_timers() {
            return None;
        }
        const WM_TIMER: u32 = 0x0113;
        if !((min == 0 && max == 0) || (WM_TIMER >= min && WM_TIMER <= max)) {
            return None;
        }
        let now = now_ns();
        let (hwnd, id, cb) =
            crate::win64_user_gdi_ext::peek_due_timer(caller_tid, hwnd_filter, now, remove)?;
        Some(WinMsg {
            hwnd,
            message: WM_TIMER,
            wparam: id,
            lparam: cb,
            time: (now / 1_000_000) as u32,
            ..WinMsg::default()
        })
    }
    pub fn queue_status(flags: u32) -> u32 {
        ensure_user_queue();
        let caller_tid = full_tid();
        let status = ACTIVE.lock().as_mut().map_or(0, |p| p.windows.status(caller_tid, flags));
        let mut all = status >> 16;
        let mut unseen = status & 0xffff;
        if (flags & 0x0010) != 0 {
            let (due, fresh) =
                crate::win64_user_gdi_ext::due_timer_status(caller_tid, now_ns(), true);
            if due {
                all |= 0x0010; // QS_TIMER
            }
            if fresh {
                unseen |= 0x0010;
            }
        }
        (all << 16) | unseen
    }
    pub fn msg_wait_multiple(
        count: u32,
        handles: u64,
        timeout_ms: u32,
        wake_mask: u32,
        flags: u32,
    ) -> u32 {
        ensure_user_queue();
        trace_pump(|a| a.waits += 1);
        let caller_tid = full_tid();
        if count > 63 || flags & !7 != 0 { return wait_failure(87); }
        let mut snapshot = [0; 64];
        if count != 0 && let Err(e) = snapshot_wait_handles(count, handles as *const u64, &mut snapshot) {
            return wait_failure(e);
        }
        let objects = &snapshot[..count as usize];
        let wait_all = flags & 1 != 0;
        let mut ready = false;
        let mut wait = |ms| {
            let deadline = if ms == INFINITE { u64::MAX } else {
                now_ns().saturating_add(u64::from(ms) * 1_000_000)
            };
            loop {
                if worker_exiting(caller_tid) { return wait_failure(995); }
                drain_native_input();
                let status = queue_status(wake_mask);
                ready = status >> 16 != 0 && (ready || flags & 4 != 0 || status & 0xffff != 0);
                if count == 0 && ready { return 0; }
                let left = deadline.saturating_sub(now_ns());
                let slice = left.div_ceil(1_000_000).min(10) as u32;
                if count != 0 && (!wait_all || ready) {
                    // A message is the last index. Never consume a WaitAll subset
                    // while waiting for input, or bypass a lower ready handle.
                    let timeout = if !wait_all && ready { 0 } else { slice };
                    let result = wait_objects_impl(objects, wait_all, timeout, caller_tid);
                    if result != WAIT_TIMEOUT { return result; }
                    if ready && !wait_all { return count; }
                } else if slice != 0 {
                    win32_sleep(slice);
                }
                if slice == 0 { return WAIT_TIMEOUT; }
            }
        };
        if flags & 2 != 0 { crate::win64_sysinfo_fs::alertable_wait(timeout_ms, wait) }
        else { wait(timeout_ms) }
    }
    pub fn file_size(handle: u64) -> Option<u64> {
        let mut size = 0i64;
        if win32_get_file_size_ex(handle, &mut size) != 0 && size >= 0 {
            Some(size as u64)
        } else {
            None
        }
    }
    pub fn fill_random(buf: u64, len: u32) -> bool {
        win32_bcrypt_gen_random(0, buf as *mut u8, len, 0) == 0
    }
    pub fn read_file_raw(
        handle: u64,
        buf: u64,
        len: u32,
        offset: Option<u64>,
    ) -> core::result::Result<u32, u32> {
        let mut read = 0u32;
        let mut ov = Overlapped {
            internal: 0,
            internal_high: 0,
            offset: offset.unwrap_or(0) as u32,
            offset_high: (offset.unwrap_or(0) >> 32) as u32,
            event: 0,
        };
        // Only pass a stack-local OVERLAPPED to synchronous fast disk files that
        // consume explicit file offsets. Passing a stack pointer to a named pipe
        // could be retained asynchronously across return and corrupt the stack.
        let ov_ptr = if offset.is_some() && is_fast_file_handle(handle) {
            &mut ov as *mut Overlapped
        } else {
            core::ptr::null_mut()
        };
        if win32_read_file(handle, buf as *mut u8, len, &mut read, ov_ptr) != 0 {
            Ok(read)
        } else {
            Err(win32_get_last_error())
        }
    }
    pub fn write_file_raw(
        handle: u64,
        buf: u64,
        len: u32,
        offset: Option<u64>,
    ) -> core::result::Result<u32, u32> {
        let mut written = 0u32;
        let mut ov = Overlapped {
            internal: 0,
            internal_high: 0,
            offset: offset.unwrap_or(0) as u32,
            offset_high: (offset.unwrap_or(0) >> 32) as u32,
            event: 0,
        };
        // Only pass a stack-local OVERLAPPED to synchronous fast disk files.
        let ov_ptr = if offset.is_some() && is_fast_file_handle(handle) {
            &mut ov as *mut Overlapped
        } else {
            core::ptr::null_mut()
        };
        if win32_write_file(handle, buf as *const u8, len, &mut written, ov_ptr) != 0 {
            Ok(written)
        } else {
            Err(win32_get_last_error())
        }
    }
    pub fn create_empty_file(teb: u64, win_path: &str) -> bool {
        let h = open_win32_file(teb, win_path, 0x4000_0000, 2); // GENERIC_WRITE, CREATE_ALWAYS
        if h == INVALID_HANDLE_VALUE {
            return false;
        }
        let _ = win32_close_handle(h);
        true
    }
    pub fn ensure_directory(win_path: &str) -> bool {
        let Ok(backend) = get_backend() else {
            return false;
        };
        let norm = normalize_win_path_fast(win_path);
        ensure_dir_tree(backend, norm.as_str())
    }
    pub fn create_directory(teb: u64, win_path: &str) -> u32 {
        let Ok(backend) = get_backend() else {
            win32_set_last_error_teb(teb, 3);
            return 0;
        };
        let norm = normalize_win_path_fast(win_path);
        if resolve_ext4_path_with_stat(backend, norm.as_str()).is_some() {
            win32_set_last_error_teb(teb, 183); // ERROR_ALREADY_EXISTS
            return 0;
        }
        if ensure_dir_tree(backend, norm.as_str()) {
            let norm_str = norm.as_str();
            crate::win64_sysinfo_fs::notify_directory_change(norm_str, 1, 0x0002);
            if norm_str.contains("benchmark") || norm_str.contains("Benchmark") || norm_str.contains("Cyberpunk") {
                crate::application_runtime::log_line(format_args!(
                    "AluminOS: win64-mkdir path={norm_str}"
                ));
            }
            win32_set_last_error_teb(teb, 0);
            1
        } else {
            let norm_str = norm.as_str();
            if norm_str.contains("benchmark") || norm_str.contains("Benchmark") || norm_str.contains("Cyberpunk") {
                let meta_err = backend.path_metadata(norm_str.as_bytes(), true).err();
                crate::application_runtime::log_line(format_args!(
                    "AluminOS: win64-mkdir-fail path={norm_str} err={meta_err:?}"
                ));
            }
            win32_set_last_error_teb(teb, 3); // ERROR_PATH_NOT_FOUND
            0
        }
    }
    pub fn set_display_mode_override(mode: Option<(u32, u32)>) {
        match mode {
            Some((w, h)) if w > 0 && h > 0 => {
                DISPLAY_MODE_OVERRIDE.store((u64::from(w) << 32) | u64::from(h), Ordering::Release);
                crate::application_runtime::log_line(format_args!(
                    "AluminOS: win64-display-mode w={w} h={h}"
                ));
            }
            _ => {
                DISPLAY_MODE_OVERRIDE.store(0, Ordering::Release);
            }
        }
    }
    pub fn delete_file(teb: u64, win_path: &str) -> u32 {
        let Ok(backend) = get_backend() else {
            win32_set_last_error_teb(teb, 2);
            return 0;
        };
        let norm_in = normalize_win_path_fast(win_path);
        let norm = resolve_ext4_for_open(backend, norm_in.as_str(), false);
        crate::win64_page_cache::discard(&norm);
        evict_open_read_files_for_path(&norm);
        match backend.remove(norm.as_bytes(), false) {
            Ok(()) => {
                crate::win64_page_cache::discard(&norm);
                crate::win64_sysinfo_fs::notify_directory_change(&norm, 2, 0x0001);
                win32_set_last_error_teb(teb, 0);
                1
            }
            Err(err) => {
                let code = match err {
                    aluminos_native_services::Error::Missing => 2,
                    aluminos_native_services::Error::AlreadyExists => 183,
                    aluminos_native_services::Error::NoSpace => 112,
                    _ => 5,
                };
                win32_set_last_error_teb(teb, code);
                0
            }
        }
    }
    pub fn is_process_exiting() -> bool {
        PROCESS_EXITING.load(Ordering::Acquire)
            || crate::win64_multiprocess::thread_cancelled(full_tid())
    }
    pub fn move_file(teb: u64, src_win: &str, dst_win: &str, replace_existing: bool) -> u32 {
        let Ok(backend) = get_backend() else {
            win32_set_last_error_teb(teb, 2);
            return 0;
        };
        let src_norm = normalize_win_path_fast(src_win);
        let (src, is_dir) = match resolve_ext4_path_with_stat(backend, src_norm.as_str()) {
            Some((p, stat)) => (
                p,
                stat.kind == crate::win64_page_cache::CachedFileKind::Directory,
            ),
            None => (src_norm.into_arc_str(), true),
        };
        let dst_norm = normalize_win_path_fast(dst_win);
        let dst = resolve_ext4_for_open(backend, dst_norm.as_str(), true);
        evict_open_read_files_for_path(&src);
        evict_open_read_files_for_path(&dst);
        if !replace_existing && resolve_ext4_path_with_stat(backend, &dst).is_some() {
            win32_set_last_error_teb(teb, 183); // ERROR_ALREADY_EXISTS
            return 0;
        }
        ensure_parent_dirs(backend, &dst);
        match backend.rename(None, src.as_bytes(), None, dst.as_bytes()) {
            Ok(()) => {
                crate::win64_page_cache::rename_entry(&src, &dst, is_dir);
                let mask = if is_dir { 0x0002 } else { 0x0001 };
                crate::win64_sysinfo_fs::notify_directory_change(&src, 4, mask);
                crate::win64_sysinfo_fs::notify_directory_change(&dst, 5, mask);
                if dst.contains("summary.json")
                    || dst.contains("frames.csv")
                    || dst.contains("UserSettings.json")
                    || dst.contains("vkd3d-proton.cache")
                {
                    crate::application_runtime::log_line(format_args!(
                        "AluminOS: win64-move-file dst={dst}"
                    ));
                }
                win32_set_last_error_teb(teb, 0);
                1
            }
            Err(err) => {
                let code = match err {
                    aluminos_native_services::Error::Missing => 2,
                    aluminos_native_services::Error::AlreadyExists => 183,
                    aluminos_native_services::Error::NoSpace => 112,
                    _ => 5,
                };
                win32_set_last_error_teb(teb, code);
                0
            }
        }
    }
    pub fn set_current_dir(path: String) -> bool {
        set_current_dir_shared(to_win_path(&path));
        true
    }
    pub fn update_file_path(handle: u64, new_win_path: &str) {
        let Some(file_arc) = fast_file_get(handle) else {
            return;
        };
        let norm = normalize_win_path_fast(new_win_path).into_arc_str();
        let mut f = file_arc.state.lock();
        f.path = norm;
        f.cached_clean = None;
        f.cached_folio = None;
    }
    pub fn resize_file(handle: u64, new_len: u64) -> Result<(), u32> {
        let Some(file_arc) = fast_file_get(handle) else {
            return Err(6); // ERROR_INVALID_HANDLE
        };
        let mut f = file_arc.state.lock();
        if !file_arc.grant.writable() {
            return Err(5); // ERROR_ACCESS_DENIED
        }
        f.cached_clean = None;
        f.cached_folio = None;
        if f.is_ram_backed() {
            return if f.ram_truncate(new_len) {
                Ok(())
            } else {
                Err(8) // ERROR_NOT_ENOUGH_MEMORY
            };
        }
        crate::win64_page_cache::truncate(&f.path, new_len);
        f.size = new_len;
        Ok(())
    }
    pub fn flush_mapped_view(base: u64, bytes: usize) -> bool {
        flush_mapped_view_range(base, bytes)
    }
    pub fn env_map() -> Vec<(String, String)> {
        let pid = win32_get_current_process_id();
        if let Some(list) = crate::win64_multiprocess::with_child(pid, |c| {
            c.env_vars
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect()
        }) {
            return list;
        }
        ACTIVE.lock().as_ref().map_or_else(Vec::new, |p| {
            p.env_vars
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect()
        })
    }
    pub fn cpu_index() -> u32 {
        crate::arch::runtime::current_cpu_index().unwrap_or(0) as u32
    }
    pub fn cpu_index_fast() -> Option<u32> {
        read_teb_home_cpu(current_teb_raw()).map(|c| c as u32)
    }
    #[allow(dead_code)]
    pub fn tls_alloc() -> u32 {
        win32_tls_alloc()
    }
    #[allow(dead_code)]
    pub fn tls_set(slot: u32, value: u64) -> i32 {
        win32_tls_set_value(slot, value)
    }
    pub fn clock() -> u64 {
        let mut ticks = 0;
        win32_get_system_time(&mut ticks);
        ticks
    }
    pub fn memory_usage() -> (u64, u64) {
        let free = HOST_ENV.get().map_or(0, |env| env.frames.memory_budget().1);
        let reserved = ACTIVE.lock().as_ref().map_or(0, |p| p.regions.iter().map(VirtualRegion::len).sum());
        (free, reserved)
    }
    fn metadata_times(meta: &aluminos_native_services::Metadata) -> [u64; 4] {
        let ticks = |t: aluminos_native_services::Timestamp| {
            aluminos_win64::abi::unix_filetime(t.seconds, t.nanos)
        };
        [
            meta.stored.and_then(|m| m.created).map_or(0, ticks),
            ticks(meta.accessed),
            ticks(meta.modified),
            ticks(meta.changed),
        ]
    }

    pub fn file_times(path: &str) -> [u64; 4] {
        let Ok(backend) = get_backend() else { return [0; 4] };
        let norm = normalize_win_path_fast(path);
        let Some((resolved, _)) = resolve_ext4_path_with_stat(backend, norm.as_str()) else {
            return [0; 4];
        };
        backend.path_metadata(resolved.as_bytes(), true).map_or([0; 4], |m| metadata_times(&m))
    }

    pub fn file_metadata(path: &str) -> Option<(u32, u64)> {
        use crate::win64_page_cache::{CachedFileKind, StatMetaLookup};
        let norm = normalize_win_path_fast(path);
        match crate::win64_page_cache::lookup_stat_meta_effective(norm.as_str()) {
            Some(StatMetaLookup::Present(stat)) => {
                let is_dir = stat.kind == CachedFileKind::Directory;
                return Some((if is_dir { 16 } else { 128 }, stat.size));
            }
            Some(StatMetaLookup::NotFound) => return None,
            None => {}
        }
        let backend = get_backend().ok()?;
        let (resolved, stat) = resolve_ext4_path_with_stat(backend, norm.as_str())?;
        let is_dir = stat.kind == CachedFileKind::Directory;
        let len = if is_dir {
            stat.size
        } else {
            crate::win64_page_cache::effective_size(&resolved, stat.size)
        };
        Some((if is_dir { 16 } else { 128 }, len))
    }
    pub fn file_handle_info(handle: u64) -> Option<(String, u32, u64)> {
        let file_arc = fast_file_get(handle)?;
        let f = file_arc.state.lock();
        let attrs = if f.is_dir { 16 } else { 128 };
        let len = if f.is_ram_backed() || f.is_dir {
            f.size
        } else {
            crate::win64_page_cache::effective_size(&f.path, f.size)
        };
        Some((String::from(&*f.path), attrs, len))
    }
    pub fn set_std_handle(kind: u32, handle: u64) -> bool {
        let index = STD_INPUT_HANDLE.wrapping_sub(kind) as usize;
        let mut guard = ACTIVE.lock();
        let Some(slot) = guard.as_mut().and_then(|p| p.std_handles.get_mut(index)) else {
            return false;
        };
        *slot = handle;
        true
    }
    fn load_cached_dir_entries(
        dir_raw: &str,
    ) -> Option<(Arc<str>, Arc<Vec<crate::win64_page_cache::CachedDirEntry>>)> {
        use aluminos_native_services::DirectorySnapshot;
        use crate::win64_page_cache::{
            CachedDirEntry, fs_meta_generation, get_dir, put_dir_and_child_stats,
        };
        let backend = get_backend().ok()?;
        let (dir, _) = resolve_ext4_path_with_stat(backend, dir_raw)?;
        let entries = if let Some(cached) = get_dir(&dir) {
            cached
        } else {
            let meta_gen = fs_meta_generation();
            let mut options = read_options();
            options.directory = true;
            let directory = backend.open(dir.as_bytes(), options).ok()?;
            let listing = backend.snapshot_directory(&directory).ok()?;
            // Fetch timestamps with sizes for the entire snapshot, including
            // directories. FindNextFile must not issue an IPC per returned entry.
            let inodes: Vec<u32> = (0..listing.len())
                .filter_map(|index| listing.entry(index))
                .filter(|item| matches!(item.kind, aluminos_native_services::FileKind::Regular
                    | aluminos_native_services::FileKind::Directory))
                .filter_map(|item| u32::try_from(item.object).ok().filter(|n| *n != 0))
                .collect();
            let mut batch = backend.batch_relative_metadata(&directory, &inodes)
                .ok().flatten().unwrap_or_default();
            batch.sort_unstable_by_key(|m| m.object);
            let mut built = Vec::with_capacity(listing.len());
            for index in 0..listing.len() {
                let item = listing.entry(index)?;
                let name = core::str::from_utf8(item.name).ok()?;
                let meta = batch.binary_search_by_key(&item.object, |m| m.object)
                    .ok().map(|pos| batch[pos])
                    .or_else(|| backend.relative_metadata(&directory, item.name, true).ok());
                let is_dir = meta.map_or(item.kind, |m| m.kind) == aluminos_native_services::FileKind::Directory;
                let [created, accessed, modified, _] = meta.as_ref().map_or([0; 4], metadata_times);
                built.push(CachedDirEntry {
                    name: String::from(name),
                    times: [created, accessed, modified],
                    is_dir,
                    size: if is_dir { 0 } else { meta.map_or(0, |m| m.length) },
                    inode: meta.map_or(0, |m| m.object as u32),
                });
            }
            let arc = Arc::new(built);
            put_dir_and_child_stats(&dir, Arc::clone(&arc), meta_gen);
            arc
        };
        Some((dir, entries))
    }
    pub fn find_files(pattern: &str) -> Option<u64> {
        let path = normalize_win_path_fast(pattern);
        let (dir, leaf_pat) = path.as_str().rsplit_once('/')?;
        let dir_raw = if dir.is_empty() { "/" } else { dir };
        let (dir, entries) = load_cached_dir_entries(dir_raw)?;
        let match_all = leaf_pat == "*" || leaf_pat == "*.*";
        let start_idx = if match_all {
            if entries.is_empty() {
                return None;
            }
            0
        } else {
            entries
                .iter()
                .position(|item| crate::win64_extended::matches_filename(leaf_pat, &item.name))?
        };
        search_insert(
            dir,
            entries,
            start_idx,
            if match_all { None } else { Some(String::from(leaf_pat)) },
        )
    }
    pub fn query_directory_file<F>(
        handle: u64,
        pattern: Option<&str>,
        restart: bool,
        single: bool,
        mut emit: F,
    ) -> Result<usize, i32>
    where
        F: FnMut(&str, u32, u64, [u64; 3], u32) -> bool,
    {
        const STATUS_BUFFER_OVERFLOW: i32 = 0x8000_0005u32 as i32;
        const STATUS_NO_MORE_FILES: i32 = 0x8000_0006u32 as i32;
        const STATUS_INVALID_HANDLE: i32 = 0xC000_0008u32 as i32;
        const STATUS_INVALID_PARAMETER: i32 = 0xC000_000Du32 as i32;
        const STATUS_NO_SUCH_FILE: i32 = 0xC000_000Fu32 as i32;

        let file = fast_file_get(handle).ok_or(STATUS_INVALID_HANDLE)?;
        let dir_path = {
            let st = file.state.lock();
            if !st.is_dir {
                return Err(STATUS_INVALID_PARAMETER);
            }
            String::from(&*st.path)
        };
        let pat = pattern.and_then(|p| {
            let p = p.trim();
            if p.is_empty() || p == "*" || p == "*.*" {
                None
            } else {
                Some(String::from(p))
            }
        });
        let probe = crate::derpl_bridge::wds_open_or_restart_dir(handle, 0, pat.is_some(), false);
        let need_load = !probe.ok || !probe.reused || restart;
        let scan_open = if need_load {
            let (resolved, entries) = load_cached_dir_entries(&dir_path)
                .ok_or(STATUS_INVALID_PARAMETER)?;
            let total = u32::try_from(entries.len()).unwrap_or(u32::MAX);
            let opened = crate::derpl_bridge::wds_open_or_restart_dir(
                handle,
                total,
                pat.is_some(),
                true,
            );
            if !opened.ok {
                return Err(STATUS_INVALID_PARAMETER);
            }
            *DIR_SCAN_PAYLOADS[opened.slot as usize].lock() = Some(DirScanPayload {
                dir: resolved,
                entries,
                pattern: pat,
            });
            opened
        } else {
            probe
        };
        let cursor = crate::derpl_bridge::wds_peek(scan_open.handle);
        if !cursor.valid {
            return Err(STATUS_INVALID_HANDLE);
        }
        let slot = cursor.slot as usize;
        let payload_guard = DIR_SCAN_PAYLOADS[slot].lock();
        let payload = payload_guard.as_ref().ok_or(STATUS_INVALID_HANDLE)?;
        let mut idx = cursor.index as usize;
        let mut emitted = 0usize;
        let mut overflow = false;
        while idx < payload.entries.len() {
            let item = &payload.entries[idx];
            if let Some(p) = payload.pattern.as_deref()
                && !crate::win64_extended::matches_filename(p, &item.name)
            {
                idx += 1;
                continue;
            }
            let attr = if item.is_dir { 0x10 } else { 0x80 };
            let len = if item.is_dir {
                item.size
            } else {
                crate::win64_page_cache::effective_size_child(&payload.dir, &item.name, item.size)
            };
            if !emit(&item.name, attr, len, item.times, item.inode) {
                if emitted == 0 {
                    overflow = true;
                }
                break;
            }
            idx += 1;
            emitted += 1;
            if single {
                break;
            }
        }
        drop(payload_guard);
        if overflow {
            return Err(STATUS_BUFFER_OVERFLOW);
        }
        let _ = crate::derpl_bridge::wds_advance(scan_open.handle, idx as u32);
        if emitted == 0 {
            if cursor.first_scan && cursor.has_pattern {
                Err(STATUS_NO_SUCH_FILE)
            } else {
                Err(STATUS_NO_MORE_FILES)
            }
        } else {
            Ok(emitted)
        }
    }
    pub fn find_next(handle: u64) -> Option<(String, u32, u64, [u64; 3])> {
        search_next(handle)
    }
    pub fn find_close(handle: u64) -> bool {
        search_close(handle)
    }
    pub fn remove_directory(path: &str) -> bool {
        let Ok(backend) = get_backend() else {
            return false;
        };
        let norm_in = normalize_win_path_fast(path);
        let norm = resolve_ext4_for_open(backend, norm_in.as_str(), false);
        if backend.remove(norm.as_bytes(), true).is_ok() {
            crate::win64_page_cache::on_rmdir(&norm);
            true
        } else {
            false
        }
    }
    pub fn socket_error(tid: u32, value: Option<i32>) -> i32 {
        let mut guard = ACTIVE.lock();
        let Some(p) = guard.as_mut() else {
            return 10050;
        };
        if let Some(error) = value {
            p.socket_errors.insert(tid, error);
        }
        p.socket_errors.get(&tid).copied().unwrap_or(10050)
    }
    pub fn address_string(tid: u32, text: &str) -> u64 {
        let mut guard = ACTIVE.lock();
        let Some(p) = guard.as_mut() else {
            return 0;
        };
        let slot = p
            .address_strings
            .entry(tid)
            .or_insert_with(|| Box::new([0; 16]));
        slot[..text.len()].copy_from_slice(text.as_bytes());
        slot[text.len()] = 0;
        slot.as_ptr() as u64
    }
    pub fn primary_image() -> Option<(u32, u64, String)> {
        let guard = ACTIVE.lock();
        let process = guard.as_ref()?;
        Some((process.pid as u32, process.peb_va, process.exe_path.clone()))
    }
    pub fn live_threads(pid: u32) -> u32 {
        SYNC_HANDLES.lock().threads.values().filter(|&&owner| owner == pid).count() as u32
    }
    pub fn module_path(pid: u32, module: u64) -> Option<String> {
        let guard = ACTIVE.lock();
        let process = guard.as_ref()?;
        process.modules.iter().find(|m| m.pid == u64::from(pid) && m.base == module)
            .map(|m| m.full_path.clone())
    }
    pub fn modules(owner: u32) -> Vec<(String, u64, u64)> {
        let owner = u64::from(owner);
        ACTIVE.lock().as_ref().map_or_else(Vec::new, |p| {
            p.modules
                .iter()
                .filter(|m| m.pid == owner)
                .map(|m| (m.name.clone(), m.base, m.end - m.base))
                .collect()
        })
    }
    pub fn module_info(owner: u32, module: u64) -> Option<(u64, u32, u64)> {
        if builtin_dll_for_hmod(module).is_some() {
            return Some((module, builtin::IMAGE_SIZE as u32, 0));
        }
        let guard = ACTIVE.lock();
        let p = guard.as_ref()?;
        let target = if module == 0 { crate::win64_multiprocess::with_child(owner, |c| c.image_base).unwrap_or(p.image_base) } else { module };
        if let Some(m) = p.modules.iter().find(|m| m.pid == u64::from(owner) && m.base == target) {
            return Some((
                m.base,
                m.end.saturating_sub(m.base).min(u32::MAX as u64) as u32,
                m.entry,
            ));
        }
        if u64::from(owner) == p.pid && target == p.image_base && p.image_base != 0 {
            return Some((
                p.image_base,
                p.image_end.saturating_sub(p.image_base).min(u32::MAX as u64) as u32,
                p.image_base,
            ));
        }
        None
    }
    pub fn file_path(handle: u64) -> Option<String> {
        Some(String::from(&*fast_file_get(handle)?.state.lock().path))
    }
    pub fn environment() -> Option<Vec<u16>> {
        let entries = env_map();
        if entries.is_empty() && ACTIVE.lock().is_none() {
            return None;
        }
        let mut block = Vec::new();
        for (key, value) in &entries {
            block.extend(key.encode_utf16());
            block.push(b'=' as u16);
            block.extend(value.encode_utf16());
            block.push(0);
        }
        if block.is_empty() {
            block.push(0);
        }
        block.push(0);
        Some(block)
    }
    pub fn set_environment(key: String, value: Option<String>) -> bool {
        update_process_env(key, value)
    }
    pub fn error_mode(value: Option<u32>) -> u32 {
        ACTIVE.lock().as_mut().map_or(0, |p| {
            let previous = p.error_mode;
            if let Some(mode) = value {
                p.error_mode = mode;
            }
            previous
        })
    }
    pub fn affinity(thread: u64, mask: u64, active_mask: u64) -> u64 {
        if mask == 0 || mask & !active_mask != 0 {
            return 0;
        }
        let prev = ACTIVE.lock().as_mut().map_or(0, |p| {
            let old = p.affinity_masks.insert(thread, mask).unwrap_or(active_mask);
            WIN32_AFFINITY_COUNT.store(p.affinity_masks.len(), Ordering::Release);
            old
        });
        if prev != 0 && thread == u64::from(win32_get_current_thread_id()) {
            let effective = mask & win64_allowed_mask();
            if effective != 0 {
                if let Ok(home) = crate::browser_smp::homes().current() {
                    home.set_current_allowed(effective);
                }
            }
        }
        prev
    }
    pub fn module_base(pc: u64) -> u64 {
        if let Some(module) = builtin_image_for(pc) { return module; }
        ACTIVE.lock().as_ref().map_or(0, |p| {
            if (p.image_base..p.image_end).contains(&pc) {
                return p.image_base;
            }
            p.modules
                .iter()
                .find(|m| (m.base..m.end).contains(&pc))
                .map_or(0, |m| m.base)
        })
    }
    pub fn invalidate(hwnd: u64, rect: Option<WinRect>, erase: bool) -> bool {
        let ok = ACTIVE.lock().as_mut().is_some_and(|p| p.windows.invalidate_rect(hwnd, rect, erase));
        if ok { win32_msg_wake(); }
        ok
    }
    pub fn validate(hwnd: u64, rect: Option<WinRect>) -> bool {
        ACTIVE.lock().as_mut().is_some_and(|p| p.windows.validate_rect(hwnd, rect))
    }
    pub fn update_rect(hwnd: u64, consume: bool) -> Option<(WinRect, bool)> {
        let mut guard = ACTIVE.lock();
        let windows = &mut guard.as_mut()?.windows;
        if consume { windows.take_update(hwnd) } else { windows.update_rect(hwnd) }
    }
    pub fn window_title(hwnd: u64) -> Option<String> {
        ACTIVE
            .lock()
            .as_ref()?
            .windows
            .get(hwnd)
            .map(|w| w.title.clone())
    }
    pub fn window_handles() -> Vec<u64> {
        enum_windows(0, None)
    }
    pub fn window_class(hwnd: u64) -> Option<String> {
        Some(ACTIVE.lock().as_ref()?.windows.get(hwnd)?.class_name.clone())
    }
    pub fn register_class(name: &str, wnd_proc: u64, instance: u64, style: u32) -> u16 {
        if name.is_empty() {
            error(87);
            return 0;
        }
        if !user_queue() { error(8); return 0; }
        let pid = win32_get_current_process_id();
        let mut guard = ACTIVE.lock();
        let Some(p) = guard.as_mut() else {
            error(8);
            return 0;
        };
        if p.windows.input.class_by_name(pid, name).is_some() {
            error(1410); // ERROR_CLASS_ALREADY_EXISTS
            return 0;
        }
        let atom = p.windows.input.register_class(pid, name, wnd_proc, instance, style);
        if atom == 0 {
            error(8);
        }
        atom
    }
    pub fn class_info(class_arg: u64, wide: bool) -> Option<(u16, u32, u64, u64)> {
        let pid = win32_get_current_process_id();
        let name = if class_arg > 0xffff {
            Some(if wide {
                crate::win64_extended::wide(class_arg)?
            } else {
                crate::win64_extended::ansi(class_arg)?
            })
        } else {
            None
        };
        let guard = ACTIVE.lock();
        let class = match &name {
            Some(text) => guard.as_ref()?.windows.input.get_class(pid, ClassId::Name(text))?,
            None => guard.as_ref()?.windows.input.get_class(pid, ClassId::Atom(class_arg as u16))?,
        };
        Some((class.atom, class.style, class.wnd_proc, class.instance))
    }
    pub fn unregister_class(class_arg: u64, wide: bool) -> Result<(), u32> {
        let pid = win32_get_current_process_id();
        let name = if class_arg > 0xffff {
            let text = if wide {
                crate::win64_extended::wide(class_arg)
            } else {
                crate::win64_extended::ansi(class_arg)
            };
            Some(text.ok_or(87u32)?)
        } else {
            None
        };
        let mut guard = ACTIVE.lock();
        let Some(p) = guard.as_mut() else {
            return Err(1411);
        };
        match &name {
            Some(text) => p.windows.unregister_class(pid, ClassId::Name(text)),
            None => p.windows.unregister_class(pid, ClassId::Atom(class_arg as u16)),
        }
    }
    pub fn window_process(hwnd:u64) -> Option<(u32,u32)> {
        let _guard = ACTIVE.lock();
        let info = core_api::ww_info(hwnd);
        (info.hwnd != 0).then_some((info.tid as u32, info.pid))
    }
    pub fn find_window(parent:u64,after:u64,class:u64,title:u64,wide:bool)->u64 {
        let read = |s| if wide { crate::win64_extended::wide(s) } else { crate::win64_extended::ansi(s) };
        let atom=(1..=0xffff).contains(&class).then_some(class as u16);
        let text=if class > 0xffff { read(class) } else { None };
        let title=read(title);
        ACTIVE.lock().as_ref().and_then(|p| p.windows.find(parent,after,atom,text.as_deref(),title.as_deref())).unwrap_or(0)
    }
    pub fn window_long(hwnd:u64,index:i32)->i64 { win32_get_window_long_ptr(hwnd,index) }
    pub fn translate(from:u64,to:u64,ptr:u64,count:u32)->Option<WinPoint>{
        if ptr==0 || count==0 || ptr.checked_add(u64::from(count)*8).is_none() { return None; }
        let delta=ACTIVE.lock().as_ref()?.windows.translation(from,to)?;
        for i in 0..u64::from(count) {
            let at=ptr+i*8;
            let mut point=crate::win64_extended::get::<WinPoint>(at)?;
            point.x=point.x.wrapping_add(delta.x);
            point.y=point.y.wrapping_add(delta.y);
            crate::win64_extended::put(at,point);
        }
        Some(delta)
    }
    pub fn window_dpi_context(hwnd: u64) -> Option<i32> {
        Some(ACTIVE.lock().as_ref()?.windows.get(hwnd)?.dpi_context)
    }
    pub fn ancestor(hwnd: u64, flags: u32) -> u64 {
        ACTIVE.lock().as_ref().and_then(|p| p.windows.ancestor(hwnd, flags)).unwrap_or(0)
    }
    pub fn child_of(parent: u64, child: u64) -> bool {
        ACTIVE.lock().as_ref().is_some_and(|p| p.windows.is_child(parent, child))
    }
    pub fn capture() -> u64 {
        ACTIVE.lock().as_ref().map_or(0, |_| core_api::ww_input().capture)
    }
    pub fn window_from_point(x: i32, y: i32) -> u64 {
        ACTIVE.lock().as_ref().map_or(0, |p| p.windows.hit_child(core_api::ww_hit_test_top(x, y), WinPoint { x, y }))
    }
    pub fn window_info(hwnd: u64, info_ptr: u64) -> i32 {
        crate::win64_extended::kernel(|teb| {
            if info_ptr == 0 {
                return 0;
            }
            let fg = core_api::ww_input().foreground;
            let info = ACTIVE.lock().as_ref().and_then(|p| {
                let w = p.windows.get(hwnd)?;
                let rc_win = scale_rect_to_thread(p.windows.screen_rect(hwnd)?, teb);
                let rc_cli = scale_rect_to_thread(w.client_rect(), teb);
                Some((rc_win, rc_cli, w.style, w.ex_style, fg == hwnd))
            });
            let Some((rc_win, rc_cli, style, ex_style, active)) = info else {
                return 0;
            };
            // WINDOWINFO (60 bytes): cbSize(0), rcWindow(4..20), rcClient(20..36),
            // dwStyle(36), dwExStyle(40), dwWindowStatus(44), cxWindowBorders(48),
            // cyWindowBorders(52), atomWindowType(56), wCreatorVersion(58).
            let _ = crate::win64_extended::put(info_ptr, [0u8; 60]);
            let _ = crate::win64_extended::put(info_ptr, 60u32);
            let _ = crate::win64_extended::put(info_ptr + 4, rc_win);
            let _ = crate::win64_extended::put(info_ptr + 20, rc_cli);
            let _ = crate::win64_extended::put(info_ptr + 36, style);
            let _ = crate::win64_extended::put(info_ptr + 40, ex_style);
            let _ = crate::win64_extended::put(info_ptr + 44, u32::from(active));
            let _ = crate::win64_extended::put(info_ptr + 58, 0x0501u16);
            1
        })
    }
    pub fn enable_mouse_in_pointer(enable: bool) -> u32 {
        if enable {
            WIN64_MOUSE_IN_POINTER.store(true, Ordering::Release);
        }
        1
    }
    pub fn mouse_in_pointer_enabled() -> u32 {
        u32::from(WIN64_MOUSE_IN_POINTER.load(Ordering::Acquire))
    }
    pub fn pointer_info(id: u32, info_ptr: u64) -> i32 {
        crate::win64_extended::kernel(|teb| {
            if id != POINTER_ID_MOUSE || info_ptr == 0 {
                win32_set_last_error_teb(teb, 87);
                return 0;
            }
            let (pt, hwnd, flags_hi) = {
                let guard = ACTIVE.lock();
                let Some(p) = guard.as_ref() else { return 0 };
                let fg = core_api::ww_input().foreground;
                let hwnd = if fg != 0 {
                    fg
                } else {
                    p.windows.top_level().next().unwrap_or(0)
                };
                (
                    p.windows.input.cursor_pos,
                    hwnd,
                    (pointer_message_wparam(&p.windows.input) >> 16) as u32,
                )
            };
            let sx = scale_physical_to_thread(pt.x, teb);
            let sy = scale_physical_to_thread(pt.y, teb);
            let frame = WIN64_POINTER_FRAME.fetch_add(1, Ordering::Relaxed);
            // POINTER_INFO on Win64 is 96 bytes.
            let mut buf = [0u8; 96];
            buf[0..4].copy_from_slice(&PT_MOUSE.to_le_bytes());
            buf[4..8].copy_from_slice(&POINTER_ID_MOUSE.to_le_bytes());
            buf[8..12].copy_from_slice(&frame.to_le_bytes());
            buf[12..16].copy_from_slice(&(flags_hi << 1).to_le_bytes());
            buf[16..24].copy_from_slice(&0x1001u64.to_le_bytes()); // sourceDevice
            buf[24..32].copy_from_slice(&hwnd.to_le_bytes()); // hwndTarget
            buf[32..36].copy_from_slice(&sx.to_le_bytes());
            buf[36..40].copy_from_slice(&sy.to_le_bytes());
            buf[40..44].copy_from_slice(&sx.to_le_bytes());
            buf[44..48].copy_from_slice(&sy.to_le_bytes());
            buf[48..52].copy_from_slice(&pt.x.to_le_bytes());
            buf[52..56].copy_from_slice(&pt.y.to_le_bytes());
            buf[56..60].copy_from_slice(&pt.x.to_le_bytes());
            buf[60..64].copy_from_slice(&pt.y.to_le_bytes());
            buf[68..72].copy_from_slice(&1u32.to_le_bytes()); // historyCount
            if !crate::win64_extended::copy(info_ptr, &buf) {
                return 0;
            }
            1
        })
    }
    pub fn raw_input_buffer(data: u64, size_ptr: u64, hdr_size: u32) -> u32 {
        WIN64_INPUT_RAW_BUF_CALLS.fetch_add(1, Ordering::Relaxed);
        crate::win64_extended::kernel(|teb| {
            if size_ptr == 0 || hdr_size != 24 {
                win32_set_last_error_teb(teb, 87);
                return u32::MAX;
            }
            ensure_user_queue();
            drain_native_input();
            let caller_tid = if teb != 0 {
                crate::win64_extended::get::<u64>(teb + 72).unwrap_or(0)
            } else {
                0
            };
            if data == 0 {
                let needed = ACTIVE
                    .lock()
                    .as_mut()
                    .and_then(|p| {
                        let m = p.windows.peek_message_for_thread(caller_tid, 0, WM_INPUT, WM_INPUT, 0)?;
                        let (_, len) = p.windows.input.get_raw_input(m.lparam)?.encode(false);
                        Some(len as u32)
                    })
                    .unwrap_or(0);
                let _ = crate::win64_extended::put(size_ptr, needed);
                return 0;
            }
            let cap = crate::win64_extended::get::<u32>(size_ptr).unwrap_or(0) as usize;
            let mut written = 0usize;
            let mut count = 0u32;
            loop {
                let next = ACTIVE.lock().as_mut().and_then(|p| {
                    let m = p.windows.peek_message_for_thread(caller_tid, 0, WM_INPUT, WM_INPUT, 0)?;
                    let (bytes, len) = p.windows.input.get_raw_input(m.lparam)?.encode(false);
                    if written + len > cap {
                        return Some(Err(len as u32));
                    }
                    let _ = p.windows.peek_message_for_thread(caller_tid, 0, WM_INPUT, WM_INPUT, 1);
                    if p.windows.is_message_queue_empty() {
                        WIN32_HAS_MESSAGES.store(false, Ordering::Release);
                    }
                    Some(Ok((bytes, len)))
                });
                match next {
                    None => break,
                    Some(Err(needed)) => {
                        if count == 0 {
                            let _ = crate::win64_extended::put(size_ptr, needed);
                            win32_set_last_error_teb(teb, 122); // ERROR_INSUFFICIENT_BUFFER
                            return u32::MAX;
                        }
                        break;
                    }
                    Some(Ok((bytes, len))) => {
                        if !crate::win64_extended::copy(data + written as u64, &bytes[..len]) {
                            return u32::MAX;
                        }
                        written += len;
                        count += 1;
                    }
                }
            }
            let _ = crate::win64_extended::put(size_ptr, written as u32);
            WIN64_INPUT_RAW_BUF_ITEMS.fetch_add(count, Ordering::Relaxed);
            count
        })
    }
    pub fn gui_thread_input(thread: u32) -> Option<[u64; 3]> {
        let _guard = ACTIVE.lock();
        let input = core_api::ww_input();
        let tid = if thread != 0 { u64::from(thread) } else { core_api::ww_info(input.foreground).tid };
        let pid = *SYNC_HANDLES.lock().threads.get(&tid)?;
        if !core_api::ww_has_queue(pid, tid) { return None; }
        Some([input.foreground, input.focus, input.capture].map(|h|
            if core_api::ww_info(h).tid == tid { h } else { 0 }))
    }
    pub fn related_window(hwnd: u64, command: u32) -> Result<u64, u32> {
        let guard = ACTIVE.lock();
        let windows = &guard.as_ref().ok_or(1400u32)?.windows;
        let next = |parent, after| windows.find(parent, after, None, None, None).unwrap_or(0);
        if hwnd == DESKTOP_WINDOW && command == 5 { return Ok(next(0, 0)); }
        let w = windows.get(hwnd).ok_or(1400u32)?;
        let parent = core_api::ww_info(hwnd).parent;
        Ok(match command {
            0 => next(parent, 0),
            1 | 3 => {
                let mut last = 0;
                loop {
                    let item = next(parent, last);
                    if item == 0 || (command == 3 && item == hwnd) { break last; }
                    last = item;
                }
            }
            2 => next(parent, hwnd),
            4 => w.parent,
            5 => next(hwnd, 0),
            _ => return Err(87),
        })
    }
    pub fn enum_windows(parent: u64, tid: Option<u32>) -> Vec<u64> {
        let guard = ACTIVE.lock();
        let Some(p) = guard.as_ref() else { return Vec::new() };
        let windows = &p.windows;
        if parent == 0 || parent == DESKTOP_WINDOW {
            return windows.top_level().filter(|&h| tid.is_none_or(|t| core_api::ww_info(h).tid == u64::from(t))).collect();
        }
        windows.records.iter().filter(|w| windows.is_child(parent, w.hwnd)).map(|w| w.hwnd).collect()
    }
    pub fn owns_window(hwnd: u64, tid: u64) -> bool {
        let _guard = ACTIVE.lock();
        tid != 0 && core_api::ww_info(hwnd).tid == tid
    }
    pub fn user_queue() -> bool {
        ensure_user_queue();
        core_api::ww_has_queue(pid(), full_tid())
    }
    pub fn window_owner(hwnd: u64) -> Option<(u32,u64)> {
        let guard = ACTIVE.lock();
        let parent = guard.as_ref()?.windows.parent_or_owner(hwnd)?;
        Some((core_api::ww_info(hwnd).tid as u32, parent))
    }
    pub fn wndproc(hwnd: u64) -> u64 {
        ACTIVE
            .lock()
            .as_ref()
            .and_then(|p| p.windows.get(hwnd).map(|w| w.wnd_proc))
            .unwrap_or(0)
    }
    pub fn default_proc(hwnd: u64, msg: u32, w: u64, l: u64) -> i64 {
        win32_def_window_proc(hwnd, msg, w, l)
    }
    pub fn focus(hwnd: u64) -> i32 {
        let _guard = ACTIVE.lock();
        i32::from(core_api::ww_set_foreground(hwnd) && core_api::ww_set_focus(hwnd))
    }
    pub fn raise_window(hwnd: u64) -> u32 {
        let mut guard = ACTIVE.lock();
        let Some(p) = guard.as_mut() else { return 0 };
        if core_api::ww_info(hwnd).parent == 0 { u32::from(core_api::ww_raise(hwnd)) }
        else { u32::from(p.windows.set_z_order(hwnd, 0)) }
    }
    pub fn window_exists(hwnd: u64) -> i32 {
        win32_is_window(hwnd)
    }
    pub fn post_thread_message(target: u32, message: u32, wparam: u64, lparam: u64) -> i32 {
        ensure_user_queue();
        crate::win64_extended::kernel(|_| {
            let result = ACTIVE.lock().as_mut().ok_or(1444u32).and_then(|p|
                p.windows.post(u64::from(target), WinMsg { message, wparam, lparam, ..WinMsg::default() }));
            win64_event(format_args!("thread-post tid={} target={target} msg={message:#x} error={}",
                tid(), result.err().unwrap_or(0)));
            if let Err(code) = result { error(code); return 0; }
            win32_msg_wake();
            1
        })
    }

    pub fn window_visible(hwnd: u64) -> bool {
        ACTIVE.lock().as_ref().is_some_and(|p| p.windows.is_visible(hwnd))
    }
    pub fn visible_native_window(hwnd: u64) -> Option<(u64, WinPoint)> {
        let guard = ACTIVE.lock();
        let windows = &guard.as_ref()?.windows;
        let info = core_api::ww_info(hwnd);
        if info.native == 0 || !info.visible { return None; }
        Some((info.native, windows.translation(hwnd, 0)?))
    }
    pub fn has_gpu_surface(native_id: u64) -> bool {
        native_id != 0
            && ACTIVE
                .lock()
                .as_ref()
                .is_some_and(|p| p.vk_surfaces.iter().any(|&(_, _, id)| id == native_id))
    }
    pub fn set_parent(child: u64, new_parent: u64) -> Option<u64> {
        let prev = {
            let mut guard = ACTIVE.lock();
            let p = guard.as_mut()?;
            let old = p.windows.parent_or_owner(child)?;
            if !p.windows.valid_link(child, new_parent) || !core_api::ww_set_parent(child, new_parent) {
                return None;
            }
            p.windows.get_mut(child)?.parent = 0;
            old
        };
        sync_subsurfaces_for(child);
        win32_msg_wake();
        Some(prev)
    }
    pub fn rect(hwnd: u64, out: *mut WinRect) -> i32 {
        if out.is_null() { return 0; }
        let r = if hwnd == DESKTOP_WINDOW {
            let (w, h) = physical_output_size();
            Some(WinRect { left: 0, top: 0, right: w as i32, bottom: h as i32 })
        } else {
            ACTIVE.lock().as_ref().and_then(|p| p.windows.get(hwnd).map(|w| w.client_rect()))
        };
        i32::from(r.is_some_and(|rect| crate::win64_extended::put(out as u64, rect)))
    }
    pub fn cursor() -> WinPoint {
        let mut point = WinPoint::default();
        win32_get_cursor_pos(&mut point);
        point
    }
    pub fn console(handle: u64, bytes: &[u8]) -> i32 {
        win32_write_console_a(
            handle,
            bytes.as_ptr(),
            bytes.len() as u32,
            ptr::null_mut(),
            0,
        )
    }
    pub fn open_thread(pid: u32, tid: u32, access: u32) -> Result<u64, u32> {
        let mut sync = SYNC_HANDLES.lock();
        let tid = u64::from(tid);
        if *sync.threads.get(&tid).ok_or(87u32)? != pid {
            return Err(5);
        }
        sync.thread(pid, tid, access, false)
    }
    pub fn thread_id_for_handle(handle: u64) -> Option<u32> {
        query_thread(handle).ok().map(|(tid, _)| tid as u32)
    }
    pub fn get_affinity(thread: u64, active_mask: u64) -> u64 {
        ACTIVE
            .lock()
            .as_ref()
            .and_then(|p| p.affinity_masks.get(&thread).copied())
            .unwrap_or(active_mask)
    }
    pub fn spawn_thread(entry: u64, param: u64) -> u64 {
        spawn_win64_thread(entry, param, ptr::null_mut(), 0, 0)
    }
    pub fn open_win32_file_path(teb: u64, path: &str, access: u32, disp: u32) -> u64 {
        open_win32_file(teb, path, access, disp)
    }
    pub fn copy_file(teb: u64, src_win: &str, dst_win: &str, fail_if_exists: bool) -> u32 {
        let Ok(backend) = get_backend() else {
            win32_set_last_error_teb(teb, 2);
            return 0;
        };
        let src_norm = normalize_win_path_fast(src_win);
        let dst_norm = normalize_win_path_fast(dst_win);
        let src = resolve_ext4_for_open(backend, src_norm.as_str(), false);
        let dst = resolve_ext4_for_open(backend, dst_norm.as_str(), true);
        if fail_if_exists && backend.path_metadata(dst.as_bytes(), true).is_ok() {
            win32_set_last_error_teb(teb, 80); // ERROR_FILE_EXISTS
            return 0;
        }
        if crate::win64_page_cache::has_pending_write(&src) && !flush_page_cache_path(&src, false) {
            win32_set_last_error_teb(teb, 5);
            return 0;
        }
        let read_opts = OpenOptions {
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
        let Ok(src_owned) = backend.open(src.as_bytes(), read_opts) else {
            win32_set_last_error_teb(teb, 2);
            return 0;
        };
        let total = backend.metadata(&src_owned).map_or(0, |m| m.length);
        crate::win64_page_cache::discard(&dst);
        evict_open_read_files_for_path(&dst);
        let write_opts = OpenOptions {
            access: FileAccess::ReadWrite,
            create: true,
            exclusive: false,
            truncate: true,
            directory: false,
            follow_links: true,
            permissions: CreationPermissions::from(NativePermissions {
                read: true,
                write: true,
                execute: false,
            }),
        };
        let dst_owned = match backend.open(dst.as_bytes(), write_opts) {
            Ok(f) => f,
            Err(_) => {
                ensure_parent_dirs(backend, &dst);
                let Ok(f) = backend.open(dst.as_bytes(), write_opts) else {
                    win32_set_last_error_teb(teb, 5);
                    return 0;
                };
                f
            }
        };
        const COPY_CHUNK: usize = 1024 * 1024;
        let mut buf = Vec::new();
        let buf_len = (total as usize).min(COPY_CHUNK);
        if buf_len > 0 {
            if buf.try_reserve_exact(buf_len).is_err() {
                win32_set_last_error_teb(teb, 8);
                return 0;
            }
            buf.resize(buf_len, 0);
        }
        let mut off = 0u64;
        while off < total {
            let want = ((total - off) as usize).min(buf.len());
            let Ok(got) = backend.read_at(&src_owned, off, &mut buf[..want]) else {
                win32_set_last_error_teb(teb, 5);
                return 0;
            };
            if got == 0 {
                break;
            }
            let mut written = 0usize;
            while written < got {
                let pos = aluminos_native_services::WritePosition::At(off + written as u64);
                match backend.write(&dst_owned, pos, &buf[written..got]) {
                    Ok(res) if res.bytes > 0 => written += res.bytes,
                    _ => {
                        win32_set_last_error_teb(teb, 5);
                        return 0;
                    }
                }
            }
            off += got as u64;
        }
        crate::win64_page_cache::on_file_flushed(&dst);
        crate::win64_sysinfo_fs::notify_directory_change(&dst, 1, 0x0001);
        win32_set_last_error_teb(teb, 0);
        1
    }
    pub fn create_hard_link(teb: u64, dst_win: &str, src_win: &str) -> u32 {
        let Ok(backend) = get_backend() else {
            win32_set_last_error_teb(teb, 2);
            return 0;
        };
        let src_norm = normalize_win_path_fast(src_win);
        let dst_norm = normalize_win_path_fast(dst_win);
        let src = resolve_ext4_for_open(backend, src_norm.as_str(), false);
        let dst = resolve_ext4_for_open(backend, dst_norm.as_str(), true);
        if crate::win64_page_cache::has_pending_write(&src) && !flush_page_cache_path(&src, false) {
            win32_set_last_error_teb(teb, 5);
            return 0;
        }
        if backend.path_metadata(dst.as_bytes(), true).is_ok() {
            win32_set_last_error_teb(teb, 183); // ERROR_ALREADY_EXISTS
            return 0;
        }
        ensure_parent_dirs(backend, &dst);
        match backend.link_path(src.as_bytes(), dst.as_bytes()) {
            Ok(()) => {
                crate::win64_page_cache::on_file_flushed(&dst);
                crate::win64_sysinfo_fs::notify_directory_change(&dst, 1, 0x0001);
                win32_set_last_error_teb(teb, 0);
                1
            }
            Err(aluminos_native_services::Error::Unsupported) => {
                copy_file(teb, src_win, dst_win, true)
            }
            Err(err) => {
                let code = match err {
                    aluminos_native_services::Error::Missing => 2,
                    aluminos_native_services::Error::AlreadyExists => 183,
                    aluminos_native_services::Error::NoSpace => 112,
                    _ => 5,
                };
                win32_set_last_error_teb(teb, code);
                0
            }
        }
    }
    pub fn current_dir() -> String {
        (*get_current_dir()).clone()
    }
    pub fn yield_thread() -> i32 {
        win32_switch_to_thread()
    }
    pub fn now_ns() -> u64 {
        if let Some(ns) = crate::arch::fast_now_ns() {
            return ns;
        }
        crate::win64_extended::kernel(|_| {
            HOST_ENV
                .get()
                .map_or(0, |env| Host::now_ns(env.host))
        })
    }
}

#[cfg(test)]
mod cp2077_resolution_tests {
    use super::*;

    #[test]
    fn sparse_page_state_tracks_commit_protection_guard_and_decommit() {
        use ReservationAccess::{NoAccess, ReadOnly, ReadWrite};
        let total = 4_194_304;
        let mut pages = PageStateMap::new(total, false, NoAccess, false).unwrap();
        assert_eq!(pages.spans.len(), 1);
        assert_eq!(pages.run_len_from(13), total - 13);

        pages.set_range(10, 4, true, ReadWrite, false);
        pages.set_range(14, 4, true, ReadWrite, false);
        assert_eq!(pages.spans.len(), 3);
        assert_eq!(pages.run_len_from(11), 7);
        assert!(pages.intersecting(9, 18).any(|s| !s.committed));
        assert!(pages.intersecting(10, 18).all(|s| s.committed));

        pages.set_range(12, 3, true, ReadOnly, true);
        pages.set_range(13, 1, true, ReadOnly, false);
        assert!(pages.get(12).guard && pages.get(14).guard);
        assert!(!pages.get(13).guard);
        assert_eq!(pages.get(13).access, ReadOnly);
        assert_eq!(pages.run_len_from(12), 1);

        pages.set_range(12, 3, true, ReadWrite, false);
        assert_eq!(pages.run_len_from(10), 8);
        pages.set_range(10, 8, false, NoAccess, false);
        assert_eq!(pages.spans.len(), 1);
        assert_eq!(pages.run_len_from(0), total);
    }

    #[test]
    fn query_runs_distinguish_reserved_and_committed_noaccess_at_region_edges() {
        let mut pages = PageStateMap::new(8, false, ReservationAccess::NoAccess, false).unwrap();
        pages.set_range(0, 3, true, ReservationAccess::NoAccess, false);
        pages.set_range(7, 1, true, ReservationAccess::NoAccess, false);
        assert_eq!(pages.run_len_from(1), 2);
        assert_eq!(pages.run_len_from(3), 4);
        assert_eq!(pages.run_len_from(7), 1);
        pages.set_range(0, 8, true, ReservationAccess::ReadOnly, false);
        assert_eq!(pages.spans.len(), 1);
        assert_eq!(pages.run_len_from(0), 8);
    }

    #[test]
    fn kernel32_startup_exports_resolve_and_alias_existing_implementations() {
        for name in ["GetCurrentPackageId", "SetDefaultDllDirectories", "IsValidLocaleName", "EnumSystemLocalesEx"] {
            assert!(resolve_win32_symbol("kernel32.dll", name).is_some(), "{name}");
        }
        for (alias, original) in [
            ("GetTempPath2W", "GetTempPathW"),
            ("GetFileInformationByHandleExW", "GetFileInformationByHandleEx"),
            ("SetFileInformationByHandleW", "SetFileInformationByHandle"),
        ] {
            let addr = resolve_win32_symbol("kernel32.dll", original).unwrap();
            assert_eq!(resolve_win32_symbol("kernel32.dll", alias), Some(addr));
        }
    }

    #[test]
    fn mapped_heap_sizes_round_up_and_obey_the_single_allocation_limit() {
        let cap = 1024 * 1024 * 1024;
        assert_eq!(mapped_heap_bytes(0), None);
        assert_eq!(mapped_heap_bytes(1), Some(PAGE_BYTES as usize));
        assert_eq!(mapped_heap_bytes(WIN32_HEAP_MMAP_THRESHOLD + 1),
                   Some(WIN32_HEAP_MMAP_THRESHOLD + PAGE_BYTES as usize));
        assert_eq!(mapped_heap_bytes(cap), Some(cap));
        assert_eq!(mapped_heap_bytes(cap + 1), None);
        assert_eq!(mapped_heap_bytes(usize::MAX), None);
    }

    #[test]
    fn nt_delays_use_filetime_ticks_and_preserve_fractional_milliseconds() {
        let now = 1_234_567;
        let now_ft = unix_to_filetime(1_767_398_400, 0);
        assert_eq!(now_ft, FILETIME_AT_BOOT);
        assert_eq!(nt_delay_deadline(now, now_ft, -5_000), now + 500_000);
        assert_eq!(
            nt_delay_deadline(now, now_ft, (now_ft + 20_000) as i64),
            now + 2_000_000
        );
        assert_eq!(nt_delay_deadline(now, now_ft, 1), now);
        assert_eq!(nt_delay_deadline(now, now_ft, i64::MIN), u64::MAX);
    }

    #[test]
    fn derpl_sync_alias_rights_atomic_wait_and_abandonment() {
        let pid = 7001;
        let tid = 0x1_0000_004d;
        let mut sync = SYNC_HANDLES.lock();
        let base = core_api::WsCreate {
            pid, kind: 1, name: 90, access: SYNCHRONIZE | 2, tid: 0, initial: 0, maximum: 0, manual: false,
        };
        let (event, _) = sync.publish(base, true, false).unwrap();
        assert!(is_sync_handle(event));
        let (read, _) = sync.publish(core_api::WsCreate { access: SYNCHRONIZE, ..base }, false, true).unwrap();
        assert_eq!(sync.duplicate(pid, read, pid, Some(2), false, false), Err(5));
        let (sem, _) = sync.publish(core_api::WsCreate { kind: 3, name: 0, initial: 1, maximum: 1, ..base }, false, false).unwrap();
        let (mutex, _) = sync.publish(core_api::WsCreate { kind: 2, name: 0, tid, access: SYNCHRONIZE | 1, ..base }, false, false).unwrap();
        let thread = sync.thread(pid, tid, THREAD_ALL, false).unwrap();
        let mut handles = core_api::WsHandles { items: [0; 64] };
        let inherited = sync.duplicate(pid, event, pid + 1, None, true, true).unwrap();
        assert_eq!(inherited, event);
        let raw_child = sync.alias(pid + 1, inherited).unwrap().raw;
        assert_ne!(raw_child, event);
        let mut wakes = new_wakes();
        assert_eq!(core_api::ws_set_event(pid + 1, raw_child, &mut wakes), 0);
        handles.items[..2].copy_from_slice(&[read, sem]);
        assert_eq!(core_api::ws_probe_wait(pid, tid, &mut handles, 2, false).code, 0);
        sync.retire(pid + 1);
        handles.items[..4].copy_from_slice(&[sem, read, mutex, thread]);
        assert_eq!(core_api::ws_arm_wait(pid, 77, &mut handles, 4, true).code, WAIT_TIMEOUT);
        assert_eq!(core_api::ws_release_semaphore(pid, sem, 1, &mut 0, &mut wakes), 298);
        assert_eq!(core_api::ws_complete_thread(tid, 12, &mut wakes), 0);
        assert_eq!(wakes.count, 0);
        let (mut owner, mut exit) = (0, 0);
        assert_eq!(core_api::ws_query_thread(pid, thread, &mut owner, &mut exit), 0);
        assert_eq!((owner, exit), (tid, 12));
        assert_eq!(core_api::ws_pulse_event(pid, event, &mut wakes), 0);
        assert_eq!((wakes.count, wakes.tids[0]), (1, 77));
        assert_eq!(core_api::ws_finish_wait(pid, 77, true).code, 130);
        assert_eq!(core_api::ws_release_mutex(pid, 77, mutex, &mut wakes), 0);
        sync.close(pid, event, &mut wakes).unwrap();
        assert!(sync.alias(pid, event).is_err());
        assert_eq!(core_api::ws_set_event(pid, read, &mut wakes), 5);
        sync.retire(pid);
    }

    #[test]
    fn derpl_window_filter_order_paint_and_retirement() {
        let pid = 7002;
        let tid = 0x1_0000_004e;
        let mut windows = UserWindows::default();
        assert!(core_api::ww_ensure_queue(pid, tid));
        let bounds = core_api::WwBounds { x: 0, y: 0, width: 64, height: 64, client_w: 64, client_h: 64 };
        let root = core_api::ww_create_window(pid, tid, 0, 999, bounds, true);
        let child = core_api::ww_create_window(pid, tid, root, 0, bounds, true);
        assert_ne!(child, 0);
        assert_eq!(windows.top_level().collect::<Vec<_>>(), [root]);
        for (hwnd, message) in [(root, 50), (child, 60), (root, 70)] {
            assert!(windows.post_message(WinMsg { hwnd, message, ..WinMsg::default() }));
        }
        assert_eq!(windows.status(tid, 8), 0x80008);
        for remove in [0, 1] {
            assert_eq!(windows.peek_message_for_thread(tid, root, 60, 60, remove).unwrap().hwnd, child);
            assert_eq!(windows.status(tid, 8), 0x80000);
        }
        for message in [50, 70] {
            assert_eq!(windows.peek_message_for_thread(tid, 0, 0, 0, 1).unwrap().message, message);
        }
        let posted = |code| WinMsg { message: code, ..WinMsg::default() };
        for code in 100..116 { windows.post(tid, posted(code)).unwrap(); }
        assert_eq!(windows.post(tid, posted(116)), Err(1816));
        assert_eq!(windows.peek_message_for_thread(tid, 0, 115, 115, 1).unwrap().message, 115);
        windows.post(tid, posted(aluminos_win64::window::WM_QUIT)).unwrap();
        assert_eq!(windows.peek_message_for_thread(tid, child, 60, 60, 1).unwrap().message,
            aluminos_win64::window::WM_QUIT);
        for code in 100..115 {
            assert_eq!(windows.peek_message_for_thread(tid, u64::MAX, 0, 0, 1).unwrap().message, code);
        }
        assert!(windows.payloads.is_empty());
        assert!(core_api::ww_set_dirty(child, true));
        assert_eq!(windows.status(tid, 8), 0);
        assert_eq!(windows.status(tid, 32), 0x200020);
        assert!(core_api::ww_set_capture(child));
        assert!(core_api::ww_set_visible(root, false, false));
        assert_eq!(core_api::ww_input().capture, 0);
        let popup = core_api::ww_create_window(pid, tid, 0, 1000, bounds, true);
        assert!(core_api::ww_set_visible(root, true, true));
        assert!(windows.set_z_order(popup, u64::MAX));
        assert_eq!(core_api::ww_hit_test_top(1, 1), popup);
        assert_eq!(windows.top_level().collect::<Vec<_>>(), [popup, root]);
        assert_eq!(core_api::ww_destroy_window(popup), 1);
        assert_eq!(core_api::ww_pop_retired_native(), 1000);
        assert_eq!(core_api::ww_retire_process(pid), 2);
        assert_eq!(core_api::ww_pop_retired_native(), 999);
        assert_eq!(core_api::ww_pop_retired_native(), 0);
    }

    #[test]
    fn surface_query_thunks_forward_every_argument() {
        assert_eq!(vulkan_int_arity("vkGetPhysicalDeviceSurfaceCapabilities2KHR"), 3);
        assert_eq!(vulkan_int_arity("vkGetPhysicalDeviceSurfaceFormats2KHR"), 4);
    }

    #[test]
    fn file_reads_resume_short_chunks_and_preserve_zero_tail() {
        let end = EXT4_READ_CHUNK + 1;
        let mut bytes = vec![0; end + 1];
        let mut consumed = 0;
        read_ext4_exact(&mut bytes[..end], |offset, dst| {
            assert_eq!(offset as usize, consumed);
            assert!(dst.len() <= EXT4_READ_CHUNK);
            let n = dst.len().min(EXT4_READ_CHUNK / 2);
            dst[..n].fill(42);
            consumed += n;
            Ok(n)
        }).unwrap();
        assert_eq!(consumed, end);
        assert!(bytes[..end].iter().all(|&b| b == 42));
        assert_eq!(bytes[end], 0);
        assert!(read_ext4_exact(&mut bytes, |_, _| Ok(0)).is_err());
        assert!(Ext4FileBuf::zeroed(MAX_FILE_BYTES + 1).is_err());
    }

    #[test]
    fn builtin_handles_round_trip_and_resolve_ordinals() {
        for &(name, handle) in EXTRA_MODULES {
            assert!(handle - FIRST_HMOD < BUILTIN_BYTES);
            assert_eq!(lookup_builtin_module(name), Some((name, handle)));
            assert_eq!(lookup_builtin_module(&name.to_ascii_uppercase()), Some((name, handle)));
            assert_eq!(builtin_dll_for_hmod(handle), Some(name));
        }
        for (dll, ordinal, symbol) in [
            ("ws2_32.dll", 9, "htons"),
            ("oleaut32.dll", 2, "SysAllocString"),
        ] {
            let handler = resolve_win32_symbol(dll, symbol).expect("named handler");
            assert_eq!(resolve_win32_ordinal(dll, ordinal), Some(handler));
        }
        assert_eq!(resolve_win32_ordinal("hid.dll", 9), None);
        for (dll, symbol) in [
            ("winhttp.dll", "WinHttpOpen"),
            ("winhttp.dll", "WinHttpSendRequest"),
            ("winhttp.dll", "WinHttpQueryHeaders"),
            ("userenv.dll", "GetUserProfileDirectoryW"),
            ("rpcrt4.dll", "UuidCreate"),
            ("api-ms-win-core-path-l1-1-0.dll", "PathCchSkipRoot"),
            ("kernel32.dll", "GetActiveProcessorCount"),
            ("kernel32.dll", "K32GetModuleInformation"),
            ("kernel32.dll", "IsWow64Process"),
            ("kernel32.dll", "IsWow64Process2"),
            ("kernel32.dll", "AppPolicyGetProcessTerminationMethod"),
            ("kernel32.dll", "SetSearchPathMode"),
            ("kernel32.dll", "GetThreadDescription"),
            ("kernel32.dll", "GetProductInfo"),
            ("kernel32.dll", "LCMapStringW"),
            ("psapi.dll", "GetModuleInformation"),
            ("psapi.dll", "EnumProcessModules"),
            ("psapi.dll", "EnumProcessModulesEx"),
            ("psapi.dll", "GetProcessMemoryInfo"),
            ("user32.dll", "CopyRect"),
            ("user32.dll", "EnumDisplaySettingsA"),
            ("shell32.dll", "SHGetSpecialFolderPathA"),
            ("crypt32.dll", "CryptMsgClose"),
            ("ntdll.dll", "RtlGetVersion"),
            ("ntdll.dll", "RtlGetNtVersionNumbers"),
            ("ntdll.dll", "NtQuerySystemInformation"),
            ("dwmapi.dll", "DwmIsCompositionEnabled"),
            ("shcore.dll", "GetDpiForMonitor"),
            ("imm32.dll", "ImmGetContext"),
            ("uxtheme.dll", "SetWindowTheme"),
            ("dxcore.dll", "DXCoreCreateAdapterFactory"),
            ("wintrust.dll", "WinVerifyTrust"),
            ("wtsapi32.dll", "WTSQuerySessionInformationW"),
            ("avrt.dll", "AvSetMmThreadCharacteristicsW"),
        ] {
            assert!(
                resolve_win32_symbol(dll, symbol).is_some(),
                "missing Win64 handler for {dll}!{symbol}"
            );
        }
    }

    #[test]
    fn main_executable_always_owns_tls_slot_zero() {
        assert_eq!(select_tls_slot(false, 1), Ok(1));
        assert_eq!(select_tls_slot(false, 2), Ok(2));
        assert_eq!(select_tls_slot(true, 3), Ok(0));
        assert!(select_tls_slot(false, 0).is_err());
        assert!(select_tls_slot(false, MAX_TLS_MODULES).is_err());
        assert_eq!(lookup_builtin_module("api-ms-win-security-systemfunctions-l1-1-0"), Some(("advapi32.dll", HMOD_ADVAPI32)));
        assert_eq!(lookup_builtin_module("cryptbase.dll"), Some(("advapi32.dll", HMOD_ADVAPI32)));
        assert!(resolve_win32_symbol("advapi32.dll", "SystemFunction036").is_some());
        assert!(resolve_win32_symbol("api-ms-win-security-systemfunctions-l1-1-0", "SystemFunction036").is_some());
    }

    #[test]
    fn win_path_normalization_collapses_dots_and_clamps_worker_stacks() {
        let cwd = r"C:\native\games\Cyberpunk 2077\bin\x64";
        assert_eq!(
            normalize_win_path_with_cwd(r"..\..\r6\cache\final.redscripts", cwd),
            "/native/games/Cyberpunk 2077/r6/cache/final.redscripts"
        );
        assert_eq!(
            normalize_win_path_with_cwd(r"\\?\C:\native\games\Cyberpunk 2077\bin\x64\..\..\r6\.\cache\tweakdb.bin", cwd),
            "/native/games/Cyberpunk 2077/r6/cache/tweakdb.bin"
        );
        assert_eq!(normalize_win_path_with_cwd(r"C:\a\..\..", cwd), "/");
        assert_eq!(win64_worker_stack_bytes(0), WIN64_WORKER_STACK_BYTES);
        assert_eq!(win64_worker_stack_bytes(65536), WIN64_WORKER_STACK_BYTES);
        assert_eq!(win64_worker_stack_bytes(6 * 1024 * 1024 + 1), 6 * 1024 * 1024 + 4096);
        assert_eq!(win64_worker_stack_bytes(64 * 1024 * 1024), 16 * 1024 * 1024);
    }

    #[test]
    fn worker_tls_state_propagates_dynamic_dll_slots() {
        let mut worker = WorkerTlsState::new();
        let ptrs = Arc::clone(&worker.pointers);
        assert_eq!(ptrs[12].load(Ordering::Acquire), 0);
        worker.install_slot(12, &[1, 2, 3, 4], 28).unwrap();
        let slot12 = ptrs[12].load(Ordering::Acquire);
        assert_ne!(slot12, 0);
        assert_eq!(worker.blocks.len(), 1);
        assert_eq!(worker.blocks[0].len(), 32);
        assert_eq!(&worker.blocks[0][..4], &[1, 2, 3, 4]);
        assert!(worker.blocks[0][4..].iter().all(|&b| b == 0));
        assert!(worker.install_slot(MAX_TLS_MODULES, &[], 0).is_err());
    }

    #[test]
    fn inplace_atomic_srwlock_fast_path_preserves_exclusion_and_shared_counts() {
        let word = AtomicU64::new(0);
        let va = (&word as *const AtomicU64) as u64;
        assert_eq!(win32_try_acquire_srw_exclusive(va), 1);
        assert_eq!(word.load(Ordering::Acquire), SRW_LOCKED);
        assert_eq!(win32_try_acquire_srw_exclusive(va), 0);
        assert_eq!(win32_try_acquire_srw_shared(va), 0);
        win32_release_srw_exclusive(va);
        assert_eq!(word.load(Ordering::Acquire), 0);

        assert_eq!(win32_try_acquire_srw_shared(va), 1);
        assert_eq!(win32_try_acquire_srw_shared(va), 1);
        assert_eq!(win32_try_acquire_srw_exclusive(va), 0);
        assert_eq!(word.load(Ordering::Acquire) >> 2, 2);
        win32_release_srw_shared(va);
        assert_eq!(word.load(Ordering::Acquire) >> 2, 1);
        assert_eq!(win32_try_acquire_srw_exclusive(va), 0);
        win32_release_srw_shared(va);
        assert_eq!(word.load(Ordering::Acquire), 0);
        assert_eq!(win32_try_acquire_srw_exclusive(va), 1);
        win32_release_srw_exclusive(va);

        word.store(SRW_LOCKED | SRW_WAITERS | (2 * SRW_SHARED_UNIT), Ordering::Release);
        {
            let mut shard = SRW_WAIT_SHARDS[sync_va_shard(va)].lock();
            srw_shard_register(&mut shard, va, 42, true);
        }
        assert!(srw_release_slow(va, true).is_empty());
        assert_eq!(word.load(Ordering::Acquire), SRW_LOCKED | SRW_WAITERS | SRW_SHARED_UNIT);
        assert!(srw_shard_has_waiters(&SRW_WAIT_SHARDS[sync_va_shard(va)].lock(), va));
        assert_eq!(srw_release_slow(va, true), vec![42]);
        assert_eq!(word.load(Ordering::Acquire), 0);
        assert!(!srw_shard_has_waiters(&SRW_WAIT_SHARDS[sync_va_shard(va)].lock(), va));
    }

    #[test]
    fn handle_ranges_are_disjoint_from_sync_and_file_handles_stay_monotonic() {
        for base in [
            FAST_FILE_BASE,
            MAPPING_HANDLE_BASE,
            0x3500_0000,
            0x4300_0000, // win64_sysinfo_fs pipes
            0x4500_0000, // IOCP / timers
        ] {
            for off in [0u64, 4, 0x20, 0x1FFC, 0x4000, 0x4020, 0x1_0000, 0xFF_FFFC] {
                let h = base + off;
                assert!(
                    !is_sync_handle(h),
                    "handle {h:#x} in range {base:#x} must never match is_sync_handle"
                );
            }
        }
        // Verify file handles with bit 13 clear allocate, duplicate, track open_handles,
        // close cleanly, and stay monotonic across fast_file_reset_all().
        let h1 = fast_file_insert(FileGrant::open(0x80000000), WinFileState {
            path: Arc::<str>::from("/test/tz"),
            inode: 123,
            offset: 0,
            is_dir: false,
            size: 908,
            delete_on_close: false,
            has_open_read_file: false,
            disk_reads: 0,
            open_handles: AtomicU32::new(1),
            ram_data: Some(vec![1u8; 4]),
            cached_clean: None,
            cached_folio: None,
        })
        .expect("insert file handle");
        assert!(is_fast_file_handle(h1));
        assert!(!is_sync_handle(h1));
        let h2 = fast_file_duplicate(h1, 0, true).expect("dup file handle");
        assert_ne!(h1, h2);
        assert!(!is_sync_handle(h2));
        let arc1 = fast_file_remove(h1).expect("remove h1");
        assert_eq!(arc1.state.lock().open_handles.fetch_sub(1, Ordering::AcqRel), 2);
        let arc2 = fast_file_remove(h2).expect("remove h2");
        assert_eq!(arc2.state.lock().open_handles.fetch_sub(1, Ordering::AcqRel), 1);

        fast_file_reset_all();
        let h3 = alloc_fast_file_handle().expect("post-reset handle");
        assert!(h3 > h2, "file handle numbers must remain monotonic across reset");
    }

    #[test]
    fn stack_path_fast_path_decodes_utf16_and_normalizes_without_heap_for_ascii() {
        let ascii_wide: Vec<u16> = r"\\?\C:\kernel\src\.\win64_runtime.rs".encode_utf16().collect();
        let decoded = decode_wide_strict_fast(&ascii_wide).expect("valid ascii utf16");
        assert!(matches!(decoded, NormPath::Stack(_)));
        assert_eq!(decoded.as_str(), r"\\?\C:\kernel\src\.\win64_runtime.rs");

        let norm = normalize_win_path_with_cwd_fast(decoded.as_str(), r"C:\native");
        assert!(matches!(norm, NormPath::Stack(_)));
        assert_eq!(norm.as_str(), "/kernel/src/win64_runtime.rs");

        // Non-ASCII UTF-16 falls back cleanly to heap.
        let unicode_wide: Vec<u16> = "C:\\café\\data.txt".encode_utf16().collect();
        let udec = decode_wide_strict_fast(&unicode_wide).expect("valid utf16");
        assert!(matches!(udec, NormPath::Heap(_)));
        assert_eq!(
            normalize_win_path_with_cwd_fast(udec.as_str(), r"C:\").as_str(),
            "/café/data.txt"
        );

        // Unpaired surrogate must be rejected by strict decoder, replaced by lossy decoder.
        let bad = [b'C' as u16, b':' as u16, 0xD800u16];
        assert!(decode_wide_strict_fast(&bad).is_none());
        assert!(matches!(decode_wide_lossy_fast(&bad), NormPath::Heap(_)));

        // Paths > 512 bytes fall back to heap cleanly without truncation.
        let mut long_path = String::from(r"C:\");
        for _ in 0..70 {
            long_path.push_str("abcdefgh/");
        }
        long_path.push_str("leaf.rs");
        let long_norm = normalize_win_path_with_cwd_fast(&long_path, r"C:\");
        assert!(matches!(long_norm, NormPath::Heap(_)));
        assert!(long_norm.as_str().ends_with("/leaf.rs"));
    }

    #[test]
    fn stdout_batcher_coalesces_lines_preserves_prefix_and_flushes_on_threshold() {
        let mut b = StdoutBatcher::new();
        assert!(!b.push_bytes(b"first ", 1_000_000, false));
        assert!(!b.push_bytes(b"line\r\nsecond line\npart", 2_000_000, false));
        let batch = b.take_batch(false, 3_000_000).expect("two complete lines");
        assert_eq!(
            batch,
            "AluminOS: win64-stdout first line\nAluminOS: win64-stdout second line"
        );
        // Partial tail stays pending until newline or force_partial=true.
        assert!(b.take_batch(false, 4_000_000).is_none());
        let tail = b.take_batch(true, 5_000_000).expect("forced tail");
        assert_eq!(tail, "AluminOS: win64-stdout part");

        // Reaching >= 1024 bytes triggers automatic flush.
        let mut triggered = false;
        for _ in 0..30 {
            if b.push_bytes(b"kernel/src/win64_runtime.rs:42\n", 10_000_000, false) {
                triggered = true;
                break;
            }
        }
        assert!(triggered);
        let big = b.take_batch(false, 10_000_000).expect("batched lines");
        for line in big.lines() {
            assert!(line.starts_with("AluminOS: win64-stdout "));
        }
    }

    #[test]
    fn per_cv_waiter_word_isolates_independent_condition_variables() {
        let cv_a = AtomicU64::new(0);
        let cv_b = AtomicU64::new(0);
        let va_a = (&cv_a as *const AtomicU64) as u64;
        let va_b = (&cv_b as *const AtomicU64) as u64;
        assert!(!cv_has_waiters(va_a));
        assert!(!cv_has_waiters(va_b));

        cv_waiter_enter(va_a);
        assert!(cv_has_waiters(va_a));
        assert!(!cv_has_waiters(va_b));
        assert_eq!(cv_a.load(Ordering::Acquire), 1);

        cv_waiter_enter(va_a);
        assert_eq!(cv_a.load(Ordering::Acquire), 2);
        cv_waiter_leave(va_a);
        assert!(cv_has_waiters(va_a));
        cv_waiter_leave(va_a);
        assert!(!cv_has_waiters(va_a));
        assert_eq!(cv_a.load(Ordering::Acquire), 0);

        // Unaligned CV pointer falls back cleanly to the unaligned atomic counter.
        let unaligned = va_b | 1;
        assert!(!cv_has_waiters(unaligned));
        cv_waiter_enter(unaligned);
        assert!(cv_has_waiters(unaligned));
        cv_waiter_leave(unaligned);
        assert!(!cv_has_waiters(unaligned));
    }

    #[test]
    fn heap_large_shard_distributes_across_2m_blocks_and_lazy_zero_touches_only_committed() {
        let mut seen = [false; HEAP_LARGE_SHARDS_LEN];
        for i in 0..HEAP_LARGE_SHARDS_LEN {
            let addr = (i as u64) * HUGEPAGE_BYTES;
            seen[heap_large_shard(addr)] = true;
        }
        assert!(seen.iter().all(|&s| s));

        let bits = [0b101u64]; // chunks 0 and 2 committed, chunk 1 uncommitted
        assert_eq!(lazy_committed_bytes(&bits), 2 * (LAZY_CHUNK_BYTES as usize));
        let mut buf = vec![0xAAu8; 3 * (LAZY_CHUNK_BYTES as usize)];
        let base = buf.as_mut_ptr() as u64;
        let zeroed = zero_lazy_committed_chunks(base, buf.len() as u64, &bits);
        assert_eq!(zeroed, 2 * LAZY_CHUNK_BYTES);
        let c = LAZY_CHUNK_BYTES as usize;
        assert!(buf[..c].iter().all(|&b| b == 0));
        assert!(buf[c..2 * c].iter().all(|&b| b == 0xAA));
        assert!(buf[2 * c..3 * c].iter().all(|&b| b == 0));
    }
}
