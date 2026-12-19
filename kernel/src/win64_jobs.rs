#![forbid(unsafe_code)]
use crate::{
    win64_extended::{copy, get, put},
    win64_multiprocess as processes,
    win64_runtime::cp2077 as rt,
    win64_sync_once as ports,
};
use aluminos_win64::jobs::{END, FIRST};
use spin::Mutex;

use alloc::{collections::BTreeMap, sync::Arc, vec::Vec};
use aluminos_win64::{commit::Reservations, derpl_ffi::process_sync::*};
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

// Commit classes shared with the process engine.
const THREAD: u32 = 1;
const VIEW: u32 = 2;
const IMAGE: u32 = 3;
const HEAP: u32 = 4;
const PRIVATE: u32 = 5;

static NEXT_KEY: AtomicU64 = AtomicU64::new(1);
static ENABLED: AtomicBool = AtomicBool::new(false);
static ACCOUNTS: Mutex<BTreeMap<u32, Arc<Mutex<Account>>>> = Mutex::new(BTreeMap::new());

pub(crate) struct Account {
    pid: u32,
    heaps: BTreeMap<u64, u64>,
    reservations: Reservations,
    private: Vec<(u64, u64)>,
}

#[inline]
pub(crate) fn enabled() -> bool {
    ENABLED.load(Ordering::Acquire)
}

pub(crate) fn account(pid: u32) -> Option<Arc<Mutex<Account>>> {
    if !enabled() {
        return None;
    }
    ACCOUNTS.lock().get(&pid).cloned()
}

fn track_member(accounts: &mut BTreeMap<u32, Arc<Mutex<Account>>>, pid: u32) {
    if wps_job_contains(pid, 0, pid).value != 0 {
        accounts.entry(pid).or_insert_with(|| {
            Arc::new(Mutex::new(Account {
                pid,
                heaps: BTreeMap::new(),
                reservations: Reservations::default(),
                private: Vec::new(),
            }))
        });
        ENABLED.store(true, Ordering::Release);
    }
}

// DerpL debits all memberships at reserve time. Only an unpublished ticket
// can roll back. Published images are purged at process retirement.
pub(crate) struct Charge {
    pid: u32,
    ticket: u64,
}

impl Charge {
    fn reserve(pid: u32, kind: u32, key: u64, bytes: u64) -> Option<Self> {
        let r = wps_charge_reserve(pid, kind, key, bytes);
        if r.error != 0 {
            notify();
            return None;
        }
        Some(Self {
            pid,
            ticket: r.value,
        })
    }

    pub(crate) fn image(pid: u32, bytes: u64) -> Option<Self> {
        if account(pid).is_none() {
            return Some(Self { pid, ticket: 0 });
        }
        Self::reserve(pid, IMAGE, NEXT_KEY.fetch_add(1, Ordering::Relaxed), bytes)
    }

    pub(crate) fn publish(mut self) -> bool {
        if self.ticket != 0 && wps_charge_publish(self.pid, self.ticket, 0, true).error != 0 {
            return false;
        }
        self.ticket = 0;
        true
    }
}

impl Drop for Charge {
    fn drop(&mut self) {
        if self.ticket != 0 {
            let _ = wps_charge_publish(self.pid, self.ticket, 0, false);
        }
    }
}

impl Account {
    pub(crate) fn heap_alloc(&mut self, bytes: u64, make: impl FnOnce() -> u64) -> u64 {
        // The address is unknown until after admission. Keep just its lease key.
        let key = NEXT_KEY.fetch_add(1, Ordering::Relaxed);
        let Some(charge) = Charge::reserve(self.pid, HEAP, key, bytes) else {
            return 0;
        };
        let address = make();
        if address == 0 || !charge.publish() {
            return 0;
        }
        self.heaps.insert(address, key);
        address
    }

    pub(crate) fn heap_free(&mut self, address: u64, free: impl FnOnce() -> i32) -> i32 {
        let ok = free();
        if ok != 0
            && let Some(key) = self.heaps.remove(&address)
        {
            let _ = wps_charge_release(self.pid, HEAP, key, 0);
        }
        ok
    }

    pub(crate) fn virtual_alloc(
        &mut self,
        start: u64,
        bytes: u64,
        reserve: bool,
        commit: bool,
        make: impl FnOnce() -> u64,
    ) -> u64 {
        let mut pending = None;
        let address = self
            .reservations
            .virtual_alloc(start, bytes, reserve, commit, |delta| {
                if delta != 0 {
                    let key = NEXT_KEY.fetch_add(1, Ordering::Relaxed);
                    let Some(charge) = Charge::reserve(self.pid, PRIVATE, key, delta) else {
                        return 0;
                    };
                    pending = Some((charge, key, delta));
                }
                make()
            });
        if address != 0
            && let Some((charge, key, delta)) = pending
        {
            if !charge.publish() {
                return 0;
            }
            self.private.push((key, delta));
        }
        address
    }

