//! Win64 multi-process registry & full-duplex named pipe manager.
//!
//! Layers child process identity (PID, PEB, image base, command line, environment,
//! standard handles, and waitable exit event) and real cross-process named pipes
//! (`aluminos_win64::process::PipeRegistry`) on top of AluminOS's SASOS Win64 runtime.
#![forbid(unsafe_code)]

use alloc::{
    collections::BTreeMap,
    string::String,
    vec::Vec,
};
use aluminos_win64::process::{
    DEFAULT_PIPE_CAPACITY, KernelObjectId, MAX_PIPE_CAPACITY, NamedPipeState,
    PIPE_UNLIMITED_INSTANCES, PipeError, PipeTable, ProcessId, STILL_ACTIVE,
    normalize_pipe_name,
};
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use spin::Mutex;

pub(crate) const NAMED_PIPE_HANDLE_BASE: u64 = 0x5100_0000;
pub(crate) const NAMED_PIPE_HANDLE_END: u64 = 0x5200_0000;
pub(crate) const PROCESS_HANDLE_BASE: u64 = 0x5200_0000;
pub(crate) const PROCESS_HANDLE_END: u64 = 0x5300_0000;

const ERROR_FILE_NOT_FOUND: u32 = 2;
const ERROR_ACCESS_DENIED: u32 = 5;
const ERROR_INVALID_HANDLE: u32 = 6;
const ERROR_NOT_ENOUGH_MEMORY: u32 = 8;
const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_BROKEN_PIPE: u32 = 109;
const ERROR_SEM_TIMEOUT: u32 = 121;
const ERROR_INVALID_NAME: u32 = 123;
const ERROR_PIPE_BUSY: u32 = 231;
const ERROR_NO_DATA: u32 = 232;
const ERROR_PIPE_NOT_CONNECTED: u32 = 233;
const ERROR_PIPE_CONNECTED: u32 = 535;
const ERROR_IO_PENDING: u32 = 997;

const PIPE_NOWAIT: u32 = 0x0000_0001;

// ---------------------------------------------------------------------------
// Process registry & waitable process handles
// ---------------------------------------------------------------------------

pub(crate) struct ChildProcessRecord {
    pub(crate) pid: u32,
    pub(crate) image_base: u64,
    pub(crate) peb_va: u64,
    pub(crate) exe_path: String,
    pub(crate) exe_dir: String,
    pub(crate) cmd_line_a: Vec<u8>,
    pub(crate) cmd_line_w: Vec<u16>,
    pub(crate) env_vars: BTreeMap<String, String>,
    pub(crate) std_handles: [u64; 3],
    pub(crate) exit_event: u64,
    pub(crate) exit_code: u32,
    pub(crate) exited: bool,
    pub(crate) terminated: bool,
}

struct MultiProcessState {
    next_handle: u64,
    primary_pid: u32,
    primary_exit_event: u64,
    children: BTreeMap<u32, ChildProcessRecord>,
    handles: BTreeMap<u64, u32>,
}

impl MultiProcessState {
    const fn new() -> Self {
        Self {
            next_handle: PROCESS_HANDLE_BASE,
            primary_pid: 0,
            primary_exit_event: 0,
            children: BTreeMap::new(),
            handles: BTreeMap::new(),
        }
    }

    fn alloc_handle(&mut self, pid: u32) -> Option<u64> {
        let h = self.next_handle;
        if h >= PROCESS_HANDLE_END {
            return None;
        }
        self.next_handle = h.wrapping_add(4);
        self.handles.insert(h, pid);
        PROCESS_HANDLE_COUNT.fetch_add(1, Ordering::Release);
        Some(h)
    }
}

static PROCESSES: Mutex<MultiProcessState> = Mutex::new(MultiProcessState::new());
static PRIMARY_PID: AtomicU32 = AtomicU32::new(0);
static CHILD_COUNT: AtomicUsize = AtomicUsize::new(0);
static PROCESS_HANDLE_COUNT: AtomicUsize = AtomicUsize::new(0);

