#![forbid(unsafe_code)]
#![allow(non_snake_case)]

use crate::arch::win64::win64_fn;
use crate::derpl_bridge::{self, IocpPacket};
use crate::local_lock::LocalLock;
use crate::win64_extended::{ansi, callback, fail, get, kernel, put};
use crate::win64_runtime::cp2077 as rt;
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use spin::Mutex;

const ERROR_INVALID_HANDLE: u32 = 6;
const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_NOT_FOUND: u32 = 1168;

const INIT_ONCE_CHECK_ONLY: u32 = 0x0000_0001;
const INIT_ONCE_ASYNC: u32 = 0x0000_0002;
const INIT_ONCE_INIT_FAILED: u32 = 0x0000_0004;

const WAIT_OBJECT_0: u32 = 0;
const WAIT_TIMEOUT: u32 = 258;

#[derive(Clone, Debug, PartialEq, Eq)]
struct WaitableTimer {
    manual_reset: bool,
    armed: bool,
    deadline_ns: u64,
    period_ns: u64,
    completion: u64,
    arg: u64,
    generation: u64,
}

static ONCE_LOCK: Mutex<()> = Mutex::new(());
pub(crate) static NAMED_EVENTS: Mutex<BTreeMap<String, u64>> = Mutex::new(BTreeMap::new());
static TIMERS: Mutex<BTreeMap<u64, WaitableTimer>> = Mutex::new(BTreeMap::new());
static ARMED_TIMERS: AtomicUsize = AtomicUsize::new(0);

fn sync_armed_timers(timers: &BTreeMap<u64, WaitableTimer>) {
    ARMED_TIMERS.store(timers.values().filter(|t| t.armed).count(), Ordering::Release);
}

pub(crate) fn reset_process_state() {
    NAMED_EVENTS.lock().clear();
    TIMERS.lock().clear();
    ARMED_TIMERS.store(0, Ordering::Release);
    let ids: Vec<u64> = PORTS.with(|ports| {
        let keys: Vec<u64> = ports.keys().copied().collect();
        ports.clear();
        keys
    });
    for id in ids {
        drain_and_destroy_derpl_port(id);
    }
    WORK.lock().clear();
    POOL_TIMERS.lock().clear();
    WAITS.lock().clear();
}

enum OnceState {
    Initialize,
    Complete(u64),
    Busy,
}

fn begin_once(once: u64, check_only: bool, async_mode: bool) -> Result<OnceState, u32> {
    loop {
        let state = kernel(|_| {
            let _guard = ONCE_LOCK.lock();
            let raw = get::<u64>(once).ok_or(ERROR_INVALID_PARAMETER)?;
            match raw & 3 {
                2 => Ok(OnceState::Complete(raw & !3)),
                _ if check_only => Err(ERROR_NOT_FOUND),
                0 => {
                    put(once, 1u64);
                    Ok(OnceState::Initialize)
                }
                1 if async_mode => Ok(OnceState::Initialize),
                1 => Ok(OnceState::Busy),
                _ => Err(ERROR_INVALID_PARAMETER),
            }
        })?;
        match state {
            OnceState::Busy => rt::sleep(1),
            _ => return Ok(state),
        }
    }
}

fn finish_once(once: u64, raw: u64) {
    kernel(|_| {
        let _guard = ONCE_LOCK.lock();
        put(once, raw);
    });
}

fn complete_once(once: u64, flags: u32, context: u64) -> Result<(), u32> {
    kernel(|_| {
        let _guard = ONCE_LOCK.lock();
        let raw = get::<u64>(once).ok_or(ERROR_INVALID_PARAMETER)?;
        if (flags & INIT_ONCE_INIT_FAILED) != 0 {
            if (raw & 3) != 1 {
                return Err(ERROR_INVALID_PARAMETER);
            }
            put(once, 0u64);
            return Ok(());
        }
        if (raw & 3) == 2 {
            return Err(ERROR_INVALID_PARAMETER);
        }
        put(once, context | 2);
        Ok(())
    })
}

struct Port {
    consumer: u32,
    delivered: u64,
    posted: u64,
    io_ok: u64,
    io_zero: u64,
    io_err: u64,
    queued: usize,
    last: (u32, u64, u64, u32),
    wake: u64,
    keys: BTreeMap<(u32,u64), u64>,
}

static NEXT_PORT: AtomicU64 = AtomicU64::new(0x4100_0000);
static PORTS: LocalLock<BTreeMap<u64, Port>> = LocalLock::new(BTreeMap::new());
static IOCP_DROPPED: AtomicUsize = AtomicUsize::new(0);

fn drain_and_destroy_derpl_port(id: u64) {
    for _ in 0..512 {
        if derpl_bridge::iocp_dequeue(id).is_err() {
            break;
        }
    }
    let _ = derpl_bridge::iocp_destroy(id);
}

// Host unit tests have no active guest process to own the runtime event handles.
#[cfg(test)]
mod port_events {
    use aluminos_win64::sync::NtSyncEngine;
    use spin::Mutex;

    static ENGINE: Mutex<Option<NtSyncEngine>> = Mutex::new(None);

    pub(super) fn create() -> u64 {
        ENGINE
            .lock()
            .get_or_insert_with(NtSyncEngine::new)
            .create_event(false, false)
            .unwrap_or(0)
    }

    pub(super) fn signal(wake: u64) -> bool {
        ENGINE
            .lock()
            .as_mut()
            .is_some_and(|engine| engine.set_event(wake).is_ok())
    }

