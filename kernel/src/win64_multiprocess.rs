//! Win64 multi-process registry & full-duplex named pipe manager.
//!
//! Layers child process identity (PID, PEB, image base, command line, environment,
//! standard handles, and waitable exit event) and real cross-process named pipes
//! (`aluminos_win64::process::PipeTable`) on top of AluminOS's SASOS Win64 runtime.
#![forbid(unsafe_code)]

use alloc::{collections::BTreeMap, string::String, vec::Vec};
use aluminos_win64::process::{
    DEFAULT_PIPE_CAPACITY, MAX_PIPE_CAPACITY, NamedPipeState, PIPE_UNLIMITED_INSTANCES, PipeError,
    PipeTable, ProcessId, STILL_ACTIVE, normalize_pipe_name,
};
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use spin::Mutex;

pub(crate) const NAMED_PIPE_HANDLE_BASE: u64 = 0x5110_0000;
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

pub(crate) mod info;
type Token = aluminos_win64::security::Token;
pub(crate) struct ChildProcessRecord {
    pub(crate) identity: Token,
    pub(crate) parent: u32,
    pub(crate) deny_children:bool,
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

pub(crate) const PROCESS_QUERY_LIMITED: u32 = 0x1000;
pub(crate) const PROCESS_DUP_HANDLE: u32 = 0x40;
const PROCESS_ALL: u32 = 0x1fffff;

#[derive(Clone, Copy)]
struct ProcessHandle {
    owner: u32,
    target: u32,
    access: u32,
}

impl ProcessHandle {
    fn new(owner: u32, target: u32, mut access: u32) -> Self {
        if access & 0x0400 != 0 { access |= PROCESS_QUERY_LIMITED; }
        Self { owner, target, access }
    }
}

struct MultiProcessState {
    next_handle: u64,
    primary_pid: u32,
    primary_exit_event: u64,
    threads: Option<aluminos_win64::process::ChildThreads>,
    dpi_contexts: BTreeMap<u32, i32>,
    children: BTreeMap<u32, ChildProcessRecord>,
    handles: BTreeMap<u64, ProcessHandle>,
}

impl MultiProcessState {
    const fn new() -> Self {
        Self {
            next_handle: PROCESS_HANDLE_BASE,
            primary_pid: 0,
            primary_exit_event: 0,
            threads: None,
            dpi_contexts: BTreeMap::new(),
            children: BTreeMap::new(),
            handles: BTreeMap::new(),
        }
    }

    fn process(&self, owner: u32, h: u64, access: u32) -> Result<u32, u32> {
        if h == u64::MAX { return Ok(owner); }
        let entry = self.handles.get(&h).filter(|e| e.owner == owner).ok_or(6u32)?;
        if access & !entry.access != 0 { return Err(5); }
        Ok(entry.target)
    }

    fn alloc_handle(&mut self, entry: ProcessHandle) -> Option<u64> {
        let h = self.next_handle;
        if h >= PROCESS_HANDLE_END {
            return None;
        }
        self.next_handle = h.wrapping_add(4);
        self.handles.insert(h, entry);
        PROCESS_HANDLE_COUNT.fetch_add(1, Ordering::Release);
        Some(h)
    }
}

static PROCESSES: Mutex<MultiProcessState> = Mutex::new(MultiProcessState::new());
static CANCELLING: AtomicBool = AtomicBool::new(false);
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
    process_handle_pid(handle).is_some()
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

pub(crate) fn dpi_context(pid: u32) -> i32 {
    PROCESSES
        .lock()
        .dpi_contexts
        .get(&pid)
        .copied()
        .unwrap_or(-1)
}

pub(crate) fn set_dpi_context(pid: u32, context: i32) -> bool {
    let mut state = PROCESSES.lock();
    if state.dpi_contexts.contains_key(&pid) {
        return false;
    }
    state.dpi_contexts.insert(pid, context);
    true
}

pub(crate) fn init_primary(pid: u32, exit_event: u64) {
    PRIMARY_PID.store(pid, Ordering::Release);
    let mut state = PROCESSES.lock();
    state.primary_pid = pid;
    state.threads = Some(Default::default());
    CANCELLING.store(false, Ordering::Release);
    state.primary_exit_event = exit_event;
    state.children.clear();
    state.dpi_contexts.clear();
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
        state.dpi_contexts.clear();
        state.primary_pid = 0;
        state.threads = None;
        CANCELLING.store(false, Ordering::Release);
        state.next_handle = PROCESS_HANDLE_BASE;
        CHILD_COUNT.store(0, Ordering::Release);
        PROCESS_HANDLE_COUNT.store(0, Ordering::Release);
    }
    info::reset();
    reset_named_pipes();
    events_to_close
}

