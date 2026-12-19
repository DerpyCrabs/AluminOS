//! Serialize guest initialization with completion publication and retirement.
use super::*;
use crate::derpl_bridge::win64_net_io_ffi as iocp;
use crate::win64_overlapped::PENDING;

static DELIVERY: Mutex<()> = Mutex::new(());

pub(crate) fn range_pinned(addr: u64, len: usize) -> bool {
    wws_range_pinned(rt::pid(), addr, len as u64)
}

fn check(code: u32) -> Result<(), u32> {
    if code == 0 { Ok(()) } else { Err(code) }
}

// The shared kernel IOCP exposes packet reservations through a bound receive
// slot. Only associated descriptors need a slot. The submitted operation and
// its final byte count, errors and notification policy belong to Winsock.
pub(super) fn associate(pid: u32, h: u64, q: u64, key: u64) -> Result<(), u32> {
    let _guard = DELIVERY.lock();
    if !wws_is_socket(pid, h) {
        return Err(6);
    }
    let existing = wws_required_queue(WwsRequest {
        pid,
        socket: h,
        ..Default::default()
    });
    if existing.value != 0 {
        return Err(6);
    }
    check(iocp::wnio_open_socket(pid, h, 2, true))?;
    let result = check(iocp::wnio_change(pid, h, 2))
        .and_then(|_| check(iocp::wnio_bind_port(pid, h, q, key)))
        .and_then(|_| check(wws_associate(pid, h, q, key).error));
    if result.is_err() {
        iocp::wnio_close_socket(pid, h);
    }
    result
}

fn reserve(r: &mut WwsRequest) -> Result<(), i32> {
    r.reserved_queue = value(wws_required_queue(*r))?;
    if r.reserved_queue == 0 {
        return Ok(());
    }
    let slot = iocp::Request {
        pid: r.pid,
        tid: r.tid,
        socket: r.socket,
        over: r.over,
        op: 4,
        length: MAX_IO as u32,
        ..Default::default()
    };
    check(iocp::wnio_begin(slot, &mut r.reservation)).map_err(|e| e as i32)
}

fn packet(c: WwsCompletion) -> bool {
    if c.reservation == 0 {
        return true;
    }
    let release = c.queue == 0;
    let progress = iocp::Progress {
        ticket: c.reservation,
        immediate: release,
        readable: true,
        error: if release { 995 } else { c.error },
        bytes: c.bytes,
        ..Default::default()
    };
    let ready = iocp::wnio_ready(c.pid, c.socket, progress);
    if ready != 0 && ready != 1168 {
        return false;
    }
    iocp::wnio_claim(c.reservation);
    let mut wake = iocp::WakeList::default();
    if iocp::wnio_flush_notifications(c.reservation, &mut wake) != 0 {
        return false;
    }
    if wake.signal != 0 {
        let owner = crate::win64_sync_once::wake_owner(wake.signal).unwrap_or(c.pid);
        rt::set_event_for_pid(owner, wake.signal);
    }
    true
}

fn claim() -> Option<WwsCompletion> {
    let mut bytes = Vec::new();
    let mut c = wws_claim(0, 0, &mut bytes);
    if c.ticket == 0 && c.size != 0 {
        bytes.resize(c.size, 0);
        c = wws_claim(0, 0, &mut bytes);
    }
    if c.ticket == 0 {
        return None;
    }
    if !c.retired {
        for i in 0.. {
            let action = wws_write_action(c.ticket, i);
            if action.length == 0 {
                break;
            }
            let literal = action.value.to_le_bytes();
            let src = if action.literal {
                &literal[..action.length]
            } else {
                &bytes[action.offset..action.offset + action.length]
            };
            if !copy(action.destination, src) {
                wws_flush(c.ticket, false);
                return None;
            }
        }
    }
    let delivered = packet(c);
    wws_flush(c.ticket, delivered);
    delivered.then_some(c)
}

fn drain_until_idle(ticket: u64) -> Option<WwsCompletion> {
    let mut matched = None;
    while let Some(c) = claim() {
        if c.ticket == ticket {
            matched = Some(c);
        }
    }
    events::deliver();
    matched
}

fn drain() {
    drain_until_idle(0);
}

// A reset must reach the kernel while the submitting process is current.
pub(super) fn event_update(f: impl FnOnce() -> Result<u64, i32>) -> Result<u64, i32> {
    let _guard = DELIVERY.lock();
    let result = f();
    events::deliver();
    notify_waiters();
    result
}

