#![forbid(unsafe_code)]
use crate::{
    win64_extended::{copy, get, put},
    win64_multiprocess as processes,
    win64_runtime::cp2077 as rt,
    win64_sync_once as ports,
};
use alloc::vec::Vec;
use aluminos_win64::jobs::{END, FIRST, Jobs, Notice};
use spin::Mutex;

use alloc::{collections::BTreeMap, sync::Arc};
use aluminos_win64::commit::{Block, Commit};
use core::sync::atomic::{AtomicBool, Ordering};

type Account = Arc<Mutex<Commit>>;
static LIMITED: AtomicBool = AtomicBool::new(false);
static ACCOUNTS: Mutex<BTreeMap<u32, Account>> = Mutex::new(BTreeMap::new());

#[inline]
pub(crate) fn enabled() -> bool {
    LIMITED.load(Ordering::Acquire)
}

pub(crate) fn account(pid: u32) -> Option<Account> {
    if !enabled() {
        return None;
    }
    ACCOUNTS.lock().get(&pid).cloned()
}

// A failing image load rolls back its charge. Published images stay resident
// for the lifetime of the Win64 process.
pub(crate) struct ImageCharge(Option<Account>, u64);
impl ImageCharge {
    pub(crate) fn reserve(pid: u32, bytes: u64) -> Option<Self> {
        let account = account(pid);
        if account.as_ref().is_some_and(|a| !a.lock().charge(bytes)) {
            return None;
        }
        Some(Self(account, bytes))
    }
    pub(crate) fn publish(mut self) {
        self.0 = None;
    }
}
impl Drop for ImageCharge {
    fn drop(&mut self) {
        if let Some(account) = &self.0 {
            account.lock().refund(self.1);
        }
    }
}

pub(crate) fn release_thread(pid: u32, tid: u64) {
    if let Some(account) = account(pid) {
        account.lock().remove(Block::Thread(tid));
    }
}
pub(crate) fn view(base: u64, bytes: usize) -> bool {
    account(rt::pid()).is_none_or(|a| {
        a.lock()
            .block(Block::View(base), (bytes as u64).next_multiple_of(4096))
    })
}

static JOBS: Mutex<Jobs> = Mutex::new(Jobs::new());

pub(crate) fn reset() {
    *JOBS.lock() = Jobs::new();
    ACCOUNTS.lock().clear();
    LIMITED.store(false, Ordering::Release);
}
pub(crate) fn is_handle(h: u64) -> bool {
    (FIRST..END).contains(&h)
}
pub(crate) fn valid(h: u64) -> bool {
    JOBS.lock().limits(rt::pid(), h).is_ok()
}

fn post(events: Vec<Notice>) {
    for event in events {
        if let Some(wake) =
            ports::enqueue(event.port, event.code, event.key, u64::from(event.pid), 0)
        {
            rt::set_event(wake);
        }
    }
}

fn stop(pids: Vec<u32>, code: u32) {
    for pid in pids {
        if pid == processes::primary_pid() {
            crate::win64_runtime::request_shutdown();
        } else if let Some(event) = processes::mark_child_exited(pid, code) {
            rt::set_event(event);
        }
    }
}

fn pid(h: u64) -> Result<u32, u32> {
    if h == u64::MAX {
        Ok(rt::pid())
    } else {
        processes::process_handle_pid(h).ok_or(6)
    }
}

pub(crate) fn create(sa: u64, name: u64) -> Result<u64, u32> {
    if sa != 0 || name != 0 {
        return Err(50);
    }
    JOBS.lock().create(rt::pid())
}

