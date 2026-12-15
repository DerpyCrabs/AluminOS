//! Ticket payloads and publication. Only the issuer supplies guest addresses.
//! No address is looked up via OVERLAPPED contents or a completion ticket.
use super::*;
use crate::win64_extended::{copy, fail, get, kernel, put, read_bytes};
use crate::win64_overlapped::{CANCELLED, PENDING as STATUS_PENDING};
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
    fn pin_for(owner: u32, handle: u64) -> Option<Self> {
        if handle == 0 {
            return None;
        }
        let pin = rt::duplicate_sync_for_pid(owner, handle)?;
        Some(Self { owner, handle: pin })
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
    port: Option<Event>,
}
impl Wake {
    pub(super) fn deliver(self) {
        if self.signal && self.event.handle != 0 {
            rt::set_event_for_pid(self.event.owner, self.event.handle);
        }
        if let Some(port) = self.port {
            rt::set_event_for_pid(port.owner, port.handle);
        }
    }
}

struct Claim(u64);
impl Drop for Claim {
    fn drop(&mut self) {
        let _ = derpl_bridge::wpipe_ack(self.0);
    }
}

pub(super) struct Submission {
    pub(super) pid: u32,
    pub(super) tid: u64,
    pub(super) handle: u64,
    ticket: u64,
    op: u32,
    instance: u64,
    server: bool,
    over: Pin,
    destination: Pin,
    snapshot: Vec<u8>,
    staging: Vec<u8>,
    transact: bool,
    event: Event,
    raw_event: u64,
    port: Option<(u64, u64)>,
}

fn nt_status(error: u32) -> u64 {
    match error {
        0 => 0,
        CANCELLED => 0xc0000120,
        INVALID => 0xc0000008,
        NOT_CONNECTED => 0xc00000b0,
        MORE_DATA => 0x80000005,
        ARG => 0xc000000d,
        5 => 0xc0000022,
        _ => 0xc000014b,
    }
}

impl Submission {
    fn request(&self) -> derpl_bridge::WpipeRequest {
        derpl_bridge::WpipeRequest {
            pid: self.pid,
            tid: self.tid,
            handle: self.handle,
            over: self.over.address,
            op: self.op,
            length: if self.op == WRITE {
                self.snapshot.len()
            } else {
                self.staging.len()
            } as u32,
            event: self.raw_event,
        }
    }

    fn publish(
        &self,
        result: derpl_bridge::WpipeCompletion,
        adapter: &mut Adapter,
    ) -> Option<Event> {
        let n = result.bytes as usize;
        if self.op == READ && n != 0 {
            copy(self.destination.address, &self.staging[..n]);
        }
        put(self.over.address + 8, result.bytes as u64);
        put(self.over.address, nt_status(result.error));
        if result.post_port
            && let Some((id, key)) = self.port
        {
            return adapter.post(
                id,
                derpl_bridge::IocpPacket {
                    key,
                    over: self.over.address,
                    bytes: result.bytes,
                    error: result.error,
                },
            );
        }
        None
    }
}

// wnio_post shares a bounded port with other producers. Reserve space for
// overflow *before* admitting a pipe request so a full port never discards
// its completion. Hold only the value packet after publication, not guest
// pointers, event handles, or a claim that could block worker retirement.
impl Adapter {
    fn post(&mut self, id: u64, packet: derpl_bridge::IocpPacket) -> Option<Event> {
        if !self.packets.iter().any(|&(port, _)| port == id) {
            match derpl_bridge::iocp_post(id, packet) {
                Ok(wake) => {
                    let owner = crate::win64_sync_once::port_owner(id).unwrap_or_else(rt::pid);
                    return Event::pin_for(owner, wake);
                }
                Err(10055) => {}
                Err(_) => return None, // closed port
            }
        }
        self.packets.push_back((id, packet));
        None
    }