    pub(super) fn close(wake: u64) {
        if let Some(engine) = ENGINE.lock().as_mut() {
            let _ = engine.close_handle(wake);
        }
    }
}

#[cfg(not(test))]
mod port_events {
    use super::rt;

    pub(super) fn create() -> u64 {
        rt::event(0, 0, 0)
    }
    pub(super) fn signal(wake: u64) -> bool {
        rt::set_event(wake)
    }
    pub(super) fn close(wake: u64) {
        rt::close_sync_handle(wake);
    }
}

pub(crate) fn describe_ports(out: &mut impl core::fmt::Write) {
    let _ = PORTS.try_with(|ports| {
        for (id, port) in ports.iter().rev().filter(|(_, port)| !port.keys.is_empty()).take(32) {
            let (lb, lk, lo, le) = port.last;
            let _ = write!(
                out,
                "win64-port h={id:#x} wake={:#x} delivered={} posted={} io_ok={} io_zero={} io_err={} last=({lb},{lk:#x},{lo:#x},{le}) queued={} consumer={} files=",
                port.wake, port.delivered, port.posted, port.io_ok, port.io_zero, port.io_err, port.queued, port.consumer
            );
            for (pid, handle) in port.keys.keys().take(12) {
                let _ = write!(out, "{pid}/{handle:#x},");
            }
            let _ = writeln!(out);
        }
    });
}

pub(crate) fn association(pid:u32,handle: u64) -> Option<(u64,u64)> {
    PORTS.with(|ports| ports.iter().find_map(|(&id,port)|port.keys.get(&(pid,handle)).map(|&key|(id,key))))
}

pub(crate) fn forget_association(pid:u32,handle: u64) {
    PORTS.with(|ports| {
        for port in ports.values_mut() {port.keys.remove(&(pid,handle));}
    });
}

fn enqueue_kind(port_id: u64, bytes: u32, key: u64, over: u64, error: u32, posted: bool) -> Option<u64> {
    let wake = match derpl_bridge::iocp_post(
        port_id,
        IocpPacket {
            key,
            over,
            bytes,
            error,
        },
    ) {
        Ok(w) => w,
        Err(10055) => {
            let count = IOCP_DROPPED.fetch_add(1, Ordering::Relaxed) + 1;
            if count <= 8 {
                crate::boot_journal::record_reason(format_args!(
                    "win64: derpl iocp queue full port={port_id:#x} dropped={count}"
                ));
            }
            return None;
        }
        Err(_) => return None,
    };
    PORTS.with(|ports| {
        if let Some(port) = ports.get_mut(&port_id) {
            if posted {
                port.posted = port.posted.wrapping_add(1);
            } else if error != 0 {
                port.io_err = port.io_err.wrapping_add(1);
            } else if bytes == 0 {
                port.io_zero = port.io_zero.wrapping_add(1);
            } else {
                port.io_ok = port.io_ok.wrapping_add(1);
            }
            port.last = (bytes, key, over, error);
            port.queued = port.queued.saturating_add(1);
        }
    });
    Some(wake)
}

pub(crate) fn enqueue(port: u64, bytes: u32, key: u64, over: u64, error: u32) -> Option<u64> {
    enqueue_kind(port, bytes, key, over, error, false)
}

pub(crate) fn is_iocp_handle(handle: u64) -> bool {
    PORTS.with(|ports| ports.contains_key(&handle))
}

pub(crate) fn close_iocp_handle(handle: u64) -> bool {
    let removed = PORTS.with(|ports| ports.remove(&handle));
    if let Some(port) = removed {
        drain_and_destroy_derpl_port(handle);
        crate::win64_multiprocess::flush_pipe_completions(handle);
        port_events::signal(port.wake);
        port_events::close(port.wake);
        true
    } else {
        false
    }
}

pub(crate) fn cleanup_timer_handle(handle: u64) {
    let mut timers = TIMERS.lock();
    if timers.remove(&handle).is_some() {
        sync_armed_timers(&timers);
    }
    drop(timers);
    NAMED_EVENTS.lock().retain(|_, &mut h| h != handle);
}

fn compute_timer_deadline_ns(now_ns: u64, now_filetime: u64, due_time: i64) -> u64 {
    if due_time < 0 {
        now_ns.saturating_add(due_time.unsigned_abs().saturating_mul(100))
    } else if due_time == 0 {
        now_ns
    } else {
        let delta_ticks = (due_time as u64).saturating_sub(now_filetime);
        now_ns.saturating_add(delta_ticks.saturating_mul(100))
    }
}

fn advance_periodic_deadline(deadline_ns: u64, now_ns: u64, period_ns: u64) -> u64 {
    if period_ns == 0 {
        return 0;
    }
    if deadline_ns > now_ns {
        return deadline_ns;
    }
    let steps = (now_ns - deadline_ns) / period_ns + 1;
    deadline_ns.saturating_add(steps.saturating_mul(period_ns))
}

