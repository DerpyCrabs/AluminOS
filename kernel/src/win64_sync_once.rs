#![forbid(unsafe_code)]
#![allow(non_snake_case)]

use crate::arch::win64::win64_fn;
use crate::derpl_bridge::{self, WtmDueBatch};
use crate::local_lock::LocalLock;
use crate::win64_extended::{ansi, callback, fail, get, kernel, put};
use crate::win64_runtime::cp2077 as rt;
use alloc::collections::BTreeMap;
use alloc::string::String;
use aluminos_win64::derpl_ffi::process_sync::*;
use core::sync::atomic::{AtomicBool, Ordering};
use spin::Mutex;

const ERROR_INVALID_HANDLE: u32 = 6;
const ERROR_INVALID_PARAMETER: u32 = 87;

const INIT_ONCE_CHECK_ONLY: u32 = 0x0000_0001;
const INIT_ONCE_ASYNC: u32 = 0x0000_0002;
const INIT_ONCE_INIT_FAILED: u32 = 0x0000_0004;

const WAIT_OBJECT_0: u32 = 0;
const WAIT_TIMEOUT: u32 = 258;

static ONCE_LOCK: Mutex<()> = Mutex::new(());
pub(crate) static NAMED_EVENTS: Mutex<BTreeMap<String, u64>> = Mutex::new(BTreeMap::new());

// File I/O APCs have a 32-bit first argument. Timer APCs need the full
// pointer, and at most one undelivered completion per timer.
struct TimerApc {
    routine: u64,
    args: [u64; 3],
}

#[derive(Default)]
struct TimerOwner {
    event_pid: u32,
    arming_pid: u32,
    arming_tid: u64,
    pending: Option<TimerApc>,
}

static TIMER_OWNERS: Mutex<BTreeMap<u64, TimerOwner>> = Mutex::new(BTreeMap::new());
static TIMER_APCS_PENDING: AtomicBool = AtomicBool::new(false);

impl TimerOwner {
    fn rearm(&mut self, pid: u32, tid: u64) {
        self.arming_pid = pid;
        self.arming_tid = tid;
        self.pending = None;
    }

    fn queue_apc(&mut self, routine: u64, arg: u64, time: u64) -> bool {
        if routine == 0 || self.pending.is_some() {
            return false;
        }
        self.pending = Some(TimerApc {
            routine,
            args: [arg, time & 0xffff_ffff, time >> 32],
        });
        true
    }

    fn signal(&mut self, handle: u64, routine: u64, arg: u64) -> bool {
        // Publish before waking an event waiter. It will take the same lock
        // before consuming the APC, including for the last one-shot timer.
        let queued = routine != 0 && self.queue_apc(routine, arg, rt::clock());
        if queued {
            TIMER_APCS_PENDING.store(true, Ordering::Release);
        }
        if !rt::set_event_for_pid(self.event_pid, handle) {
            self.pending = None;
            return false;
        }
        if queued && self.arming_tid != rt::full_tid() {
            crate::win64_runtime::wake_tids(&[self.arming_tid]);
        }
        true
    }

    fn take_apc(&mut self, pid: u32, tid: u64, teb: u64) -> Option<TimerApc> {
        if teb == 0 || pid == 0 || tid == 0 || self.arming_pid != pid || self.arming_tid != tid {
            return None;
        }
        self.pending.take()
    }
}

fn deliver_timer_apcs() -> bool {
    if !TIMER_APCS_PENDING.load(Ordering::Acquire) {
        return false;
    }
    kernel(|entry_teb| {
        let teb = if entry_teb != 0 {
            entry_teb
        } else {
            rt::callback_teb()
        };
        let (pid, tid) = (rt::pid(), rt::full_tid());
        let mut delivered = false;
        loop {
            let apc = {
                let mut timers = TIMER_OWNERS.lock();
                let next = timers
                    .values_mut()
                    .find_map(|timer| timer.take_apc(pid, tid, teb));
                if next.is_none() && !timers.values().any(|timer| timer.pending.is_some()) {
                    TIMER_APCS_PENDING.store(false, Ordering::Release);
                }
                next
            };
            let Some(apc) = apc else { return delivered };
            // Guest code can rearm, cancel or close any timer.
            callback(apc.routine, apc.args, teb);
            delivered = true;
        }
    })
}

pub(crate) fn reset_process_state() {
    NAMED_EVENTS.lock().clear();
    {
        let mut timers = TIMER_OWNERS.lock();
        timers.clear();
        TIMER_APCS_PENDING.store(false, Ordering::Release);
        derpl_bridge::wtm_reset_all();
    }
    let queues = PORTS.with(core::mem::take);
    for (id, q) in queues {
        wps_close(q.owner, id);
        if q.sockets {
            derpl_bridge::iocp_destroy(id);
        }
        port_events::close(q.owner, q.wake);
    }
}
enum OnceState {
    Initialize,
    Complete(u64),
}
fn update_once(once: u64, flags: u32, complete: bool, ctx: u64) -> Result<WpsResult, u32> {
    kernel(|_| {
        let _guard = ONCE_LOCK.lock();
        let mut word = [get::<u64>(once).ok_or(ERROR_INVALID_PARAMETER)?];
        let r = wps_once_update(
            rt::pid(),
            rt::full_tid(),
            once,
            &mut word,
            flags,
            complete,
            ctx,
        );
        if r.error != 0 {
            return Err(r.error);
        }
        if complete || r.value == 1 {
            put(once, word[0]);
        }
        Ok(r)
    })
}
fn begin_once(once: u64, flags: u32) -> Result<OnceState, u32> {
    loop {
        let r = update_once(once, flags, false, 0)?;
        match r.value {
            0 => return Ok(OnceState::Complete(r.extra)),
            1 => return Ok(OnceState::Initialize),
            258 => loop {
                rt::sleep(1);
                let wait =
                    kernel(|_| wps_finish_wait(rt::pid(), rt::full_tid(), r.extra, 0, false));
                if wait.error != 0 {
                    return Err(wait.error);
                }
                if wait.value != 258 {
                    break;
                }
            },
            _ => return Err(ERROR_INVALID_PARAMETER),
        }
    }
}
fn complete_once(once: u64, flags: u32, context: u64) -> Result<(), u32> {
    update_once(once, flags, true, context).map(|_| ())
}