pub(crate) fn register_child(record: ChildProcessRecord) -> Option<u64> {
    let pid = record.pid;
    let mut state = PROCESSES.lock();
    let handle = state.alloc_handle(ProcessHandle::new(rt::pid(), pid, PROCESS_ALL))?;
    state.children.insert(pid, record);
    CHILD_COUNT.fetch_add(1, Ordering::Release);
    Some(handle)
}

pub(crate) fn open_process(pid: u32, access: u32) -> Option<u64> {
    if pid == 0 {
        return None;
    }
    let mut state = PROCESSES.lock();
    let valid = pid == state.primary_pid || state.children.contains_key(&pid);
    if !valid {
        return None;
    }
    state.alloc_handle(ProcessHandle::new(rt::pid(), pid, access))
}

pub(crate) fn duplicate_process_handle(
    src: u64, handle: u64, dst: u64, access: u32, options: u32,
) -> Result<u64, u32> {
    let owner = rt::pid();
    let mut state = PROCESSES.lock();
    let from = state.process(owner, src, PROCESS_DUP_HANDLE)?;
    let entry = if handle == u64::MAX {
        ProcessHandle::new(from, from, PROCESS_ALL)
    } else {
        *state.handles.get(&handle).filter(|e| e.owner == from).ok_or(6u32)?
    };
    let to = state.process(owner, dst, PROCESS_DUP_HANDLE);
    if options & 1 != 0 && handle != u64::MAX {
        state.handles.remove(&handle);
        PROCESS_HANDLE_COUNT.fetch_sub(1, Ordering::Release);
    }
    let grant = if options & 2 != 0 { entry.access } else { access };
    if grant & !entry.access != 0 { return Err(5); }
    state.alloc_handle(ProcessHandle::new(to?, entry.target, grant)).ok_or(8)
}

pub(crate) fn process_identity(owner: u32, handle: u64) -> Result<(u32, Token), u32> {
    let state = PROCESSES.lock();
    let target = state.process(owner, handle, PROCESS_QUERY_LIMITED)?;
    if target == state.primary_pid {
        return Ok((target, crate::win64_security::session()));
    }
    let record = state.children.get(&target).ok_or(6u32)?;
    Ok((target, record.identity.clone()))
}

