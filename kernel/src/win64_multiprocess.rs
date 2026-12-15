//! Win64 process metadata and guest resources. DerpL owns process and pipe
//! leases, worker lifetime, connection state, framing and pending I/O.
#![forbid(unsafe_code)]

use crate::derpl_bridge;
use crate::win64_runtime::cp2077 as rt;
use alloc::{collections::BTreeMap, string::String, sync::Arc, vec::Vec};
use aluminos_win64::process::STILL_ACTIVE;
use core::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};
use spin::Mutex;

mod pipes;
pub(crate) use pipes::*;

pub(crate) const NAMED_PIPE_HANDLE_BASE: u64 = 0x5110_0000;
pub(crate) const NAMED_PIPE_HANDLE_END: u64 = 0x5200_0000;
pub(crate) const PROCESS_HANDLE_BASE: u64 = 0x5200_0000;
pub(crate) const PROCESS_HANDLE_END: u64 = 0x5300_0000;

pub(crate) mod info;
type Token = aluminos_win64::security::Token;
pub(crate) struct ChildProcessRecord {
    pub(crate) identity: Token,
    pub(crate) parent: u32,
    pub(crate) deny_children: bool,
    pub(crate) pid: u32,
    pub(crate) image_base: u64,
    pub(crate) peb_va: u64,
    pub(crate) exe_path: String,
    pub(crate) exe_dir: String,
    pub(crate) current_dir: Arc<String>,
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

struct Child {
    record: ChildProcessRecord,
    cleanup_done: bool,
}

struct MultiProcessState {
    primary_pid: u32,
    primary_exit_event: u64,
    dpi_contexts: BTreeMap<u32, i32>,
    children: Vec<Child>,
}

impl MultiProcessState {
    const fn new() -> Self {
        Self {
            primary_pid: 0,
            primary_exit_event: 0,
            dpi_contexts: BTreeMap::new(),
            children: Vec::new(),
        }
    }
}

static PROCESSES: Mutex<MultiProcessState> = Mutex::new(MultiProcessState::new());

static PRIMARY_PID: AtomicU32 = AtomicU32::new(0);
static CHILD_COUNT: AtomicUsize = AtomicUsize::new(0);

#[inline]
pub(crate) fn is_process_handle_range(handle: u64) -> bool {
    (PROCESS_HANDLE_BASE..PROCESS_HANDLE_END).contains(&handle)
}

#[inline]
pub(crate) fn is_process_handle(handle: u64) -> bool {
    if !is_process_handle_range(handle) {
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
    pid != primary
        && PROCESSES
            .lock()
            .children
            .iter()
            .any(|c| c.record.pid == pid)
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
    if pid == 0 {
        return;
    }
    let _gate = pipes::GATE.lock();
    let mut state = PROCESSES.lock();
    if derpl_bridge::wpipe_init_primary(pid, exit_event) != 0 {
        return;
    }
    state.primary_pid = pid;
    state.primary_exit_event = exit_event;
    PRIMARY_PID.store(pid, Ordering::Release);
}

pub(crate) fn reset_all() -> Vec<u64> {
    let mut events = Vec::new();
    loop {
        let mut gate = pipes::GATE.lock();
        let mut state = PROCESSES.lock();
        if derpl_bridge::wpipe_init_primary(0, 0) == 170 {
            drop(state);
            drop(gate);
            core::hint::spin_loop();
            continue;
        }
        PRIMARY_PID.store(0, Ordering::Release);
        CHILD_COUNT.store(0, Ordering::Release);
        let old = core::mem::replace(&mut *state, MultiProcessState::new());
        drop(state);
        gate.reset();
        drop(gate);
        pipes::deliver();
        let collect = events.try_reserve(old.children.len() + 1).is_ok();
        for event in core::iter::once(old.primary_exit_event)
            .chain(old.children.iter().map(|c| c.record.exit_event))
            .filter(|&event| event != 0)
        {
            if collect {
                events.push(event);
            } else {
                rt::close_sync_handle(event);
            }
        }
        info::reset();
        return events;
    }
}

pub(crate) fn register_child(record: ChildProcessRecord) -> Option<u64> {
    let owner = rt::pid();
    let mut state = PROCESSES.lock();
    state.children.try_reserve(1).ok()?;
    let handle = derpl_bridge::wpipe_register_child(owner, record.pid, record.exit_event).ok()?;
    state.children.push(Child {
        record,
        cleanup_done: false,
    });
    CHILD_COUNT.store(state.children.len(), Ordering::Release);
    Some(handle)
}

// CloseHandle, CLOSE_SOURCE and automatic owner retirement can all release
// the last reference. Keep events until runtime cleanup and exit publication.
fn reap_children() {
    let mut i = 0;
    loop {
        let mut state = PROCESSES.lock();
        let Some(child) = state.children.get(i) else {
            break;
        };
        let pid = child.record.pid;
        if !child.cleanup_done || derpl_bridge::wpipe_reap_child(pid) != 0 {
            i += 1;
            continue;
        }
        let child = state.children.remove(i);
        state.dpi_contexts.remove(&pid);
        CHILD_COUNT.store(state.children.len(), Ordering::Release);
        drop(state);
        if child.record.exit_event != 0 {
            rt::close_sync_handle(child.record.exit_event);
        }
    }
}

pub(crate) fn finish_child_cleanup(pid: u32) {
    if let Some(child) = PROCESSES
        .lock()
        .children
        .iter_mut()
        .find(|c| c.record.pid == pid)
    {
        child.cleanup_done = true;
    }
    reap_children();
}

pub(crate) fn open_process(pid: u32, access: u32) -> Option<u64> {
    if pid == 0 {
        return None;
    }
    derpl_bridge::wpipe_open_process(rt::pid(), pid, access).ok()
}

pub(crate) fn duplicate_process_handle(
    src: u64,
    handle: u64,
    dst: u64,
    access: u32,
    options: u32,
) -> Result<u64, u32> {
    let gate = pipes::GATE.lock();
    let result =
        derpl_bridge::wpipe_duplicate_process_handle(rt::pid(), src, handle, dst, access, options);
    drop(gate);
    if options & 1 != 0 {
        reap_children();
    }
    result
}

pub(crate) fn process_identity(owner: u32, handle: u64) -> Result<(u32, Token), u32> {
    let t = derpl_bridge::wpipe_process_target(owner, handle, PROCESS_QUERY_LIMITED);
    if t.error != 0 {
        return Err(t.error);
    }
    let state = PROCESSES.lock();
    if t.pid == state.primary_pid {
        return Ok((t.pid, crate::win64_security::session()));
    }
    let child = state
        .children
        .iter()
        .find(|c| c.record.pid == t.pid)
        .ok_or(6u32)?;
    Ok((t.pid, child.record.identity.clone()))
}

pub(crate) fn close_process_handle(handle: u64) -> bool {
    if !is_process_handle_range(handle) {
        return false;
    }
    let gate = pipes::GATE.lock();
    let closed = derpl_bridge::wpipe_close_process_handle(rt::pid(), handle);
    drop(gate);
    if closed {
        reap_children();
    }
    closed
}

pub(crate) fn process_handle_pid(handle: u64) -> Option<u32> {
    if handle == u64::MAX || !is_process_handle_range(handle) {
        return None;
    }
    process_target(handle, 0).ok()
}

pub(crate) fn process_target(handle: u64, access: u32) -> Result<u32, u32> {
    let t = derpl_bridge::wpipe_process_target(rt::pid(), handle, access);
    if t.error == 0 {
        Ok(t.pid)
    } else {
        Err(t.error)
    }
}

pub(crate) fn process_wait_event(handle: u64) -> Option<u64> {
    if !is_process_handle_range(handle) {
        return None;
    }
    let event = derpl_bridge::wpipe_process_wait_event(rt::pid(), handle);
    (event != 0).then_some(event)
}

pub(crate) fn register_thread(pid: u32, tid: u64) -> bool {
    derpl_bridge::wpipe_register_thread(pid, tid) == 0
}

pub(crate) fn thread_cancelled(tid: u64) -> bool {
    derpl_bridge::wpipe_thread_cancelled(tid)
}

pub(crate) fn describe_children(out: &mut impl core::fmt::Write) {
    let Some(state) = PROCESSES.try_lock() else {
        return;
    };
    for child in state.children.iter().rev().take(32).map(|c| &c.record) {
        let mut rem = Vec::new();
        let mut after = 0u64;
        while rem.len() < 8 {
            let tid = derpl_bridge::wpipe_next_cancelled(child.pid, after);
            if tid == 0 {
                break;
            }
            rem.push(tid);
            after = tid;
        }
        let _ = writeln!(
            out,
            "win64-child pid={} exited={} terminated={} code={:#x} parent={} cancelled_tids={:?}",
            child.pid, child.exited, child.terminated, child.exit_code, child.parent, rem
        );
    }
}

fn wake_cancelled_threads(pid: u32) {
    let mut after = 0;
    loop {
        let tid = derpl_bridge::wpipe_next_cancelled(pid, after);
        if tid == 0 {
            break;
        }
        crate::win64_runtime::wake_tids(&[tid]);
        after = tid;
    }
}

fn retire(tid: u64, io_only: bool) -> Option<(u32, u64)> {
    loop {
        let mut pipes = pipes::GATE.lock();
        let exit = if io_only {
            derpl_bridge::wpipe_retire_pipe_io(tid)
        } else {
            derpl_bridge::wpipe_retire_thread(tid)
        };
        if exit.error == 170 {
            drop(pipes);
            core::hint::spin_loop();
            continue;
        }
        if exit.error != 0 {
            return None;
        }
        pipes.retired(exit.pid, tid, exit.last);
        drop(pipes);
        pipes::deliver();
        if exit.last {
            reap_children();
        }
        return exit.last.then_some((exit.pid, exit.event));
    }
}

pub(crate) fn retire_pipe_io(tid: u64) {
    let _ = retire(tid, true);
}

pub(crate) fn retire_thread(tid: u64) -> Option<(u32, u64)> {
    retire(tid, false)
}

fn stop(
    code: u32,
    terminated: bool,
    action: impl Fn() -> derpl_bridge::WpipeExit,
) -> Option<(u32, bool, u64)> {
    loop {
        let mut pipes = pipes::GATE.lock();
        let exit = action();
        if exit.error == 170 {
            drop(pipes);
            core::hint::spin_loop();
            continue;
        }
        if exit.error != 0 {
            return None;
        }
        if exit.primary {
            return Some((exit.pid, true, 0));
        }
        if let Some(child) = PROCESSES
            .lock()
            .children
            .iter_mut()
            .find(|c| c.record.pid == exit.pid)
        {
            child.record.exited = true;
            child.record.terminated = terminated;
            child.record.exit_code = code;
        }
        if exit.last {
            pipes.retired(exit.pid, 0, true);
        }
        drop(pipes);
        pipes::deliver();
        if exit.last {
            finish_child_cleanup(exit.pid);
        } else {
            wake_cancelled_threads(exit.pid);
        }
        return Some((exit.pid, false, exit.event));
    }
}

pub(crate) fn mark_child_exited(pid: u32, code: u32) -> Option<u64> {
    let (_, _, event) = stop(code, false, || {
        derpl_bridge::wpipe_mark_child_exited(pid, code)
    })?;
    (event != 0).then_some(event)
}

pub(crate) fn terminate_process_handle(handle: u64, code: u32) -> Option<(u32, bool, u64)> {
    let owner = rt::pid();
    stop(code, true, || {
        derpl_bridge::wpipe_terminate_process_handle(owner, handle, code)
    })
}

pub(crate) fn get_exit_code(handle: u64) -> Option<u32> {
    if !is_process_handle_range(handle) {
        return None;
    }
    derpl_bridge::wpipe_get_exit_code(rt::pid(), handle).ok()
}

pub(crate) fn with_child<R>(pid: u32, f: impl FnOnce(&ChildProcessRecord) -> R) -> Option<R> {
    if CHILD_COUNT.load(Ordering::Acquire) == 0
        || pid == 0
        || pid == PRIMARY_PID.load(Ordering::Acquire)
    {
        return None;
    }
    let state = PROCESSES.lock();
    state
        .children
        .iter()
        .find(|c| c.record.pid == pid)
        .map(|c| f(&c.record))
}

pub(crate) fn with_child_mut<R>(pid: u32, f: impl FnOnce(&mut ChildProcessRecord) -> R) -> Option<R> {
    if CHILD_COUNT.load(Ordering::Acquire) == 0
        || pid == 0
        || pid == PRIMARY_PID.load(Ordering::Acquire)
    {
        return None;
    }
    let mut state = PROCESSES.lock();
    state
        .children
        .iter_mut()
        .find(|c| c.record.pid == pid)
        .map(|c| f(&mut c.record))
}

pub(crate) fn child_current_dir(pid: u32) -> Option<Arc<String>> {
    with_child(pid, |c| Arc::clone(&c.current_dir))
}

pub(crate) fn set_child_current_dir(pid: u32, dir: String) -> bool {
    if CHILD_COUNT.load(Ordering::Acquire) == 0
        || pid == 0
        || pid == PRIMARY_PID.load(Ordering::Acquire)
    {
        return false;
    }
    let mut state = PROCESSES.lock();
    let Some(child) = state.children.iter_mut().find(|c| c.record.pid == pid) else {
        return false;
    };
    child.record.current_dir = Arc::new(dir);
    true
}

pub(crate) fn is_process_alive(pid: u32) -> bool {
    let state = PROCESSES.lock();
    pid != 0
        && (pid == state.primary_pid
            || state
                .children
                .iter()
                .any(|c| c.record.pid == pid && !c.record.exited))
}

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
    5
}

#[cfg(test)]
mod tests;