fn arm_waitable_timer_at(
    timers: &mut BTreeMap<u64, WaitableTimer>,
    handle: u64,
    now_ns: u64,
    now_filetime: u64,
    raw_due: i64,
    period_ms: i32,
    completion: u64,
    arg: u64,
) -> Result<(bool, bool, u64), u32> {
    if period_ms < 0 {
        return Err(ERROR_INVALID_PARAMETER);
    }
    let Some(timer) = timers.get_mut(&handle) else {
        return Err(ERROR_INVALID_HANDLE);
    };
    let deadline_ns = compute_timer_deadline_ns(now_ns, now_filetime, raw_due);
    let period_ns = (period_ms as u64).saturating_mul(1_000_000);
    timer.generation = timer.generation.wrapping_add(1);
    let generation = timer.generation;
    timer.deadline_ns = deadline_ns;
    timer.period_ns = period_ns;
    timer.completion = completion;
    timer.arg = arg;
    timer.armed = true;
    let due_now = deadline_ns <= now_ns;
    if due_now {
        if period_ns > 0 {
            timer.deadline_ns = advance_periodic_deadline(deadline_ns, now_ns, period_ns);
        } else {
            timer.armed = false;
        }
    }
    Ok((due_now, timer.manual_reset, generation))
}

fn collect_due_timers_at(timers: &mut BTreeMap<u64, WaitableTimer>, now_ns: u64) -> (Vec<u64>, Option<u64>) {
    let mut due = Vec::new();
    let mut next_deadline: Option<u64> = None;
    for (&handle, timer) in timers.iter_mut() {
        if !timer.armed {
            continue;
        }
        if timer.deadline_ns <= now_ns {
            due.push(handle);
            if timer.period_ns > 0 {
                timer.deadline_ns =
                    advance_periodic_deadline(timer.deadline_ns, now_ns, timer.period_ns);
                next_deadline = Some(match next_deadline {
                    Some(prev) => prev.min(timer.deadline_ns),
                    None => timer.deadline_ns,
                });
            } else {
                timer.armed = false;
            }
        } else {
            next_deadline = Some(match next_deadline {
                Some(prev) => prev.min(timer.deadline_ns),
                None => timer.deadline_ns,
            });
        }
    }
    (due, next_deadline)
}

#[allow(dead_code)]
pub(crate) fn poll_due_timers() -> Option<u64> {
    if ARMED_TIMERS.load(Ordering::Acquire) == 0 {
        return None;
    }
    let now_ns = rt::now_ns();
    let (due, next_deadline) = kernel(|_| {
        let mut timers = TIMERS.lock();
        let res = collect_due_timers_at(&mut timers, now_ns);
        sync_armed_timers(&timers);
        res
    });
    for handle in due {
        let _ = rt::set_event(handle);
    }
    next_deadline
}

struct PoolWork {
    pfn: u64,
    ctx: u64,
    pending: u32,
    active: u32,
    closing: bool,
}

struct PoolTimer {
    pfn: u64,
    ctx: u64,
    armed: bool,
    deadline_ns: u64,
    period_ns: u64,
    window_ms: u32,
    active: u32,
    closing: bool,
    generation: u64,
}

struct PoolWait {
    pfn: u64,
    ctx: u64,
    handle: u64,
    armed: bool,
    deadline_ns: Option<u64>,
    active: u32,
    closing: bool,
    generation: u64,
}

static NEXT_POOL: AtomicU64 = AtomicU64::new(0x4200_0000);
static WORK: Mutex<BTreeMap<u64, PoolWork>> = Mutex::new(BTreeMap::new());
static POOL_TIMERS: Mutex<BTreeMap<u64, PoolTimer>> = Mutex::new(BTreeMap::new());
static WAITS: Mutex<BTreeMap<u64, PoolWait>> = Mutex::new(BTreeMap::new());

struct WorkActiveGuard {
    id: u64,
}

impl Drop for WorkActiveGuard {
    fn drop(&mut self) {
        let mut table = WORK.lock();
        if let Some(entry) = table.get_mut(&self.id) {
            entry.active = entry.active.saturating_sub(1);
            if entry.closing && entry.active == 0 && entry.pending == 0 {
                table.remove(&self.id);
            }
        }
    }
}

struct PoolTimerActiveGuard {
    id: u64,
}

impl Drop for PoolTimerActiveGuard {
    fn drop(&mut self) {
        let mut table = POOL_TIMERS.lock();
        if let Some(entry) = table.get_mut(&self.id) {
            entry.active = entry.active.saturating_sub(1);
            if entry.closing && entry.active == 0 {
                table.remove(&self.id);
            }
        }
    }
}

struct PoolWaitActiveGuard {
    id: u64,
}

impl Drop for PoolWaitActiveGuard {
    fn drop(&mut self) {
        let mut table = WAITS.lock();
        if let Some(entry) = table.get_mut(&self.id) {
            entry.active = entry.active.saturating_sub(1);
            if entry.closing && entry.active == 0 {
                table.remove(&self.id);
            }
        }
    }
}

fn drain_one_work_item(work: u64) -> bool {
    let job = kernel(|_| {
        let mut table = WORK.lock();
        let entry = table.get_mut(&work)?;
        if entry.pending == 0 {
            return None;
        }
        entry.pending -= 1;
        entry.active = entry.active.saturating_add(1);
        Some((entry.pfn, entry.ctx))
    });
    let Some((pfn, ctx)) = job else {
        return false;
    };
    let _guard = WorkActiveGuard { id: work };
    kernel(|teb| {
        callback(pfn, [0, ctx, work, 0], teb);
    });
    true
}