struct CompletionQueue {
    owner: u32,
    object: u64,
    sockets: bool,
    consumer: u32,
    delivered: u64,
    posted: u64,
    io_ok: u64,
    io_zero: u64,
    io_err: u64,
    queued: usize,
    last: (u32, u64, u64, u32),
    wake: u64,
    keys: BTreeMap<(u32, u64), u64>,
}

static PORTS: LocalLock<BTreeMap<u64, CompletionQueue>> = LocalLock::new(BTreeMap::new());
mod port_events {
    use super::rt;

    pub(super) fn create() -> (u32, u64) {
        (rt::pid(), rt::event(0, 0, 0))
    }
    pub(super) fn signal(owner: u32, wake: u64) -> bool {
        rt::set_event_for_pid(owner, wake)
    }
    pub(super) fn close(owner: u32, wake: u64) {
        rt::close_sync_handle_for_pid(owner, wake);
    }
}

pub(crate) fn describe_ports(out: &mut impl core::fmt::Write) {
    let _ = PORTS.try_with(|ports| {
        for (id, queue) in ports.iter().rev().filter(|(_, queue)| !queue.keys.is_empty()).take(32) {
            let (lb, lk, lo, le) = queue.last;
            let _ = write!(
                out,
                "win64-queue h={id:#x} wake={:#x} delivered={} posted={} io_ok={} io_zero={} io_err={} last=({lb},{lk:#x},{lo:#x},{le}) queued={} consumer={} files=",
                queue.wake, queue.delivered, queue.posted, queue.io_ok, queue.io_zero, queue.io_err, queue.queued, queue.consumer
            );
            for (pid, handle) in queue.keys.keys().take(12) {
                let _ = write!(out, "{pid}/{handle:#x},");
            }
            let _ = writeln!(out);
        }
    });
}

pub(crate) fn association(pid: u32, handle: u64) -> Option<(u64, u64)> {
    let a = wps_association(pid, handle, false);
    if a.error != 0 || a.value == 0 {
        return None;
    }
    PORTS.with(|ports| {
        ports
            .iter()
            .find_map(|(&id, q)| (q.object == a.value).then_some((id, a.extra)))
    })
}
pub(crate) fn pending_wake(id: u64) -> Option<(u32, u64)> {
    let (owner, wake) = queue_wake(id)?;
    (wps_sync_state(owner, id).value != 0).then_some((owner, wake))
}
pub(crate) fn queue_wake(id: u64) -> Option<(u32, u64)> {
    PORTS.with(|ports| ports.get(&id).map(|q| (q.owner, q.wake)))
}
pub(crate) fn forget_association(pid: u32, handle: u64) {
    wps_association(pid, handle, true);
    PORTS.with(|ports| {
        for queue in ports.values_mut() {
            queue.keys.remove(&(pid, handle));
        }
    });
}

pub(crate) fn port_owner(id: u64) -> Option<u32> {
    PORTS.with(|ports| ports.get(&id).map(|p| p.owner))
}

pub(crate) fn wake_owner(wake: u64) -> Option<u32> {
    PORTS.with(|ports| {
        ports
            .values()
            .find_map(|p| (p.wake == wake).then_some(p.owner))
    })
}

fn enqueue_kind(
    port_id: u64,
    bytes: u32,
    key: u64,
    over: u64,
    error: u32,
    posted: bool,
) -> Option<(u32, u64)> {
    let (owner, wake) = queue_wake(port_id)?;
    if posted {
        drain_sockets(port_id);
    }
    if wps_cq_post(owner, port_id, bytes, key, over, error).error != 0 {
        return None;
    }
    let owner = PORTS.with(|ports| {
        if let Some(queue) = ports.get_mut(&port_id) {
            if posted {
                queue.posted = queue.posted.wrapping_add(1);
            } else if error != 0 {
                queue.io_err = queue.io_err.wrapping_add(1);
            } else if bytes == 0 {
                queue.io_zero = queue.io_zero.wrapping_add(1);
            } else {
                queue.io_ok = queue.io_ok.wrapping_add(1);
            }
            queue.last = (bytes, key, over, error);
            queue.queued = queue.queued.saturating_add(1);
            Some(queue.owner)
        } else {
            None
        }
    })?;
    Some((owner, wake))
}

pub(crate) fn enqueue(
    queue: u64,
    bytes: u32,
    key: u64,
    over: u64,
    error: u32,
) -> Option<(u32, u64)> {
    enqueue_kind(queue, bytes, key, over, error, false)
}

pub(crate) fn is_iocp_handle(handle: u64) -> bool {
    port_owner(handle).is_some()
}

pub(crate) fn close_iocp_handle(handle: u64) -> bool {
    let Some(q) = PORTS.with(|ports| ports.remove(&handle)) else {
        return false;
    };
    if q.sockets {
        derpl_bridge::iocp_destroy(handle);
    }
    wps_close(q.owner, handle);
    crate::win64_multiprocess::flush_pipe_completions(handle);
    port_events::signal(q.owner, q.wake);
    port_events::close(q.owner, q.wake);
    true
}

// Winsock reserves packet storage when the receive is issued.
fn drain_sockets(id: u64) {
    if PORTS.with(|ports| ports.get(&id).is_some_and(|q| q.sockets)) {
        while let Ok((pkt, _)) = derpl_bridge::iocp_dequeue(id) {
            if enqueue(id, pkt.bytes, pkt.key, pkt.over, pkt.error).is_none() {
                break;
            }
        }
    }
}

