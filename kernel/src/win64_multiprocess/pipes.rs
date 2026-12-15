//! Rust owns bytes, names and external resources. GATE serializes these with
//! the corresponding DerpL transitions, including process finalization.
use super::{NAMED_PIPE_HANDLE_BASE, NAMED_PIPE_HANDLE_END, derpl_bridge, rt};
use crate::win64_sync_once as ports;
use alloc::{collections::VecDeque, string::String, vec::Vec};
use aluminos_win64::{
    pipe_io::{Operation, file_rights},
    process::{
        DEFAULT_PIPE_CAPACITY, MAX_PIPE_CAPACITY, PIPE_UNLIMITED_INSTANCES, normalize_pipe_name,
    },
};
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use spin::Mutex;

mod io;
pub(crate) use io::*;

const INVALID: u32 = 6;
const FULL: u32 = 8;
const ARG: u32 = 87;
const BROKEN_PIPE: u32 = 109;
const NOT_CONNECTED: u32 = 233;
const MORE_DATA: u32 = 234;
const PENDING: u32 = 997;
const CONNECT: u32 = 1;
const READ: u32 = 2;
const WRITE: u32 = 3;
const LISTEN: u32 = 1;
const BROKEN: u32 = 3;
const DETACHED: u32 = 4;
const NOWAIT: u32 = 1;

fn status(error: u32) -> Result<(), u32> {
    if error == 0 { Ok(()) } else { Err(error) }
}
fn info(pid: u32, handle: u64) -> Result<derpl_bridge::WpipeInfo, u32> {
    let info = derpl_bridge::wpipe_pipe_info(pid, handle);
    status(info.error)?;
    Ok(info)
}

struct Payload {
    instance: u64,
    name: String,
    id: u64,
    outgoing: VecDeque<u8>,
    incoming: VecDeque<u8>,
}

impl Payload {
    fn channel(&mut self, server: bool, writing: bool) -> &mut VecDeque<u8> {
        if server == writing {
            &mut self.outgoing
        } else {
            &mut self.incoming
        }
    }

    fn transfer(
        &mut self,
        server: bool,
        op: u32,
        step: derpl_bridge::WpipeStep,
        src: &[u8],
        dst: &mut [u8],
    ) {
        let n = step.bytes as usize;
        if n == 0 {
            return;
        }
        let queue = self.channel(server, op == WRITE);
        if op == WRITE {
            let start = step.offset as usize;
            queue.extend(&src[start..start + n]);
        } else {
            peek(queue, &mut dst[..n]);
            queue.drain(..n);
        }
    }
}

fn peek(queue: &VecDeque<u8>, dst: &mut [u8]) {
    let (a, b) = queue.as_slices();
    let n = dst.len().min(a.len());
    let (first, rest) = dst.split_at_mut(n);
    first.copy_from_slice(&a[..n]);
    rest.copy_from_slice(&b[..rest.len()]);
}

#[derive(Default)]
struct Activity {
    reads: u64,
    writes: u64,
    received: u64,
    sent: u64,
    error: u32,
}

struct Alias {
    pid: u32,
    handle: u64,
    // Zero denotes a detached client. It remains closable but never keeps
    // a reusable instance slot or a later connection's storage alive.
    instance: u64,
    server: bool,
    activity: Activity,
}

pub(super) struct Adapter {
    instances: Vec<Payload>,
    aliases: Vec<Alias>,
    pending: Vec<io::Submission>,
    wakes: VecDeque<io::Wake>,
    packets: VecDeque<(u64, derpl_bridge::IocpPacket)>,
    next_name: u64,
}

pub(super) static GATE: Mutex<Adapter> = Mutex::new(Adapter {
    instances: Vec::new(),
    aliases: Vec::new(),
    pending: Vec::new(),
    wakes: VecDeque::new(),
    packets: VecDeque::new(),
    next_name: 1,
});
static EPOCH: AtomicU64 = AtomicU64::new(1);
static SHUTDOWN: AtomicBool = AtomicBool::new(false);