    pub(crate) fn virtual_free(
        &mut self,
        base: u64,
        bytes: u64,
        release: bool,
        free: impl FnOnce() -> i32,
    ) -> i32 {
        let (ok, mut refund) = self.reservations.virtual_free(base, bytes, release, free);
        // PRIVATE leases are fungible within a PID. A single decommit can
        // cross several commits, or split one. Never pass zero (release all).
        while refund != 0 {
            let Some((key, remaining)) = self.private.last_mut() else {
                return 0;
            };
            let amount = refund.min(*remaining);
            if wps_charge_release(self.pid, PRIVATE, *key, amount).error != 0 {
                return 0;
            }
            refund -= amount;
            *remaining -= amount;
            if *remaining == 0 {
                self.private.pop();
            }
        }
        ok
    }
}

pub(crate) fn thread(pid: u32, tid: u64, bytes: u64) -> bool {
    account(pid).is_none() || Charge::reserve(pid, THREAD, tid, bytes).is_some_and(Charge::publish)
}

pub(crate) fn release_thread(pid: u32, tid: u64) {
    if account(pid).is_some() {
        let _ = wps_charge_release(pid, THREAD, tid, 0);
    }
}

pub(crate) fn view(base: u64, bytes: usize) -> bool {
    let pid = rt::pid();
    account(pid).is_none()
        || (bytes as u64)
            .checked_next_multiple_of(4096)
            .and_then(|size| Charge::reserve(pid, VIEW, base, size))
            .is_some_and(Charge::publish)
}

pub(crate) fn release_view(pid: u32, base: u64) {
    if account(pid).is_some() {
        let _ = wps_charge_release(pid, VIEW, base, 0);
    }
}

fn value(r: WpsResult) -> Result<u64, u32> {
    if r.error == 0 {
        Ok(r.value)
    } else {
        Err(r.error)
    }
}
static NOTICES: Mutex<Vec<u64>> = Mutex::new(Vec::new());
fn notify() {
    let queues = NOTICES.lock().clone();
    for (owner, wake) in queues.into_iter().filter_map(ports::pending_wake) {
        rt::set_event_for_pid(owner, wake);
    }
}
pub(crate) fn reset() {
    NOTICES.lock().clear();
    ACCOUNTS.lock().clear();
    ENABLED.store(false, Ordering::Release);
}
pub(crate) fn is_handle(h: u64) -> bool {
    (FIRST..END).contains(&h)
}
pub(crate) fn valid(h: u64) -> bool {
    wps_job_query(rt::pid(), h, &mut []).error == 0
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
    value(wps_job_create(owner))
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
            let result = value(wps_job_limits(owner, h, flags, limit, process, total)).map(|_| ());
            trace_limits(class, flags, result);
            result
        }
        4 if len >= 4 => {
            let q = wps_job_query(owner, h, &mut []);
            if q.error != 0 {
                return Err(q.error);
            }
            let bits = get::<u32>(buf).ok_or(87u32)?;
            let result = if bits == 0 { Ok(()) } else { Err(50) };
            trace_limits(class, bits, result);
            result
        }
        7 if len >= 16 => {
            let [key, queue] = get::<[u64; 2]>(buf).ok_or(87u32)?;
            ports::queue_wake(queue).ok_or(6u32)?;
            value(wps_job_associate(owner, h, queue, key))?;
            let mut ids = NOTICES.lock();
            if !ids.contains(&queue) {
                ids.push(queue);
            }
            drop(ids);
            notify();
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
    let mut data = [0; 6];
    let info = wps_job_query(rt::pid(), h, &mut data);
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
        put(buf + 40, info.extra as u32);
        if class == 9 {
            put(buf + 112, data[0]);
            put(buf + 120, data[1]);
            put(buf + 128, data[4]);
            put(buf + 136, data[3]);
        }
    }
    Ok(())
}

pub(crate) fn contains(process: u64, h: u64) -> Result<bool, u32> {
    let target = pid(process)?;
    value(wps_job_contains(rt::pid(), h, target)).map(|n| n != 0)
}
pub(crate) fn assign(h: u64, process: u64) -> Result<(), u32> {
    let target = pid(process)?;
    if target != processes::primary_pid()
        && !processes::with_child(target, |c| !c.exited).unwrap_or(false)
    {
        return Err(6);
    }
    let mut accounts = ACCOUNTS.lock();
    let err = wps_job_join(rt::pid(), target, false, &[h]).error;
    if err == 0 {
        track_member(&mut accounts, target);
    }
    drop(accounts);
    notify();
    if err == 0 { Ok(()) } else { Err(err) }
}
pub(crate) fn start(parent: u32, child: u32, jobs: &[u64]) -> Result<(), u32> {
    if jobs.len() > 64 {
        return Err(87);
    }
    let mut accounts = ACCOUNTS.lock();
    let err = wps_job_join(parent, child, true, jobs).error;
    if err == 0 {
        track_member(&mut accounts, child);
    }
    drop(accounts);
    notify();
    if err == 0 { Ok(()) } else { Err(err) }
}