fn create_queue(file: u64, existing: u64, key: u64, threads: u32) -> Result<u64, u32> {
    let pid = rt::pid();
    let wake = if existing == 0 {
        let (_, w) = port_events::create();
        if w == 0 {
            return Err(8);
        }
        w
    } else {
        queue_wake(existing).ok_or(ERROR_INVALID_HANDLE)?.1
    };
    let r = wps_cq_create(pid, file, existing, key, threads);
    if r.error != 0 {
        if existing == 0 {
            port_events::close(pid, wake);
        }
        return Err(r.error);
    }
    let id = r.value;
    let socket = file != u64::MAX && crate::win64_winsock::is_socket(file);
    let bind = PORTS
        .with(|ports| {
            let q = ports.entry(id).or_insert_with(|| CompletionQueue {
                owner: pid,
                object: r.extra,
                sockets: false,
                wake,
                consumer: 0,
                delivered: 0,
                posted: 0,
                io_ok: 0,
                io_zero: 0,
                io_err: 0,
                queued: 0,
                last: (0, 0, 0, 0),
                keys: BTreeMap::new(),
            });
            if socket && !q.sockets {
                if derpl_bridge::iocp_create(id, wake) != 0 {
                    return Err(8u32);
                }
                q.sockets = true;
            }
            if file != u64::MAX {
                q.keys.insert((pid, file), key);
            }
            Ok(())
        })
        .and_then(|_| {
            if socket {
                crate::win64_winsock::bind_port(pid, file, id, key)
            } else {
                Ok(())
            }
        });
    if let Err(e) = bind {
        forget_association(pid, file);
        if existing == 0 {
            close_iocp_handle(id);
        }
        return Err(e);
    }
    Ok(id)
}

fn register_timer(handle: u64, manual: bool) -> bool {
    let mut timers = TIMER_OWNERS.lock();
    if !derpl_bridge::wtm_register(handle, manual) {
        return false;
    }
    timers.insert(
        handle,
        TimerOwner {
            event_pid: rt::pid(),
            ..Default::default()
        },
    );
    true
}

pub(crate) fn cleanup_timer_handle(handle: u64) {
    {
        let mut timers = TIMER_OWNERS.lock();
        let _ = derpl_bridge::wtm_forget(handle);
        timers.remove(&handle);
    }
    NAMED_EVENTS.lock().retain(|_, &mut h| h != handle);
}

#[allow(dead_code)]
pub(crate) fn poll_due_timers() -> Option<u64> {
    let now_ns = rt::now_ns();
    let mm_next = crate::win64_gui_compat::poll_due_mm_timers(now_ns);
    // Another thread may have observed the last one-shot expiry.
    if derpl_bridge::wtm_armed_count() == 0 && !TIMER_APCS_PENDING.load(Ordering::Acquire) {
        return mm_next;
    }
    loop {
        let mut batch = WtmDueBatch::default();
        let count = kernel(|_| {
            // Serialize the batch with rearm and cancellation so a previous
            // arm's guest pointer can never be routed to a new thread.
            let mut timers = TIMER_OWNERS.lock();
            derpl_bridge::wtm_poll_due(now_ns, &mut batch);
            let count = (batch.count as usize).min(batch.handles.len());
            for i in 0..count {
                let handle = batch.handles[i];
                if let Some(timer) = timers.get_mut(&handle) {
                    timer.signal(handle, batch.completions[i], batch.args[i]);
                }
            }
            count
        });
        let next_deadline = match (batch.has_next.then_some(batch.next_deadline_ns), mm_next) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        // A callback may change the next deadline. Take a fresh snapshot
        // at the same instant before letting the caller park.
        if count < batch.handles.len() && !deliver_timer_apcs() {
            return next_deadline;
        }
    }
}

struct WorkActiveGuard {
    id: u64,
}

impl Drop for WorkActiveGuard {
    fn drop(&mut self) {
        derpl_bridge::wtp_work_finish(self.id);
    }
}

struct PoolTimerActiveGuard {
    id: u64,
}

impl Drop for PoolTimerActiveGuard {
    fn drop(&mut self) {
        derpl_bridge::wtp_timer_finish(self.id);
    }
}

struct PoolWaitActiveGuard {
    id: u64,
}

impl Drop for PoolWaitActiveGuard {
    fn drop(&mut self) {
        derpl_bridge::wtp_wait_finish(self.id);
    }
}

fn drain_one_work_item(work: u64) -> bool {
    let job = kernel(|_| derpl_bridge::wtp_work_claim(work));
    if !job.found {
        return false;
    }
    let _guard = WorkActiveGuard { id: work };
    kernel(|teb| {
        callback(job.pfn, [0, job.ctx, work, 0], teb);
    });
    true
}

fn poll_pool_wait_once(wait: u64) -> bool {
    let _ = poll_due_timers();
    let probe = kernel(|_| derpl_bridge::wtp_wait_probe(wait));
    if !probe.armed || probe.handle == 0 {
        return false;
    }
    let result = rt::wait_single(probe.handle, 0);
    let now_ns = rt::now_ns();
    let ready = result == WAIT_OBJECT_0
        || (result == WAIT_TIMEOUT && probe.has_deadline && now_ns >= probe.deadline_ns);
    if !ready {
        return false;
    }
    let job = kernel(|_| derpl_bridge::wtp_wait_claim(wait, probe.generation));
    if !job.found {
        return false;
    }
    let _guard = PoolWaitActiveGuard { id: wait };
    kernel(|teb| {
        callback(job.pfn, [0, job.ctx, wait, u64::from(result)], teb);
    });
    true
}