fn changed() {
    EPOCH.fetch_add(1, Ordering::Release);
}

fn with_gate<R>(f: impl FnOnce(&mut Adapter) -> R) -> R {
    let result = f(&mut GATE.lock());
    deliver();
    result
}

pub(super) fn deliver() {
    loop {
        let wake = GATE.lock().wakes.pop_front();
        let Some(wake) = wake else { break };
        wake.deliver();
    }
}

impl Adapter {
    fn name_id(&self, name: &str) -> Option<u64> {
        self.instances.iter().find(|p| p.name == name).map(|p| p.id)
    }
    fn storage(&mut self, instance: u64) -> Result<&mut Payload, u32> {
        self.instances
            .iter_mut()
            .find(|p| p.instance == instance)
            .ok_or(INVALID)
    }
    fn attach(&mut self, pid: u32, handle: u64, instance: u64, server: bool) {
        self.aliases.push(Alias {
            pid,
            handle,
            instance,
            server,
            activity: Activity::default(),
        });
    }
    fn clear(&mut self, instance: u64) {
        if let Ok(p) = self.storage(instance) {
            p.outgoing.clear();
            p.incoming.clear();
        }
        for a in &mut self.aliases {
            if !a.server && a.instance == instance {
                a.instance = 0;
            }
        }
    }
    fn forget(&mut self, pid: u32, handle: u64) {
        if let Some(i) = self
            .aliases
            .iter()
            .position(|a| a.pid == pid && a.handle == handle)
        {
            let old = self.aliases.swap_remove(i);
            ports::forget_association(pid, handle);
            if old.instance != 0 && !self.aliases.iter().any(|a| a.instance == old.instance) {
                self.instances.retain(|p| p.instance != old.instance);
            }
        }
    }
    pub(super) fn retired(&mut self, pid: u32, tid: u64, last: bool) {
        self.discard(|s| s.pid == pid && (last || s.tid == tid));
        if last {
            while let Some(a) = self.aliases.iter().find(|a| a.pid == pid) {
                self.forget(pid, a.handle);
            }
        }
        let _ = self.pump(0);
        changed();
    }
    pub(super) fn reset(&mut self) {
        self.discard(|_| true);
        for a in self.aliases.drain(..) {
            ports::forget_association(a.pid, a.handle);
        }
        self.instances.clear();
        self.packets.clear();
        SHUTDOWN.store(false, Ordering::Release);
        changed();
    }
}

pub(crate) fn describe_pipes(out: &mut impl core::fmt::Write) {
    let Some(mgr) = GATE.try_lock() else { return };
    for a in mgr.aliases.iter().rev().take(64) {
        let (pid, h) = (a.pid, a.handle);
        let Ok(i) = info(pid, h) else { continue };
        let pending = mgr.pending.iter().any(|s| s.pid == pid && s.handle == h);
        let stats = &a.activity;
        let _ = writeln!(
            out,
            "win64-channel pid={pid} h={h:#x} server={} client={} unread={} pending={pending} reads={} rx={} writes={} tx={} error={}",
            i.server,
            i.client,
            i.queued,
            stats.reads,
            stats.received,
            stats.writes,
            stats.sent,
            stats.error
        );
    }
}

pub(crate) fn is_named_pipe_handle_range(handle: u64) -> bool {
    (NAMED_PIPE_HANDLE_BASE..NAMED_PIPE_HANDLE_END).contains(&handle)
}
pub(crate) fn is_named_pipe_handle(handle: u64) -> bool {
    is_named_pipe_handle_range(handle) && info(rt::pid(), handle).is_ok()
}
pub(crate) fn is_named_pipe_path(raw: &str) -> bool {
    normalize_pipe_name(raw).is_ok()
}

