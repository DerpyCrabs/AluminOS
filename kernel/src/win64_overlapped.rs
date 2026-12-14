//! Completion shared by pipes and Winsock. Callers hold the object registry
//! until status and completion packets are visible, then drop the wake list.
#![forbid(unsafe_code)]

use crate::win64_extended::{get, put};
use crate::win64_runtime::cp2077 as rt;
use crate::win64_sync_once as ports;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, Ordering};

pub const PENDING: u64 = 0x103;
pub const CANCELLED: u32 = 995;

static BEGIN_REJECTED: AtomicU64 = AtomicU64::new(0);
static FINISH_DROPPED: AtomicU64 = AtomicU64::new(0);

pub(crate) fn describe(out: &mut impl core::fmt::Write) {
    let rejected = BEGIN_REJECTED.load(Ordering::Relaxed);
    let dropped = FINISH_DROPPED.load(Ordering::Relaxed);
    let _ = writeln!(out, "win64-overlapped begin_rejected={rejected} finish_dropped={dropped}");
}

#[derive(Default)]
pub struct WakeList(Vec<u64>);

impl Drop for WakeList {
    fn drop(&mut self) {
        for event in self.0.drain(..) {
            rt::set_event(event);
        }
    }
}

pub struct Completion {
    pid: u32,
    over: u64,
    event: u64,
    skip_success: bool,
    port: Option<(u64, u64)>,
}

impl Completion {
    pub fn begin(pid: u32, handle: u64, modes: u8, over: u64) -> Result<Self, u32> {
        if over < 0x10000 || over.checked_add(32).is_none() || !rt::is_overlapped_writable(pid, over, 32) {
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
        let port = ports::association(pid, handle);
        put(over + 8, 0u64);
        put(over, PENDING);
        Ok(Self {
            pid,
            over,
            event,
            skip_success: modes & 1 != 0,
            port,
        })
    }

    pub fn associated(&self) -> bool {
        self.port.is_some()
    }

    pub fn finish(self, result: Result<usize, u32>, immediate: bool, wake: &mut WakeList) {
        if !rt::is_overlapped_writable(self.pid, self.over, 16) {
            let n = FINISH_DROPPED.fetch_add(1, Ordering::Relaxed);
            if n < 16 {
                crate::application_runtime::log_line(format_args!(
                    "AluminOS: win64-overlapped-reject op=finish pid={} over={:#x}",
                    self.pid, self.over
                ));
            }
            return;
        }
        let n = result.unwrap_or(0);
        let error = result.err().unwrap_or(0);
        let status: u64 = match error {
            0 => 0,
            CANCELLED => 0xc0000120,
            6 => 0xc0000008,
            233 => 0xc00000b0,
            10040 => 0x80000005, // WSAEMSGSIZE / STATUS_BUFFER_OVERFLOW
            10054 => 0xc000020d,
            10053 => 0xc0000241,
            _ => 0xc000014b,
        };
        put(self.over + 8, n as u64);
        put(self.over, status);
        if immediate && error != 0 {
            return;
        }
        if self.event & !1 != 0 {
            wake.0.push(self.event & !1);
        }
        if self.event & 1 == 0
            && !(immediate && self.skip_success)
            && let Some((id, key)) = self.port
            && let Some(signal) = ports::enqueue(id, n as u32, key, self.over, error)
        {
            wake.0.push(signal);
        }
    }
}