#[inline]
pub(crate) fn is_process_handle_range(handle: u64) -> bool {
    (PROCESS_HANDLE_BASE..PROCESS_HANDLE_END).contains(&handle)
}

#[inline]
pub(crate) fn is_process_handle(handle: u64) -> bool {
    if PROCESS_HANDLE_COUNT.load(Ordering::Acquire) == 0 || !is_process_handle_range(handle) {
        return false;
    }
    PROCESSES.lock().handles.contains_key(&handle)
}

#[inline]
pub(crate) fn primary_pid() -> u32 {
    PRIMARY_PID.load(Ordering::Acquire)
}

#[inline]
pub(crate) fn is_child_pid(pid: u32) -> bool {
    if pid == 0 || CHILD_COUNT.load(Ordering::Acquire) == 0 {
        return false;
    }
    let primary = PRIMARY_PID.load(Ordering::Acquire);
    pid != primary && PROCESSES.lock().children.contains_key(&pid)
}

pub(crate) fn init_primary(pid: u32, exit_event: u64) {
    PRIMARY_PID.store(pid, Ordering::Release);
    let mut state = PROCESSES.lock();
    state.primary_pid = pid;
    state.primary_exit_event = exit_event;
    state.children.clear();
    state.handles.clear();
    state.next_handle = PROCESS_HANDLE_BASE;
    CHILD_COUNT.store(0, Ordering::Release);
    PROCESS_HANDLE_COUNT.store(0, Ordering::Release);
}

pub(crate) fn reset_all() -> Vec<u64> {
    PRIMARY_PID.store(0, Ordering::Release);
    let mut events_to_close = Vec::new();
    {
        let mut state = PROCESSES.lock();
        if state.primary_exit_event != 0 {
            events_to_close.push(state.primary_exit_event);
            state.primary_exit_event = 0;
        }
        for (_, rec) in core::mem::take(&mut state.children) {
            if rec.exit_event != 0 {
                events_to_close.push(rec.exit_event);
            }
        }
        state.handles.clear();
        state.primary_pid = 0;
        state.next_handle = PROCESS_HANDLE_BASE;
        CHILD_COUNT.store(0, Ordering::Release);
        PROCESS_HANDLE_COUNT.store(0, Ordering::Release);
    }
    reset_named_pipes();
    events_to_close
}

pub(crate) fn register_child(record: ChildProcessRecord) -> Option<u64> {
    let pid = record.pid;
    let mut state = PROCESSES.lock();
    let handle = state.alloc_handle(pid)?;
    state.children.insert(pid, record);
    CHILD_COUNT.fetch_add(1, Ordering::Release);
    Some(handle)
}

pub(crate) fn open_process(pid: u32) -> Option<u64> {
    if pid == 0 {
        return None;
    }
    let mut state = PROCESSES.lock();
    let valid = pid == state.primary_pid || state.children.contains_key(&pid);
    if !valid {
        return None;
    }
    state.alloc_handle(pid)
}

pub(crate) fn duplicate_process_handle(handle: u64) -> Option<u64> {
    if !is_process_handle_range(handle) {
        return None;
    }
    let mut state = PROCESSES.lock();
    let pid = *state.handles.get(&handle)?;
    state.alloc_handle(pid)
}

pub(crate) fn close_process_handle(handle: u64) -> bool {
    if PROCESS_HANDLE_COUNT.load(Ordering::Acquire) == 0 || !is_process_handle_range(handle) {
        return false;
    }
    let mut state = PROCESSES.lock();
    if state.handles.remove(&handle).is_some() {
        PROCESS_HANDLE_COUNT.fetch_sub(1, Ordering::Release);
        true
    } else {
        false
    }
}

