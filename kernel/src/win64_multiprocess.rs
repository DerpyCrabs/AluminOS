//! Win64 process metadata and guest resources. DerpL owns process and pipe
//! leases, worker lifetime, connection state, framing and pending I/O.
#![forbid(unsafe_code)]

use crate::win64_runtime::cp2077 as rt;
use alloc::{collections::BTreeMap, string::String, sync::Arc, vec::Vec};
use aluminos_win64::derpl_ffi::process_sync::*;
#[cfg(test)]
use aluminos_win64::process::STILL_ACTIVE;
use core::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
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
    threads: BTreeMap<u64, u32>,
    children: Vec<Child>,
}

impl MultiProcessState {
    const fn new() -> Self {
        Self {
            primary_pid: 0,
            primary_exit_event: 0,
            threads: BTreeMap::new(),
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

fn value(r: WpsResult) -> Result<u64, u32> {
    if r.error == 0 {
        Ok(r.value)
    } else {
        Err(r.error)
    }
}
pub(crate) fn dpi_context(pid: u32) -> i32 {
    value(wps_dpi(pid, false, 0)).map_or(-1, |v| v as i32)
}
pub(crate) fn set_dpi_context(pid: u32, context: i32) -> bool {
    wps_dpi(pid, true, context as u32).error == 0
}

pub(crate) fn init_primary(pid: u32, exit_event: u64) {
    if pid == 0 {
        return;
    }
    let _gate = pipes::GATE.lock();
    let mut state = PROCESSES.lock();
    if wps_process_state(pid).error != 0 && wps_process_create(pid, 0, true).error != 0 {
        return;
    }
    state.primary_pid = pid;
    state.primary_exit_event = exit_event;
    PRIMARY_PID.store(pid, Ordering::Release);
}

pub(crate) fn reset_all() -> Vec<u64> {
    let old = pipes::with_retirement(|gate| {
        let mut state = PROCESSES.lock();
        for &tid in state.threads.keys() {
            if wps_thread_exit(tid, 0).error == 170 {
                return Err(170);
            }
        }
        for child in &state.children {
            wps_process_exit(child.record.pid, 0);
        }
        wps_process_exit(state.primary_pid, 0);
        for child in &state.children {
            wps_reap(child.record.pid);
        }
        wps_reap(state.primary_pid);
        PRIMARY_PID.store(0, Ordering::Release);
        CHILD_COUNT.store(0, Ordering::Release);
        let old = core::mem::replace(&mut *state, MultiProcessState::new());
        drop(state);
        gate.reset();
        Ok(old)
    })
    .expect("pipe session reset can only be blocked by a publisher");
    let mut events = Vec::new();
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
    crate::win64_jobs::reset();
    events
}

pub(crate) fn register_child(record: ChildProcessRecord) -> Option<u64> {
    let owner = rt::pid();
    let mut state = PROCESSES.lock();
    state.children.try_reserve(1).ok()?;
    let pid = record.pid;
    value(wps_process_create(pid, record.parent, true)).ok()?;
    let init = || {
        value(wps_process_init(
            pid,
            record.image_base,
            record.peb_va,
            u64::from(pid),
            record.deny_children,
        ))?;
        value(wps_metadata_set(
            pid,
            1,
            &[],
            record.exe_path.as_bytes(),
            false,
        ))?;
        value(wps_metadata_set(
            pid,
            3,
            &[],
            record.current_dir.as_bytes(),
            false,
        ))?;
        value(wps_open_process(owner, pid, 0x1fffff, 0))
    };
    let Ok(handle) = init() else {
        wps_process_exit(pid, 1);
        wps_reap(pid);
        return None;
    };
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
        if !child.cleanup_done || wps_reap(pid).error != 0 {
            i += 1;
            continue;
        }
        let child = state.children.remove(i);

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
    value(wps_open_process(rt::pid(), pid, access, 0)).ok()
}

pub(crate) fn duplicate_process_handle(
    src: u64,
    handle: u64,
    dst: u64,
    access: u32,
    options: u32,
) -> Result<u64, u32> {
    let gate = pipes::GATE.lock();
    let result = value(wps_duplicate_between(
        rt::pid(),
        src,
        handle,
        dst,
        rt::full_tid(),
        access,
        false,
        options,
    ));
    drop(gate);
    if options & 1 != 0 {
        reap_children();
    }
    result
}

pub(crate) fn process_identity(owner: u32, handle: u64) -> Result<(u32, Token), u32> {
    let target = value(wps_process_target(owner, handle, PROCESS_QUERY_LIMITED))? as u32;
    let state = PROCESSES.lock();
    if target == state.primary_pid {
        return Ok((target, crate::win64_security::session()));
    }
    let child = state
        .children
        .iter()
        .find(|c| c.record.pid == target)
        .ok_or(6u32)?;
    Ok((target, child.record.identity.clone()))
}

pub(crate) fn close_process_handle(handle: u64) -> bool {
    if !is_process_handle_range(handle) {
        return false;
    }
    let gate = pipes::GATE.lock();
    let closed = wps_close(rt::pid(), handle).error == 0;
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
    value(wps_process_target(rt::pid(), handle, access)).map(|pid| pid as u32)
}
fn exit_event(state: &MultiProcessState, pid: u32) -> u64 {
    if pid == state.primary_pid {
        return state.primary_exit_event;
    }
    state
        .children
        .iter()
        .find(|c| c.record.pid == pid)
        .map_or(0, |c| c.record.exit_event)
}
#[allow(dead_code)]
pub(crate) fn process_wait_event(handle: u64) -> Option<u64> {
    if !is_process_handle_range(handle) {
        return None;
    }
    let pid = process_target(handle, 0x100000).ok()?;
    let event = exit_event(&PROCESSES.lock(), pid);
    (event != 0).then_some(event)
}
pub(crate) fn create_thread_handle(pid: u32, owner: u32, tid: u64, entry: u64, suspended: bool) -> Result<u64, u32> {
    let mut state = PROCESSES.lock();
    let h = value(wps_thread_create(pid, owner, tid, entry, suspended))?;
    state.threads.insert(tid, pid);
    Ok(h)
}
pub(crate) fn register_thread(pid: u32, tid: u64) -> bool {
    let Ok(h) = create_thread_handle(pid, pid, tid, 0, false) else { return false; };
    wps_close(pid, h);
    true
}
pub(crate) fn thread_cancelled(tid: u64) -> bool {
    wps_thread_snapshot(tid, &mut []).flags & 1 != 0
}
pub(crate) fn describe_children(out: &mut impl core::fmt::Write) {
    let Some(state) = PROCESSES.try_lock() else {
        return;
    };
    for c in state.children.iter().rev().take(32).map(|c| &c.record) {
        let _ = writeln!(
            out,
            "win64-child pid={} exited={} terminated={} code={:#x} parent={} threads={}",
            c.pid,
            c.exited,
            c.terminated,
            c.exit_code,
            c.parent,
            wps_live_threads(c.pid).value
        );
    }
}
pub(crate) fn retire_pipe_io(tid: u64) {
    let _ = pipes::with_retirement(|pipes| {
        let Some(pid) = PROCESSES.lock().threads.get(&tid).copied() else {
            return Ok(());
        };
        pipes::status(wps_io_retire(pid, tid).error)?;
        pipes.retired(pid, tid, false);
        Ok(())
    });
}
pub(crate) fn retire_thread(tid: u64) -> Option<(u32, u64)> {
    pipes::with_retirement(|pipes| {
        let mut state = PROCESSES.lock();
        let pid = value(wps_thread_exit(tid, 0))? as u32;
        state.threads.remove(&tid);
        let last = wps_process_state(pid).flags == 2;
        pipes.retired(pid, tid, last);
        Ok(last.then(|| (pid, exit_event(&state, pid))))
    })
    .ok()
    .flatten()
}

fn stop(
    code: u32,
    terminated: bool,
    action: impl Fn() -> Result<u32, u32>,
) -> Option<(u32, bool, u64)> {
    let (pid, primary, event, last, tids) = pipes::with_retirement(|pipes| {
        let mut state = PROCESSES.lock();
        let pid = action()?;
        if pid == state.primary_pid {
            return Ok((pid, true, 0, false, Vec::new()));
        }
        let child = state
            .children
            .iter_mut()
            .find(|c| c.record.pid == pid)
            .ok_or(6u32)?;
        child.record.exited = true;
        child.record.terminated = terminated;
        child.record.exit_code = code;
        let last = wps_process_state(pid).flags == 2;
        let event = if last {
            pipes.retired(pid, 0, true);
            child.record.exit_event
        } else {
            0
        };
        let tids = state
            .threads
            .iter()
            .filter_map(|(&tid, &owner)| (owner == pid && thread_cancelled(tid)).then_some(tid))
            .collect();
        Ok((pid, false, event, last, tids))
    })
    .ok()?;
    if last {
        finish_child_cleanup(pid);
    }
    if !tids.is_empty() {
        crate::win64_runtime::wake_tids(&tids);
    }
    Some((pid, primary, event))
}
pub(crate) fn job_stopped(pid: u32, code: u32) -> Option<u64> {
    let (_, _, event) = stop(code, true, || Ok(pid))?;
    (event != 0).then_some(event)
}
pub(crate) fn mark_child_exited(pid: u32, code: u32) -> Option<u64> {
    let (_, _, event) = stop(code, false, || {
        value(wps_process_exit(pid, code))?;
        Ok(pid)
    })?;
    (event != 0).then_some(event)
}
pub(crate) fn terminate_process_handle(handle: u64, code: u32) -> Option<(u32, bool, u64)> {
    let owner = rt::pid();
    stop(code, true, || {
        let pid = value(wps_process_target(owner, handle, 1))? as u32;
        value(wps_terminate(owner, handle, code))?;
        Ok(pid)
    })
}
pub(crate) fn get_exit_code(handle: u64) -> Option<u32> {
    if !is_process_handle_range(handle) {
        return None;
    }
    value(wps_exit_code(rt::pid(), handle, rt::full_tid()))
        .ok()
        .map(|n| n as u32)
}

// Both callbacks run under PROCESSES. They must not enter the pipe adapter.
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

pub(crate) fn with_child_mut<R>(
    pid: u32,
    f: impl FnOnce(&mut ChildProcessRecord) -> R,
) -> Option<R> {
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

#[allow(dead_code)]
pub(crate) fn child_current_dir(pid: u32) -> Option<Arc<String>> {
    with_child(pid, |c| Arc::clone(&c.current_dir))
}

pub(crate) fn set_child_current_dir(pid: u32, dir: String) -> bool {
    with_child_mut(pid, |child| {
        if wps_metadata_set(pid, 3, &[], dir.as_bytes(), false).error != 0 {
            return false;
        }
        child.current_dir = Arc::new(dir);
        true
    })
    .unwrap_or(false)
}

pub(crate) fn is_process_alive(pid: u32) -> bool {
    let state = wps_process_state(pid);
    state.error == 0 && state.flags == 0
}

/// Extracts `(executable_token, full_command_line)` following Windows
/// `CreateProcessW` rules for `lpApplicationName` + `lpCommandLine`.
pub(crate) fn parse_create_process_spec(
    app: Option<&str>,
    cmd: Option<&str>,
) -> Option<(String, String)> {
    let a = app.unwrap_or_default().as_bytes();
    let c = cmd.unwrap_or_default().as_bytes();
    let mut exe = alloc::vec![0;a.len().max(c.len())];
    let mut line = alloc::vec![0;exe.len()+2];
    let r = wps_parse_command(a, c, &mut exe, &mut line);
    value(r).ok()?;
    exe.truncate(r.value as usize);
    line.truncate(r.extra as usize);
    Some((String::from_utf8(exe).ok()?, String::from_utf8(line).ok()?))
}

#[allow(dead_code)]
pub(crate) const fn pipe_access_denied() -> u32 {
    5
}

#[cfg(test)]
mod tests;

// The retirement tests drive a claim directly, before any guest write.
#[cfg(test)]
mod derpl_bridge {
    use super::*;
    pub struct WpipeRequest {
        pub pid: u32,
        pub tid: u64,
        pub handle: u64,
        pub over: u64,
        pub op: u32,
        pub length: u32,
        pub event: u64,
    }
    pub fn wpipe_submit_io(r: WpipeRequest) -> Result<u64, u32> {
        let ticket = value(wps_io_begin(r.pid, r.tid, r.handle, r.over, r.event, true))?;
        assert_eq!((r.op, r.length), (1, 0));
        Ok(ticket)
    }
    pub fn wpipe_cancel_io(pid: u32, h: u64, over: u64, tid: u64) -> u32 {
        wps_io_cancel(pid, h, tid, over).error
    }
    pub struct Claim {
        pub ticket: u64,
    }
    pub fn wpipe_claim(ticket: u64) -> Claim {
        assert_eq!(wps_io_claim(rt::pid(), ticket, &mut [], &mut []).error, 0);
        Claim { ticket }
    }
    pub fn wpipe_ack(ticket: u64) -> bool {
        wps_io_publish(rt::pid(), ticket, false).error == 0
    }
    pub fn wpipe_retire_pipe_io(tid: u64) -> WpsResult {
        wps_io_retire(rt::pid(), tid)
    }
    pub fn wpipe_mark_child_exited(pid: u32, code: u32) -> Result<u32, u32> {
        value(wps_process_exit(pid, code)).map(|_| pid)
    }
    pub fn wpipe_close_pipe(pid: u32, h: u64) -> u32 {
        wps_close(pid, h).error
    }
}
