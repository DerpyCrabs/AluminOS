//! Ticket payloads and publication. Only the issuer supplies guest addresses.
//! No address is looked up via OVERLAPPED contents or a completion ticket.
use super::*;
use crate::win64_extended::{copy, fail, get, kernel, put, read_bytes};
use aluminos_libc_thread_runtime::NativeServices;
use core::sync::atomic::AtomicUsize;

// Publish before validating under the heap arena lock. Free/realloc consult
// this table under that same lock. Never call the allocator with PINS held.
// Each of the 512 outstanding requests can retain two allocations.
static PINS: Mutex<[Option<(u64, u64)>; 1024]> = Mutex::new([None; 1024]);

static PIN_COUNT: AtomicUsize = AtomicUsize::new(0);

pub(crate) fn pipe_range_pinned(addr: u64, len: usize) -> bool {
    if len == 0 {
        return false;
    }
    if crate::win64_winsock::range_pinned(addr, len) {
        return true;
    }
    if PIN_COUNT.load(Ordering::Acquire) == 0 {
        return false;
    }
    let end = addr.saturating_add(len as u64);
    crate::arch::runtime::with_local_interrupts_masked(|| {
        PINS.lock()
            .iter()
            .flatten()
            .any(|&(a, b)| a < end && addr < b)
    })
}

struct Pin {
    address: u64,
    slot: Option<usize>,
}
impl Pin {
    fn new(address: u64, len: usize) -> Result<Self, u32> {
        if len == 0 {
            return Ok(Self {
                address,
                slot: None,
            });
        }
        let end = address.checked_add(len as u64).ok_or(ARG)?;
        if address < 0x10000 {
            return Err(ARG);
        }
        // The issuing stack cannot be freed until retire_pipe_io has fenced
        // this full TID. Never trust a guest TEB for the bounds.
        if let Ok(stack) = crate::application_runtime::THREADS.get().current_stack()
            && stack.contains(address as usize, len)
        {
            return Ok(Self {
                address,
                slot: None,
            });
        }
        let slot = crate::arch::runtime::with_local_interrupts_masked(|| {
            let mut pins = PINS.lock();
            let index = pins.iter().position(Option::is_none).ok_or(FULL)?;
            pins[index] = Some((address, end));
            PIN_COUNT.fetch_add(1, Ordering::Release);
            Ok::<_, u32>(index)
        })?;
        let pin = Self {
            address,
            slot: Some(slot),
        };
        if !rt::is_overlapped_writable(rt::pid(), address, len) {
            return Err(ARG);
        }
        Ok(pin)
    }
}
impl Drop for Pin {
    fn drop(&mut self) {
        if let Some(slot) = self.slot {
            crate::arch::runtime::with_local_interrupts_masked(|| {
                PINS.lock()[slot] = None;
                PIN_COUNT.fetch_sub(1, Ordering::Release);
            });
        }
    }
}

struct Event {
    owner: u32,
    handle: u64,
}
impl Event {
    fn pin(handle: u64) -> Result<Self, u32> {
        let owner = rt::pid();
        let mut pin = 0;
        if handle != 0
            && (rt::security_sync_id(handle).is_none()
                || !rt::duplicate_handle(u64::MAX, handle, u64::MAX, &mut pin, 0, 0, 2))
        {
            return Err(INVALID);
        }
        Ok(Self { owner, handle: pin })
    }
}
impl Drop for Event {
    fn drop(&mut self) {
        if self.handle != 0 {
            rt::close_sync_handle_for_pid(self.owner, self.handle);
        }
    }
}

pub(super) struct Wake {
    event: Event,
    signal: bool,
    queue: Option<(u32, u64)>,
}
impl Wake {
    pub(super) fn deliver(self) {
        if self.signal && self.event.handle != 0 {
            rt::set_event_for_pid(self.event.owner, self.event.handle);
        }
        if let Some((owner, wake)) = self.queue {
            rt::set_event_for_pid(owner, wake);
        }
    }
}

