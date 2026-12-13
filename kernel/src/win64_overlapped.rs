//! Completion shared by pipes and Winsock. Callers hold the object registry
//! until status and completion packets are visible, then drop the wake list.
#![forbid(unsafe_code)]

use crate::win64_extended::{get, put};
use crate::win64_runtime::cp2077 as rt;
use crate::win64_sync_once as ports;
use alloc::vec::Vec;

pub const PENDING: u64 = 0x103;
pub const CANCELLED: u32 = 995;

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
    over: u64,
    event: u64,
    skip_success: bool,
    port: Option<(u64, u64)>,
}

impl Completion {
    pub fn begin(pid: u32, handle: u64, modes: u8, over: u64) -> Result<Self, u32> {
        if over < 0x10000 || over.checked_add(32).is_none() {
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