win64_fn! {
    pub(crate) fn InitOnceBeginInitialize(once: u64, flags: u32, pending: u64, context: u64) -> u32 {
        if once == 0 || pending == 0 || (flags & (INIT_ONCE_CHECK_ONLY | INIT_ONCE_ASYNC)) == (INIT_ONCE_CHECK_ONLY | INIT_ONCE_ASYNC) {
            return fail(ERROR_INVALID_PARAMETER);
        }
        match begin_once(once, flags) {
            Ok(OnceState::Initialize) => { put(pending, 1i32); }
            Ok(OnceState::Complete(value)) => {
                put(pending, 0i32);
                put(context, value);
            }
            Err(code) => return fail(code),
        }
        1
    }

    pub(crate) fn InitOnceComplete(once: u64, flags: u32, context: u64) -> u32 {
        if once == 0
            || (context & 3) != 0
            || (flags & (INIT_ONCE_INIT_FAILED | INIT_ONCE_ASYNC)) == (INIT_ONCE_INIT_FAILED | INIT_ONCE_ASYNC)
        {
            return fail(ERROR_INVALID_PARAMETER);
        }
        match complete_once(once, flags, context) {
            Ok(()) => 1,
            Err(code) => fail(code),
        }
    }

    pub(crate) fn RtlRunOnceExecuteOnce(once: u64, init_fn: u64, param: u64, context: u64) -> u32 {
        if once == 0 || init_fn == 0 {
            return 0xc000000d;
        }
        match begin_once(once,0) {
            Ok(OnceState::Complete(value)) => { put(context, value); }
            Ok(OnceState::Initialize) => {
                if kernel(|teb| callback(init_fn, [once, param, context, 0], teb)) as u32 == 0 {
                    let _=complete_once(once,INIT_ONCE_INIT_FAILED,0);
                    return 0xc0000001;
                }
                let _=complete_once(once,0,get::<u64>(context).unwrap_or(0) & !3);
            }
            Err(_) => return 0xc000000d,
        }
        0
    }

    pub(crate) fn CreateSemaphoreExW(sec: u64, initial: i32, max: i32, name: u64, _flags: u32, _access: u32) -> u64 {
        rt::semaphore_w(sec, initial, max, name)
    }

    pub(crate) fn OpenEventA(_access: u32, _inherit: i32, name: u64) -> u64 {
        rt::open_sync(name, false, aluminos_win64::sync::SyncKind::Event)
    }

    pub(crate) fn OpenEventW(_access: u32, _inherit: i32, name: u64) -> u64 {
        rt::open_sync(name, true, aluminos_win64::sync::SyncKind::Event)
    }

    pub(crate) fn CreateWaitableTimerA(sec: u64, manual_reset: i32, name: u64) -> u64 {
        let is_manual = manual_reset != 0;
        let handle = rt::event(sec, 0, u32::from(is_manual));
        if handle != 0 {
            let registered = kernel(|_| {
                if !register_timer(handle, is_manual) {
                    return false;
                }
                if let Some(name) = ansi(name).filter(|s| !s.is_empty()) {
                    NAMED_EVENTS.lock().insert(name, handle);
                }
                true
            });
            if !registered {
                rt::close_sync_handle(handle);
                return u64::from(fail(8));
            }
        }
        handle
    }

    pub(crate) fn CreateWaitableTimerExW(sec: u64, name: u64, flags: u32, _access: u32) -> u64 {
        let is_manual = (flags & 1) != 0;
        let handle = rt::event(sec, 0, u32::from(is_manual));
        if handle != 0 {
            let registered = kernel(|_| {
                if !register_timer(handle, is_manual) {
                    return false;
                }
                if let Some(name) = crate::win64_extended::wide(name).filter(|s| !s.is_empty()) {
                    NAMED_EVENTS.lock().insert(name, handle);
                }
                true
            });
            if !registered {
                rt::close_sync_handle(handle);
                return u64::from(fail(8));
            }
        }
        handle
    }

    pub(crate) fn SetWaitableTimer(handle: u64, due_time: u64, period: i32, completion: u64, arg: u64, _resume: i32) -> u32 {
        let Some(raw_due) = get::<i64>(due_time) else {
            return fail(ERROR_INVALID_PARAMETER);
        };
        let now_ns = rt::now_ns();
        let now_ft = rt::clock();
        let armed = kernel(|_| {
            let mut timers = TIMER_OWNERS.lock();
            let timer = timers.get_mut(&handle).ok_or(ERROR_INVALID_HANDLE)?;
            let armed = derpl_bridge::wtm_arm(handle, now_ns, now_ft, raw_due, period, completion, arg);
            if armed.error != 0 {
                return Err(armed.error);
            }
            timer.rearm(rt::pid(), rt::full_tid());
            if armed.due_now && !timer.signal(handle, completion, arg) {
                return Err(ERROR_INVALID_HANDLE);
            }
            Ok(armed)
        });
        let armed = match armed {
            Ok(armed) => armed,
            Err(error) => return fail(error),
        };
        if !armed.due_now && !armed.manual_reset {
            // Clear any stale auto-reset signal when re-arming for a future deadline.
            let _ = rt::wait_single(handle, 0);
        }
        let _ = poll_due_timers();
        1
    }

    pub(crate) fn CreateIoCompletionPort(file_handle: u64, existing_port: u64, completion_key: u64, _max_threads: u32) -> u64 {
        kernel(|_|create_queue(file_handle,existing_port,completion_key,_max_threads)).unwrap_or_else(|e|fail(e) as u64)
    }

    pub(crate) fn PostQueuedCompletionStatus(queue: u64, bytes: u32, key: u64, overlapped: u64) -> u32 {
        let wake = kernel(|_| enqueue_kind(queue,bytes,key,overlapped,0,true));
        let Some((owner, wake)) = wake else { return fail(ERROR_INVALID_HANDLE) };
        port_events::signal(owner, wake);
        1
    }

    pub(crate) fn GetQueuedCompletionStatus(queue: u64, bytes_out: u64, key_out: u64, overlapped_out: u64, timeout_ms: u32) -> u32 {
        if bytes_out == 0 || key_out == 0 || overlapped_out == 0 {
            return fail(ERROR_INVALID_PARAMETER);
        }
        let deadline = rt::clock().saturating_add(u64::from(timeout_ms) * 10_000);
        let tid = rt::tid();
        loop {
            let _ = poll_due_timers();
            let next = kernel(|_| {
                let (owner, wake) = PORTS.with(|ports| ports.get(&queue).map(|p| (p.owner, p.wake)))?;
                drain_sockets(queue);
                let pkt = wps_cq_get(owner, queue, rt::full_tid(), 0, 0);
                if pkt.error==258 && pkt.extra==0{return Some((None,owner,wake,0))}
                PORTS.with(|ports|{
                    if let Some(q)=ports.get_mut(&queue){
                        q.consumer=tid;
                        q.delivered=q.delivered.wrapping_add(1);
                        q.queued=q.queued.saturating_sub(1);
                    }
                });
                crate::win64_multiprocess::flush_pipe_completions(queue);
                let baton=if wps_sync_state(owner,queue).value!=0{wake}else{0};
                Some((Some((pkt.flags,pkt.value,pkt.extra,pkt.error)),owner,wake,baton))
            });
            let Some((item, owner, wake, baton_wake)) = next else {
                put(overlapped_out, 0u64);
                return fail(ERROR_INVALID_HANDLE);
            };
            if baton_wake != 0 {
                // Pass the baton on auto-reset wake so other waiting consumers wake immediately.
                port_events::signal(owner, baton_wake);
            }
            if let Some((bytes, key, overlapped, error)) = item {
                put(bytes_out, bytes);
                put(key_out, key);
                put(overlapped_out, overlapped);
                return if error == 0 {1} else {fail(error)};
            }
            let chunk = if timeout_ms == u32::MAX {
                20
            } else {
                let remaining = deadline.saturating_sub(rt::clock());
                if timeout_ms == 0 || remaining == 0 {
                    put(overlapped_out, 0u64);
                    return fail(WAIT_TIMEOUT);
                }
                remaining.div_ceil(10_000).min(20) as u32
            };
            if rt::wait_single(wake, chunk) == u32::MAX {
                put(overlapped_out, 0u64);
                return fail(ERROR_INVALID_HANDLE);
            }
        }
    }

    pub(crate) fn QueueUserAPC(_func: u64, _thread: u64, _data: u64) -> u32 { 1 }

    pub(crate) fn CreateThreadpoolWork(pfn: u64, ctx: u64, _env: u64) -> u64 {
        if pfn == 0 {
            return fail(ERROR_INVALID_PARAMETER) as u64;
        }
        let id = kernel(|_| derpl_bridge::wtp_work_create(pfn, ctx));
        if id == 0 { fail(8) as u64 } else { id }
    }

    pub(crate) fn SubmitThreadpoolWork(work: u64) {
        if kernel(|_| derpl_bridge::wtp_work_submit(work)) {
            let _ = drain_one_work_item(work);
        }
    }

    pub(crate) fn CloseThreadpoolWork(work: u64) {
        kernel(|_| derpl_bridge::wtp_work_close(work));
    }

    pub(crate) fn CreateThreadpoolTimer(pfn: u64, ctx: u64, _env: u64) -> u64 {
        if pfn == 0 {
            return fail(ERROR_INVALID_PARAMETER) as u64;
        }
        let id = kernel(|_| derpl_bridge::wtp_timer_create(pfn, ctx));
        if id == 0 { fail(8) as u64 } else { id }
    }

    pub(crate) fn SetThreadpoolTimer(timer: u64, due: u64, period: u32, window: u32) {
        let raw_due = if due == 0 {
            None
        } else {
            let Some(val) = get::<i64>(due) else {
                return;
            };
            Some(val)
        };
        let now_ns = rt::now_ns();
        let now_ft = rt::clock();
        let fire = kernel(|_| {
            derpl_bridge::wtp_timer_set(
                timer,
                now_ns,
                now_ft,
                raw_due.is_some(),
                raw_due.unwrap_or(0),
                period,
                window,
            )
        });
        if fire.found {
            let _guard = PoolTimerActiveGuard { id: timer };
            kernel(|teb| {
                callback(fire.pfn, [0, fire.ctx, timer, 0], teb);
            });
        }
        let _ = poll_due_timers();
    }

    pub(crate) fn WaitForThreadpoolTimerCallbacks(timer: u64, cancel: i32) {
        if cancel != 0 {
            kernel(|_| derpl_bridge::wtp_timer_cancel(timer));
        } else {
            let now_ns = rt::now_ns();
            let fire = kernel(|_| derpl_bridge::wtp_timer_try_fire(timer, now_ns));
            if fire.found {
                let _guard = PoolTimerActiveGuard { id: timer };
                kernel(|teb| {
                    callback(fire.pfn, [0, fire.ctx, timer, 0], teb);
                });
            }
        }
        for _ in 0..500 {
            let active = kernel(|_| {
                let mut has_dl = false;
                let mut dl = 0u64;
                let mut act = 0u32;
                if derpl_bridge::wtp_timer_state(timer, &mut has_dl, &mut dl, &mut act) {
                    act
                } else {
                    0
                }
            });
            if active == 0 {
                break;
            }
            #[cfg(test)]
            break;
            #[cfg(not(test))]
            rt::sleep(1);
        }
    }

    pub(crate) fn CloseThreadpoolTimer(timer: u64) {
        kernel(|_| derpl_bridge::wtp_timer_close(timer));
    }

    pub(crate) fn CreateThreadpoolWait(pfn: u64, ctx: u64, _env: u64) -> u64 {
        if pfn == 0 {
            return fail(ERROR_INVALID_PARAMETER) as u64;
        }
        let id = kernel(|_| derpl_bridge::wtp_wait_create(pfn, ctx));
        if id == 0 { fail(8) as u64 } else { id }
    }

    pub(crate) fn SetThreadpoolWait(wait: u64, handle: u64, timeout: u64) {
        if handle == 0 {
            kernel(|_| {
                let _ = derpl_bridge::wtp_wait_set(wait, 0, false, 0, 0, 0);
            });
            return;
        }
        let (has_due, raw_due) = if timeout == 0 {
            (false, 0i64)
        } else {
            let Some(raw) = get::<i64>(timeout) else {
                return;
            };
            (true, raw)
        };
        let now_ns = rt::now_ns();
        let now_ft = rt::clock();
        let armed = kernel(|_| {
            derpl_bridge::wtp_wait_set(wait, handle, has_due, now_ns, now_ft, raw_due)
        });
        if armed {
            let _ = poll_pool_wait_once(wait);
        }
    }

    pub(crate) fn CloseThreadpoolWait(wait: u64) {
        kernel(|_| derpl_bridge::wtp_wait_close(wait));
    }
}

