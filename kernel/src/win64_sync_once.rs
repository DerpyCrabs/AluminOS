#![forbid(unsafe_code)]
#![allow(non_snake_case)]

use crate::arch::win64::win64_fn;
use crate::win64_cp2077::{ansi, callback, fail, get, kernel, put};
use crate::win64_runtime::cp2077 as rt;
use alloc::collections::{BTreeMap, BTreeSet, VecDeque};
use alloc::string::String;
use core::sync::atomic::{AtomicU64, Ordering};
use spin::Mutex;

static ONCE_LOCK: Mutex<()> = Mutex::new(());
pub(crate) static NAMED_EVENTS: Mutex<BTreeMap<String, u64>> = Mutex::new(BTreeMap::new());
static TIMERS: Mutex<BTreeSet<u64>> = Mutex::new(BTreeSet::new());

pub(crate) fn reset_process_state() {
    NAMED_EVENTS.lock().clear();
    TIMERS.lock().clear();
    PORTS.lock().clear();
    WORK.lock().clear();
    POOL_TIMERS.lock().clear();
    WAITS.lock().clear();
}

enum OnceState {
    Initialize,
    Complete(u64),
    Busy,
}

fn begin_once(once: u64, check_only: bool) -> Result<OnceState, u32> {
    loop {
        let state = kernel(|_| {
            let _guard = ONCE_LOCK.lock();
            let raw = get::<u64>(once).ok_or(87u32)?;
            match raw & 3 {
                2 => Ok(OnceState::Complete(raw & !3)),
                _ if check_only => Err(1168u32),
                0 => {
                    put(once, 1u64);
                    Ok(OnceState::Initialize)
                }
                1 => Ok(OnceState::Busy),
                _ => Err(87u32),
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

struct Port {
    wake: u64,
    queue: VecDeque<(u32, u64, u64)>,
    keys: BTreeMap<u64, u64>,
}

static NEXT_PORT: AtomicU64 = AtomicU64::new(0x4100_0000);
static PORTS: Mutex<BTreeMap<u64, Port>> = Mutex::new(BTreeMap::new());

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

pub(crate) fn is_iocp_handle(handle: u64) -> bool {
    PORTS.lock().contains_key(&handle)
}

pub(crate) fn close_iocp_handle(handle: u64) -> bool {
    let removed = PORTS.lock().remove(&handle);
    if let Some(port) = removed {
        port_events::signal(port.wake);
        port_events::close(port.wake);
        true
    } else {
        false
    }
}

pub(crate) fn cleanup_timer_handle(handle: u64) {
    TIMERS.lock().remove(&handle);
}

#[derive(Clone, Copy)]
struct PoolCallback {
    pfn: u64,
    ctx: u64,
}

type PoolTable = Mutex<BTreeMap<u64, PoolCallback>>;
static NEXT_POOL: AtomicU64 = AtomicU64::new(0x4200_0000);
static WORK: PoolTable = Mutex::new(BTreeMap::new());
static POOL_TIMERS: PoolTable = Mutex::new(BTreeMap::new());
static WAITS: PoolTable = Mutex::new(BTreeMap::new());

fn pool_create(table: &PoolTable, pfn: u64, ctx: u64) -> u64 {
    if pfn == 0 {
        return fail(87) as u64;
    }
    kernel(|_| {
        let id = NEXT_POOL.fetch_add(1, Ordering::Relaxed);
        table.lock().insert(id, PoolCallback { pfn, ctx });
        id
    })
}

fn pool_submit(table: &PoolTable, id: u64, result: u64) {
    kernel(|teb| {
        let entry = table.lock().get(&id).copied();
        if let Some(entry) = entry {
            callback(entry.pfn, [0, entry.ctx, id, result], teb);
        }
    });
}

fn immediately_due(ticks: i64) -> bool {
    if ticks <= 0 {
        ticks >= -10_000 // Within one millisecond.
    } else {
        ticks as u64 <= rt::clock()
    }
}

win64_fn! {
    pub(crate) fn InitOnceBeginInitialize(once: u64, flags: u32, pending: u64, context: u64) -> u32 {
        if once == 0 || pending == 0 {
            return fail(87);
        }
        match begin_once(once, flags & 1 != 0) {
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
        if once == 0 || context & 3 != 0 {
            return fail(87);
        }
        finish_once(once, if flags & 4 != 0 { 0 } else { context | 2 });
        1
    }

    pub(crate) fn RtlRunOnceExecuteOnce(once: u64, init_fn: u64, param: u64, context: u64) -> u32 {
        if once == 0 || init_fn == 0 {
            return 0xc000000d;
        }
        match begin_once(once, false) {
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
        rt::semaphore(sec, initial, max, name)
    }

    pub(crate) fn OpenEventA(_access: u32, _inherit: i32, name: u64) -> u64 {
        kernel(|_| {
            let name = ansi(name).filter(|s| !s.is_empty()).ok_or(87u32)?;
            NAMED_EVENTS.lock().get(&name).copied().ok_or(2)
        }).unwrap_or_else(|code| fail(code) as u64)
    }

    pub(crate) fn OpenEventW(_access: u32, _inherit: i32, name: u64) -> u64 {
        kernel(|_| {
            let name = crate::win64_cp2077::wide(name)
                .filter(|s| !s.is_empty())
                .ok_or(87u32)?;
            NAMED_EVENTS.lock().get(&name).copied().ok_or(2)
        })
        .unwrap_or_else(|code| fail(code) as u64)
    }

    pub(crate) fn CreateWaitableTimerA(sec: u64, manual_reset: i32, name: u64) -> u64 {
        let handle = rt::event(sec, name, u32::from(manual_reset != 0));
        if handle != 0 {
            kernel(|_| {
                TIMERS.lock().insert(handle);
                if let Some(name) = ansi(name).filter(|s| !s.is_empty()) {
                    NAMED_EVENTS.lock().insert(name, handle);
                }
            });
        }
        handle
    }

    pub(crate) fn CreateWaitableTimerExW(sec: u64, name: u64, flags: u32, _access: u32) -> u64 {
        let manual_reset = u32::from((flags & 1) != 0);
        let handle = rt::event(sec, 0, manual_reset);
        if handle != 0 {
            kernel(|_| {
                TIMERS.lock().insert(handle);
                if let Some(name) = crate::win64_cp2077::wide(name).filter(|s| !s.is_empty()) {
                    NAMED_EVENTS.lock().insert(name, handle);
                }
            });
        }
        handle
    }

    pub(crate) fn SetWaitableTimer(handle: u64, due_time: u64, _period: i32, completion: u64, arg: u64, _resume: i32) -> u32 {
        if !kernel(|_| TIMERS.lock().contains(&handle)) {
            return fail(6);
        }
        if immediately_due(get::<i64>(due_time).unwrap_or(0)) {
            if !rt::set_event(handle) {
                return fail(6);
            }
            if completion != 0 {
                let time = rt::clock();
                kernel(|teb| callback(completion, [arg, time & 0xffff_ffff, time >> 32, 0], teb));
            }
        }
        1
    }

    pub(crate) fn CreateIoCompletionPort(file_handle: u64, existing_port: u64, completion_key: u64, _max_threads: u32) -> u64 {
        let id = if existing_port == 0 {
            let wake = port_events::create();
            if wake == 0 {
                return fail(8) as u64;
            }
            kernel(|_| {
                let id = NEXT_PORT.fetch_add(1, Ordering::Relaxed);
                PORTS.lock().insert(id, Port { wake, queue: VecDeque::new(), keys: BTreeMap::new() });
                id
            })
        } else {
            existing_port
        };
        let found = kernel(|_| {
            let mut ports = PORTS.lock();
            let Some(port) = ports.get_mut(&id) else { return false };
            if file_handle != u64::MAX {
                port.keys.insert(file_handle, completion_key);
            }
            true
        });
        if found { id } else { fail(6) as u64 }
    }

    pub(crate) fn PostQueuedCompletionStatus(port: u64, bytes: u32, key: u64, overlapped: u64) -> u32 {
        let wake = kernel(|_| {
            let mut ports = PORTS.lock();
            let port = ports.get_mut(&port)?;
            port.queue.push_back((bytes, key, overlapped));
            Some(port.wake)
        });
        let Some(wake) = wake else { return fail(6) };
        port_events::signal(wake);
        1
    }

    pub(crate) fn GetQueuedCompletionStatus(port: u64, bytes_out: u64, key_out: u64, overlapped_out: u64, timeout_ms: u32) -> u32 {
        if bytes_out == 0 || key_out == 0 || overlapped_out == 0 {
            return fail(87);
        }
        let deadline = rt::clock().saturating_add(u64::from(timeout_ms) * 10_000);
        loop {
            let next = kernel(|_| {
                let mut ports = PORTS.lock();
                let port = ports.get_mut(&port)?;
                Some((port.queue.pop_front(), port.wake))
            });
            let Some((item, wake)) = next else {
                put(overlapped_out, 0u64);
                return fail(6);
            };
            if let Some((bytes, key, overlapped)) = item {
                put(bytes_out, bytes);
                put(key_out, key);
                put(overlapped_out, overlapped);
                return 1;
            }
            let chunk = if timeout_ms == u32::MAX {
                20
            } else {
                let remaining = deadline.saturating_sub(rt::clock());
                if timeout_ms == 0 || remaining == 0 {
                    put(overlapped_out, 0u64);
                    return fail(258);
                }
                remaining.div_ceil(10_000).min(20) as u32
            };
            if rt::wait_single(wake, chunk) == u32::MAX {
                put(overlapped_out, 0u64);
                return fail(6);
            }
        }
    }

    pub(crate) fn QueueUserAPC(_func: u64, _thread: u64, _data: u64) -> u32 { 1 }

    pub(crate) fn CreateThreadpoolWork(pfn: u64, ctx: u64, _env: u64) -> u64 {
        pool_create(&WORK, pfn, ctx)
    }

    pub(crate) fn SubmitThreadpoolWork(work: u64) { pool_submit(&WORK, work, 0); }

    pub(crate) fn CloseThreadpoolWork(work: u64) {
        kernel(|_| WORK.lock().remove(&work));
    }

    pub(crate) fn CreateThreadpoolTimer(pfn: u64, ctx: u64, _env: u64) -> u64 {
        pool_create(&POOL_TIMERS, pfn, ctx)
    }

    pub(crate) fn SetThreadpoolTimer(timer: u64, due: u64, _period: u32, _window: u32) {
        if get::<i64>(due).is_some_and(immediately_due) {
            pool_submit(&POOL_TIMERS, timer, 0);
        }
    }

    pub(crate) fn WaitForThreadpoolTimerCallbacks(_timer: u64, _cancel: i32) {}

    pub(crate) fn CloseThreadpoolTimer(timer: u64) {
        kernel(|_| POOL_TIMERS.lock().remove(&timer));
    }

    pub(crate) fn CreateThreadpoolWait(pfn: u64, ctx: u64, _env: u64) -> u64 {
        pool_create(&WAITS, pfn, ctx)
    }

    pub(crate) fn SetThreadpoolWait(wait: u64, handle: u64, timeout: u64) {
        if handle == 0 || !kernel(|_| WAITS.lock().contains_key(&wait)) {
            return;
        }
        let result = rt::wait_single(handle, 0);
        if result == 0 || (result == 258 && get::<i64>(timeout).is_some_and(immediately_due)) {
            pool_submit(&WAITS, wait, u64::from(result));
        }
    }

    pub(crate) fn CloseThreadpoolWait(wait: u64) {
        kernel(|_| WAITS.lock().remove(&wait));
    }
}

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
}