#[allow(dead_code)]
pub(crate) fn reset_named_pipes() {
    with_gate(|mgr| {
        // Normal teardown resets the core via reset_all. A standalone reset
        // must close leases too, including protected handles.
        while let Some(a) = mgr.aliases.last() {
            let (pid, h) = (a.pid, a.handle);
            let _ = derpl_bridge::wpipe_configure_pipe(pid, h, 0, 2, 0, u32::MAX);
            if derpl_bridge::wpipe_close_pipe(pid, h) != 0 {
                break;
            }
            mgr.forget(pid, h);
        }
        let _ = mgr.pump(0);
        SHUTDOWN.store(false, Ordering::Release);
        changed();
    });
}

pub(crate) fn signal_shutdown() {
    SHUTDOWN.store(true, Ordering::Release);
    changed();
}

fn fifo(size: u32) -> Result<(VecDeque<u8>, u32), u32> {
    let capacity = if size == 0 {
        DEFAULT_PIPE_CAPACITY
    } else {
        (size as usize).clamp(4096, MAX_PIPE_CAPACITY)
    };
    let mut q = VecDeque::new();
    q.try_reserve_exact(capacity).map_err(|_| FULL)?;
    Ok((q, capacity as u32))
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
    let name = normalize_pipe_name(name).map_err(|_| 123u32)?;
    let (outgoing, out_cap) = fifo(out_buf)?;
    let (incoming, in_cap) = fifo(in_buf)?;
    let mut mgr = GATE.lock();
    mgr.instances.try_reserve(1).map_err(|_| FULL)?;
    mgr.aliases.try_reserve(1).map_err(|_| FULL)?;
    let id = match mgr.name_id(&name) {
        Some(id) => id,
        None => {
            let id = mgr.next_name;
            mgr.next_name = id.checked_add(1).ok_or(FULL)?;
            id
        }
    };
    let access = file_rights(match open_mode & 3 {
        1 => 0x80000000,
        2 => 0x40000000,
        3 => 0xc0000000,
        _ => 0,
    });
    let handle = derpl_bridge::wpipe_create_pipe(derpl_bridge::WpipeCreate {
        pid: server_pid,
        name: id,
        access,
        mode: pipe_mode,
        flags: u32::from(inherit),
        limit: max_instances.clamp(1, PIPE_UNLIMITED_INSTANCES),
        outgoing: out_cap,
        incoming: in_cap,
    })?;
    let instance = info(server_pid, handle)?.instance;
    mgr.instances.push(Payload {
        instance,
        name,
        id,
        outgoing,
        incoming,
    });
    mgr.attach(server_pid, handle, instance, true);
    changed();
    Ok(handle)
}

pub(crate) fn open_named_pipe_client(
    name: &str,
    client_pid: u32,
    access: u32,
    inherit: bool,
) -> Result<u64, u32> {
    let name = normalize_pipe_name(name).map_err(|_| 123u32)?;
    with_gate(|mgr| {
        let id = mgr.name_id(&name).ok_or(2u32)?;
        mgr.aliases.try_reserve(1).map_err(|_| FULL)?;
        let handle = derpl_bridge::wpipe_open_client(
            client_pid,
            id,
            file_rights(access),
            u32::from(inherit),
        )?;
        let instance = info(client_pid, handle)?.instance;
        mgr.attach(client_pid, handle, instance, false);
        let _ = mgr.pump(0);
        changed();
        Ok(handle)
    })
}

pub(crate) fn wait_named_pipe(
    name: &str,
    timeout_ms: u32,
    now_ms: impl Fn() -> u64,
    sleep_fn: impl Fn(u32),
) -> Result<(), u32> {
    let name = normalize_pipe_name(name).map_err(|_| 123u32)?;
    let deadline = (timeout_ms != u32::MAX).then(|| {
        now_ms().saturating_add(if timeout_ms == 0 {
            50
        } else {
            u64::from(timeout_ms)
        })
    });
    loop {
        {
            let mgr = GATE.lock();
            let id = mgr.name_id(&name).ok_or(2u32)?;
            if mgr.aliases.iter().any(|a| {
                a.server
                    && mgr
                        .instances
                        .iter()
                        .any(|p| p.id == id && p.instance == a.instance)
                    && info(a.pid, a.handle).is_ok_and(|i| i.state == LISTEN)
            }) {
                return Ok(());
            }
        }
        if SHUTDOWN.load(Ordering::Acquire) || deadline.is_some_and(|d| now_ms() >= d) {
            return Err(121);
        }
        sleep_fn(1);
    }
}

