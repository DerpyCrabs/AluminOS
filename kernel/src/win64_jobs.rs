#![forbid(unsafe_code)]
use crate::{
    win64_extended::{copy, get, put},
    win64_multiprocess as processes,
    win64_runtime::cp2077 as rt,
    win64_sync_once as ports,
};
use aluminos_win64::jobs::{END, FIRST};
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
    let _ = crate::derpl_bridge::wj_release_thread(pid, tid);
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

fn ensure_registered(pid: u32) {
    if pid != 0 && crate::derpl_bridge::wj_process(pid).error != 0 {
        let mut empty = crate::derpl_bridge::WjJobList { handles: [0; 64] };
        let _ = crate::derpl_bridge::wj_start(0, pid, 0, &mut empty);
    }
}

fn drain_effects() {
    loop {
        let ev = crate::derpl_bridge::wj_pop_notice();
        if ev.code == 0 {
            break;
        }
        if let Some((owner, wake)) =
            ports::enqueue(ev.port, ev.code, ev.key, u64::from(ev.pid), 0)
        {
            rt::set_event_for_pid(owner, wake);
        }
    }
    loop {
        let mut code = 0u32;
        let pid = crate::derpl_bridge::wj_pop_kill_pid(&mut code);
        if pid == 0 {
            break;
        }
        if pid == processes::primary_pid() {
            crate::win64_runtime::request_shutdown();
        } else if let Some(event) = processes::mark_child_exited(pid, code) {
            rt::set_event(event);
        }
    }
}

pub(crate) fn reset() {
    crate::derpl_bridge::wj_reset();
    ACCOUNTS.lock().clear();
    LIMITED.store(false, Ordering::Release);
}
pub(crate) fn is_handle(h: u64) -> bool {
    (FIRST..END).contains(&h)
}
pub(crate) fn valid(h: u64) -> bool {
    crate::derpl_bridge::wj_query(rt::pid(), h).error == 0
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
    let owner = rt::pid();
    ensure_registered(owner);
    let mut handle = 0u64;
    let err = crate::derpl_bridge::wj_create(owner, &mut handle);
    if err == 0 {
        Ok(handle)
    } else {
        Err(err)
    }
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
            let process = if class == 9 {
                get::<u64>(buf + 112).ok_or(87u32)?
            } else {
                0
            };
            let total = if class == 9 {
                get::<u64>(buf + 120).ok_or(87u32)?
            } else {
                0
            };
            let err = crate::derpl_bridge::wj_set_limits(
                owner,
                h,
                crate::derpl_bridge::WjLimits {
                    flags,
                    active: limit,
                    process,
                    total,
                },
            );
            let result = if err == 0 { Ok(()) } else { Err(err) };
            trace_limits(class, flags, result);
            result
        }
        4 if len >= 4 => {
            let q = crate::derpl_bridge::wj_query(owner, h);
            if q.error != 0 {
                return Err(q.error);
            }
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
            let err = crate::derpl_bridge::wj_associate(owner, h, port, key);
            drain_effects();
            if err == 0 { Ok(()) } else { Err(err) }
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
    let info = crate::derpl_bridge::wj_query(rt::pid(), h);
    if info.error != 0 {
        return Err(info.error);
    }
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
        put(buf + 16, info.flags);
        put(buf + 40, info.active_limit);
        if class == 9 {
            put(buf + 112, info.process_limit);
            put(buf + 120, info.job_limit);
            put(buf + 128, info.process_peak);
            put(buf + 136, info.peak);
        }
    }
    Ok(())
}

pub(crate) fn contains(process: u64, h: u64) -> Result<bool, u32> {
    let target = pid(process)?;
    let mut yes = false;
    let err = crate::derpl_bridge::wj_contains(rt::pid(), h, target, &mut yes);
    if err == 0 { Ok(yes) } else { Err(err) }
}
pub(crate) fn assign(h: u64, process: u64) -> Result<(), u32> {
    let target = pid(process)?;
    if target != processes::primary_pid()
        && !processes::with_child(target, |c| !c.exited).unwrap_or(false)
    {
        return Err(6);
    }
    let err = crate::derpl_bridge::wj_assign(rt::pid(), h, target);
    drain_effects();
    if err == 0 { Ok(()) } else { Err(err) }
}
pub(crate) fn start(parent: u32, child: u32, jobs: &[u64]) -> Result<(), u32> {
    ensure_registered(parent);
    if jobs.len() > 64 {
        return Err(87);
    }
    let mut list = crate::derpl_bridge::WjJobList { handles: [0; 64] };
    for (dst, &h) in list.handles.iter_mut().zip(jobs.iter()) {
        *dst = h;
    }
    let err = crate::derpl_bridge::wj_start(parent, child, jobs.len() as u32, &mut list);
    if err != 0 {
        drain_effects();
        return Err(err);
    }
    let info = crate::derpl_bridge::wj_process(child);
    if info.error == 0 && info.process_limit != u64::MAX {
        ACCOUNTS
            .lock()
            .insert(child, Arc::new(Mutex::new(Commit::new(info.process_limit))));
        LIMITED.store(true, Ordering::Release);
    }
    drain_effects();
    Ok(())
}

pub(crate) fn terminate(h: u64, code: u32) -> Result<(), u32> {
    let err = crate::derpl_bridge::wj_terminate(rt::pid(), h, code);
    drain_effects();
    if err == 0 { Ok(()) } else { Err(err) }
}
pub(crate) fn close(owner: u32, h: u64) -> Result<(), u32> {
    let err = crate::derpl_bridge::wj_close(owner, h);
    drain_effects();
    if err == 0 { Ok(()) } else { Err(err) }
}
pub(crate) fn retire(pid: u32) {
    {
        let mut accounts = ACCOUNTS.lock();
        accounts.remove(&pid);
        LIMITED.store(!accounts.is_empty(), Ordering::Release);
    }
    let _ = crate::derpl_bridge::wj_retire_process(pid);
    drain_effects();
}