pub(crate) fn duplicate(
    src_proc: u64,
    h: u64,
    dst_proc: u64,
    options: u32,
    has_output: bool,
) -> Result<u64, u32> {
    let src = processes::process_target(src_proc, 0x40)?;
    let result = processes::process_target(dst_proc, 0x40).and_then(|dst| {
        if options & !3 != 0 || !has_output {
            return Err(87);
        }
        if dst != processes::primary_pid()
            && !processes::with_child(dst, |c| !c.exited).unwrap_or(false)
        {
            return Err(6);
        }
        value(wps_duplicate(src, h, dst, rt::full_tid(), 0, false, 2))
    });
    // Take the new reference before close, including for kill-on-close jobs.
    if options & 1 != 0 {
        let _ = close(src, h);
    }
    result
}

fn finish(owner: u32, h: u64, code: u32, f: impl FnOnce() -> WpsResult) -> Result<(), u32> {
    let n = value(wps_job_members(owner, h, &mut []))?;
    let mut members = alloc::vec![0;n as usize];
    let count = wps_job_members(owner, h, &mut members).extra as usize;
    value(f())?;
    for &pid in &members[..count] {
        if wps_process_state(pid).flags == 0 {
            continue;
        }
        if pid == processes::primary_pid() {
            crate::win64_runtime::request_shutdown();
        } else if let Some(event) = processes::job_stopped(pid, code) {
            rt::set_event(event);
        }
    }
    notify();
    Ok(())
}
pub(crate) fn terminate(h: u64, code: u32) -> Result<(), u32> {
    let owner = rt::pid();
    finish(owner, h, code, || wps_job_terminate(owner, h, code))
}
pub(crate) fn close(owner: u32, h: u64) -> Result<(), u32> {
    finish(owner, h, 0, || wps_close(owner, h))
}
pub(crate) fn retire(pid: u32) {
    let mut accounts = ACCOUNTS.lock();
    accounts.remove(&pid);
    ENABLED.store(!accounts.is_empty(), Ordering::Release);
    drop(accounts);
    notify();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aggregate_commit_includes_inherited_members_and_refunds_exact_deltas() {
        let (owner, first, second) = (7200, 7201, 7202);
        for (pid, parent) in [(owner, 0), (first, owner), (second, first)] {
            value(wps_process_create(pid, parent, true)).unwrap();
        }
        let job = value(wps_job_create(owner)).unwrap();
        value(wps_job_limits(owner, job, 0x200, 0, 0, 16)).unwrap();
        start(owner, first, &[job]).unwrap();
        start(first, second, &[]).unwrap();
        let stats = || {
            let mut fields = [0; 6];
            value(wps_job_query(owner, job, &mut fields)).unwrap();
            fields
        };
        let usage = || stats()[2];
        let account = account(first).unwrap();
        assert!(thread(second, 99, 4));
        assert_eq!(account.lock().heap_alloc(4, || 0), 0);
        assert_eq!(usage(), 4);
        assert_eq!(account.lock().heap_alloc(4, || 42), 42);
        assert_eq!(
            account.lock().virtual_alloc(0, 32, true, false, || 100),
            100
        );
        assert_eq!(
            account.lock().virtual_alloc(100, 6, false, true, || 100),
            100
        );
        assert_eq!(
            account.lock().virtual_alloc(104, 4, false, true, || 104),
            104
        );
        assert_eq!(
            account.lock().virtual_alloc(104, 4, false, true, || 104),
            104
        );
        assert!(!thread(second, 100, 1));
        let q = stats();
        assert_eq!((q[2], q[3], q[4]), (16, 16, 12));
        assert_eq!(account.lock().virtual_free(102, 4, false, || 1), 1);
        assert_eq!(usage(), 12);
        assert_eq!(account.lock().virtual_alloc(102, 4, false, true, || 0), 0);
        assert_eq!(usage(), 12);
        assert_eq!(account.lock().virtual_free(100, 0, true, || 1), 1);
        assert_eq!(usage(), 8);
        assert_eq!(account.lock().heap_free(42, || 0), 0);
        assert_eq!(usage(), 8);
        assert_eq!(account.lock().heap_free(42, || 1), 1);
        release_thread(second, 99);
        assert_eq!(usage(), 0);
        drop(Charge::image(first, 8).unwrap());
        assert_eq!(usage(), 0);
        assert!(Charge::image(first, 8).unwrap().publish());
        assert_eq!(usage(), 8);
        wps_process_exit(first, 0);
        retire(first);
        assert_eq!(usage(), 0);
        retire(second);
        retire(owner);
        for pid in [first, second, owner] {
            wps_process_exit(pid, 0);
            wps_reap(pid);
        }
    }
}
