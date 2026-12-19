//! Guest leases and wake handles are held until engine publication completes.
use super::{NAMED_PIPE_HANDLE_BASE, NAMED_PIPE_HANDLE_END, rt, value};
use crate::win64_sync_once as ports;
use alloc::{sync::Arc, vec::Vec};
use aluminos_scheduler::Thread as _;
use aluminos_win64::{derpl_ffi::process_sync::*, pipe_io::Operation, process::MAX_PIPE_CAPACITY};
use core::sync::atomic::{AtomicBool, Ordering};
use spin::Mutex;
mod io;
pub(crate) use io::*;

const INVALID: u32 = 6;
const FULL: u32 = 8;
const ARG: u32 = 87;
const BROKEN_PIPE: u32 = 109;
const ERROR_BUSY: u32 = 170;
const NOT_CONNECTED: u32 = 233;
const MORE_DATA: u32 = 234;
const PENDING: u32 = 997;
const READ: u32 = 1;
const WRITE: u32 = 2;
const CONNECT: u32 = 3;
const ALIAS_LIMIT: usize = 2048;
pub(super) fn status(error: u32) -> Result<(), u32> {
    if error == 0 { Ok(()) } else { Err(error) }
}
struct Alias {
    pid: u32,
    handle: u64,
    name: Arc<str>,
    server: bool,
}
pub(super) struct Adapter {
    aliases: Vec<Alias>,
    pending: Vec<io::Submission>,
    wakes: Vec<io::Wake>,
}
pub(super) static GATE: Mutex<Adapter> = Mutex::new(Adapter {
    aliases: Vec::new(),
    pending: Vec::new(),
    wakes: Vec::new(),
});
static SHUTDOWN: AtomicBool = AtomicBool::new(false);
fn with_gate<R>(f: impl FnOnce(&mut Adapter) -> R) -> R {
    let mut m = GATE.lock();
    let result = f(&mut m);
    let _ = m.pump(0);
    let wakes = core::mem::take(&mut m.wakes);
    drop(m);
    for w in wakes {
        w.deliver();
    }
    result
}
// A publisher still owns guest addresses on ERROR_BUSY. Never time out
// this fence: the caller may free the issuing stack as soon as we return.
pub(super) fn with_retirement<R>(
    mut attempt: impl FnMut(&mut Adapter) -> Result<R, u32>,
) -> Result<R, u32> {
    loop {
        match with_gate(&mut attempt) {
            // with_gate has released both locks and delivered deferred wakes.
            // A retiring worker may already be unregistered from Win64 waits.
            Err(ERROR_BUSY) => crate::browser_smp::homes().yield_now(),
            result => return result,
        }
    }
}

impl Adapter {
    fn reserve(&mut self, n: usize) -> Result<(), u32> {
        if self.aliases.len() + n > ALIAS_LIMIT {
            return Err(FULL);
        }
        self.aliases.try_reserve(n).map_err(|_| FULL)
    }
    pub(super) fn retired(&mut self, pid: u32, tid: u64, last: bool) {
        self.discard(|s| s.pid == pid && (last || s.tid == tid));
        if last {
            self.aliases.retain(|a| a.pid != pid);
        }
    }
    pub(super) fn reset(&mut self) {
        self.pending.clear();
        self.aliases.clear();
        self.wakes.clear();
        SHUTDOWN.store(false, Ordering::Release);
    }
    fn duplicate(
        &mut self,
        src: u32,
        h: u64,
        dst: u32,
        access: u32,
        inherit: bool,
        options: u32,
    ) -> Result<u64, u32> {
        let i = self
            .aliases
            .iter()
            .position(|a| a.pid == src && a.handle == h)
            .ok_or(INVALID)?;
        self.reserve(1)?;
        let r = wps_duplicate(src, h, dst, rt::full_tid(), access, inherit, options);
        if r.error == 0 {
            let a = &self.aliases[i];
            self.aliases.push(Alias {
                pid: dst,
                handle: r.value,
                name: a.name.clone(),
                server: a.server,
            });
        }
        if options & 1 != 0 && wps_handle_info(src, h, 0).error != 0 {
            self.aliases.swap_remove(i);
        }
        value(r)
    }
}
pub(crate) fn describe_pipes(out: &mut impl core::fmt::Write) {
    let Some(m) = GATE.try_lock() else { return };
    for s in m.pending.iter().take(32) {
        let _ = writeln!(
            out,
            "win64-pipe pending pid={} tid={} h={:#x}",
            s.pid, s.tid, s.handle
        );
    }
    for a in m.aliases.iter().rev().take(32) {
        let mut data = [0; 6];
        let r = wps_pipe_info(a.pid, a.handle, &mut data);
        let _ = writeln!(
            out,
            "win64-pipe pid={} h={:#x} state={} queued={}/{} name={}",
            a.pid, a.handle, r.value, data[4], data[5], a.name
        );
    }
}