#[allow(dead_code)]
mod extra_api {
    use super::*;

    win64_fn! {
        pub(crate) fn CancelWaitableTimer(handle: u64) -> u32 {
            match kernel(|_| {
                let mut timers = TIMER_OWNERS.lock();
                let error = derpl_bridge::wtm_cancel(handle);
                if error == 0 && let Some(timer) = timers.get_mut(&handle) {
                    timer.pending = None;
                }
                error
            }) {
                0 => 1,
                code => fail(code),
            }
        }

        pub(crate) fn WaitForThreadpoolWorkCallbacks(work: u64, cancel: i32) {
            if cancel != 0 {
                kernel(|_| derpl_bridge::wtp_work_cancel_pending(work));
            } else {
                while drain_one_work_item(work) {}
            }
            for _ in 0..500 {
                let busy = kernel(|_| derpl_bridge::wtp_work_is_busy(work));
                if !busy {
                    break;
                }
                #[cfg(test)]
                break;
                #[cfg(not(test))]
                rt::sleep(1);
            }
        }

        pub(crate) fn IsThreadpoolTimerSet(timer: u64) -> u32 {
            u32::from(kernel(|_| derpl_bridge::wtp_timer_is_set(timer)))
        }

        pub(crate) fn WaitForThreadpoolWaitCallbacks(wait: u64, cancel: i32) {
            if cancel != 0 {
                kernel(|_| derpl_bridge::wtp_wait_cancel(wait));
            } else {
                let _ = poll_pool_wait_once(wait);
            }
            for _ in 0..500 {
                let active = kernel(|_| derpl_bridge::wtp_wait_is_busy(wait));
                if !active {
                    break;
                }
                #[cfg(test)]
                break;
                #[cfg(not(test))]
                rt::sleep(1);
            }
        }
    }
}