    fn flush(&mut self, id: u64) -> Option<Event> {
        let mut wake = None;
        while let Some(i) = self.packets.iter().position(|&(port, _)| port == id) {
            match derpl_bridge::iocp_post(id, self.packets[i].1) {
                Ok(event) => {
                    if wake.is_none() {
                        let owner = crate::win64_sync_once::port_owner(id).unwrap_or_else(rt::pid);
                        wake = Event::pin_for(owner, event);
                    }
                }
                Err(10055) => break,
                Err(_) => {
                    self.packets.retain(|&(port, _)| port != id);
                    break;
                }
            }
            self.packets.remove(i);
        }
        wake
    }

    fn defer(&mut self, s: Submission, signal: bool, port: Option<Event>) {
        if s.event.handle != 0 || port.is_some() {
            self.wakes.push_back(Wake {
                event: s.event,
                signal,
                port,
            });
        }
    }
    pub(super) fn discard(&mut self, retired: impl Fn(&Submission) -> bool) {
        let mut i = 0;
        while i < self.pending.len() {
            if retired(&self.pending[i]) {
                let s = self.pending.remove(i);
                self.defer(s, false, None);
            } else {
                i += 1;
            }
        }
    }

    // Always visit tickets in issuance order. A byte-stream write may move
    // a prefix even when its status remains ERROR_IO_PENDING.
    pub(super) fn pump(&mut self, mut current: u64) -> Result<usize, u32> {
        let mut outcome = Err(PENDING);
        loop {
            let mut moved = false;
            let mut index = 0;
            while index < self.pending.len() {
                let s = &mut self.pending[index];
                let ticket = s.ticket;
                let immediate = ticket == current;
                let step = derpl_bridge::wpipe_progress(ticket, immediate);
                if step.bytes != 0 {
                    if let Some(storage) =
                        self.instances.iter_mut().find(|p| p.instance == s.instance)
                    {
                        storage.transfer(s.server, s.op, step, &s.snapshot, &mut s.staging);
                    }
                    moved = true;
                }
                if step.error == PENDING {
                    index += 1;
                    continue;
                }
                let result = derpl_bridge::wpipe_claim(ticket);
                if result.ticket == 0 {
                    index += 1;
                    continue;
                }
                let claim = Claim(result.ticket);
                moved = true;
                let mut s = self.pending.remove(index);
                if s.transact && result.error == 0 {
                    // There is one public operation and a private write phase.
                    // Identity reuse and the read submission are serialized
                    // against status, cancellation, close and retirement.
                    s.transact = false;
                    s.op = READ;
                    let req = s.request();
                    drop(claim);
                    match derpl_bridge::wpipe_submit_io(req) {
                        Ok(next) => {
                            if immediate {
                                current = next;
                            }
                            s.ticket = next;
                            self.pending.push(s);
                            continue;
                        }
                        Err(error) => {
                            let mut failed = result;
                            failed.post_port = !immediate && s.raw_event & 1 == 0;
                            failed.bytes = 0;
                            failed.error = error;
                            let port = s.publish(failed, self);
                            self.defer(s, !immediate && failed.event != 0, port);
                            if immediate {
                                outcome = Err(error);
                            }
                            continue;
                        }
                    }
                }
                let port = s.publish(result, self);
                if let Some(a) = self
                    .aliases
                    .iter_mut()
                    .find(|a| a.pid == s.pid && a.handle == s.handle)
                {
                    let stats = &mut a.activity;
                    if result.error != 0 {
                        stats.error = result.error;
                    }
                    if s.op == READ {
                        stats.reads += 1;
                        stats.received += u64::from(result.bytes);
                    } else if s.op == WRITE {
                        stats.writes += 1;
                        stats.sent += u64::from(result.bytes);
                    }
                }
                drop(claim);
                self.defer(s, result.event != 0, port);
                if immediate {
                    outcome = status(result.error).map(|_| result.bytes as usize);
                }
            }
            if !moved {
                return outcome;
            }
            changed();
        }
    }
}