pub(crate) fn set(h: u64, class: u32, buf: u64, len: u32) -> Result<(), u32> {
    if buf == 0 || buf.checked_add(u64::from(len)).is_none() {
        return Err(87);
    }
    let owner = rt::pid();
    match class {
        2 | 9 if len >= if class == 2 { 64 } else { 144 } => {
            let flags = get::<u32>(buf + 16).ok_or(87u32)?;
            let limit = get::<u32>(buf + 40).ok_or(87u32)?;
            let memory = if class == 9 {
                get::<u64>(buf + 112).ok_or(87u32)?
            } else {
                0
            };
            let result = JOBS.lock().set_limits(owner, h, flags, limit, memory);
            trace_limits(class, flags, result);
            result
        }
        4 if len >= 4 => {
            JOBS.lock().limits(owner, h)?;
            let bits = get::<u32>(buf).ok_or(87u32)?;
            let result = if bits == 0 { Ok(()) } else { Err(50) };
            trace_limits(class, bits, result);
            result
        }
        7 if len >= 16 => {
            let [key, port] = get::<[u64; 2]>(buf).ok_or(87u32)?;
            if !ports::is_iocp_handle(port) {
                return Err(6);
            }
            let events = JOBS.lock().associate(owner, h, port, key)?;
            post(events);
            Ok(())
        }
        2 | 4 | 7 | 9 => Err(24),
        _ => Err(50),
    }
}
fn trace_limits(class: u32, flags: u32, result: Result<(), u32>) {
    if crate::browser_guest::wait_tracing::enabled() {
        crate::application_runtime::log_line(format_args!(
            "AluminOS: win64-job pid={} class={class} flags={flags:#x} error={}",
            rt::pid(),
            result.err().unwrap_or(0)
        ));
    }
}

pub(crate) fn query(h: u64, class: u32, buf: u64, len: u32, returned: u64) -> Result<(), u32> {
    let (flags, limit, memory) = JOBS.lock().limits(rt::pid(), h)?;
    let needed = match class {
        2 => 64,
        4 => 4,
        9 => 144,
        _ => return Err(50),
    };
    put(returned, needed);
    if len < needed {
        return Err(24);
    }
    if buf == 0 || buf.checked_add(u64::from(needed)).is_none() {
        return Err(87);
    }
    copy(buf, &[0u8; 144][..needed as usize]);
    if class != 4 {
        put(buf + 16, flags);
        put(buf + 40, limit);
        if class == 9 {
            put(buf + 112, memory);
        }
    }
    Ok(())
}

pub(crate) fn contains(process: u64, h: u64) -> Result<bool, u32> {
    let target = pid(process)?;
    JOBS.lock().contains(rt::pid(), h, target)
}
pub(crate) fn assign(h: u64, process: u64) -> Result<(), u32> {
    let target = pid(process)?;
    if target != processes::primary_pid()
        && !processes::with_child(target, |c| !c.exited).unwrap_or(false)
    {
        return Err(6);
    }
    let events = JOBS.lock().join(rt::pid(), target, false, &[h])?;
    post(events);
    Ok(())
}
pub(crate) fn start(parent: u32, child: u32, jobs: &[u64]) -> Result<(), u32> {
    let (events, limit) = {
        let mut state = JOBS.lock();
        let events = state.join(parent, child, true, jobs)?;
        (events, state.memory_limit(child))
    };
    if let Some(limit) = limit {
        ACCOUNTS
            .lock()
            .insert(child, Arc::new(Mutex::new(Commit::new(limit))));
        LIMITED.store(true, Ordering::Release);
    }
    post(events);
    Ok(())
}

pub(crate) fn terminate(h: u64, code: u32) -> Result<(), u32> {
    let targets = JOBS.lock().members(rt::pid(), h)?;
    stop(targets, code);
    Ok(())
}
pub(crate) fn close(owner: u32, h: u64) -> Result<(), u32> {
    let targets = JOBS.lock().close(owner, h)?;
    stop(targets, 1);
    Ok(())
}
pub(crate) fn retire(pid: u32) {
    {
        let mut accounts = ACCOUNTS.lock();
        accounts.remove(&pid);
        LIMITED.store(!accounts.is_empty(), Ordering::Release);
    }
    let (events, owned) = {
        let mut jobs = JOBS.lock();
        (jobs.leave(pid), jobs.owned(pid))
    };
    post(events);
    for h in owned {
        let _ = close(pid, h);
    }
}
