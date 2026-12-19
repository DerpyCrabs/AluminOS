//! Propagate Winsock event changes to the process's waitable kernel handles.
use super::*;

pub(super) fn ensure(h: u64) -> Result<(), i32> {
    if h == 0 {
        return Ok(());
    }
    let pid = owner();
    if rt::security_sync_id(h).is_none() {
        return Err(6);
    }
    if wws_event_state(pid, h).error != 0 {
        value(wws_create_event(pid, h))?;
    }
    Ok(())
}

pub(super) fn deliver() {
    loop {
        let signal = wws_next_signal();
        if signal.handle == 0 {
            break;
        }
        if signal.set {
            rt::set_event_for_pid(signal.pid, signal.handle);
        } else {
            rt::reset_event(signal.handle);
        }
    }
}

pub(super) fn create() -> Result<u64, i32> {
    let h = rt::event(0, 0, 1);
    if h == 0 {
        return Err(WSAEINVAL);
    }
    if let Err(e) = value(wws_create_event(owner(), h)) {
        rt::close_sync_handle(h);
        return Err(e);
    }
    Ok(h)
}

pub(super) fn change(h: u64, mode: u32) -> i32 {
    let result = kernel(|_| {
        overlapped::event_update(|| {
            ensure(h)?;
            let pid = rt::pid();
            let r = match mode {
                1 => wws_set_event(pid, h),
                2 => wws_reset_event(pid, h),
                _ => wws_close_event(pid, h),
            };
            value(r)?;
            if mode == 3 {
                rt::close_sync_handle(h);
            }
            Ok(1)
        })
    });
    finish(result, 0) as i32
}

fn fd_set(p: u64) -> Result<Vec<u8>, i32> {
    if p == 0 {
        return Ok(Vec::new());
    }
    let n = get::<u32>(p).ok_or(WSAEFAULT)?;
    let size = if n == 0 || n > 64 {
        4
    } else {
        8 + 8 * n as usize
    };
    read(p, size)
}

pub(super) fn contains(p: u64, h: u64) -> bool {
    fd_set(p).is_ok_and(|set| wws_fd_is_set(&set, h))
}

pub(super) fn select_sets(rd: u64, wr: u64, ex: u64, time: u64) -> Result<u64, i32> {
    let timeout = if time == 0 {
        u64::MAX
    } else {
        let t = get::<aluminos_win64::winsock::TimeVal>(time).ok_or(WSAEFAULT)?;
        value(wws_timeval(t.tv_sec, t.tv_usec))?.saturating_mul(1000)
    };
    let [mut r, mut w, mut x] = [fd_set(rd)?, fd_set(wr)?, fd_set(ex)?];
    let count = wait(timeout, |expired| {
        wws_select(rt::pid(), &mut r, &mut w, &mut x, expired)
    })?;
    for (p, set) in [(rd, r), (wr, w), (ex, x)] {
        if !set.is_empty() {
            copy(p, &set);
        }
    }
    Ok(count)
}

pub(super) fn poll(p: u64, n: u32, timeout: i32) -> Result<u64, i32> {
    if n > 1024 {
        return Err(WSAEINVAL);
    }
    let mut entries = read(p, n as usize * 16)?;
    let ns = if timeout < 0 {
        u64::MAX
    } else {
        timeout as u64 * 1_000_000
    };
    let count = wait(ns, |expired| wws_poll(rt::pid(), &mut entries, expired))?;
    copy(p, &entries);
    Ok(count)
}

pub(super) fn multiple(p: u64, count: u32, all: bool, timeout: u32) -> Result<u64, i32> {
    if p == 0 || count == 0 || count > 64 {
        return Err(WSAEINVAL);
    }
    let mut ids = [0; 64];
    let ids = &mut ids[..count as usize];
    for (i, h) in ids.iter_mut().enumerate() {
        *h = get(p.checked_add(i as u64 * 8).ok_or(WSAEFAULT)?).ok_or(WSAEFAULT)?;
        ensure(*h)?;
    }
    let ns = if timeout == u32::MAX {
        u64::MAX
    } else {
        u64::from(timeout) * 1_000_000
    };
    wait(ns, |expired| wws_wait_events(rt::pid(), ids, all, expired))
}