pub(crate) fn disconnect_named_pipe(handle: u64) -> Result<(), u32> {
    let pid = rt::pid();
    with_gate(|mgr| {
        let i = info(pid, handle)?;
        status(derpl_bridge::wpipe_disconnect_pipe(pid, handle))?;
        mgr.clear(i.instance);
        let _ = mgr.pump(0);
        changed();
        Ok(())
    })
}

#[allow(dead_code)]
pub(crate) fn named_pipe_peek(handle: u64, dst: &mut [u8]) -> Option<Result<(usize, usize), u32>> {
    named_pipe_peek_message(handle, dst).map(|r| r.map(|(n, queued, _)| (n, queued)))
}

// A zero-length step checks read access without consuming a frame. An
// older read can hold the lane, but it cannot affect this access check.
fn check_read_access(pid: u32, h: u64) -> Result<(), u32> {
    match derpl_bridge::wpipe_sync_step(pid, h, READ, 0, false).error {
        0 | PENDING | 232 => Ok(()),
        error => Err(error),
    }
}

pub(crate) fn named_pipe_peek_message(
    handle: u64,
    dst: &mut [u8],
) -> Option<Result<(usize, usize, usize), u32>> {
    if !is_named_pipe_handle_range(handle) {
        return None;
    }
    let mut mgr = GATE.lock();
    Some(info(rt::pid(), handle).and_then(|i| {
        if matches!(i.state, LISTEN | DETACHED) {
            return Err(NOT_CONNECTED);
        }
        if i.state == BROKEN && i.queued == 0 {
            return Err(BROKEN_PIPE);
        }
        check_read_access(rt::pid(), handle)?;
        let queue = mgr.storage(i.instance)?.channel(i.is_server, false);
        let first = i.first_message as usize;
        let available = i.queued as usize;
        let n = dst.len().min(if first == 0 { available } else { first });
        peek(queue, &mut dst[..n]);
        Ok((n, available, first.saturating_sub(n)))
    }))
}

pub(crate) fn named_pipe_pid(handle: u64, server: bool) -> Result<u32, u32> {
    let i = info(rt::pid(), handle)?;
    let pid = if server { i.server } else { i.client };
    (pid != 0).then_some(pid).ok_or(NOT_CONNECTED)
}

pub(crate) fn named_pipe_get_state(handle: u64) -> Option<(u32, u32)> {
    let mut mgr = GATE.lock();
    let i = info(rt::pid(), handle).ok()?;
    let id = mgr.storage(i.instance).ok()?.id;
    Some((
        i.mode,
        mgr.instances.iter().filter(|p| p.id == id).count() as u32,
    ))
}

pub(crate) fn named_pipe_set_state(handle: u64, mode: Option<u32>) -> bool {
    let _gate = GATE.lock();
    derpl_bridge::wpipe_configure_pipe(rt::pid(), handle, 0, 0, 0, mode.unwrap_or(u32::MAX)) == 0
}
pub(crate) fn notification_modes(handle: u64, modes: u8) -> Result<(), u32> {
    let _gate = GATE.lock();
    status(derpl_bridge::wpipe_notification_modes(
        rt::pid(),
        handle,
        u32::from(modes),
    ))
}
pub(crate) fn pipe_flags(handle: u64, mask: u32, bits: u32) -> Result<u32, u32> {
    let _gate = GATE.lock();
    let pid = rt::pid();
    status(derpl_bridge::wpipe_configure_pipe(
        pid,
        handle,
        0,
        mask,
        bits,
        u32::MAX,
    ))?;
    Ok(info(pid, handle)?.flags)
}