pub(super) struct Submission {
    pub(super) pid: u32,
    pub(super) tid: u64,
    pub(super) handle: u64,
    ticket: u64,
    over: Pin,
    destination: Pin,
    event: Event,
    queue: Option<u64>,
    staging: Vec<u8>,
    claimed: bool,
    signal: bool,
}
impl Adapter {
    pub(super) fn discard(&mut self, retired: impl Fn(&Submission) -> bool) {
        self.pending.retain(|s| !retired(s));
    }
    pub(super) fn pump(&mut self, current: u64) -> Result<usize, u32> {
        let mut outcome = Err(PENDING);
        let mut i = 0;
        while i < self.pending.len() {
            let s = &mut self.pending[i];
            if !s.claimed {
                let mut addr = [0; 2];
                let r = wps_io_claim(s.pid, s.ticket, &mut s.staging, &mut addr);
                match r.error {
                    0 => {}
                    INVALID => {
                        self.pending.remove(i);
                        continue;
                    }
                    _ => {
                        i += 1;
                        continue;
                    }
                }
                if addr[0] != s.over.address || (addr[1] != 0 && addr[1] != s.destination.address) {
                    wps_io_publish(s.pid, s.ticket, false);
                    self.pending.remove(i);
                    continue;
                }
                if s.ticket == current {
                    outcome = if r.flags == 0 {
                        Ok(r.extra as usize)
                    } else {
                        Err(r.flags)
                    };
                }
                if r.extra != 0 && addr[1] != 0 {
                    let Some(data) = s.staging.get(..r.extra as usize) else {
                        wps_io_publish(s.pid, s.ticket, false);
                        self.pending.remove(i);
                        continue;
                    };
                    copy(addr[1], data);
                }
                put(addr[0] + 8, r.extra);
                put(addr[0], r.value);
                s.claimed = true;
            }
            if wps_io_publish(s.pid, s.ticket, true).error != 0 {
                break;
            }
            let s = self.pending.remove(i);
            let queue = s.queue.and_then(ports::queue_wake);
            self.wakes.push(Wake {
                event: s.event,
                signal: s.signal,
                queue,
            });
        }
        outcome
    }
}
pub(crate) fn flush_pipe_completions(_queue: u64) {
    with_gate(|_| ());
}
fn bytes(length: usize) -> Result<Vec<u8>, u32> {
    if length > MAX_PIPE_CAPACITY {
        return Err(FULL);
    }
    let mut buffer = Vec::new();
    buffer.try_reserve_exact(length).map_err(|_| FULL)?;
    buffer.resize(length, 0);
    Ok(buffer)
}

pub(crate) fn submit_io(
    handle: u64,
    over: u64,
    destination: u64,
    operation: Operation,
) -> Result<usize, u32> {
    submit(handle, over, destination, operation, None)
}

fn submit(
    handle: u64,
    over: u64,
    destination: u64,
    operation: Operation,
    response: Option<usize>,
) -> Result<usize, u32> {
    let (pid, tid) = (rt::pid(), rt::full_tid());
    let (op, snapshot, len) = match operation {
        Operation::Connect => (CONNECT, Vec::new(), 0),
        Operation::Read(n) => (READ, Vec::new(), n),
        Operation::Write(data) => (WRITE, data, response.unwrap_or(0)),
    };
    if snapshot.len() > MAX_PIPE_CAPACITY {
        return Err(FULL);
    }

    let staging = bytes(len)?;
    let over_pin = Pin::new(over, 32)?;
    let destination = Pin::new(destination, len)?;
    let raw = get::<u64>(over + 24).ok_or(ARG)?;
    let event = Event::pin(raw & !1)?;
    with_gate(|m| {
        value(wps_pipe_info(pid, handle, &mut []))?;
        if response.is_some() {
            check_read_access(pid, handle)?;
        }
        m.pending.try_reserve(1).map_err(|_| FULL)?;
        let begin = wps_io_begin(pid, tid, handle, over, raw & 1, true);
        let ticket = value(begin)?;
        if event.handle != 0 {
            rt::reset_event(event.handle);
        }
        put(over + 8, 0u64);
        put(over, begin.extra);
        let r = wps_pipe_submit(
            pid,
            ticket,
            if response.is_some() { 4 } else { op },
            &snapshot,
            destination.address,
            len as u32,
        );
        if r.error != 0 && r.error != PENDING {
            wps_io_finish(pid, ticket, r.error, 0, true);
        }
        let signal = r.error == 0 || r.error == PENDING;
        let queue = if signal && raw & 1 == 0 {
            ports::association(pid, handle).map(|a| a.0)
        } else {
            None
        };
        m.pending.push(Submission {
            pid,
            tid,
            handle,
            ticket,
            over: over_pin,
            destination,
            event,
            queue,
            staging,
            claimed: false,
            signal,
        });
        m.pump(ticket)
    })
}
pub(crate) fn cancel_io(handle: u64, over: u64, current_thread: bool) -> Result<(), u32> {
    with_gate(|_| {
        status(
            wps_io_cancel(
                rt::pid(),
                handle,
                if current_thread { rt::full_tid() } else { 0 },
                over,
            )
            .error,
        )
    })
}
#[allow(dead_code)]
pub(crate) fn io_status_for(handle: u64, over: u64) -> Result<u32, u32> {
    let _guard = GATE.lock();
    value(wps_io_status(rt::pid(), handle, over)).map(|n| n as u32)
}
#[allow(dead_code)]
pub(crate) fn io_status(over: u64) -> Result<u32, u32> {
    io_status_for(0, over)
}