pub(crate) fn process_handle_pid(handle: u64) -> Option<u32> {
    if handle == u64::MAX {
        return None;
    }
    if PROCESS_HANDLE_COUNT.load(Ordering::Acquire) == 0 || !is_process_handle_range(handle) {
        return None;
    }
    PROCESSES.lock().handles.get(&handle).copied()
}

pub(crate) fn process_wait_event(handle: u64) -> Option<u64> {
    if PROCESS_HANDLE_COUNT.load(Ordering::Acquire) == 0 || !is_process_handle_range(handle) {
        return None;
    }
    let state = PROCESSES.lock();
    let &pid = state.handles.get(&handle)?;
    if pid == state.primary_pid {
        return (state.primary_exit_event != 0).then_some(state.primary_exit_event);
    }
    state
        .children
        .get(&pid)
        .and_then(|c| (c.exit_event != 0).then_some(c.exit_event))
}

pub(crate) fn mark_child_exited(pid: u32, code: u32) -> Option<u64> {
    if CHILD_COUNT.load(Ordering::Acquire) == 0 {
        return None;
    }
    let mut state = PROCESSES.lock();
    let rec = state.children.get_mut(&pid)?;
    if !rec.exited {
        rec.exit_code = code;
        rec.exited = true;
    }
    (rec.exit_event != 0).then_some(rec.exit_event)
}

pub(crate) fn terminate_process_handle(handle: u64, code: u32) -> Option<(u32, bool, u64)> {
    if PROCESS_HANDLE_COUNT.load(Ordering::Acquire) == 0 || !is_process_handle_range(handle) {
        return None;
    }
    let mut state = PROCESSES.lock();
    let &pid = state.handles.get(&handle)?;
    if pid == state.primary_pid {
        return Some((pid, true, state.primary_exit_event));
    }
    let rec = state.children.get_mut(&pid)?;
    rec.terminated = true;
    if !rec.exited {
        rec.exit_code = code;
        rec.exited = true;
    }
    Some((pid, false, rec.exit_event))
}

pub(crate) fn get_exit_code(handle: u64) -> Option<u32> {
    if PROCESS_HANDLE_COUNT.load(Ordering::Acquire) == 0 || !is_process_handle_range(handle) {
        return None;
    }
    let state = PROCESSES.lock();
    let &pid = state.handles.get(&handle)?;
    if pid == state.primary_pid {
        return Some(STILL_ACTIVE);
    }
    let rec = state.children.get(&pid)?;
    Some(if rec.exited { rec.exit_code } else { STILL_ACTIVE })
}

pub(crate) fn with_child<R>(pid: u32, f: impl FnOnce(&ChildProcessRecord) -> R) -> Option<R> {
    if CHILD_COUNT.load(Ordering::Acquire) == 0 || pid == 0 || pid == PRIMARY_PID.load(Ordering::Acquire) {
        return None;
    }
    let state = PROCESSES.lock();
    state.children.get(&pid).map(f)
}

pub(crate) fn all_child_exe_dirs() -> Vec<String> {
    if CHILD_COUNT.load(Ordering::Acquire) == 0 {
        return Vec::new();
    }
    let state = PROCESSES.lock();
    let mut out = Vec::new();
    for rec in state.children.values() {
        if !rec.exe_dir.is_empty() && !out.iter().any(|d| d == &rec.exe_dir) {
            out.push(rec.exe_dir.clone());
        }
    }
    out
}

pub(crate) fn process_exe_path(handle: u64) -> Option<String> {
    let pid = process_handle_pid(handle)?;
    let state = PROCESSES.lock();
    state.children.get(&pid).map(|c| c.exe_path.clone())
}

// ---------------------------------------------------------------------------
// Full-duplex Named Pipes (backed by aluminos_win64::process::PipeRegistry)
// ---------------------------------------------------------------------------

struct NamedPipeHandleEntry {
    object_id: KernelObjectId,
    is_server: bool,
    pipe_mode: u32,
    canonical_name: String,
    overlapped_wait_events: Vec<u64>,
}