// Called after a successful IOCP dequeue or port destruction, outside
// the port lock. The auto-reset wake passes the baton to later consumers.
#[allow(dead_code)]
pub(crate) fn flush_pipe_completions(port: u64) {
    let wake = GATE.lock().flush(port);
    if let Some(event) = wake {
        rt::set_event_for_pid(event.owner, event.handle);
    }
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
    let (op, snapshot, len, kind) = match operation {
        Operation::Connect => (CONNECT, Vec::new(), 0, "connect"),
        Operation::Read(n) => (READ, Vec::new(), n, "read"),
        Operation::Write(data) => (WRITE, data, response.unwrap_or(0), "write"),
    };
    if snapshot.len() > MAX_PIPE_CAPACITY {
        return Err(FULL);
    }
    let staging = bytes(len)?;
    let over_pin = Pin::new(over, 32)?;
    let dst_pin = Pin::new(destination, len)?;
    let raw = get::<u64>(over + 24).ok_or(ARG)?;
    let event = Event::pin(raw & !1)?;
    let mut associated = false;
    let result = with_gate(|mgr| {
        let i = info(pid, handle)?;
        mgr.pending.try_reserve(1).map_err(|_| FULL)?;
        mgr.wakes
            .try_reserve(mgr.pending.len() + 1)
            .map_err(|_| FULL)?;
        let port = ports::association(pid, handle);
        associated = port.is_some();
        if port.is_some() && raw & 1 == 0 {
            let producers = mgr
                .pending
                .iter()
                .filter(|s| s.port.is_some() && s.raw_event & 1 == 0)
                .count();
            if producers + mgr.packets.len() >= 512 {
                return Err(FULL);
            }
            mgr.packets.try_reserve(producers + 1).map_err(|_| FULL)?;
        }
        if response.is_some() {
            check_read_access(pid, handle)?;
        }
        let mut s = Submission {
            pid,
            tid,
            handle,
            ticket: 0,
            op,
            instance: i.instance,
            server: i.is_server,
            over: over_pin,
            destination: dst_pin,
            snapshot,
            staging,
            transact: response.is_some(),
            event,
            raw_event: raw,
            port,
        };
        let ticket = derpl_bridge::wpipe_submit_io(s.request())?;
        s.ticket = ticket;
        if op == CONNECT && matches!(i.state, BROKEN | DETACHED) {
            mgr.clear(i.instance);
        }
        if s.event.handle != 0 && !rt::reset_event(s.event.handle) {
            let _ = derpl_bridge::wpipe_cancel_io(pid, handle, over, tid);
            let result = derpl_bridge::wpipe_claim(ticket);
            if result.ticket != 0 {
                drop(Claim(result.ticket));
            }
            mgr.defer(s, false, None);
            let _ = mgr.pump(0);
            return Err(INVALID);
        }
        mgr.pending.push(s);
        put(over + 8, 0u64);
        put(over, STATUS_PENDING);
        changed();
        mgr.pump(ticket)
    });
    trace_pipe(pid, handle, kind, associated, result.err().unwrap_or(0));
    result
}

fn trace_pipe(pid: u32, handle: u64, kind: &str, port: bool, error: u32) {
    static COUNT: AtomicUsize = AtomicUsize::new(0);
    if crate::browser_guest::wait_tracing::enabled() && COUNT.fetch_add(1, Ordering::Relaxed) < 120
    {
        crate::application_runtime::log_line(format_args!(
            "AluminOS: win64-pipe pid={pid} h={handle:#x} op={kind} port={port} error={error}"
        ));
    }
}

pub(crate) fn cancel_io(handle: u64, over: u64, current_thread: bool) -> Result<(), u32> {
    let (pid, tid) = (rt::pid(), if current_thread { rt::full_tid() } else { 0 });
    if current_thread && tid == 0 {
        return Err(INVALID);
    }
    with_gate(|mgr| {
        status(derpl_bridge::wpipe_cancel_io(pid, handle, over, tid))?;
        let _ = mgr.pump(0);
        changed();
        Ok(())
    })
}

