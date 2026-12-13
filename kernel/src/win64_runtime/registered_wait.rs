//! RegisterWaitForSingleObject uses a pooled Win64 worker in the caller's
//! process. The cancellation event has priority over the observed object.
use super::*;
use spin::Mutex;

static WAITS: Mutex<BTreeMap<(u32, u64), Arc<Registration>>> = Mutex::new(BTreeMap::new());
static NEXT: AtomicU64 = AtomicU64::new(0x4510_0001);

pub(super) fn retire(pid: u32) {
    WAITS.lock().retain(|&(owner, _), _| owner != pid);
}

pub(super) fn reset() {
    WAITS.lock().clear();
    NEXT.store(0x4510_0001, Ordering::Release);
}

struct State {
    active: bool,
    cancelled: bool,
    completion: u64,
}

pub(super) struct Registration {
    object: u64,
    cancel: u64,
    once: bool,
    timeout: u32,
    start_ns: u64,
    state: Mutex<State>,
}

impl Drop for Registration {
    fn drop(&mut self) {
        cp2077::close_sync_handle(self.cancel);
    }
}

impl Registration {
    pub(super) fn run(&self, tid: u64, mut callback: impl FnMut(bool)) {
        let mut start = self.start_ns;
        loop {
            let timeout = if self.timeout == INFINITE {
                INFINITE
            } else {
                let elapsed = cp2077::now_ns().saturating_sub(start) / 1_000_000;
                u64::from(self.timeout).saturating_sub(elapsed) as u32
            };
            let result = wait_objects_impl_inner(&[self.cancel, self.object], false, timeout, tid);
            if !matches!(result, 1 | WAIT_TIMEOUT) || worker_exiting(tid) {
                return;
            }
            {
                let mut state = self.state.lock();
                if state.cancelled {
                    return;
                }
                state.active = true;
            }
            callback(result == WAIT_TIMEOUT);
            let mut state = self.state.lock();
            state.active = false;
            if state.cancelled {
                let event = state.completion;
                drop(state);
                if event != 0 {
                    win32_set_event(event);
                }
                return;
            }
            if self.once || worker_exiting(tid) {
                return;
            }
            drop(state);
            start = cp2077::now_ns();
        }
    }
}

fn valid(handle: u64, event_only: bool) -> bool {
    if let Some((_, obj)) = fast_sync_lookup(handle) {
        return !event_only
            || matches!(
                obj.kind.load(Ordering::Acquire),
                FAST_KIND_AUTO_EVENT | FAST_KIND_MANUAL_EVENT
            );
    }
    if !event_only && crate::win64_multiprocess::is_process_handle(handle) {
        return true;
    }
    SYNC_ENGINE
        .lock()
        .as_mut()
        .is_some_and(|s| s.can_register_wait(handle, event_only))
}

pub(crate) fn register(
    out: u64,
    object: u64,
    cb: u64,
    ctx: u64,
    ms: u32,
    flags: u32,
) -> Result<(), u32> {
    if out == 0 || cb == 0 {
        return Err(87);
    }
    // No persistent worker or impersonation transfer.
    if flags & !(1 | 4 | 8 | 16) != 0 {
        return Err(50);
    }
    if !valid(object, false) {
        return Err(6);
    }
    let cancel = win32_create_event(1, 0);
    if cancel == 0 {
        return Err(8);
    }
    let wait = Arc::new(Registration {
        object,
        cancel,
        once: flags & 8 != 0,
        timeout: ms,
        start_ns: cp2077::now_ns(),
        state: Mutex::new(State {
            active: false,
            cancelled: false,
            completion: 0,
        }),
    });
    let pid = win32_get_current_process_id();
    let handle = NEXT.fetch_add(1, Ordering::Relaxed);
    WAITS.lock().insert((pid, handle), wait.clone());
    // The callback can run before registration returns, including unregistering itself.
    crate::win64_extended::put(out, handle);
    let child = crate::win64_multiprocess::with_child(pid, |c| (u64::from(c.pid), c.peb_va));
    let thread = spawn_win64_thread_for_process(
        None,
        child,
        cb,
        ctx,
        ptr::null_mut(),
        0,
        0,
        WorkerKind::Wait(wait),
    );
    if thread == 0 {
        WAITS.lock().remove(&(pid, handle));
        crate::win64_extended::put(out, 0u64);
        return Err(8);
    }
    cp2077::close_sync_handle(thread);
    Ok(())
}

pub(crate) fn unregister(handle: u64, completion: u64) -> Result<(), u32> {
    let synchronous = completion == u64::MAX;
    if !synchronous && completion != 0 && !valid(completion, true) {
        return Err(6);
    }
    let key = (win32_get_current_process_id(), handle);
    let mut waits = WAITS.lock();
    let wait = waits.get(&key).ok_or(6u32)?.clone();
    let mut state = wait.state.lock();
    let active = state.active;
    let event = if synchronous && active {
        let done = win32_create_event(1, 0);
        if done == 0 {
            return Err(8);
        }
        done
    } else if synchronous {
        0
    } else {
        completion
    };
    state.cancelled = true;
    state.completion = event;
    waits.remove(&key);
    drop(waits);
    drop(state);
    win32_set_event(wait.cancel);
    if active {
        if !synchronous {
            return Err(997); // ERROR_IO_PENDING; the running callback signals completion.
        }
        let status = wait_objects_impl_inner(
            &[event],
            false,
            INFINITE,
            u64::from(win32_get_current_thread_id()),
        );
        cp2077::close_sync_handle(event);
        if status != 0 {
            return Err(995);
        }
    } else if event != 0 {
        win32_set_event(event);
    }
    Ok(())
}