fn arm_pool_timer_at(
    timers: &mut BTreeMap<u64, PoolTimer>,
    timer: u64,
    now_ns: u64,
    now_filetime: u64,
    raw_due: Option<i64>,
    period_ms: u32,
    window_ms: u32,
) -> Option<(u64, u64)> {
    let entry = timers.get_mut(&timer)?;
    if entry.closing {
        return None;
    }
    entry.generation = entry.generation.wrapping_add(1);
    let Some(due) = raw_due else {
        entry.armed = false;
        entry.deadline_ns = 0;
        entry.period_ns = 0;
        entry.window_ms = 0;
        return None;
    };
    let deadline_ns = compute_timer_deadline_ns(now_ns, now_filetime, due);
    let period_ns = u64::from(period_ms).saturating_mul(1_000_000);
    entry.deadline_ns = deadline_ns;
    entry.period_ns = period_ns;
    entry.window_ms = window_ms;
    entry.armed = true;
    if deadline_ns <= now_ns {
        if period_ns > 0 {
            entry.deadline_ns = advance_periodic_deadline(deadline_ns, now_ns, period_ns);
        } else {
            entry.armed = false;
        }
        entry.active = entry.active.saturating_add(1);
        Some((entry.pfn, entry.ctx))
    } else {
        None
    }
}

fn try_fire_due_pool_timer_at(
    timers: &mut BTreeMap<u64, PoolTimer>,
    timer: u64,
    now_ns: u64,
) -> Option<(u64, u64)> {
    let entry = timers.get_mut(&timer)?;
    if entry.closing || !entry.armed || entry.deadline_ns > now_ns {
        return None;
    }
    if entry.period_ns > 0 {
        entry.deadline_ns = advance_periodic_deadline(entry.deadline_ns, now_ns, entry.period_ns);
    } else {
        entry.armed = false;
    }
    entry.active = entry.active.saturating_add(1);
    Some((entry.pfn, entry.ctx))
}

fn poll_pool_wait_once(wait: u64) -> bool {
    let _ = poll_due_timers();
    let probe = kernel(|_| {
        let table = WAITS.lock();
        let entry = table.get(&wait)?;
        if entry.closing || !entry.armed || entry.handle == 0 {
            return None;
        }
        Some((entry.handle, entry.deadline_ns, entry.generation))
    });
    let Some((handle, deadline_ns, generation)) = probe else {
        return false;
    };
    let result = rt::wait_single(handle, 0);
    let now_ns = rt::now_ns();
    let ready = result == WAIT_OBJECT_0
        || (result == WAIT_TIMEOUT && deadline_ns.is_some_and(|d| now_ns >= d));
    if !ready {
        return false;
    }
    let job = kernel(|_| {
        let mut table = WAITS.lock();
        let entry = table.get_mut(&wait)?;
        if entry.closing || !entry.armed || entry.generation != generation {
            return None;
        }
        entry.armed = false;
        entry.active = entry.active.saturating_add(1);
        Some((entry.pfn, entry.ctx))
    });
    let Some((pfn, ctx)) = job else {
        return false;
    };
    let _guard = PoolWaitActiveGuard { id: wait };
    kernel(|teb| {
        callback(pfn, [0, ctx, wait, u64::from(result)], teb);
    });
    true
}