struct NamedPipeManager {
    next_handle: u64,
    registry: PipeTable,
    handles: BTreeMap<u64, NamedPipeHandleEntry>,
}

impl NamedPipeManager {
    fn new() -> Self {
        Self {
            next_handle: NAMED_PIPE_HANDLE_BASE,
            registry: PipeTable::new(),
            handles: BTreeMap::new(),
        }
    }

    fn alloc_handle(&mut self, entry: NamedPipeHandleEntry) -> Option<u64> {
        let h = self.next_handle;
        if h >= NAMED_PIPE_HANDLE_END {
            return None;
        }
        self.next_handle = h.wrapping_add(4);
        self.handles.insert(h, entry);
        NAMED_PIPE_COUNT.fetch_add(1, Ordering::Release);
        Some(h)
    }
}

static NAMED_PIPES: Mutex<Option<NamedPipeManager>> = Mutex::new(None);
static NAMED_PIPE_COUNT: AtomicUsize = AtomicUsize::new(0);
static NAMED_PIPE_EPOCH: AtomicU64 = AtomicU64::new(1);
static NAMED_PIPE_SHUTDOWN: AtomicBool = AtomicBool::new(false);

#[inline]
fn pipe_pid(raw_pid: u32) -> ProcessId {
    let generation = (raw_pid.max(4) & 0x00FF_FFFF).max(4);
    let slot = raw_pid & 0x3F;
    let encoded = (generation << 8) | (slot << 2);
    ProcessId::from_raw(encoded).unwrap_or_else(|| ProcessId::from_raw(0x0000_0400).unwrap())
}

#[inline]
fn bump_pipe_epoch() {
    NAMED_PIPE_EPOCH.fetch_add(1, Ordering::Release);
}

#[inline]
pub(crate) fn is_named_pipe_handle_range(handle: u64) -> bool {
    (NAMED_PIPE_HANDLE_BASE..NAMED_PIPE_HANDLE_END).contains(&handle)
}

#[inline]
pub(crate) fn is_named_pipe_handle(handle: u64) -> bool {
    if NAMED_PIPE_COUNT.load(Ordering::Acquire) == 0 || !is_named_pipe_handle_range(handle) {
        return false;
    }
    NAMED_PIPES
        .lock()
        .as_ref()
        .is_some_and(|m| m.handles.contains_key(&handle))
}

pub(crate) fn is_named_pipe_path(raw: &str) -> bool {
    normalize_pipe_name(raw).is_ok()
}

pub(crate) fn reset_named_pipes() {
    NAMED_PIPE_SHUTDOWN.store(false, Ordering::Release);
    let mut guard = NAMED_PIPES.lock();
    *guard = None;
    NAMED_PIPE_COUNT.store(0, Ordering::Release);
    bump_pipe_epoch();
}

pub(crate) fn signal_shutdown() {
    NAMED_PIPE_SHUTDOWN.store(true, Ordering::Release);
    bump_pipe_epoch();
}

fn pipe_error_to_win32(err: PipeError) -> u32 {
    match err {
        PipeError::WouldBlock => ERROR_NO_DATA,
        PipeError::BrokenPipe | PipeError::Eof => ERROR_BROKEN_PIPE,
        PipeError::InvalidPipe => ERROR_INVALID_HANDLE,
        PipeError::InvalidName => ERROR_INVALID_NAME,
        PipeError::InvalidCapacity => ERROR_INVALID_PARAMETER,
        PipeError::NotFound => ERROR_FILE_NOT_FOUND,
        PipeError::NoInstances | PipeError::LimitExceeded => ERROR_PIPE_BUSY,
        PipeError::NotConnected => ERROR_PIPE_NOT_CONNECTED,
    }
}