pub(crate) fn inherit_pipes(parent: u32, child: u32, list: Option<&[u64]>) -> Result<(), u32> {
    with_gate(|mgr| {
        let original = mgr.aliases.len();
        let selected = |a: &Alias| {
            a.pid == parent
                && list.is_none_or(|l| l.contains(&a.handle))
                && info(parent, a.handle).is_ok_and(|i| i.flags & 1 != 0)
        };
        let count = mgr.aliases.iter().filter(|a| selected(a)).count();
        mgr.aliases.try_reserve(count).map_err(|_| FULL)?;
        for index in 0..original {
            let a = &mgr.aliases[index];
            if !selected(a) {
                continue;
            }
            let (h, instance, server) = (a.handle, a.instance, a.server);
            match derpl_bridge::wpipe_duplicate_pipe(parent, h, child, 0, true, 2, true) {
                Ok(alias) => mgr.attach(child, alias, instance, server),
                Err(e) => {
                    // A partially inherited child is still unpublished. Finalize
                    // it under the same gate, including protected aliases.
                    let exit = derpl_bridge::wpipe_mark_child_exited(child, 1);
                    if exit.error == 0 && exit.last {
                        if let Some(c) = super::PROCESSES
                            .lock()
                            .children
                            .iter_mut()
                            .find(|c| c.record.pid == child)
                        {
                            c.record.exited = true;
                            c.record.exit_code = 1;
                            c.cleanup_done = true;
                        }
                        mgr.retired(child, 0, true);
                    }
                    return Err(e);
                }
            }
        }
        Ok(())
    })
}

impl Adapter {
    fn duplicate(
        &mut self,
        src: u32,
        h: u64,
        dst: u32,
        access: u32,
        inherit: bool,
        options: u32,
    ) -> Result<u64, u32> {
        let i = info(src, h)?;
        if self.aliases.try_reserve(1).is_err() {
            if options <= 3 && options & 1 != 0 && derpl_bridge::wpipe_close_pipe(src, h) == 0 {
                self.forget(src, h);
                let _ = self.pump(0);
                changed();
            }
            return Err(FULL);
        }
        let result = derpl_bridge::wpipe_duplicate_pipe(
            src,
            h,
            dst,
            file_rights(access),
            inherit,
            options,
            false,
        );
        if let Ok(alias) = result {
            self.attach(dst, alias, i.instance, i.is_server);
        }
        if options & 1 != 0 && info(src, h).is_err() {
            self.forget(src, h);
            let _ = self.pump(0);
            changed();
        }
        result
    }
}

#[allow(dead_code)]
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
    let owner = rt::pid();
    with_gate(|mgr| {
        let from = derpl_bridge::wpipe_process_target(owner, src, 0x40);
        status(from.error)?;
        let to = derpl_bridge::wpipe_process_target(owner, dst, 0x40);
        let result = mgr.duplicate(
            from.pid,
            h,
            if to.error == 0 { to.pid } else { 0 },
            access,
            inherit,
            options,
        );
        if to.error != 0 && result == Err(INVALID) {
            Err(to.error)
        } else {
            result
        }
    })
}

pub(crate) fn named_pipe_close(handle: u64) -> bool {
    if !is_named_pipe_handle_range(handle) {
        return false;
    }
    with_gate(|mgr| {
        let pid = rt::pid();
        if derpl_bridge::wpipe_close_pipe(pid, handle) != 0 {
            return false;
        }
        mgr.forget(pid, handle);
        let _ = mgr.pump(0);
        changed();
        true
    })
}

pub(crate) fn retire_pipes(pid: u32) {
    // The failed-launch guard may arrive before mark_child_exited. Do not
    // forget a live alias until the core has actually retired its owner.
    with_gate(|mgr| {
        if !super::is_process_alive(pid) {
            mgr.retired(pid, 0, true);
        }
    });
}