win64_fn! {
    pub(crate) fn InitOnceBeginInitialize(once: u64, flags: u32, pending: u64, context: u64) -> u32 {
        if once == 0 || pending == 0 || (flags & (INIT_ONCE_CHECK_ONLY | INIT_ONCE_ASYNC)) == (INIT_ONCE_CHECK_ONLY | INIT_ONCE_ASYNC) {
            return fail(ERROR_INVALID_PARAMETER);
        }
        match begin_once(once, (flags & INIT_ONCE_CHECK_ONLY) != 0, (flags & INIT_ONCE_ASYNC) != 0) {
            Ok(OnceState::Initialize) => { put(pending, 1i32); }
            Ok(OnceState::Complete(value)) => {
                put(pending, 0i32);
                put(context, value);
            }
            Ok(OnceState::Busy) => unreachable!(),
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
        match begin_once(once, false, false) {
            Ok(OnceState::Complete(value)) => { put(context, value); }
            Ok(OnceState::Initialize) => {
                if kernel(|teb| callback(init_fn, [once, param, context, 0], teb)) as u32 == 0 {
                    finish_once(once, 0);
                    return 0xc0000001;
                }
                finish_once(once, (get::<u64>(context).unwrap_or(0) & !3) | 2);
            }
            Ok(OnceState::Busy) => unreachable!(),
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
            kernel(|_| {
                TIMERS.lock().insert(
                    handle,
                    WaitableTimer {
                        manual_reset: is_manual,
                        armed: false,
                        deadline_ns: 0,
                        period_ns: 0,
                        completion: 0,
                        arg: 0,
                        generation: 0,
                    },
                );
                if let Some(name) = ansi(name).filter(|s| !s.is_empty()) {
                    NAMED_EVENTS.lock().insert(name, handle);
                }
            });
        }
        handle
    }

    pub(crate) fn CreateWaitableTimerExW(sec: u64, name: u64, flags: u32, _access: u32) -> u64 {
        let is_manual = (flags & 1) != 0;
        let handle = rt::event(sec, 0, u32::from(is_manual));
        if handle != 0 {
            kernel(|_| {
                TIMERS.lock().insert(
                    handle,
                    WaitableTimer {
                        manual_reset: is_manual,
                        armed: false,
                        deadline_ns: 0,
                        period_ns: 0,
                        completion: 0,
                        arg: 0,
                        generation: 0,
                    },
                );
                if let Some(name) = crate::win64_extended::wide(name).filter(|s| !s.is_empty()) {
                    NAMED_EVENTS.lock().insert(name, handle);
                }
            });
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
            let mut timers = TIMERS.lock();
            let res = arm_waitable_timer_at(
                &mut timers,
                handle,
                now_ns,
                now_ft,
                raw_due,
                period,
                completion,
                arg,
            );
            sync_armed_timers(&timers);
            res
        });
        let (due_now, manual_reset, _gen) = match armed {
            Ok(state) => state,
            Err(code) => return fail(code),
        };
        if due_now {
            if !rt::set_event(handle) {
                return fail(ERROR_INVALID_HANDLE);
            }
            if completion != 0 {
                let time = rt::clock();
                kernel(|teb| callback(completion, [arg, time & 0xffff_ffff, time >> 32, 0], teb));
            }
        } else if !manual_reset {
            // Clear any stale auto-reset signal when re-arming for a future deadline.
            let _ = rt::wait_single(handle, 0);
        }
        let _ = poll_due_timers();
        1
    }

    pub(crate) fn CreateIoCompletionPort(file_handle: u64, existing_port: u64, completion_key: u64, _max_threads: u32) -> u64 {
        let id = if existing_port == 0 {
            let wake = port_events::create();
            if wake == 0 {
                return fail(8) as u64;
            }
            let created = kernel(|_| {
                let id = NEXT_PORT.fetch_add(1, Ordering::Relaxed);
                if derpl_bridge::iocp_create(id, wake) != 0 {
                    return None;
                }
                PORTS.with(|ports| {
                    ports.insert(id, Port {
                        consumer: 0, delivered: 0, posted: 0, io_ok: 0, io_zero: 0, io_err: 0,
                        queued: 0, last: (0, 0, 0, 0), wake, keys: BTreeMap::new(),
                    });
                });
                Some(id)
            });
            let Some(id) = created else {
                port_events::close(wake);
                return fail(1450) as u64; // ERROR_NO_SYSTEM_RESOURCES
            };
            id
        } else {
            existing_port
        };
        let found = kernel(|_| {
            let pid = rt::pid();
            if file_handle != u64::MAX && crate::win64_winsock::is_socket(file_handle) {
                let exists = PORTS.with(|ports| ports.contains_key(&id));
                return exists && crate::win64_winsock::bind_port(pid, file_handle, id, completion_key).is_ok();
            }
            PORTS.with(|ports| {
                if file_handle != u64::MAX && ports.values().any(|port|port.keys.contains_key(&(pid,file_handle))) {
                    return false;
                }
                let Some(port) = ports.get_mut(&id) else { return false };
                if file_handle != u64::MAX {
                    port.keys.insert((pid,file_handle), completion_key);
                }
                true
            })
        });
        if found { return id; }
        if existing_port == 0 {kernel(|_| close_iocp_handle(id));}
        fail(ERROR_INVALID_HANDLE) as u64
    }

    pub(crate) fn PostQueuedCompletionStatus(port: u64, bytes: u32, key: u64, overlapped: u64) -> u32 {
        let wake = kernel(|_| enqueue_kind(port,bytes,key,overlapped,0,true));
        let Some(wake) = wake else { return fail(ERROR_INVALID_HANDLE) };
        port_events::signal(wake);
        1
    }

    pub(crate) fn GetQueuedCompletionStatus(port: u64, bytes_out: u64, key_out: u64, overlapped_out: u64, timeout_ms: u32) -> u32 {
        if bytes_out == 0 || key_out == 0 || overlapped_out == 0 {
            return fail(ERROR_INVALID_PARAMETER);
        }
        let deadline = rt::clock().saturating_add(u64::from(timeout_ms) * 10_000);
        let tid = rt::tid();
        loop {
            let _ = poll_due_timers();
            let next = kernel(|_| {
                let wake = PORTS.with(|ports| ports.get(&port).map(|p| p.wake))?;
                match derpl_bridge::iocp_dequeue(port) {
                    Ok((pkt, baton_wake)) => {
                        PORTS.with(|ports| {
                            if let Some(entry) = ports.get_mut(&port) {
                                entry.consumer = tid;
                                entry.delivered = entry.delivered.wrapping_add(1);
                                entry.queued = entry.queued.saturating_sub(1);
                            }
                        });
                        crate::win64_multiprocess::flush_pipe_completions(port);
                        Some((Some((pkt.bytes, pkt.key, pkt.over, pkt.error)), wake, baton_wake))
                    }
                    Err(258) => Some((None, wake, 0)),
                    Err(_) => None,
                }
            });
            let Some((item, wake, baton_wake)) = next else {
                put(overlapped_out, 0u64);
                return fail(ERROR_INVALID_HANDLE);
            };
            if baton_wake != 0 {
                // Pass the baton on auto-reset wake so other waiting consumers wake immediately.
                port_events::signal(baton_wake);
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
        kernel(|_| {
            let id = NEXT_POOL.fetch_add(1, Ordering::Relaxed);
            WORK.lock().insert(
                id,
                PoolWork {
                    pfn,
                    ctx,
                    pending: 0,
                    active: 0,
                    closing: false,
                },
            );
            id
        })
    }

    pub(crate) fn SubmitThreadpoolWork(work: u64) {
        let queued = kernel(|_| {
            let mut table = WORK.lock();
            let Some(entry) = table.get_mut(&work) else {
                return false;
            };
            if entry.closing {
                return false;
            }
            entry.pending = entry.pending.saturating_add(1);
            true
        });
        if queued {
            let _ = drain_one_work_item(work);
        }
    }

    pub(crate) fn CloseThreadpoolWork(work: u64) {
        kernel(|_| {
            let mut table = WORK.lock();
            if let Some(entry) = table.get_mut(&work) {
                if entry.active == 0 && entry.pending == 0 {
                    table.remove(&work);
                } else {
                    entry.closing = true;
                }
            }
        });
    }

    pub(crate) fn CreateThreadpoolTimer(pfn: u64, ctx: u64, _env: u64) -> u64 {
        if pfn == 0 {
            return fail(ERROR_INVALID_PARAMETER) as u64;
        }
        kernel(|_| {
            let id = NEXT_POOL.fetch_add(1, Ordering::Relaxed);
            POOL_TIMERS.lock().insert(
                id,
                PoolTimer {
                    pfn,
                    ctx,
                    armed: false,
                    deadline_ns: 0,
                    period_ns: 0,
                    window_ms: 0,
                    active: 0,
                    closing: false,
                    generation: 0,
                },
            );
            id
        })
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
            arm_pool_timer_at(
                &mut POOL_TIMERS.lock(),
                timer,
                now_ns,
                now_ft,
                raw_due,
                period,
                window,
            )
        });
        if let Some((pfn, ctx)) = fire {
            let _guard = PoolTimerActiveGuard { id: timer };
            kernel(|teb| {
                callback(pfn, [0, ctx, timer, 0], teb);
            });
        }
        let _ = poll_due_timers();
    }

    pub(crate) fn WaitForThreadpoolTimerCallbacks(timer: u64, cancel: i32) {
        if cancel != 0 {
            kernel(|_| {
                if let Some(entry) = POOL_TIMERS.lock().get_mut(&timer) {
                    entry.armed = false;
                    entry.period_ns = 0;
                    entry.deadline_ns = 0;
                    entry.generation = entry.generation.wrapping_add(1);
                }
            });
        } else {
            let now_ns = rt::now_ns();
            let fire = kernel(|_| try_fire_due_pool_timer_at(&mut POOL_TIMERS.lock(), timer, now_ns));
            if let Some((pfn, ctx)) = fire {
                let _guard = PoolTimerActiveGuard { id: timer };
                kernel(|teb| {
                    callback(pfn, [0, ctx, timer, 0], teb);
                });
            }
        }
        for _ in 0..500 {
            let active = kernel(|_| {
                POOL_TIMERS
                    .lock()
                    .get(&timer)
                    .map_or(0, |entry| entry.active)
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
        kernel(|_| {
            let mut table = POOL_TIMERS.lock();
            if let Some(entry) = table.get_mut(&timer) {
                entry.armed = false;
                entry.period_ns = 0;
                entry.generation = entry.generation.wrapping_add(1);
                if entry.active == 0 {
                    table.remove(&timer);
                } else {
                    entry.closing = true;
                }
            }
        });
    }

    pub(crate) fn CreateThreadpoolWait(pfn: u64, ctx: u64, _env: u64) -> u64 {
        if pfn == 0 {
            return fail(ERROR_INVALID_PARAMETER) as u64;
        }
        kernel(|_| {
            let id = NEXT_POOL.fetch_add(1, Ordering::Relaxed);
            WAITS.lock().insert(
                id,
                PoolWait {
                    pfn,
                    ctx,
                    handle: 0,
                    armed: false,
                    deadline_ns: None,
                    active: 0,
                    closing: false,
                    generation: 0,
                },
            );
            id
        })
    }

    pub(crate) fn SetThreadpoolWait(wait: u64, handle: u64, timeout: u64) {
        if handle == 0 {
            kernel(|_| {
                if let Some(entry) = WAITS.lock().get_mut(&wait) {
                    entry.armed = false;
                    entry.handle = 0;
                    entry.deadline_ns = None;
                    entry.generation = entry.generation.wrapping_add(1);
                }
            });
            return;
        }
        let deadline_ns = if timeout == 0 {
            None
        } else {
            let Some(raw) = get::<i64>(timeout) else {
                return;
            };
            Some(compute_timer_deadline_ns(rt::now_ns(), rt::clock(), raw))
        };
        let armed = kernel(|_| {
            let mut table = WAITS.lock();
            let Some(entry) = table.get_mut(&wait) else {
                return false;
            };
            if entry.closing {
                return false;
            }
            entry.handle = handle;
            entry.deadline_ns = deadline_ns;
            entry.armed = true;
            entry.generation = entry.generation.wrapping_add(1);
            true
        });
        if armed {
            let _ = poll_pool_wait_once(wait);
        }
    }

    pub(crate) fn CloseThreadpoolWait(wait: u64) {
        kernel(|_| {
            let mut table = WAITS.lock();
            if let Some(entry) = table.get_mut(&wait) {
                entry.armed = false;
                entry.handle = 0;
                entry.deadline_ns = None;
                entry.generation = entry.generation.wrapping_add(1);
                if entry.active == 0 {
                    table.remove(&wait);
                } else {
                    entry.closing = true;
                }
            }
        });
    }
}

#[allow(dead_code)]
mod extra_api {
    use super::*;

    win64_fn! {
        pub(crate) fn CancelWaitableTimer(handle: u64) -> u32 {
            let ok = kernel(|_| {
                let mut timers = TIMERS.lock();
                let Some(timer) = timers.get_mut(&handle) else {
                    return false;
                };
                timer.armed = false;
                timer.deadline_ns = 0;
                timer.period_ns = 0;
                timer.completion = 0;
                timer.arg = 0;
                timer.generation = timer.generation.wrapping_add(1);
                sync_armed_timers(&timers);
                true
            });
            if ok { 1 } else { fail(ERROR_INVALID_HANDLE) }
        }

        pub(crate) fn WaitForThreadpoolWorkCallbacks(work: u64, cancel: i32) {
            if cancel != 0 {
                kernel(|_| {
                    if let Some(entry) = WORK.lock().get_mut(&work) {
                        entry.pending = 0;
                    }
                });
            } else {
                while drain_one_work_item(work) {}
            }
            for _ in 0..500 {
                let busy = kernel(|_| {
                    WORK.lock()
                        .get(&work)
                        .is_some_and(|entry| entry.active > 0 || (cancel == 0 && entry.pending > 0))
                });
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
            let is_set = kernel(|_| {
                POOL_TIMERS
                    .lock()
                    .get(&timer)
                    .is_some_and(|entry| entry.armed && !entry.closing)
            });
            u32::from(is_set)
        }

        pub(crate) fn WaitForThreadpoolWaitCallbacks(wait: u64, cancel: i32) {
            if cancel != 0 {
                kernel(|_| {
                    if let Some(entry) = WAITS.lock().get_mut(&wait) {
                        entry.armed = false;
                        entry.handle = 0;
                        entry.deadline_ns = None;
                        entry.generation = entry.generation.wrapping_add(1);
                    }
                });
            } else {
                let _ = poll_pool_wait_once(wait);
            }
            for _ in 0..500 {
                let active = kernel(|_| {
                    WAITS
                        .lock()
                        .get(&wait)
                        .map_or(0, |entry| entry.active)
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
        let port = CreateIoCompletionPort(u64::MAX, 0, 0, 0);
        assert_ne!(port, 0);
        assert_eq!(CreateIoCompletionPort(12, port, 55, 0), port);
        assert_eq!(association(rt::pid(),12),Some((port,55)));
        assert_eq!(CreateIoCompletionPort(12, port, 56, 0),0);
        assert_eq!(association(rt::pid(),12),Some((port,55)));
        let packets = [(12, 55, 80), (9, 22, 16)];
        for (bytes, key, overlapped) in packets {
            assert_eq!(PostQueuedCompletionStatus(port, bytes, key, overlapped), 1);
        }
        let mut bytes = 0u32;
        let mut key = 0u64;
        let mut overlapped = 0u64;
        let b = &raw mut bytes as u64;
        let k = &raw mut key as u64;
        let o = &raw mut overlapped as u64;
        for packet in packets {
            assert_eq!(GetQueuedCompletionStatus(port, b, k, o, 0), 1);
            assert_eq!((bytes, key, overlapped), packet);
        }
        assert_eq!(GetQueuedCompletionStatus(port, b, k, o, 0), 0);
        assert_eq!(overlapped, 0);
        assert!(is_iocp_handle(port));
        assert!(close_iocp_handle(port));
        assert!(!is_iocp_handle(port));
        assert!(!close_iocp_handle(port));
    }

    #[test]
    fn threadpool_work_handle_is_tracked_until_closed() {
        let work = CreateThreadpoolWork(0x1000, 0x2000, 0);
        assert_ne!(work, 0);
        assert_eq!(
            WORK.lock().get(&work).map(|w| (w.pfn, w.ctx)),
            Some((0x1000, 0x2000))
        );
        CloseThreadpoolWork(work);
        assert!(!WORK.lock().contains_key(&work));
    }

    #[test]
    fn timer_due_time_math_handles_relative_absolute_and_periodic_rollover() {
        let now_ns = 1_000_000_000u64;
        let now_ft = 134_118_720_000_000_000u64;

        // Zero is immediately due.
        assert_eq!(compute_timer_deadline_ns(now_ns, now_ft, 0), now_ns);
        // Negative values are relative 100ns intervals (-10_000 = 1ms = 1_000_000ns).
        assert_eq!(
            compute_timer_deadline_ns(now_ns, now_ft, -10_000),
            now_ns + 1_000_000
        );
        assert_eq!(
            compute_timer_deadline_ns(now_ns, now_ft, -250_000),
            now_ns + 25_000_000
        );
        // i64::MIN saturates safely without overflow.
        assert_eq!(compute_timer_deadline_ns(now_ns, now_ft, i64::MIN), u64::MAX);

        // Positive values are absolute FILETIMEs.
        assert_eq!(
            compute_timer_deadline_ns(now_ns, now_ft, (now_ft + 50_000) as i64),
            now_ns + 5_000_000
        );
        // Past FILETIME is immediately due.
        assert_eq!(
            compute_timer_deadline_ns(now_ns, now_ft, (now_ft - 50_000) as i64),
            now_ns
        );

        // Periodic advancement advances past current time even when multiple periods elapsed.
        assert_eq!(advance_periodic_deadline(1_000, 1_000, 500), 1_500);
        assert_eq!(advance_periodic_deadline(1_000, 2_200, 500), 2_500);
        assert_eq!(advance_periodic_deadline(3_000, 2_200, 500), 3_000);
        assert_eq!(advance_periodic_deadline(1_000, 2_200, 0), 0);
    }

    #[test]
    fn waitable_timer_schedules_fires_repeats_and_cancels() {
        let mut timers = BTreeMap::new();
        let h_oneshot = 0x5001u64;
        let h_periodic = 0x5002u64;
        for (h, manual) in [(h_oneshot, true), (h_periodic, false)] {
            timers.insert(
                h,
                WaitableTimer {
                    manual_reset: manual,
                    armed: false,
                    deadline_ns: 0,
                    period_ns: 0,
                    completion: 0,
                    arg: 0,
                    generation: 0,
                },
            );
        }

        let t0 = 10_000_000u64;
        let ft0 = 134_118_720_000_000_000u64;
        // Negative period is rejected.
        assert_eq!(
            arm_waitable_timer_at(&mut timers, h_oneshot, t0, ft0, -10_000, -1, 0, 0),
            Err(ERROR_INVALID_PARAMETER)
        );
        // Arm one-shot for +10ms and periodic for +5ms every 5ms.
        let (due1, manual1, _) =
            arm_waitable_timer_at(&mut timers, h_oneshot, t0, ft0, -100_000, 0, 0, 0).unwrap();
        assert!(!due1 && manual1);
        let (due2, manual2, _) =
            arm_waitable_timer_at(&mut timers, h_periodic, t0, ft0, -50_000, 5, 0, 0).unwrap();
        assert!(!due2 && !manual2);

        // Before 5ms: neither due, earliest deadline is +5ms.
        let (due, next) = collect_due_timers_at(&mut timers, t0 + 4_000_000);
        assert!(due.is_empty());
        assert_eq!(next, Some(t0 + 5_000_000));

        // At +5ms: periodic fires and rolls over to +10ms.
        let (due, next) = collect_due_timers_at(&mut timers, t0 + 5_000_000);
        assert_eq!(due, alloc::vec![h_periodic]);
        assert_eq!(next, Some(t0 + 10_000_000));
        assert!(timers[&h_periodic].armed);

        // At +10ms: both fire; one-shot disarms, periodic rolls to +15ms.
        let (due, next) = collect_due_timers_at(&mut timers, t0 + 10_000_000);
        assert_eq!(due, alloc::vec![h_oneshot, h_periodic]);
        assert_eq!(next, Some(t0 + 15_000_000));
        assert!(!timers[&h_oneshot].armed);
        assert!(timers[&h_periodic].armed);

        // Put into global TIMERS table and verify CancelWaitableTimer + cleanup.
        {
            let mut global = TIMERS.lock();
            global.insert(h_periodic, timers.remove(&h_periodic).unwrap());
        }
        assert_eq!(CancelWaitableTimer(h_periodic), 1);
        assert!(!TIMERS.lock()[&h_periodic].armed);
        assert_eq!(CancelWaitableTimer(0x9999), 0);
        cleanup_timer_handle(h_periodic);
        assert!(!TIMERS.lock().contains_key(&h_periodic));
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
        POOL_TIMERS.lock().get_mut(&timer).unwrap().active = 1;
        CloseThreadpoolTimer(timer);
        assert!(POOL_TIMERS.lock().contains_key(&timer));
        assert!(POOL_TIMERS.lock()[&timer].closing);
        drop(PoolTimerActiveGuard { id: timer });
        assert!(!POOL_TIMERS.lock().contains_key(&timer));
    }

    #[test]
    fn threadpool_work_and_wait_handle_cancel_disarm_and_deferred_close() {
        let work = CreateThreadpoolWork(0x1111, 0x2222, 0);
        assert_ne!(work, 0);
        {
            let mut table = WORK.lock();
            let entry = table.get_mut(&work).unwrap();
            entry.pending = 3;
            entry.active = 1;
        }
        // Cancel pending clears queued count without removing while active.
        WaitForThreadpoolWorkCallbacks(work, 1);
        assert_eq!(WORK.lock()[&work].pending, 0);
        CloseThreadpoolWork(work);
        assert!(WORK.lock().contains_key(&work));
        drop(WorkActiveGuard { id: work });
        assert!(!WORK.lock().contains_key(&work));

        // ThreadpoolWait: arm then disarm with handle == 0, and deferred close on active guard.
        let wait = CreateThreadpoolWait(0x5555, 0x6666, 0);
        assert_ne!(wait, 0);
        {
            let mut table = WAITS.lock();
            let entry = table.get_mut(&wait).unwrap();
            entry.armed = true;
            entry.handle = 0x7777;
        }
        SetThreadpoolWait(wait, 0, 0);
        assert!(!WAITS.lock()[&wait].armed);
        assert_eq!(WAITS.lock()[&wait].handle, 0);
        WAITS.lock().get_mut(&wait).unwrap().active = 1;
        CloseThreadpoolWait(wait);
        assert!(WAITS.lock().contains_key(&wait));
        drop(PoolWaitActiveGuard { id: wait });
        assert!(!WAITS.lock().contains_key(&wait));

        // Active guards survive prior eviction (e.g. reset_process_state()) without panicking.
        let orphan = CreateThreadpoolWork(0x8888, 0, 0);
        let guard = WorkActiveGuard { id: orphan };
        WORK.lock().remove(&orphan);
        drop(guard);
    }

    #[test]
    fn init_once_rejects_invalid_flag_combinations_and_supports_async() {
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
        assert_eq!(InitOnceBeginInitialize(word, INIT_ONCE_CHECK_ONLY, out, ctx), 1);
        assert_eq!((pending, context), (0, 0x4400));
    }
}