pub(super) fn flush() {
    let _guard = DELIVERY.lock();
    drain()
}

pub(super) fn close(h: u64) -> WwsResult {
    let _guard = DELIVERY.lock();
    let pid = rt::pid();
    let r = native::synchronized(|| wws_closesocket(pid, h));
    if r.error == 0 {
        drain();
        iocp::wnio_close_socket(pid, h);
    }
    r
}

pub(super) fn retire(pid: u32) {
    let _guard = DELIVERY.lock();
    native::synchronized(|| wws_retire_process(pid));
    drain();
    iocp::wnio_retire_process(pid);
}

pub(crate) fn retire_thread(tid: u64) {
    let _guard = DELIVERY.lock();
    for &pid in OWNERS.lock().iter() {
        wws_retire_thread(pid, tid as u32);
    }
    drain();
}

pub(crate) fn cancel(handle: u64, over: u64, thread: bool) -> Result<(), u32> {
    let _guard = DELIVERY.lock();
    check(wws_cancel(rt::pid(), handle, over, if thread { rt::tid() } else { 0 }).error)?;
    drain();
    Ok(())
}

pub(crate) fn status(socket: u64, over: u64) -> Result<u32, i32> {
    if over < 65536 || over.checked_add(32).is_none() {
        return Err(WSAEFAULT);
    }
    let _guard = DELIVERY.lock();
    if !wws_is_socket(rt::pid(), socket) {
        return Err(10038);
    }
    let internal = get::<u64>(over).ok_or(WSAEFAULT)?;
    let high = get::<u64>(over + 8).ok_or(WSAEFAULT)?;
    value(wws_overlapped_result(
        rt::pid(),
        socket,
        over,
        internal,
        high,
    ))
    .map(|n| n as u32)
}

pub(super) fn request(socket: u64, over: u64, kind: u32) -> WwsRequest {
    WwsRequest {
        pid: owner(),
        tid: rt::tid(),
        socket,
        over,
        kind,
        ..Default::default()
    }
}

pub(super) fn submit(
    mut r: WwsRequest,
    admit: impl FnOnce(WwsRequest) -> WwsResult,
) -> Result<u64, i32> {
    let _guard = DELIVERY.lock();
    if !rt::is_overlapped_writable(r.pid, r.over, 32) {
        return Err(87);
    }
    r.event = get::<u64>(r.over + 24).ok_or(87)?;
    events::ensure(r.event & !1)?;
    reserve(&mut r)?;
    let result = admit(r);
    if result.value == 0 {
        packet(WwsCompletion {
            pid: r.pid,
            socket: r.socket,
            reservation: r.reservation,
            ..Default::default()
        });
        return Err(result.error as i32);
    }
    put(r.over + 8, 0u64);
    put(r.over, PENDING);
    events::deliver();
    let done = drain_until_idle(result.value);
    wake_network_worker();
    notify_waiters();
    if result.error != 0 {
        return Err(result.error as i32);
    }
    done.map(|c| u64::from(c.bytes)).ok_or(997)
}

pub(super) fn transfer(r: WwsRequest, dst: &[u8], bytes: &[u8], spans: &[u8]) -> Result<u64, i32> {
    let writable = |p: u64, n: usize| n == 0 || rt::is_overlapped_writable(r.pid, p, n);
    if r.kind == 1
        && !writable(
            r.output,
            r.length as usize + r.local as usize + r.remote as usize,
        )
    {
        return Err(WSAEFAULT);
    }
    if r.kind == 4 {
        for i in 0..spans.len() / 16 {
            let a = wws_buffer_action(spans, i, r.length as usize);
            if !writable(a.destination, a.length) {
                return Err(WSAEFAULT);
            }
        }
        if r.message != 0 && !writable(r.message, 56) {
            return Err(WSAEFAULT);
        }
        if r.sender != 0 {
            let mut addr = [0; 28];
            let needed = wws_getsockname(r.pid, r.socket, &mut addr).value as usize;
            if !writable(r.sender_len, 4)
                || get::<u32>(r.sender_len).unwrap_or(0) < needed as u32
                || !writable(r.sender, needed)
            {
                return Err(WSAEFAULT);
            }
        }
    }
    submit(r, |req| wws_submit(req, dst, bytes, spans))
}