pub(crate) fn create_named_pipe(
    name: &str,
    server_pid: u32,
    pipe_mode: u32,
    max_instances: u32,
    out_buf: u32,
    in_buf: u32,
) -> Result<u64, u32> {
    let max_inst = if max_instances == 0 {
        1
    } else {
        max_instances.min(PIPE_UNLIMITED_INSTANCES)
    };
    let out_cap = if out_buf == 0 {
        DEFAULT_PIPE_CAPACITY
    } else {
        (out_buf as usize).clamp(4096, MAX_PIPE_CAPACITY)
    };
    let in_cap = if in_buf == 0 {
        DEFAULT_PIPE_CAPACITY
    } else {
        (in_buf as usize).clamp(4096, MAX_PIPE_CAPACITY)
    };
    let mut guard = NAMED_PIPES.lock();
    let mgr = guard.get_or_insert_with(NamedPipeManager::new);
    let srv = mgr
        .registry
        .create_named_pipe(name, pipe_pid(server_pid), max_inst, Some(out_cap), Some(in_cap))
        .map_err(pipe_error_to_win32)?;
    let handle = mgr
        .alloc_handle(NamedPipeHandleEntry {
            object_id: srv.server_object,
            is_server: true,
            pipe_mode,
            canonical_name: srv.canonical_name,
            overlapped_wait_events: Vec::new(),
        })
        .ok_or(ERROR_NOT_ENOUGH_MEMORY)?;
    bump_pipe_epoch();
    Ok(handle)
}

pub(crate) fn open_named_pipe_client(name: &str, client_pid: u32) -> Result<(u64, Vec<u64>), u32> {
    let mut guard = NAMED_PIPES.lock();
    let Some(mgr) = guard.as_mut() else {
        return Err(ERROR_FILE_NOT_FOUND);
    };
    let cli = mgr
        .registry
        .connect_named_pipe(name, pipe_pid(client_pid))
        .map_err(pipe_error_to_win32)?;
    let canonical = normalize_pipe_name(name).unwrap_or_default();
    let mut events_to_signal = Vec::new();
    for entry in mgr.handles.values_mut() {
        if entry.is_server && entry.canonical_name == canonical && !entry.overlapped_wait_events.is_empty() {
            if mgr.registry.named_pipe_state(entry.object_id) == Some(NamedPipeState::Connected) {
                events_to_signal.extend(entry.overlapped_wait_events.drain(..));
            }
        }
    }
    let handle = mgr
        .alloc_handle(NamedPipeHandleEntry {
            object_id: cli.client_object,
            is_server: false,
            pipe_mode: 0,
            canonical_name: canonical,
            overlapped_wait_events: Vec::new(),
        })
        .ok_or(ERROR_NOT_ENOUGH_MEMORY)?;
    bump_pipe_epoch();
    Ok((handle, events_to_signal))
}