fn synchronous(
    handle: u64,
    op: u32,
    src: &[u8],
    dst: &mut [u8],
    sleep: impl Fn(u32),
) -> Result<usize, u32> {
    let pid = rt::pid();
    let mut sent = 0;
    let mut waiting = false;
    loop {
        let r = with_gate(|_| match op {
            READ => wps_pipe_read(pid, handle, dst, false),
            WRITE => wps_pipe_write(pid, handle, &src[sent..]),
            _ => wps_pipe_connect(pid, handle, false),
        });
        match r.error {
            0 if op == WRITE => {
                sent += r.value as usize;
                if sent == src.len()
                    || r.value == 0
                    || wps_pipe_info(pid, handle, &mut []).flags & 1 != 0
                {
                    return Ok(sent);
                }
            }
            0 => return Ok(r.value as usize),
            535 if waiting => return Ok(0),
            PENDING => {
                if SHUTDOWN.load(Ordering::Acquire) {
                    return Err(BROKEN_PIPE);
                }
                waiting = op == CONNECT;
                sleep(1);
            }
            _ if sent != 0 => return Ok(sent),
            e => return Err(e),
        }
    }
}
pub(crate) fn connect_named_pipe(
    handle: u64,
    over: u64,
    sleep_fn: impl Fn(u32),
) -> Result<(), u32> {
    if over != 0 {
        return submit_io(handle, over, 0, Operation::Connect).map(|_| ());
    }
    synchronous(handle, CONNECT, &[], &mut [], sleep_fn).map(|_| ())
}

pub(crate) fn named_pipe_read(
    handle: u64,
    dst: &mut [u8],
    sleep_fn: impl Fn(u32),
) -> Option<Result<usize, u32>> {
    is_named_pipe_handle_range(handle).then(|| synchronous(handle, READ, &[], dst, sleep_fn))
}

pub(crate) fn named_pipe_write(
    handle: u64,
    src: &[u8],
    sleep_fn: impl Fn(u32),
) -> Option<Result<usize, u32>> {
    is_named_pipe_handle_range(handle).then(|| synchronous(handle, WRITE, src, &mut [], sleep_fn))
}

#[allow(dead_code)]
pub(crate) fn transact_named_pipe(
    handle: u64,
    input: u64,
    in_len: u32,
    output: u64,
    out_len: u32,
    read: u64,
    over: u64,
) -> u32 {
    kernel(|_| {
        let (in_len, out_len) = (in_len as usize, out_len as usize);
        if in_len > MAX_PIPE_CAPACITY || out_len > MAX_PIPE_CAPACITY {
            return Err(FULL);
        }
        if read == 0 && over == 0 {
            return Err(ARG);
        }
        let _count = Pin::new(read, if read == 0 { 0 } else { 4 })?;
        let mut data = bytes(in_len)?;
        {
            let _input = Pin::new(input, in_len)?;
            if !read_bytes(input, &mut data) {
                return Err(ARG);
            }
        }
        let result = if over != 0 {
            submit(handle, over, output, Operation::Write(data), Some(out_len))
        } else {
            check_read_access(rt::pid(), handle)?;
            let _output = Pin::new(output, out_len)?;
            let mut response = bytes(out_len)?;
            let written = synchronous(handle, WRITE, &data, &mut [], rt::sleep)?;
            if written != in_len {
                return Err(232);
            }
            let result = synchronous(handle, READ, &[], &mut response, rt::sleep);
            let n = match result {
                Ok(n) => n,
                Err(MORE_DATA) => out_len,
                Err(_) => 0,
            };
            if n > 0 {
                copy(output, &response[..n]);
            }
            result
        };
        if read != 0 {
            let count = match result {
                Ok(n) => n,
                Err(MORE_DATA) => out_len,
                Err(_) => 0,
            };
            put(read, count as u32);
        }
        result.map(|_| 1)
    })
    .unwrap_or_else(fail)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn saturated_port_preserves_fifo_and_exactly_once_delivery() {
        let pid = 0xfd000045;
        value(wps_process_create(pid, 0, true)).unwrap();
        let id = value(wps_cq_create(pid, u64::MAX, 0, 0, 0)).unwrap();
        for over in 0..514 {
            assert_eq!(wps_cq_post(pid, id, 3, 7, over, MORE_DATA).error, 0);
        }
        for over in 0..514 {
            let p = wps_cq_get(pid, id, 1, 0, 0);
            assert_eq!(
                (p.value, p.extra, p.flags, p.error),
                (7, over, 3, MORE_DATA)
            );
        }
        assert_eq!(wps_cq_get(pid, id, 1, 0, 0).error, 258);
        assert_eq!(wps_close(pid, id).error, 0);
        wps_process_exit(pid, 0);
        wps_reap(pid);
    }
}