pub(crate) fn close_process_handle(handle: u64) -> bool {
    if PROCESS_HANDLE_COUNT.load(Ordering::Acquire) == 0 || !is_process_handle_range(handle) {
        return false;
    }
    let mut state = PROCESSES.lock();
    if state.process(rt::pid(), handle, 0).is_ok() && state.handles.remove(&handle).is_some() {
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
    process_target(handle, 0).ok()
}

pub(crate) fn process_target(handle: u64, access: u32) -> Result<u32, u32> {
    let caller = rt::pid();
    PROCESSES.lock().process(caller, handle, access)
}

pub(crate) fn process_wait_event(handle: u64) -> Option<u64> {
    if PROCESS_HANDLE_COUNT.load(Ordering::Acquire) == 0 || !is_process_handle_range(handle) {
        return None;
    }
    let state = PROCESSES.lock();
    let pid = state.process(rt::pid(), handle, 0x100000).ok()?;
    if pid == state.primary_pid {
        return (state.primary_exit_event != 0).then_some(state.primary_exit_event);
    }
    state
        .children
        .get(&pid)
        .and_then(|c| (c.exit_event != 0).then_some(c.exit_event))
}

pub(crate) fn register_thread(pid: u32, tid: u64) -> bool {
    if pid == primary_pid() {
        return true;
    }
    let mut state = PROCESSES.lock();
    if !state.children.get(&pid).is_some_and(|c| !c.exited) {
        return false;
    }
    let Some(threads) = state.threads.as_mut() else {
        return false;
    };
    threads.register(pid, tid);
    true
}

pub(crate) fn thread_cancelled(tid: u64) -> bool {
    CANCELLING.load(Ordering::Acquire)
        && PROCESSES
            .lock()
            .threads
            .as_ref()
            .is_some_and(|t| t.cancelled(tid))
}

pub(crate) fn describe_children(out: &mut impl core::fmt::Write) {
    let Some(state) = PROCESSES.try_lock() else { return };
    for child in state.children.values().rev().take(32) {
        let live = state.threads.as_ref().map_or(0, |t| t.live_threads(child.pid));
        let _ = writeln!(out, "win64-child pid={} threads={live} exited={} terminated={} code={:#x} parent={}",
            child.pid, child.exited, child.terminated, child.exit_code, child.parent);
    }
}

pub(crate) fn retire_thread(tid: u64) -> Option<(u32, u64)> {
    if CHILD_COUNT.load(Ordering::Acquire) == 0 {
        return None;
    }
    let mut state = PROCESSES.lock();
    let threads = state.threads.as_mut()?;
    let last = threads.retire(tid);
    CANCELLING.store(threads.has_cancellations(), Ordering::Release);
    let pid = last?;
    Some((pid, state.children.get(&pid)?.exit_event))
}

pub(crate) fn mark_child_exited(pid: u32, code: u32) -> Option<u64> {
    let mut state = PROCESSES.lock();
    let rec = state.children.get_mut(&pid)?;
    if rec.exited {
        return None;
    }
    rec.exit_code = code;
    rec.exited = true;
    let event = rec.exit_event;
    let wake = state.threads.as_mut()?.stop(pid);
    if wake.is_empty() {
        return (event != 0).then_some(event);
    }
    CANCELLING.store(true, Ordering::Release);
    drop(state);
    crate::win64_runtime::wake_tids(&wake);
    // Only the last retiring thread can publish termination.
    None
}

pub(crate) fn terminate_process_handle(handle: u64, code: u32) -> Option<(u32, bool, u64)> {
    let pid = process_target(handle, 1).ok()?;
    if pid == primary_pid() {
        return Some((pid, true, 0));
    }
    PROCESSES.lock().children.get_mut(&pid)?.terminated = true;
    Some((pid, false, mark_child_exited(pid, code).unwrap_or(0)))
}

pub(crate) fn get_exit_code(handle: u64) -> Option<u32> {
    if PROCESS_HANDLE_COUNT.load(Ordering::Acquire) == 0 || !is_process_handle_range(handle) {
        return None;
    }
    let state = PROCESSES.lock();
    let pid = state.process(rt::pid(), handle, PROCESS_QUERY_LIMITED).ok()?;
    if pid == state.primary_pid {
        return Some(STILL_ACTIVE);
    }
    let rec = state.children.get(&pid)?;
    Some(if rec.exited {
        rec.exit_code
    } else {
        STILL_ACTIVE
    })
}

pub(crate) fn with_child<R>(pid: u32, f: impl FnOnce(&ChildProcessRecord) -> R) -> Option<R> {
    if CHILD_COUNT.load(Ordering::Acquire) == 0
        || pid == 0
        || pid == PRIMARY_PID.load(Ordering::Acquire)
    {
        return None;
    }
    let state = PROCESSES.lock();
    state.children.get(&pid).map(f)
}

// ---------------------------------------------------------------------------
// Full-duplex Named Pipes (backed by aluminos_win64::process::PipeTable)
// ---------------------------------------------------------------------------

use crate::win64_extended::{copy, get};
use crate::win64_runtime::cp2077 as rt;
use crate::win64_sync_once as ports;
use aluminos_win64::pipe_io::{Operation, PendingIo, Transfer};

use crate::win64_overlapped::{CANCELLED, Completion, PENDING, WakeList};

struct Submission {
    pid: u32,
    tid: u32,
    handle: u64,
    over: u64,
    destination: u64,
    completion: Completion,
}

impl Submission {
    fn finish(
        self,
        result: Result<Transfer, u32>,
        immediate: bool,
        wake: &mut WakeList,
    ) -> Result<usize, u32> {
        let count = result.map(|transfer| match transfer {
            Transfer::Read(bytes) => {
                copy(self.destination, &bytes);
                bytes.len()
            }
            Transfer::Sent(n) => n,
        });
        self.completion.finish(count, immediate, wake);
        count
    }
}

impl NamedPipeManager {
    fn progress(&mut self, current: Option<(u32, u64)>, wake: &mut WakeList) -> Result<usize, u32> {
        let mut outcome = Err(ERROR_IO_PENDING);
        self.pending.progress(&mut self.registry, |tag, transfer| {
            let immediate = current == Some((tag.pid, tag.over));
            let result = transfer.map_err(pipe_error_to_win32);
            if crate::browser_guest::wait_tracing::enabled() {
                let stats = self.activity.entry((tag.pid, tag.handle)).or_default();
                match &result {
                    Ok(Transfer::Read(bytes)) => {
                        stats.reads += 1;
                        stats.received += bytes.len() as u64;
                    }
                    Ok(Transfer::Sent(bytes)) => {
                        stats.writes += 1;
                        stats.sent += *bytes as u64;
                    }
                    Err(error) => stats.error = *error,
                }
            }
            let result = tag.finish(result, immediate, wake);
            if immediate {
                outcome = result;
            }
        });
        outcome
    }

    fn pump(&mut self, wake: &mut WakeList) {
        let _ = self.progress(None, wake);
    }

    fn cancel(&mut self, predicate: impl Fn(&Submission) -> bool, wake: &mut WakeList) -> bool {
        let mut found = false;
        self.pending.cancel(predicate, |tag| {
            found = true;
            let _ = tag.finish(Err(CANCELLED), false, wake);
        });
        if found {
            self.pump(wake);
        }
        found
    }
}

pub(crate) fn notification_modes(handle: u64, modes: u8) -> Result<(), u32> {
    if modes & !3 != 0 {
        return Err(ERROR_INVALID_PARAMETER);
    }
    let mut guard = NAMED_PIPES.lock();
    let entry = guard
        .as_mut()
        .and_then(|m| m.handles.get_mut(&(rt::pid(), handle)))
        .ok_or(ERROR_INVALID_HANDLE)?;
    entry.modes |= modes;
    Ok(())
}

pub(crate) fn submit_io(
    handle: u64,
    over: u64,
    destination: u64,
    operation: Operation,
) -> Result<usize, u32> {
    if over < 0x10000 || over.checked_add(32).is_none() {
        return Err(ERROR_INVALID_PARAMETER);
    }
    let pid = rt::pid();
    let tid = rt::tid();
    let mut wake = WakeList::default();
    let mut guard = NAMED_PIPES.lock();
    let mgr = guard.as_mut().ok_or(ERROR_INVALID_HANDLE)?;
    let entry = mgr
        .handles
        .get(&(rt::pid(), handle))
        .ok_or(ERROR_INVALID_HANDLE)?;
    let object = entry.object_id;
    if mgr
        .pending
        .contains(|tag| tag.pid == pid && tag.over == over)
    {
        return Err(ERROR_INVALID_PARAMETER);
    }
    let kind = match operation {
        Operation::Connect => {
            if !entry.is_server {
                return Err(ERROR_INVALID_HANDLE);
            }
            match mgr.registry.named_pipe_state(object) {
                Some(NamedPipeState::Connected) => return Err(ERROR_PIPE_CONNECTED),
                Some(NamedPipeState::Disconnected) => mgr
                    .registry
                    .reconnect_named_pipe(object)
                    .map_err(pipe_error_to_win32)?,
                Some(NamedPipeState::Listening) => {}
                None => return Err(ERROR_INVALID_HANDLE),
            }
            "connect"
        }
        Operation::Read(_) if entry.access & 1 == 0 => return Err(ERROR_ACCESS_DENIED),
        Operation::Write(_) if entry.access & 2 == 0 => return Err(ERROR_ACCESS_DENIED),
        Operation::Read(_) => "read",
        Operation::Write(_) => "write",
    };
    let completion = Completion::begin(pid, handle, entry.modes, over)?;
    let associated = completion.associated();
    let tag = Submission { pid, tid, handle, over, destination, completion };
    mgr.pending.submit(object, tag, operation);
    let result = mgr.progress(Some((pid, over)), &mut wake);
    drop(guard);
    drop(wake);
    bump_pipe_epoch();
    trace_pipe(pid, handle, kind, associated, result.err().unwrap_or(0));
    result
}

fn trace_pipe(pid: u32, handle: u64, kind: &str, port: bool, error: u32) {
    use crate::browser_guest::wait_tracing;
    static COUNT: AtomicUsize = AtomicUsize::new(0);
    if wait_tracing::enabled() && COUNT.fetch_add(1, Ordering::Relaxed) < 120 {
        crate::application_runtime::log_line(format_args!(
            "AluminOS: win64-pipe pid={pid} h={handle:#x} op={kind} port={port} error={error}"
        ));
    }
}

pub(crate) fn io_status(over: u64) -> Result<u32, u32> {
    if over < 0x10000 || over.checked_add(16).is_none() {
        return Err(ERROR_INVALID_PARAMETER);
    }
    let _guard = NAMED_PIPES.lock();
    match get::<u64>(over) {
        Some(PENDING) => Err(996),
        Some(0) => Ok(get::<u64>(over + 8).unwrap_or(0) as u32),
        Some(0xc0000120) => Err(CANCELLED),
        Some(0xc0000008) => Err(ERROR_INVALID_HANDLE),
        Some(0xc00000b0) => Err(ERROR_PIPE_NOT_CONNECTED),
        _ => Err(ERROR_BROKEN_PIPE),
    }
}

pub(crate) fn cancel_io(handle: u64, over: u64, current_thread: bool) -> Result<(), u32> {
    let (pid, tid) = (rt::pid(), rt::tid());
    let mut wake = WakeList::default();
    let mut guard = NAMED_PIPES.lock();
    let mgr = guard
        .as_mut()
        .filter(|m| m.handles.contains_key(&(rt::pid(), handle)))
        .ok_or(ERROR_INVALID_HANDLE)?;
    let found = mgr.cancel(
        |tag| {
            tag.pid == pid
                && tag.handle == handle
                && (!current_thread || tag.tid == tid)
                && (over == 0 || tag.over == over)
        },
        &mut wake,
    );
    if !found && !current_thread {
        return Err(1168);
    }
    Ok(())
}

pub(crate) fn retire_pipe_io(tid: u64) {
    if NAMED_PIPE_COUNT.load(Ordering::Acquire) == 0 {
        return;
    }
    let mut wake = WakeList::default();
    let mut guard = NAMED_PIPES.lock();
    if let Some(mgr) = guard.as_mut() {
        // The retiring worker may have supplied stack buffers. Never
        // dereference them after return, even to publish cancellation.
        mgr.pending.cancel(|tag| u64::from(tag.tid) == tid, |_| {});
        mgr.pump(&mut wake);
    }
}

use aluminos_win64::{
    pipe_io::{self, PipeHandle, PipeHandles},
    process::HandleFlags,
};

#[derive(Default)]
struct PipeActivity {
    reads: u64,
    writes: u64,
    received: u64,
    sent: u64,
    error: u32,
}

pub(crate) fn describe_pipes(out: &mut impl core::fmt::Write) {
    let Some(guard) = NAMED_PIPES.try_lock() else { return };
    let Some(mgr) = guard.as_ref() else { return };
    for (&(pid, h), entry) in mgr.handles.iter().rev().take(64) {
        let empty = PipeActivity::default();
        let stats = mgr.activity.get(&(pid, h)).unwrap_or(&empty);
        let object = entry.object_id;
        let server = mgr.registry.named_pipe_server_pid(object).map_or(0, ProcessId::generation);
        let client = mgr.registry.named_pipe_client_pid(object).map_or(0, ProcessId::generation);
        let unread = mgr.registry.available(object).unwrap_or(0);
        let pending = mgr.pending.contains(|tag| tag.pid == pid && tag.handle == h);
        let _ = writeln!(out, "win64-channel pid={pid} h={h:#x} server={server} client={client} unread={unread} pending={pending} reads={} rx={} writes={} tx={} error={}",
            stats.reads, stats.received, stats.writes, stats.sent, stats.error);
    }
}

struct NamedPipeManager {
    next_handle: u64,
    registry: PipeTable,
    pending: PendingIo<Submission>,
    activity: BTreeMap<(u32, u64), PipeActivity>,
    handles: PipeHandles,
}

impl NamedPipeManager {
    fn new() -> Self {
        Self {
            next_handle: NAMED_PIPE_HANDLE_BASE,
            registry: PipeTable::new(),
            pending: PendingIo::new(),
            activity: BTreeMap::new(),
            handles: BTreeMap::new(),
        }
    }

    fn alloc_handle(&mut self, pid: u32, entry: PipeHandle) -> Option<u64> {
        let h = self.next_handle;
        if h >= NAMED_PIPE_HANDLE_END {
            return None;
        }
        self.next_handle = h.wrapping_add(4);
        self.handles.insert((pid, h), entry);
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
        .is_some_and(|m| m.handles.contains_key(&(rt::pid(), handle)))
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
    open_mode: u32,
    inherit: bool,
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
        .create_named_pipe(
            name,
            pipe_pid(server_pid),
            max_inst,
            Some(out_cap),
            Some(in_cap),
        )
        .map_err(pipe_error_to_win32)?;
    let handle = mgr
        .alloc_handle(
            server_pid,
            PipeHandle {
                access: pipe_io::file_rights(match open_mode & 3 {
                    1 => 0x80000000,
                    2 => 0x40000000,
                    3 => 0xc0000000,
                    _ => 0,
                }),
                flags: HandleFlags(u32::from(inherit)),
                object_id: srv.server_object,
                is_server: true,
                pipe_mode,
                modes: 0,
            },
        )
        .ok_or(ERROR_NOT_ENOUGH_MEMORY)?;
    bump_pipe_epoch();
    Ok(handle)
}

pub(crate) fn open_named_pipe_client(
    name: &str,
    client_pid: u32,
    access: u32,
    inherit: bool,
) -> Result<u64, u32> {
    let mut wake = WakeList::default();
    let mut guard = NAMED_PIPES.lock();
    let mgr = guard.as_mut().ok_or(ERROR_FILE_NOT_FOUND)?;
    let cli = mgr
        .registry
        .connect_named_pipe(name, pipe_pid(client_pid))
        .map_err(pipe_error_to_win32)?;
    let handle = mgr
        .alloc_handle(
            client_pid,
            PipeHandle {
                flags: HandleFlags(u32::from(inherit)),
                access: pipe_io::file_rights(access),
                object_id: cli.client_object,
                is_server: false,
                pipe_mode: 0,
                modes: 0,
            },
        )
        .ok_or(ERROR_NOT_ENOUGH_MEMORY)?;
    mgr.pump(&mut wake);
    bump_pipe_epoch();
    Ok(handle)
}

pub(crate) fn connect_named_pipe(
    handle: u64,
    over: u64,
    sleep_fn: impl Fn(u32),
) -> Result<(), u32> {
    if over != 0 {
        return submit_io(handle, over, 0, Operation::Connect).map(|_| ());
    }
    let mut waiting = false;
    loop {
        {
            let mut guard = NAMED_PIPES.lock();
            let mgr = guard.as_mut().ok_or(ERROR_INVALID_HANDLE)?;
            let entry = mgr
                .handles
                .get(&(rt::pid(), handle))
                .filter(|e| e.is_server)
                .ok_or(ERROR_INVALID_HANDLE)?;
            let obj = entry.object_id;
            match mgr.registry.named_pipe_state(obj) {
                Some(NamedPipeState::Connected) if waiting => return Ok(()),
                Some(NamedPipeState::Connected) => return Err(ERROR_PIPE_CONNECTED),
                Some(NamedPipeState::Disconnected) => {
                    mgr.registry
                        .reconnect_named_pipe(obj)
                        .map_err(pipe_error_to_win32)?;
                    bump_pipe_epoch();
                }
                Some(NamedPipeState::Listening) => {}
                None => return Err(ERROR_INVALID_HANDLE),
            }
            if entry.pipe_mode & PIPE_NOWAIT != 0 {
                return Err(ERROR_PIPE_LISTENING);
            }
        }
        if NAMED_PIPE_SHUTDOWN.load(Ordering::Acquire) {
            return Err(ERROR_BROKEN_PIPE);
        }
        waiting = true;
        sleep_fn(1);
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
        let ms = if timeout_ms == 0 {
            50
        } else {
            u64::from(timeout_ms)
        };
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
    let mut wake = WakeList::default();
    let mut guard = NAMED_PIPES.lock();
    let Some(mgr) = guard.as_mut() else {
        return Err(ERROR_INVALID_HANDLE);
    };
    let obj = mgr
        .handles
        .get(&(rt::pid(), handle))
        .filter(|e| e.is_server)
        .ok_or(ERROR_INVALID_HANDLE)?
        .object_id;
    mgr.registry
        .disconnect_named_pipe(obj)
        .map_err(pipe_error_to_win32)?;
    mgr.pump(&mut wake);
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
            let mut wake = WakeList::default();
            let mut guard = NAMED_PIPES.lock();
            let Some(mgr) = guard.as_mut() else {
                return None;
            };
            let Some(entry) = mgr.handles.get(&(rt::pid(), handle)) else {
                return None;
            };
            if entry.access & 1 == 0 {
                return Some(Err(ERROR_ACCESS_DENIED));
            }
            nonblocking = (entry.pipe_mode & PIPE_NOWAIT) != 0;
            let obj = entry.object_id;
            let result = mgr.registry.read(obj, dst);
            if result.is_ok() {
                mgr.pump(&mut wake);
            }
            result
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
            let mut wake = WakeList::default();
            let mut guard = NAMED_PIPES.lock();
            let Some(mgr) = guard.as_mut() else {
                return None;
            };
            let Some(entry) = mgr.handles.get(&(rt::pid(), handle)) else {
                return None;
            };
            if entry.access & 2 == 0 {
                return Some(Err(ERROR_ACCESS_DENIED));
            }
            nonblocking = (entry.pipe_mode & PIPE_NOWAIT) != 0;
            let obj = entry.object_id;
            let result = mgr.registry.write(obj, &src[written..]);
            if result.is_ok() {
                mgr.pump(&mut wake);
            }
            result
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
                    return Some(if written > 0 {
                        Ok(written)
                    } else {
                        Err(ERROR_NO_DATA)
                    });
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
    let entry = mgr.handles.get(&(rt::pid(), handle))?;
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

pub(crate) fn named_pipe_pid(handle: u64, server: bool) -> Result<u32, u32> {
    let guard = NAMED_PIPES.lock();
    let mgr = guard.as_ref().ok_or(6u32)?;
    let object = mgr.handles.get(&(rt::pid(), handle)).ok_or(6u32)?.object_id;
    let pid = if server {
        mgr.registry.named_pipe_server_pid(object)
    } else {
        mgr.registry.named_pipe_client_pid(object)
    };
    // pipe_pid stores the caller-visible id in the generation field.
    pid.map(ProcessId::generation).ok_or(233) // ERROR_PIPE_NOT_CONNECTED
}

pub(crate) fn named_pipe_get_state(handle: u64) -> Option<(u32, u32)> {
    if NAMED_PIPE_COUNT.load(Ordering::Acquire) == 0 || !is_named_pipe_handle_range(handle) {
        return None;
    }
    let guard = NAMED_PIPES.lock();
    let mgr = guard.as_ref()?;
    let entry = mgr.handles.get(&(rt::pid(), handle))?;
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
    let Some(entry) = mgr.handles.get_mut(&(rt::pid(), handle)) else {
        return false;
    };
    if let Some(m) = mode {
        entry.pipe_mode = m;
    }
    true
}

pub(crate) fn pipe_flags(handle: u64, mask: u32, bits: u32) -> Result<u32, u32> {
    if mask & !3 != 0 {
        return Err(ERROR_INVALID_PARAMETER);
    }
    let pid = rt::pid();
    let mut guard = NAMED_PIPES.lock();
    let entry = guard
        .as_mut()
        .and_then(|m| m.handles.get_mut(&(pid, handle)))
        .ok_or(ERROR_INVALID_HANDLE)?;
    entry.flags = entry
        .flags
        .without(HandleFlags(mask))
        .union(HandleFlags(bits & mask));
    Ok(entry.flags.raw())
}

pub(crate) fn inherit_pipes(parent: u32, child: u32, list: Option<&[u64]>) -> Result<(), u32> {
    if NAMED_PIPE_COUNT.load(Ordering::Acquire) == 0 {
        return Ok(());
    }
    let mut guard = NAMED_PIPES.lock();
    let Some(mgr) = guard.as_mut() else {
        return Ok(());
    };
    let n = pipe_io::inherit(&mut mgr.registry, &mut mgr.handles, parent, child, list)
        .map_err(pipe_error_to_win32)?;
    NAMED_PIPE_COUNT.fetch_add(n, Ordering::Release);
    if crate::browser_guest::wait_tracing::enabled() {
        crate::application_runtime::log_line(format_args!(
            "AluminOS: win64-pipe-inherit parent={parent} pid={child} count={n} listed={}",
            list.map_or(0, |l| l
                .iter()
                .filter(|&&h| is_named_pipe_handle_range(h))
                .count())
        ));
    }
    Ok(())
}

pub(crate) fn duplicate_pipe(
    src: u32,
    h: u64,
    dst: Option<u32>,
    access: u32,
    inherit: bool,
    options: u32,
) -> Result<u64, u32> {
    let mut wake = WakeList::default();
    let mut guard = NAMED_PIPES.lock();
    let mgr = guard.as_mut().ok_or(ERROR_INVALID_HANDLE)?;
    let entry = *mgr.handles.get(&(src, h)).ok_or(ERROR_INVALID_HANDLE)?;
    let result = (|| {
        let dst = dst.ok_or(ERROR_INVALID_HANDLE)?;
        let alias = entry
            .duplicate((options & 2 == 0).then_some(access), inherit)
            .ok_or(ERROR_ACCESS_DENIED)?;
        mgr.registry
            .add_ref(alias.object_id)
            .map_err(pipe_error_to_win32)?;
        if let Some(new) = mgr.alloc_handle(dst, alias) {
            return Ok(new);
        }
        let _ = mgr.registry.close(alias.object_id);
        Err(ERROR_NOT_ENOUGH_MEMORY)
    })();
    if options & 1 != 0 {
        mgr.close(src, h, false, &mut wake);
    }
    result
}

impl NamedPipeManager {
    fn close(&mut self, pid: u32, h: u64, retire: bool, wake: &mut WakeList) -> bool {
        if !retire
            && self
                .handles
                .get(&(pid, h))
                .is_some_and(|e| e.flags.is_protected_from_close())
        {
            return false;
        }
        let Some(entry) = self.handles.remove(&(pid, h)) else {
            return false;
        };
        NAMED_PIPE_COUNT.fetch_sub(1, Ordering::Release);
        self.cancel(|tag| tag.pid == pid && tag.handle == h, wake);
        self.activity.remove(&(pid, h));
        ports::forget_association(pid, h);
        let _ = self.registry.close(entry.object_id);
        self.pump(wake);
        bump_pipe_epoch();
        true
    }
}

pub(crate) fn named_pipe_close(handle: u64) -> bool {
    if !is_named_pipe_handle_range(handle) {
        return false;
    }
    let mut wake = WakeList::default();
    let mut guard = NAMED_PIPES.lock();
    guard
        .as_mut()
        .is_some_and(|mgr| mgr.close(rt::pid(), handle, false, &mut wake))
}

pub(crate) fn is_process_alive(pid: u32) -> bool {
    let state = PROCESSES.lock();
    state.children.get(&pid).map_or(true, |c| !c.exited)
}

pub(crate) fn retire_pipes(pid: u32) {
    let mut wake = WakeList::default();
    let mut guard = NAMED_PIPES.lock();
    if let Some(mgr) = guard.as_mut() {
        mgr.pending.cancel(|tag| tag.pid == pid, |_| {});
        let owned = mgr
            .handles
            .range((pid, 0)..=(pid, u64::MAX))
            .map(|((_, h), _)| *h)
            .collect::<Vec<_>>();
        for h in owned {
            mgr.close(pid, h, true, &mut wake);
        }
    }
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