/// Step-based `ConnectNamedPipe` check:
/// - `Ok(true)` -> newly connected (return 1)
/// - `Ok(false)` -> already connected (set ERROR_PIPE_CONNECTED, return 0)
/// - `Err(ERROR_IO_PENDING)` -> overlapped event registered
/// - `Err(code)` -> error
pub(crate) fn connect_named_pipe(
    handle: u64,
    overlapped_event: Option<u64>,
    sleep_fn: impl Fn(u32),
) -> Result<bool, u32> {
    if !is_named_pipe_handle_range(handle) {
        return Err(ERROR_INVALID_HANDLE);
    }
    loop {
        let state_check = {
            let mut guard = NAMED_PIPES.lock();
            let Some(mgr) = guard.as_mut() else {
                return Err(ERROR_INVALID_HANDLE);
            };
            let Some(entry) = mgr.handles.get_mut(&handle) else {
                return Err(ERROR_INVALID_HANDLE);
            };
            if !entry.is_server {
                return Err(ERROR_INVALID_HANDLE);
            }
            let obj = entry.object_id;
            let nonblocking = (entry.pipe_mode & PIPE_NOWAIT) != 0;
            match mgr.registry.named_pipe_state(obj) {
                Some(NamedPipeState::Connected) => return Err(ERROR_PIPE_CONNECTED),
                Some(NamedPipeState::Disconnected) => {
                    mgr.registry
                        .reconnect_named_pipe(obj)
                        .map_err(pipe_error_to_win32)?;
                    bump_pipe_epoch();
                    if let Some(ev) = overlapped_event {
                        if ev != 0 {
                            entry.overlapped_wait_events.push(ev);
                        }
                        return Err(ERROR_IO_PENDING);
                    }
                    if nonblocking {
                        return Err(ERROR_PIPE_LISTENING);
                    }
                    false
                }
                Some(NamedPipeState::Listening) => {
                    if let Some(ev) = overlapped_event {
                        if ev != 0 {
                            entry.overlapped_wait_events.push(ev);
                        }
                        return Err(ERROR_IO_PENDING);
                    }
                    if nonblocking {
                        return Err(ERROR_PIPE_LISTENING);
                    }
                    false
                }
                None => return Err(ERROR_INVALID_HANDLE),
            }
        };
        let _ = state_check;
        if NAMED_PIPE_SHUTDOWN.load(Ordering::Acquire) {
            return Err(ERROR_BROKEN_PIPE);
        }
        sleep_fn(1);
        // Check if client connected while we slept.
        let guard = NAMED_PIPES.lock();
        let Some(mgr) = guard.as_ref() else {
            return Err(ERROR_INVALID_HANDLE);
        };
        let Some(entry) = mgr.handles.get(&handle) else {
            return Err(ERROR_INVALID_HANDLE);
        };
        if mgr.registry.named_pipe_state(entry.object_id) == Some(NamedPipeState::Connected) {
            return Ok(true);
        }
    }
}

const ERROR_PIPE_LISTENING: u32 = 536;

pub(crate) fn wait_named_pipe(
    name: &str,
    timeout_ms: u32,
    now_ms: impl Fn() -> u64,
    sleep_fn: impl Fn(u32),
) -> Result<(), u32> {
    let deadline = if timeout_ms == u32::MAX {
        None
    } else {
        let ms = if timeout_ms == 0 { 50 } else { u64::from(timeout_ms) };
        Some(now_ms().saturating_add(ms))
    };
    loop {
        let ready = {
            let guard = NAMED_PIPES.lock();
            match guard.as_ref() {
                None => return Err(ERROR_FILE_NOT_FOUND),
                Some(mgr) => mgr.registry.has_listening_instance(name),
            }
        };
        match ready {
            Ok(true) => return Ok(()),
            Ok(false) => {
                if NAMED_PIPE_SHUTDOWN.load(Ordering::Acquire) {
                    return Err(ERROR_SEM_TIMEOUT);
                }
                if deadline.is_some_and(|d| now_ms() >= d) {
                    return Err(ERROR_SEM_TIMEOUT);
                }
                sleep_fn(1);
            }
            Err(e) => return Err(pipe_error_to_win32(e)),
        }
    }
}

pub(crate) fn disconnect_named_pipe(handle: u64) -> Result<(), u32> {
    if NAMED_PIPE_COUNT.load(Ordering::Acquire) == 0 || !is_named_pipe_handle_range(handle) {
        return Err(ERROR_INVALID_HANDLE);
    }
    let mut guard = NAMED_PIPES.lock();
    let Some(mgr) = guard.as_mut() else {
        return Err(ERROR_INVALID_HANDLE);
    };
    let obj = mgr
        .handles
        .get(&handle)
        .filter(|e| e.is_server)
        .ok_or(ERROR_INVALID_HANDLE)?
        .object_id;
    mgr.registry
        .disconnect_named_pipe(obj)
        .map_err(pipe_error_to_win32)?;
    bump_pipe_epoch();
    Ok(())
}