pub(crate) fn is_named_pipe_handle_range(handle: u64) -> bool {
    (NAMED_PIPE_HANDLE_BASE..NAMED_PIPE_HANDLE_END).contains(&handle)
}

pub(crate) fn is_named_pipe_handle(handle: u64) -> bool {
    is_named_pipe_handle_range(handle) && wps_pipe_info(rt::pid(), handle, &mut []).error == 0
}
pub(crate) fn is_named_pipe_path(raw: &str) -> bool {
    wps_pipe_open(rt::pid(), raw.as_bytes(), 0, 0, true).error != 123
}
#[allow(dead_code)]
pub(crate) fn reset_named_pipes() -> Result<(), u32> {
    with_gate(|m| {
        while let Some(a) = m.aliases.last() {
            status(wps_handle_flags(a.pid, a.handle, 2, 0).error)?;
            status(wps_close(a.pid, a.handle).error)?;
            m.aliases.pop();
        }
        Ok(())
    })
}
pub(crate) fn signal_shutdown() {
    SHUTDOWN.store(true, Ordering::Release);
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
    if name.is_empty() {
        return Err(123);
    }
    with_gate(|m| {
        m.reserve(1)?;
        let handle = value(wps_pipe_create(
            server_pid,
            name.as_bytes(),
            open_mode,
            pipe_mode,
            max_instances,
            in_buf,
            out_buf,
            inherit as u32,
        ))?;
        m.aliases.push(Alias {
            pid: server_pid,
            handle,
            name: name[9..].replace('\\', "/").to_ascii_lowercase().into(),
            server: true,
        });
        Ok(handle)
    })
}
pub(crate) fn open_named_pipe_client(
    name: &str,
    client_pid: u32,
    access: u32,
    inherit: bool,
) -> Result<u64, u32> {
    with_gate(|m| {
        m.reserve(1)?;
        let handle = value(wps_pipe_open(
            client_pid,
            name.as_bytes(),
            access,
            inherit as u32,
            false,
        ))?;
        m.aliases.push(Alias {
            pid: client_pid,
            handle,
            name: Arc::from(""),
            server: false,
        });
        Ok(handle)
    })
}
pub(crate) fn wait_named_pipe(
    name: &str,
    timeout_ms: u32,
    now_ms: impl Fn() -> u64,
    sleep_fn: impl Fn(u32),
) -> Result<(), u32> {
    let deadline = (timeout_ms != u32::MAX).then(|| {
        now_ms().saturating_add(if timeout_ms == 0 {
            50
        } else {
            u64::from(timeout_ms)
        })
    });
    loop {
        match wps_pipe_open(rt::pid(), name.as_bytes(), 0, 0, true).error {
            0 => return Ok(()),
            231 => {}
            e => return Err(e),
        }
        if SHUTDOWN.load(Ordering::Acquire) || deadline.is_some_and(|d| now_ms() >= d) {
            return Err(121);
        }
        sleep_fn(1);
    }
}
pub(crate) fn disconnect_named_pipe(handle: u64) -> Result<(), u32> {
    with_gate(|_| status(wps_pipe_connect(rt::pid(), handle, true).error))
}
#[allow(dead_code)]
pub(crate) fn named_pipe_peek(handle: u64, dst: &mut [u8]) -> Option<Result<(usize, usize), u32>> {
    named_pipe_peek_message(handle, dst).map(|r| r.map(|(n, queued, _)| (n, queued)))
}

