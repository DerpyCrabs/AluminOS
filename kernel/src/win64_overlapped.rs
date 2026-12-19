//! Completion shared by pipes and Winsock. Callers hold the object registry
//! until status and completion packets are visible, then drop the wake list.
#![forbid(unsafe_code)]

use crate::win64_extended::{get, put};
use crate::win64_runtime::cp2077 as rt;
use crate::win64_sync_once as ports;
use alloc::vec::Vec;
use aluminos_win64::derpl_ffi::process_sync::*;
use core::sync::atomic::{AtomicU64, Ordering};

pub const PENDING: u64 = 0x103;
pub const CANCELLED: u32 = 995;

static BEGIN_REJECTED: AtomicU64 = AtomicU64::new(0);
static FINISH_DROPPED: AtomicU64 = AtomicU64::new(0);

pub(crate) fn describe(out: &mut impl core::fmt::Write) {
    let rejected = BEGIN_REJECTED.load(Ordering::Relaxed);
    let dropped = FINISH_DROPPED.load(Ordering::Relaxed);
    let _ = writeln!(
        out,
        "win64-overlapped begin_rejected={rejected} finish_dropped={dropped}"
    );
}

#[derive(Default)]
pub struct WakeList(Vec<(u32, u64)>);

impl Drop for WakeList {
    fn drop(&mut self) {
        for (pid, event) in self.0.drain(..) {
            rt::set_event_for_pid(pid, event);
        }
    }
}

pub struct Completion {
    pid: u32,
    over: u64,
    event: u64,
    ticket: u64,
    queue: Option<u64>,
}

impl Completion {
    pub fn begin(pid: u32, handle: u64, modes: u8, over: u64) -> Result<Self, u32> {
        if over < 0x10000
            || over.checked_add(32).is_none()
            || !rt::is_overlapped_writable(pid, over, 32)
        {
            let n = BEGIN_REJECTED.fetch_add(1, Ordering::Relaxed);
            if n < 16 {
                crate::application_runtime::log_line(format_args!(
                    "AluminOS: win64-overlapped-reject op=begin pid={pid} h={handle:#x} over={over:#x}"
                ));
            }
            return Err(87);
        }
        let event = get::<u64>(over + 24).ok_or(87u32)?;
        if event & !1 != 0 && !rt::reset_event(event & !1) {
            return Err(6);
        }
        let queue = ports::association(pid, handle).map(|q| q.0);
        if modes != 0 && queue.is_some() {
            let r = wps_io_modes(pid, handle, modes.into());
            if r.error != 0 {
                return Err(r.error);
            }
        }
        let r = wps_io_begin(pid, rt::full_tid(), handle, over, event & 1, true);
        if r.error != 0 {
            return Err(r.error);
        }
        put(over + 8, 0u64);
        put(over, r.extra);
        Ok(Self {
            pid,
            over,
            event,
            ticket: r.value,
            queue,
        })
    }
    pub fn finish(self, result: Result<usize, u32>, immediate: bool, wake: &mut WakeList) {
        let n = result.unwrap_or(0) as u32;
        let error = result.err().unwrap_or(0);
        if wps_io_finish(self.pid, self.ticket, error, n, immediate).error != 0 {
            return;
        }
        let r = wps_io_claim(self.pid, self.ticket, &mut [], &mut []);
        if r.error != 0 {
            return;
        }
        if !rt::is_overlapped_writable(self.pid, self.over, 16) {
            let n = FINISH_DROPPED.fetch_add(1, Ordering::Relaxed);
            if n < 16 {
                crate::application_runtime::log_line(format_args!(
                    "AluminOS: win64-overlapped-reject op=finish pid={} over={:#x}",
                    self.pid, self.over
                ));
            }
            wps_io_publish(self.pid, self.ticket, false);
            return;
        }
        put(self.over + 8, r.extra);
        put(self.over, r.value);
        if wps_io_publish(self.pid, self.ticket, true).error != 0 {
            wps_io_publish(self.pid, self.ticket, false);
            FINISH_DROPPED.fetch_add(1, Ordering::Relaxed);
            return;
        }
        if immediate && error != 0 {
            return;
        }
        if self.event & !1 != 0 {
            wake.0.push((self.pid, self.event & !1));
        }
        if self.event & 1 == 0
            && let Some(q) = self.queue.and_then(ports::queue_wake)
        {
            wake.0.push(q);
        }
    }
}