pub(crate) fn named_pipe_read(
    handle: u64,
    dst: &mut [u8],
    sleep_fn: impl Fn(u32),
) -> Option<Result<usize, u32>> {
    if NAMED_PIPE_COUNT.load(Ordering::Acquire) == 0 || !is_named_pipe_handle_range(handle) {
        return None;
    }
    if dst.is_empty() {
        return Some(Ok(0));
    }
    loop {
        let nonblocking;
        let res = {
            let mut guard = NAMED_PIPES.lock();
            let Some(mgr) = guard.as_mut() else {
                return None;
            };
            let Some(entry) = mgr.handles.get(&handle) else {
                return None;
            };
            nonblocking = (entry.pipe_mode & PIPE_NOWAIT) != 0;
            let obj = entry.object_id;
            mgr.registry.read(obj, dst)
        };
        match res {
            Ok(n) => {
                bump_pipe_epoch();
                return Some(Ok(n));
            }
            Err(PipeError::WouldBlock) => {
                if nonblocking {
                    return Some(Err(ERROR_NO_DATA));
                }
                if NAMED_PIPE_SHUTDOWN.load(Ordering::Acquire) {
                    return Some(Err(ERROR_BROKEN_PIPE));
                }
                sleep_fn(1);
            }
            Err(e) => return Some(Err(pipe_error_to_win32(e))),
        }
    }
}

pub(crate) fn named_pipe_write(
    handle: u64,
    src: &[u8],
    sleep_fn: impl Fn(u32),
) -> Option<Result<usize, u32>> {
    if NAMED_PIPE_COUNT.load(Ordering::Acquire) == 0 || !is_named_pipe_handle_range(handle) {
        return None;
    }
    if src.is_empty() {
        return Some(Ok(0));
    }
    let mut written = 0usize;
    while written < src.len() {
        let nonblocking;
        let res = {
            let mut guard = NAMED_PIPES.lock();
            let Some(mgr) = guard.as_mut() else {
                return None;
            };
            let Some(entry) = mgr.handles.get(&handle) else {
                return None;
            };
            nonblocking = (entry.pipe_mode & PIPE_NOWAIT) != 0;
            let obj = entry.object_id;
            mgr.registry.write(obj, &src[written..])
        };
        match res {
            Ok(n) => {
                written += n;
                bump_pipe_epoch();
                if nonblocking {
                    break;
                }
            }
            Err(PipeError::WouldBlock) => {
                if written > 0 || nonblocking {
                    return Some(if written > 0 { Ok(written) } else { Err(ERROR_NO_DATA) });
                }
                if NAMED_PIPE_SHUTDOWN.load(Ordering::Acquire) {
                    return Some(Err(ERROR_BROKEN_PIPE));
                }
                sleep_fn(1);
            }
            Err(e) => {
                return Some(if written > 0 {
                    Ok(written)
                } else {
                    Err(pipe_error_to_win32(e))
                });
            }
        }
    }
    Some(Ok(written))
}

pub(crate) fn named_pipe_peek(handle: u64, dst: &mut [u8]) -> Option<Result<(usize, usize), u32>> {
    if NAMED_PIPE_COUNT.load(Ordering::Acquire) == 0 || !is_named_pipe_handle_range(handle) {
        return None;
    }
    let guard = NAMED_PIPES.lock();
    let mgr = guard.as_ref()?;
    let entry = mgr.handles.get(&handle)?;
    let obj = entry.object_id;
    let avail = match mgr.registry.available(obj) {
        Ok(a) => a,
        Err(e) => return Some(Err(pipe_error_to_win32(e))),
    };
    let copied = if dst.is_empty() || avail == 0 {
        0
    } else {
        match mgr.registry.peek(obj, dst) {
            Ok(n) => n,
            Err(PipeError::WouldBlock) => 0,
            Err(e) => return Some(Err(pipe_error_to_win32(e))),
        }
    };
    Some(Ok((copied, avail)))
}