fn lookup(pid: u32, handle: u64, over: u64) -> Result<u32, u32> {
    let result = derpl_bridge::wpipe_io_status(pid, handle, over);
    status(result.error).map(|_| result.bytes)
}

#[allow(dead_code)]
pub(crate) fn io_status_for(handle: u64, over: u64) -> Result<u32, u32> {
    let _gate = GATE.lock();
    lookup(rt::pid(), handle, over)
}

// Legacy API for callers without a handle. Only consult the caller's leases,
// never guest memory. New ABI entry points must pass the actual handle.
#[allow(dead_code)]
pub(crate) fn io_status(over: u64) -> Result<u32, u32> {
    let pid = rt::pid();
    let mgr = GATE.lock();
    for a in mgr.aliases.iter().filter(|a| a.pid == pid) {
        let r = lookup(pid, a.handle, over);
        if r != Err(1168) {
            return r;
        }
    }
    Err(1168)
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
        let epoch = EPOCH.load(Ordering::Acquire);
        let result = with_gate(|mgr| {
            let i = info(pid, handle)?;
            let length = if op == WRITE {
                src.len() - sent
            } else {
                dst.len()
            };
            let length = u32::try_from(length).map_err(|_| ARG)?;
            let storage = mgr.storage(i.instance)?;
            let step = derpl_bridge::wpipe_sync_step(pid, handle, op, length, waiting);
            storage.transfer(i.is_server, op, step, &src[sent..], dst);
            if op == CONNECT
                && matches!(i.state, BROKEN | DETACHED)
                && matches!(step.error, PENDING | 536)
            {
                mgr.clear(i.instance);
                changed();
            }
            if step.bytes != 0 {
                changed();
            }
            let _ = mgr.pump(0);
            status(step.error)?;
            Ok((step.bytes as usize, i.mode & NOWAIT != 0))
        });
        match result {
            Ok((n, nowait)) => {
                if op != WRITE {
                    return Ok(n);
                }
                sent += n;
                if sent == src.len() || nowait || n == 0 {
                    return Ok(sent);
                }
            }
            Err(_) if sent != 0 => return Ok(sent),
            Err(PENDING) => {
                if SHUTDOWN.load(Ordering::Acquire) {
                    return Err(BROKEN_PIPE);
                }
                waiting = op == CONNECT;
                if epoch == EPOCH.load(Ordering::Acquire) {
                    sleep(1);
                }
            }
            Err(e) => return Err(e),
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
        let id = 0x4100abcd;
        assert_eq!(derpl_bridge::iocp_create(id, 1), 0);
        let mut adapter = Adapter {
            instances: Vec::new(),
            aliases: Vec::new(),
            pending: Vec::new(),
            wakes: VecDeque::new(),
            packets: VecDeque::with_capacity(2),
            next_name: 1,
        };
        let packet = |over| derpl_bridge::IocpPacket {
            key: 7,
            over,
            bytes: 3,
            error: MORE_DATA,
        };
        for over in 0..512 {
            assert_eq!(derpl_bridge::iocp_post(id, packet(over)), Ok(1));
        }
        adapter.post(id, packet(512));
        assert_eq!(derpl_bridge::iocp_dequeue(id).unwrap().0, packet(0));
        adapter.post(id, packet(513));
        assert_eq!(adapter.packets.len(), 2);
        adapter.flush(id);
        assert_eq!(adapter.packets.len(), 1);
        assert_eq!(derpl_bridge::iocp_dequeue(id).unwrap().0, packet(1));
        adapter.flush(id);
        assert!(adapter.packets.is_empty());
        for over in 2..514 {
            assert_eq!(derpl_bridge::iocp_dequeue(id).unwrap().0, packet(over));
        }
        assert_eq!(derpl_bridge::iocp_dequeue(id), Err(258));
        assert_eq!(derpl_bridge::iocp_destroy(id), 0);
    }
}
