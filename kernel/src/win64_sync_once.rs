#![forbid(unsafe_code)]
#![allow(non_snake_case)]

use crate::arch::win64::win64_fn;
use crate::derpl_bridge::{self, IocpPacket, WtmDueBatch};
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

static ONCE_LOCK: Mutex<()> = Mutex::new(());
pub(crate) static NAMED_EVENTS: Mutex<BTreeMap<String, u64>> = Mutex::new(BTreeMap::new());
static TIMER_OWNERS: Mutex<BTreeMap<u64, u32>> = Mutex::new(BTreeMap::new());

pub(crate) fn reset_process_state() {
    NAMED_EVENTS.lock().clear();
    TIMER_OWNERS.lock().clear();
    derpl_bridge::wtm_reset_all();
    let ids: Vec<u64> = PORTS.with(|ports| {
        let keys: Vec<u64> = ports.keys().copied().collect();
        ports.clear();
        keys
    });
    for id in ids {
        drain_and_destroy_derpl_port(id);
    }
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
    owner: u32,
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
    use crate::derpl_bridge;

    const TEST_PID: u32 = 1;

    pub(super) fn create() -> (u32, u64) {
        let created = derpl_bridge::ws_create_event(TEST_PID, false, false);
        (TEST_PID, if created.error == 0 { created.handle } else { 0 })
    }

    pub(super) fn signal(_owner: u32, wake: u64) -> bool {
        derpl_bridge::ws_signal_event(TEST_PID, wake).error == 0
    }

    pub(super) fn close(_owner: u32, wake: u64) {
        let _ = derpl_bridge::ws_close_handle(TEST_PID, wake);
    }
}

#[cfg(not(test))]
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

pub(crate) fn port_owner(id: u64) -> Option<u32> {
    PORTS.with(|ports| ports.get(&id).map(|p| p.owner))
}

pub(crate) fn wake_owner(wake: u64) -> Option<u32> {
    PORTS.with(|ports| ports.values().find_map(|p| (p.wake == wake).then_some(p.owner)))
}

fn enqueue_kind(port_id: u64, bytes: u32, key: u64, over: u64, error: u32, posted: bool) -> Option<(u32, u64)> {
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
    let owner = PORTS.with(|ports| {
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
            Some(port.owner)
        } else {
            None
        }
    })?;
    Some((owner, wake))
}

pub(crate) fn enqueue(port: u64, bytes: u32, key: u64, over: u64, error: u32) -> Option<(u32, u64)> {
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
        port_events::signal(port.owner, port.wake);
        port_events::close(port.owner, port.wake);
        true
    } else {
        false
    }
}

pub(crate) fn cleanup_timer_handle(handle: u64) {
    let _ = derpl_bridge::wtm_forget(handle);
    TIMER_OWNERS.lock().remove(&handle);
    NAMED_EVENTS.lock().retain(|_, &mut h| h != handle);
}

#[allow(dead_code)]
pub(crate) fn poll_due_timers() -> Option<u64> {
    let now_ns = rt::now_ns();
    let mm_next = crate::win64_gui_compat::poll_due_mm_timers(now_ns);
    if derpl_bridge::wtm_armed_count() == 0 {
        return mm_next;
    }
    loop {
        let mut batch = WtmDueBatch {
            count: 0,
            has_next: false,
            next_deadline_ns: 0,
            handles: [0; 32],
            completions: [0; 32],
            args: [0; 32],
        };
        kernel(|_| derpl_bridge::wtm_poll_due(now_ns, &mut batch));
        let count = (batch.count as usize).min(batch.handles.len());
        for i in 0..count {
            let handle = batch.handles[i];
            let owner = TIMER_OWNERS.lock().get(&handle).copied().unwrap_or_else(rt::pid);
            let _ = rt::set_event_for_pid(owner, handle);
        }
        let next_deadline = match (batch.has_next.then_some(batch.next_deadline_ns), mm_next) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        if count < batch.handles.len() {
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
            let registered = kernel(|_| {
                if !derpl_bridge::wtm_register(handle, is_manual) {
                    return false;
                }
                TIMER_OWNERS.lock().insert(handle, rt::pid());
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
                if !derpl_bridge::wtm_register(handle, is_manual) {
                    return false;
                }
                TIMER_OWNERS.lock().insert(handle, rt::pid());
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
            derpl_bridge::wtm_arm(handle, now_ns, now_ft, raw_due, period, completion, arg)
        });
        if armed.error != 0 {
            return fail(armed.error);
        }
        if armed.due_now {
            let owner = TIMER_OWNERS.lock().get(&handle).copied().unwrap_or_else(rt::pid);
            if !rt::set_event_for_pid(owner, handle) {
                return fail(ERROR_INVALID_HANDLE);
            }
            if completion != 0 {
                let time = rt::clock();
                kernel(|teb| callback(completion, [arg, time & 0xffff_ffff, time >> 32, 0], teb));
            }
        } else if !armed.manual_reset {
            // Clear any stale auto-reset signal when re-arming for a future deadline.
            let _ = rt::wait_single(handle, 0);
        }
        let _ = poll_due_timers();
        1
    }

    pub(crate) fn CreateIoCompletionPort(file_handle: u64, existing_port: u64, completion_key: u64, _max_threads: u32) -> u64 {
        let id = if existing_port == 0 {
            let (owner, wake) = port_events::create();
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
                        owner, consumer: 0, delivered: 0, posted: 0, io_ok: 0, io_zero: 0, io_err: 0,
                        queued: 0, last: (0, 0, 0, 0), wake, keys: BTreeMap::new(),
                    });
                });
                Some(id)
            });
            let Some(id) = created else {
                port_events::close(owner, wake);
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
        let Some((owner, wake)) = wake else { return fail(ERROR_INVALID_HANDLE) };
        port_events::signal(owner, wake);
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
                let (owner, wake) = PORTS.with(|ports| ports.get(&port).map(|p| (p.owner, p.wake)))?;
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
                        Some((Some((pkt.bytes, pkt.key, pkt.over, pkt.error)), owner, wake, baton_wake))
                    }
                    Err(258) => Some((None, owner, wake, 0)),
                    Err(_) => None,
                }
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
            match kernel(|_| derpl_bridge::wtm_cancel(handle)) {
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
        assert_eq!(derpl_bridge::wtm_compute_deadline_ns(now_ns, now_ft, 0), now_ns);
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
        assert_eq!(&batch.handles[..batch.count as usize], &[h_oneshot, h_periodic]);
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
        assert!(derpl_bridge::wtp_timer_state(timer, &mut has_dl, &mut dl, &mut active));
        assert_eq!(active, 1);
        drop(PoolTimerActiveGuard { id: timer });
        assert!(!derpl_bridge::wtp_timer_state(timer, &mut has_dl, &mut dl, &mut active));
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