#[allow(unused_imports)]
pub(crate) use extra_api::{
    CancelWaitableTimer, IsThreadpoolTimerSet, WaitForThreadpoolWaitCallbacks,
    WaitForThreadpoolWorkCallbacks,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn once_retries_after_failure_and_preserves_completed_context() {
        wps_process_create(rt::pid(), 0, true);
        let mut once = 0u64;
        let mut pending = -1i32;
        let mut context = 0u64;
        let word = &raw mut once as u64;
        let out = &raw mut pending as u64;
        let ctx = &raw mut context as u64;
        assert_eq!(InitOnceBeginInitialize(word, 1, out, ctx), 0);
        assert_eq!(InitOnceBeginInitialize(word, 0, out, ctx), 1);
        assert_eq!((once, pending), (1, 1));
        assert_eq!(InitOnceBeginInitialize(word, 1, out, ctx), 0);
        assert_eq!(InitOnceComplete(word, 4, 0), 1);
        assert_eq!(once, 0);
        assert_eq!(InitOnceBeginInitialize(word, 0, out, ctx), 1);
        assert_eq!(InitOnceComplete(word, 0, 0x1234), 1);
        assert_eq!(once, 0x1236);
        for flags in [1, 0] {
            pending = -1;
            context = 0;
            assert_eq!(InitOnceBeginInitialize(word, flags, out, ctx), 1);
            assert_eq!((pending, context), (0, 0x1234));
        }
    }

    #[test]
    fn completion_port_dequeues_fifo_and_clears_overlapped_on_timeout() {
        wps_process_create(rt::pid(), 0, true);
        let queue = CreateIoCompletionPort(u64::MAX, 0, 0, 0);
        assert_ne!(queue, 0);
        assert_eq!(CreateIoCompletionPort(12, queue, 55, 0), queue);
        assert_eq!(association(rt::pid(), 12), Some((queue, 55)));
        assert_eq!(CreateIoCompletionPort(12, queue, 56, 0), 0);
        assert_eq!(association(rt::pid(), 12), Some((queue, 55)));
        let packets = [(12, 55, 80), (9, 22, 16)];
        for (bytes, key, overlapped) in packets {
            assert_eq!(PostQueuedCompletionStatus(queue, bytes, key, overlapped), 1);
        }
        let mut bytes = 0u32;
        let mut key = 0u64;
        let mut overlapped = 0u64;
        let b = &raw mut bytes as u64;
        let k = &raw mut key as u64;
        let o = &raw mut overlapped as u64;
        for packet in packets {
            assert_eq!(GetQueuedCompletionStatus(queue, b, k, o, 0), 1);
            assert_eq!((bytes, key, overlapped), packet);
        }
        assert_eq!(GetQueuedCompletionStatus(queue, b, k, o, 0), 0);
        assert_eq!(overlapped, 0);
        assert!(is_iocp_handle(queue));
        assert!(close_iocp_handle(queue));
        assert!(!is_iocp_handle(queue));
        assert!(!close_iocp_handle(queue));
    }

    #[test]
    fn threadpool_work_handle_is_tracked_until_closed() {
        let work = CreateThreadpoolWork(0x1000, 0x2000, 0);
        assert_ne!(work, 0);
        assert!(derpl_bridge::wtp_work_submit(work));
        let job = derpl_bridge::wtp_work_claim(work);
        assert!(job.found);
        assert_eq!((job.pfn, job.ctx), (0x1000, 0x2000));
        derpl_bridge::wtp_work_finish(work);
        CloseThreadpoolWork(work);
        assert!(!derpl_bridge::wtp_work_submit(work));
    }

    #[test]
    fn timer_due_time_math_handles_relative_absolute_and_periodic_rollover() {
        let now_ns = 1_000_000_000u64;
        let now_ft = 134_118_720_000_000_000u64;

        // Zero is immediately due.
        assert_eq!(
            derpl_bridge::wtm_compute_deadline_ns(now_ns, now_ft, 0),
            now_ns
        );
        // Negative values are relative 100ns intervals (-10_000 = 1ms = 1_000_000ns).
        assert_eq!(
            derpl_bridge::wtm_compute_deadline_ns(now_ns, now_ft, -10_000),
            now_ns + 1_000_000
        );
        assert_eq!(
            derpl_bridge::wtm_compute_deadline_ns(now_ns, now_ft, -250_000),
            now_ns + 25_000_000
        );
        // i64::MIN saturates safely without overflow.
        assert_eq!(
            derpl_bridge::wtm_compute_deadline_ns(now_ns, now_ft, i64::MIN),
            u64::MAX
        );

        // Positive values are absolute FILETIMEs.
        assert_eq!(
            derpl_bridge::wtm_compute_deadline_ns(now_ns, now_ft, (now_ft + 50_000) as i64),
            now_ns + 5_000_000
        );
        // Past FILETIME is immediately due.
        assert_eq!(
            derpl_bridge::wtm_compute_deadline_ns(now_ns, now_ft, (now_ft - 50_000) as i64),
            now_ns
        );

        // Periodic advancement advances past current time even when multiple periods elapsed.
        assert_eq!(derpl_bridge::wtm_advance_periodic(1_000, 1_000, 500), 1_500);
        assert_eq!(derpl_bridge::wtm_advance_periodic(1_000, 2_200, 500), 2_500);
        assert_eq!(derpl_bridge::wtm_advance_periodic(3_000, 2_200, 500), 3_000);
        assert_eq!(derpl_bridge::wtm_advance_periodic(1_000, 2_200, 0), 0);
    }

    #[test]
    fn timer_apc_preserves_context_and_only_runs_on_the_arming_thread() {
        let mut timer = TimerOwner::default();
        timer.rearm(7, 42);
        let arg = 0x1234_5678_90ab_cdef;
        let time = 0x01dc_1234_89ab_cdef;
        assert!(!timer.queue_apc(0, arg, time));
        assert!(timer.queue_apc(0x1000, arg, time));
        assert!(!timer.queue_apc(0x1000, arg, time + 1));
        assert!(timer.take_apc(8, 42, 1).is_none());
        assert!(timer.take_apc(7, 43, 1).is_none());
        assert!(timer.take_apc(7, 42, 0).is_none());
        let apc = timer.take_apc(7, 42, 1).unwrap();
        assert_eq!(apc.routine, 0x1000);
        assert_eq!(apc.args, [arg, 0x89ab_cdef, 0x01dc_1234]);
        assert!(timer.take_apc(7, 42, 1).is_none());
        assert!(timer.queue_apc(0x1000, arg, time + 2));
        timer.rearm(7, 43);
        assert!(timer.take_apc(7, 43, 1).is_none());
    }

    #[test]
    fn waitable_timer_schedules_fires_repeats_and_cancels() {
        derpl_bridge::wtm_reset_all();
        let h_oneshot = 0x5001u64;
        let h_periodic = 0x5002u64;
        assert!(derpl_bridge::wtm_register(h_oneshot, true));
        assert!(derpl_bridge::wtm_register(h_periodic, false));

        let t0 = 10_000_000u64;
        let ft0 = 134_118_720_000_000_000u64;
        // Negative period is rejected.
        assert_eq!(
            derpl_bridge::wtm_arm(h_oneshot, t0, ft0, -10_000, -1, 0, 0).error,
            ERROR_INVALID_PARAMETER
        );
        // Arm one-shot for +10ms and periodic for +5ms every 5ms.
        let r1 = derpl_bridge::wtm_arm(h_oneshot, t0, ft0, -100_000, 0, 0, 0);
        assert_eq!(r1.error, 0);
        assert!(!r1.due_now && r1.manual_reset);
        let r2 = derpl_bridge::wtm_arm(h_periodic, t0, ft0, -50_000, 5, 0, 0);
        assert_eq!(r2.error, 0);
        assert!(!r2.due_now && !r2.manual_reset);

        let mut batch = WtmDueBatch {
            count: 0,
            has_next: false,
            next_deadline_ns: 0,
            handles: [0; 32],
            completions: [0; 32],
            args: [0; 32],
        };
        // Before 5ms: neither due, earliest deadline is +5ms.
        derpl_bridge::wtm_poll_due(t0 + 4_000_000, &mut batch);
        assert_eq!(batch.count, 0);
        assert!(batch.has_next && batch.next_deadline_ns == t0 + 5_000_000);

        // At +5ms: periodic fires and rolls over to +10ms.
        derpl_bridge::wtm_poll_due(t0 + 5_000_000, &mut batch);
        assert_eq!(&batch.handles[..batch.count as usize], &[h_periodic]);
        assert!(batch.has_next && batch.next_deadline_ns == t0 + 10_000_000);

        // At +10ms: both fire; one-shot disarms, periodic rolls to +15ms.
        derpl_bridge::wtm_poll_due(t0 + 10_000_000, &mut batch);
        assert_eq!(
            &batch.handles[..batch.count as usize],
            &[h_oneshot, h_periodic]
        );
        assert!(batch.has_next && batch.next_deadline_ns == t0 + 15_000_000);

        assert_eq!(CancelWaitableTimer(h_periodic), 1);
        assert_eq!(derpl_bridge::wtm_armed_count(), 0);
        assert_eq!(CancelWaitableTimer(0x9999), 0);
        cleanup_timer_handle(h_periodic);
        assert_eq!(CancelWaitableTimer(h_periodic), 0);
    }

    #[test]
    fn threadpool_timer_tracks_armed_state_disarm_and_deferred_close() {
        let timer = CreateThreadpoolTimer(0x3000, 0x4000, 0);
        assert_ne!(timer, 0);
        assert_eq!(IsThreadpoolTimerSet(timer), 0);

        // Arm for a future deadline (10 seconds from now): stays set and does not fire yet.
        let future_due: i64 = -100_000_000;
        SetThreadpoolTimer(timer, &raw const future_due as u64, 50, 0);
        assert_eq!(IsThreadpoolTimerSet(timer), 1);

        // Disarm with NULL due pointer.
        SetThreadpoolTimer(timer, 0, 0, 0);
        assert_eq!(IsThreadpoolTimerSet(timer), 0);

        // Re-arm and cancel via WaitForThreadpoolTimerCallbacks(timer, TRUE).
        SetThreadpoolTimer(timer, &raw const future_due as u64, 0, 0);
        assert_eq!(IsThreadpoolTimerSet(timer), 1);
        WaitForThreadpoolTimerCallbacks(timer, 1);
        assert_eq!(IsThreadpoolTimerSet(timer), 0);

        // Simulate an active callback during CloseThreadpoolTimer: deferred until guard drops.
        let job = derpl_bridge::wtp_timer_set(timer, 100, 100, true, 0, 0, 0);
        assert!(job.found);
        CloseThreadpoolTimer(timer);
        let mut has_dl = false;
        let mut dl = 0u64;
        let mut active = 0u32;
        assert!(derpl_bridge::wtp_timer_state(
            timer,
            &mut has_dl,
            &mut dl,
            &mut active
        ));
        assert_eq!(active, 1);
        drop(PoolTimerActiveGuard { id: timer });
        assert!(!derpl_bridge::wtp_timer_state(
            timer,
            &mut has_dl,
            &mut dl,
            &mut active
        ));
    }

    #[test]
    fn threadpool_work_and_wait_handle_cancel_disarm_and_deferred_close() {
        let work = CreateThreadpoolWork(0x1111, 0x2222, 0);
        assert_ne!(work, 0);
        assert!(derpl_bridge::wtp_work_submit(work));
        assert!(derpl_bridge::wtp_work_submit(work));
        assert!(derpl_bridge::wtp_work_claim(work).found);
        // Cancel pending clears queued count without removing while active.
        WaitForThreadpoolWorkCallbacks(work, 1);
        CloseThreadpoolWork(work);
        assert!(derpl_bridge::wtp_work_is_busy(work));
        drop(WorkActiveGuard { id: work });
        assert!(!derpl_bridge::wtp_work_is_busy(work));

        // ThreadpoolWait: arm then disarm with handle == 0, and deferred close on active guard.
        let wait = CreateThreadpoolWait(0x5555, 0x6666, 0);
        assert_ne!(wait, 0);
        assert!(derpl_bridge::wtp_wait_set(wait, 0x7777, false, 0, 0, 0));
        SetThreadpoolWait(wait, 0, 0);
        let probe = derpl_bridge::wtp_wait_probe(wait);
        assert!(!probe.armed && probe.handle == 0);
        assert!(derpl_bridge::wtp_wait_set(wait, 0x7777, false, 0, 0, 0));
        let armed = derpl_bridge::wtp_wait_probe(wait);
        assert!(derpl_bridge::wtp_wait_claim(wait, armed.generation).found);
        CloseThreadpoolWait(wait);
        assert!(derpl_bridge::wtp_wait_is_busy(wait));
        drop(PoolWaitActiveGuard { id: wait });
        assert!(!derpl_bridge::wtp_wait_is_busy(wait));

        // Active guards survive prior eviction (e.g. reset_process_state()) without panicking.
        let orphan = CreateThreadpoolWork(0x8888, 0, 0);
        let guard = WorkActiveGuard { id: orphan };
        derpl_bridge::wtm_reset_all();
        drop(guard);
    }

    #[test]
    fn init_once_rejects_invalid_flag_combinations_and_supports_async() {
        wps_process_create(rt::pid(), 0, true);
        let mut once = 0u64;
        let mut pending = -1i32;
        let mut context = 0u64;
        let word = &raw mut once as u64;
        let out = &raw mut pending as u64;
        let ctx = &raw mut context as u64;

        // CHECK_ONLY | ASYNC is invalid.
        assert_eq!(
            InitOnceBeginInitialize(word, INIT_ONCE_CHECK_ONLY | INIT_ONCE_ASYNC, out, ctx),
            0
        );
        // INIT_FAILED | ASYNC is invalid.
        assert_eq!(
            InitOnceComplete(word, INIT_ONCE_INIT_FAILED | INIT_ONCE_ASYNC, 0),
            0
        );
        // Async mode lets two callers begin initializing concurrently; first completion wins.
        assert_eq!(InitOnceBeginInitialize(word, INIT_ONCE_ASYNC, out, ctx), 1);
        assert_eq!(pending, 1);
        pending = -1;
        assert_eq!(InitOnceBeginInitialize(word, INIT_ONCE_ASYNC, out, ctx), 1);
        assert_eq!(pending, 1);
        assert_eq!(InitOnceComplete(word, INIT_ONCE_ASYNC, 0x4400), 1);
        assert_eq!(InitOnceComplete(word, INIT_ONCE_ASYNC, 0x8800), 0);
        assert_eq!(
            InitOnceBeginInitialize(word, INIT_ONCE_CHECK_ONLY, out, ctx),
            1
        );
        assert_eq!((pending, context), (0, 0x4400));
    }
}