fn check_read_access(pid: u32, h: u64) -> Result<(), u32> {
    status(wps_pipe_read(pid, h, &mut [], true).error)
}
pub(crate) fn named_pipe_peek_message(
    handle: u64,
    dst: &mut [u8],
) -> Option<Result<(usize, usize, usize), u32>> {
    is_named_pipe_handle_range(handle).then(|| {
        let r = wps_pipe_read(rt::pid(), handle, dst, true);
        if r.error == 536 {
            return Err(NOT_CONNECTED);
        }
        status(r.error)?;
        if r.extra == 0 && wps_pipe_info(rt::pid(), handle, &mut []).value == 3 {
            return Err(BROKEN_PIPE);
        }
        Ok((r.value as usize, r.extra as usize, r.flags as usize))
    })
}
pub(crate) fn named_pipe_pid(handle: u64, server: bool) -> Result<u32, u32> {
    let mut data = [0; 6];
    value(wps_pipe_info(rt::pid(), handle, &mut data))?;
    let pid = data[usize::from(!server)] as u32;
    (pid != 0).then_some(pid).ok_or(NOT_CONNECTED)
}
pub(crate) fn named_pipe_get_state(handle: u64) -> Option<(u32, u32)> {
    let m = GATE.lock();
    let pid = rt::pid();
    let r = wps_pipe_info(pid, handle, &mut []);
    value(r).ok()?;
    let id = value(wps_handle_info(pid, handle, 0)).ok()?;
    let mut instances = alloc::collections::BTreeMap::new();
    for a in m.aliases.iter().filter(|a| a.server) {
        instances.insert(wps_handle_info(a.pid, a.handle, 0).value, &a.name);
    }
    let name = instances.get(&id)?;
    Some((
        r.flags & 3,
        instances.values().filter(|n| *n == name).count() as u32,
    ))
}
pub(crate) fn named_pipe_set_state(handle: u64, mode: Option<u32>) -> bool {
    mode.map_or_else(
        || is_named_pipe_handle(handle),
        |v| wps_pipe_mode(rt::pid(), handle, v).error == 0,
    )
}
pub(crate) fn notification_modes(handle: u64, modes: u8) -> Result<(), u32> {
    status(wps_io_modes(rt::pid(), handle, modes.into()).error)
}
pub(crate) fn pipe_flags(handle: u64, mask: u32, bits: u32) -> Result<u32, u32> {
    value(wps_handle_flags(rt::pid(), handle, mask, bits)).map(|n| n as u32)
}
pub(crate) fn inherit_pipes(parent: u32, child: u32, list: Option<&[u64]>) -> Result<(), u32> {
    let result = with_gate(|m| {
        let selected: Vec<_> = m
            .aliases
            .iter()
            .filter(|a| {
                a.pid == parent
                    && list.is_none_or(|l| l.contains(&a.handle))
                    && wps_handle_info(parent, a.handle, 0).flags & 1 != 0
            })
            .map(|a| a.handle)
            .collect();
        m.reserve(selected.len())?;
        status(wps_inherit(parent, child, true, &selected).error)?;
        for h in selected {
            let a = m
                .aliases
                .iter()
                .find(|a| a.pid == parent && a.handle == h)
                .ok_or(INVALID)?;
            m.aliases.push(Alias {
                pid: child,
                handle: h,
                name: a.name.clone(),
                server: a.server,
            });
        }
        Ok(())
    });
    if result.is_err() {
        super::mark_child_exited(child, 1);
    }
    result
}
pub(crate) fn duplicate_pipe(
    src: u32,
    h: u64,
    dst: Option<u32>,
    access: u32,
    inherit: bool,
    options: u32,
) -> Result<u64, u32> {
    with_gate(|m| m.duplicate(src, h, dst.unwrap_or(0), access, inherit, options))
}

#[allow(dead_code)]
pub(crate) fn duplicate_pipe_handles(
    src: u64,
    h: u64,
    dst: u64,
    access: u32,
    inherit: bool,
    options: u32,
) -> Result<u64, u32> {
    let from = super::process_target(src, 0x40)?;
    let to = super::process_target(dst, 0x40);
    let r = duplicate_pipe(from, h, to.ok(), access, inherit, options);
    to.and(r)
}
pub(crate) fn named_pipe_close(handle: u64) -> bool {
    if !is_named_pipe_handle_range(handle) {
        return false;
    }
    with_gate(|m| {
        let pid = rt::pid();
        if wps_close(pid, handle).error != 0 {
            return false;
        }
        m.aliases.retain(|a| a.pid != pid || a.handle != handle);
        true
    })
}
pub(crate) fn retire_pipes(pid: u32) {
    with_gate(|m| {
        if wps_process_state(pid).flags == 2 {
            m.retired(pid, 0, true)
        }
    })
}