pub(crate) fn named_pipe_get_state(handle: u64) -> Option<(u32, u32)> {
    if NAMED_PIPE_COUNT.load(Ordering::Acquire) == 0 || !is_named_pipe_handle_range(handle) {
        return None;
    }
    let guard = NAMED_PIPES.lock();
    let mgr = guard.as_ref()?;
    let entry = mgr.handles.get(&handle)?;
    Some((entry.pipe_mode, 1))
}

pub(crate) fn named_pipe_set_state(handle: u64, mode: Option<u32>) -> bool {
    if NAMED_PIPE_COUNT.load(Ordering::Acquire) == 0 || !is_named_pipe_handle_range(handle) {
        return false;
    }
    let mut guard = NAMED_PIPES.lock();
    let Some(mgr) = guard.as_mut() else {
        return false;
    };
    let Some(entry) = mgr.handles.get_mut(&handle) else {
        return false;
    };
    if let Some(m) = mode {
        entry.pipe_mode = m;
    }
    true
}

pub(crate) fn named_pipe_duplicate(handle: u64) -> Option<u64> {
    if NAMED_PIPE_COUNT.load(Ordering::Acquire) == 0 || !is_named_pipe_handle_range(handle) {
        return None;
    }
    let mut guard = NAMED_PIPES.lock();
    let mgr = guard.as_mut()?;
    let (object_id, is_server, pipe_mode, canonical_name) = {
        let entry = mgr.handles.get(&handle)?;
        (
            entry.object_id,
            entry.is_server,
            entry.pipe_mode,
            entry.canonical_name.clone(),
        )
    };
    mgr.registry.add_ref(object_id).ok()?;
    mgr.alloc_handle(NamedPipeHandleEntry {
        object_id,
        is_server,
        pipe_mode,
        canonical_name,
        overlapped_wait_events: Vec::new(),
    })
}

pub(crate) fn named_pipe_close(handle: u64) -> bool {
    if NAMED_PIPE_COUNT.load(Ordering::Acquire) == 0 || !is_named_pipe_handle_range(handle) {
        return false;
    }
    let mut guard = NAMED_PIPES.lock();
    let Some(mgr) = guard.as_mut() else {
        return false;
    };
    let Some(entry) = mgr.handles.remove(&handle) else {
        return false;
    };
    NAMED_PIPE_COUNT.fetch_sub(1, Ordering::Release);
    let _ = mgr.registry.close(entry.object_id);
    bump_pipe_epoch();
    true
}

// ---------------------------------------------------------------------------
// CreateProcess command-line / executable path parsing
// ---------------------------------------------------------------------------

/// Extracts `(executable_token, full_command_line)` following Windows
/// `CreateProcessW` rules for `lpApplicationName` + `lpCommandLine`.
pub(crate) fn parse_create_process_spec(
    app: Option<&str>,
    cmd: Option<&str>,
) -> Option<(String, String)> {
    let app_trim = app.map(str::trim).filter(|s| !s.is_empty());
    let cmd_str = cmd.unwrap_or("").trim();

    if let Some(app_name) = app_trim {
        let full_cmd = if cmd_str.is_empty() {
            if app_name.contains(' ') && !app_name.starts_with('"') {
                alloc::format!("\"{app_name}\"")
            } else {
                String::from(app_name)
            }
        } else {
            String::from(cmd_str)
        };
        return Some((String::from(app_name), full_cmd));
    }

    if cmd_str.is_empty() {
        return None;
    }
    let exe = if let Some(rest) = cmd_str.strip_prefix('"') {
        let end = rest.find('"').unwrap_or(rest.len());
        &rest[..end]
    } else {
        let end = cmd_str
            .find(|c: char| c.is_ascii_whitespace())
            .unwrap_or(cmd_str.len());
        &cmd_str[..end]
    };
    if exe.is_empty() {
        return None;
    }
    Some((String::from(exe), String::from(cmd_str)))
}

#[allow(dead_code)]
pub(crate) const fn pipe_access_denied() -> u32 {
    ERROR_ACCESS_DENIED
}
