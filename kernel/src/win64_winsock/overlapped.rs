//! DerpL owns admission, state, ordering, cancellation, completion and IOCP
//! reservations. The adapter retains guest descriptors and byte buffers by
//! ticket under SOCKETS, including during thread and process retirement.
use super::*;
use crate::win64_overlapped::{CANCELLED, PENDING};
use alloc::collections::BTreeSet;

// Publish ranges before validating against the heap/VA registries. Free and
// unmap can query these without taking SOCKETS, including under allocator locks.
// No allocation, guest lookup or Arc destruction is allowed under PINS.
type Ranges = Arc<[(u64, u64)]>;
static PINS: Mutex<[Option<Ranges>; 1024]> = Mutex::new([const { None }; 1024]);
static PIN_COUNT: AtomicU32 = AtomicU32::new(0);

pub(crate) fn range_pinned(addr: u64, len: usize) -> bool {
    if len == 0 || PIN_COUNT.load(Ordering::Acquire) == 0 {
        return false;
    }
    let end = addr.saturating_add(len as u64);
    crate::arch::runtime::with_local_interrupts_masked(|| {
        PINS.lock()
            .iter()
            .flatten()
            .any(|ranges| ranges.iter().any(|&(a, b)| a < end && addr < b))
    })
}

struct Pins(usize);

impl Pins {
    fn new(pid: u32, over: u64, op: &Operation) -> Result<Self, i32> {
        let mut ranges = Vec::new();
        let mut add = |addr: u64, size: usize| -> Result<(), i32> {
            if size > 0 {
                if addr < 0x10000 {
                    return Err(WSAEFAULT);
                }
                ranges.push((addr, addr.checked_add(size as u64).ok_or(WSAEFAULT)?));
            }
            Ok(())
        };
        add(over, 32).map_err(|_| 87)?;
        match op {
            Operation::Accept {
                output,
                receive,
                local,
                remote,
                ..
            } => {
                add(
                    *output,
                    *receive as usize + *local as usize + *remote as usize,
                )?;
            }
            Operation::Receive {
                buffers,
                sender,
                message,
                ..
            } => {
                if let Some(msg) = message {
                    add(*msg + 32, 4)?;
                    add(*msg + 48, 4)?;
                }
                let mut left = MAX_IO_CHUNK_BYTES;
                for b in buffers {
                    let len = (b.len as usize).min(left);
                    add(b.buf, len)?;
                    left -= len;
                }
                if let Some((from, len, needed)) = *sender {
                    add(from, needed as usize)?;
                    add(len, 4)?;
                }
            }
            _ => {}
        }
        let ranges = Ranges::from(ranges);
        let pin = crate::arch::runtime::with_local_interrupts_masked(|| {
            let mut pins = PINS.lock();
            let index = pins.iter().position(Option::is_none).ok_or(10055)?;
            pins[index] = Some(ranges.clone());
            PIN_COUNT.fetch_add(1, Ordering::Release);
            Ok::<_, i32>(Self(index))
        })?;
        for &(start, end) in ranges.iter() {
            if !rt::is_overlapped_writable(pid, start, (end - start) as usize) {
                return Err(if start == over { 87 } else { WSAEFAULT });
            }
        }
        Ok(pin)
    }
}

impl Drop for Pins {
    fn drop(&mut self) {
        let held = crate::arch::runtime::with_local_interrupts_masked(|| {
            let held = PINS.lock()[self.0].take();
            PIN_COUNT.fetch_sub(1, Ordering::Release);
            held
        });
        drop(held);
    }
}

enum Operation {
    AddressChange(u64),
    Connect {
        payload: Vec<u8>,
        sent: u32,
    },
    Send {
        payload: Vec<u8>,
        sent: u32,
        dest: Option<ip::Destination>,
    },
    Accept {
        target: u64,
        output: u64,
        receive: u32,
        local: u32,
        remote: u32,
        attached: bool,
    },
    Receive {
        buffers: Vec<WsaBuf>,
        sender: Option<(u64, u64, i32)>,
        peek: bool,
        message: Option<u64>,
    },
}

pub(super) struct Request {
    owner: u32,
    thread: u32,
    socket: u64,
    over: u64,
    event: Option<events::EventRef>,
    claimed: bool,
    _pins: Pins,
    op: Operation,
}

fn address(at: u64, family: i32, ip: [u8; 4], port: u16) {
    if family == AF_INET6 {
        put(at, ipv4_to_sockaddr_in6(ip, port));
    } else {
        put(at, SockAddrIn::new(ip, port));
    }
}

// The socket supplied by AcceptEx retains its own options, handle and IOCP.
fn attach(table: &mut Entries, listener: u64, target: u64, ticket: u64) -> Result<bool, i32> {
    let dest = table.get(&target).ok_or(WSAENOTSOCK)?;
    let owner = dest.owner;
    if dest.state != SocketState::Unbound {
        return Err(WSAEINVAL);
    }
    let source = table.get_mut(&listener).ok_or(WSAENOTSOCK)?;
    let SocketTransport::NativeListener {
        accepted_loopback,
        accepted_native,
        ..
    } = &mut source.transport
    else {
        return Err(WSAEINVAL);
    };
    let token = if !accepted_loopback.is_empty() {
        0
    } else if let Some((conn, ..)) = accepted_native.front() {
        conn.token
    } else {
        return Ok(false);
    };
    check(wnio::wnio_attach_accept(
        owner, listener, target, ticket, token,
    ))?;
    let (transport, local_ip, port, remote_ip, remote_port, v4) =
        if let Some(queued) = accepted_loopback.pop_front() {
            let accepted = table.remove(&queued).ok_or(WSAECONNRESET)?;
            check(bridge::wnio_close_socket(owner, queued))?;
            if let SocketTransport::LoopbackTcp {
                peer_handle: Some(peer),
                ..
            } = &accepted.transport
                && let Some(other) = table.get_mut(peer)
                && let SocketTransport::LoopbackTcp { peer_handle, .. } = &mut other.transport
            {
                *peer_handle = Some(target);
            }
            (
                accepted.transport,
                accepted.local_ip,
                accepted.local_port,
                accepted.peer_ip,
                accepted.peer_port,
                accepted.peer_is_v4,
            )
        } else if let Some((conn, remote, port)) = accepted_native.pop_front() {
            let local = if source.local_ip == [0; 4] {
                cached_local_ipv4()
            } else {
                source.local_ip
            };
            (
                SocketTransport::NativeTcp {
                    conn: Some(conn),
                    pending_connect: None,
                    pending_close: false,
                    tx_queue: VecDeque::new(),
                    tx_writable: true,
                    rx_queue: VecDeque::new(),
                    peer_eof: false,
                },
                local,
                source.local_port,
                remote,
                port,
                true,
            )
        } else {
            return Ok(false);
        };
    let accepted = table.get_mut(&target).ok_or(WSAENOTSOCK)?;
    accepted.state = SocketState::Connected;
    accepted.transport = transport;
    accepted.local_ip = local_ip;
    accepted.local_port = port;
    accepted.peer_ip = remote_ip;
    accepted.peer_port = remote_port;
    accepted.peer_is_v4 = v4;
    accepted.accepted_from = Some(listener);
    Ok(true)
}

fn scatter_slices(s1: &[u8], s2: &[u8], buffers: &[WsaBuf]) -> Result<usize, i32> {
    let first = s1.len().min(MAX_IO_CHUNK_BYTES) as u32;
    let second = s2.len().min(MAX_IO_CHUNK_BYTES) as u32;
    let available = first.saturating_add(second).min(MAX_IO_CHUNK_BYTES as u32);
    let mut total = 0u32;
    for buf in buffers {
        if total >= available {
            break;
        }
        let Some(spans) = crate::derpl_bridge::wnio_spans(first, second, total, buf.len) else {
            return Err(WSAEINVAL);
        };
        let mut dst = buf.buf;
        if spans.first_len > 0 {
            let start = spans.first_offset as usize;
            let len = spans.first_len as usize;
            if !copy(dst, &s1[start..start + len]) {
                return Err(WSAEFAULT);
            }
            dst = dst.wrapping_add(len as u64);
        }
        if spans.second_len > 0 {
            let start = spans.second_offset as usize;
            let len = spans.second_len as usize;
            if !copy(dst, &s2[start..start + len]) {
                return Err(WSAEFAULT);
            }
        }
        total = total
            .saturating_add(spans.first_len)
            .saturating_add(spans.second_len);
    }
    Ok(total as usize)
}

fn scatter(bytes: &[u8], buffers: &[WsaBuf]) -> Result<usize, i32> {
    scatter_slices(bytes, &[], buffers)
}

fn receive(
    entry: &mut SocketEntry,
    buffers: &[WsaBuf],
    peek: bool,
    sender: Option<(u64, u64, i32)>,
    wake_net: &mut bool,
) -> Result<Option<usize>, i32> {
    if entry.options.shutdown_recv {
        return Err(WSAESHUTDOWN);
    }
    if let SocketTransport::LoopbackUdp { rx_datagrams }
    | SocketTransport::NativeUdp { rx_datagrams, .. } = &mut entry.transport
    {
        if let SocketState::Failed(code) = entry.state {
            return Err(code);
        }
        let Some((ip, port, bytes)) = rx_datagrams.front() else {
            return Ok(None);
        };
        if let Some((at, len, needed)) = sender {
            address(at, entry.family, *ip, *port);
            put(len, needed);
        }
        let total = scatter(bytes, buffers)?;
        let truncated = total < bytes.len();
        if !peek {
            rx_datagrams.pop_front();
        }
        return if truncated {
            Err(WSAEMSGSIZE)
        } else {
            Ok(Some(total))
        };
    }
    let (rx, eof, is_native) = match &mut entry.transport {
        SocketTransport::LoopbackTcp {
            rx_queue, peer_eof, ..
        } => (rx_queue, *peer_eof, false),
        SocketTransport::NativeTcp {
            rx_queue, peer_eof, ..
        } => (rx_queue, *peer_eof, true),
        _ => {
            if let SocketState::Failed(code) = entry.state {
                return Err(code);
            }
            return Err(WSAENOTCONN);
        }
    };
    if rx.is_empty() {
        if eof || entry.state == SocketState::Closed {
            return Ok(Some(0));
        }
        if let SocketState::Failed(code) = entry.state {
            return Err(code);
        }
        return Ok(None);
    }
    // A zero-size WSARecv is a readiness request and consumes no data.
    // Scatter directly from VecDeque's two ring slices without rotating the queue.
    let (s1, s2) = rx.as_slices();
    let total = scatter_slices(s1, s2, buffers)?;
    if !peek {
        rx.drain(..total);
        if is_native && total > 0 {
            *wake_net = true;
        }
    }
    Ok(Some(total))
}

#[derive(Default)]
pub(super) struct Wakes {
    signals: Vec<(u32, wnio::WakeList, Option<events::EventRef>)>,
    network: bool,
    peer: bool,
}

impl Wakes {
    pub fn deliver(self) {
        for (owner, wake, held) in self.signals {
            if wake.event != 0 {
                let ev_owner = held.as_ref().map_or(owner, |h| h.owner);
                rt::set_event_for_pid(ev_owner, wake.event);
            }
            if wake.signal != 0 {
                let port_owner = crate::win64_sync_once::wake_owner(wake.signal).unwrap_or(owner);
                rt::set_event_for_pid(port_owner, wake.signal);
            }
        }
        if self.network {
            wake_network_worker();
        }
        if let Some(Some(event)) = SOCKET_EVENT.get() {
            event.notify();
        }
    }
}

fn progress_record(ticket: u64, immediate: bool) -> wnio::Progress {
    wnio::Progress {
        ticket,
        immediate,
        generation: namespace::generation(),
        bytes: 0,
        queued: 0,
        window: 0,
        offset: 0,
        error: 0,
        readable: false,
    }
}

// Synchronous accept needs the same atomic native lease transfer as AcceptEx.
// Its private identity is never a guest address. The low event bit suppresses
// IOCP. SOCKETS covers the whole transaction, including claim and flush.
pub(super) fn accept_native(pid: u32, socket: u64, target: u64, token: u64) -> Result<(), i32> {
    let mut ticket = 0;
    check(wnio::wnio_begin(
        wnio::Request {
            pid,
            tid: rt::tid(),
            socket,
            over: u64::MAX - 32,
            event: 1,
            target,
            generation: 0,
            op: 1,
            length: 0,
        },
        &mut ticket,
    ))?;
    let mut progress = progress_record(ticket, true);
    progress.error = wnio::wnio_attach_accept(pid, socket, target, ticket, token);
    check(wnio::wnio_ready(pid, socket, progress))?;
    let result = wnio::wnio_claim(ticket);
    let mut wake = wnio::WakeList {
        event: 0,
        signal: 0,
    };
    check(wnio::wnio_flush_notifications(ticket, &mut wake))?;
    check(result.error)
}

impl Operation {
    fn descriptor(&self) -> (u32, u32, u64, u64) {
        match self {
            Self::Accept {
                target, receive, ..
            } => (1, *receive, *target, 0),
            Self::Connect { payload, .. } => (2, payload.len() as u32, 0, 0),
            Self::Send { payload, .. } => (3, payload.len() as u32, 0, 0),
            Self::Receive { buffers, .. } => {
                let length = buffers.iter().fold(0u32, |n, b| n.saturating_add(b.len));
                (4, length.min(MAX_IO_CHUNK_BYTES as u32), 0, 0)
            }
            Self::AddressChange(generation) => (5, 0, 0, *generation),
        }
    }

    fn writes(&self) -> bool {
        matches!(self, Self::Connect { .. } | Self::Send { .. })
    }
}

pub(super) fn writing(table: &SocketTable, socket: u64) -> bool {
    table
        .requests
        .values()
        .any(|r| r.socket == socket && r.op.writes() && !r.claimed)
}

impl Request {
    fn transfer(
        &mut self,
        table: &mut Entries,
        g: &mut wnio::Progress,
        wake: &mut Wakes,
    ) -> Result<bool, i32> {
        let dest = match &self.op {
            Operation::Send { dest, .. } => *dest,
            _ => None,
        };
        match &mut self.op {
            Operation::AddressChange(_) => {}
            Operation::Connect { payload, sent } | Operation::Send { payload, sent, .. } => {
                let Some(step) = stage_send(table, self.socket, payload, *sent, dest)? else {
                    return Ok(false);
                };
                g.offset = *sent;
                g.bytes = step.bytes;
                g.queued = step.queued;
                g.window = step.window;
                *sent += step.bytes;
                wake.network |= step.network;
                wake.peer |= !step.network;
            }
            Operation::Accept {
                target,
                output,
                receive: n,
                local,
                attached,
                ..
            } => {
                if !*attached {
                    if !attach(table, self.socket, *target, g.ticket)? {
                        return Ok(false);
                    }
                    *attached = true;
                }
                let entry = table.get_mut(target).ok_or(WSAENOTSOCK)?;
                if *n != 0 {
                    let buffer = WsaBuf {
                        buf: *output,
                        len: *n,
                        _pad: 0,
                    };
                    let Some(count) = receive(entry, &[buffer], false, None, &mut wake.network)?
                    else {
                        return Ok(false);
                    };
                    g.bytes = count as u32;
                    wake.peer |=
                        count > 0 && matches!(entry.transport, SocketTransport::LoopbackTcp { .. });
                }
                let addr = *output + u64::from(*n);
                address(addr, entry.family, entry.local_ip, entry.local_port);
                address(
                    addr + u64::from(*local),
                    entry.family,
                    entry.peer_ip,
                    entry.peer_port,
                );
                g.readable = true;
            }
            Operation::Receive {
                buffers,
                peek,
                sender,
                message,
            } => {
                let entry = table.get_mut(&self.socket).ok_or(WSAENOTSOCK)?;
                let Some(count) = receive(entry, buffers, *peek, *sender, &mut wake.network)?
                else {
                    return Ok(false);
                };
                if let Some(msg) = message {
                    put(*msg + 32, 0u32);
                    put(*msg + 48, 0u32);
                }
                wake.peer |= !*peek
                    && count > 0
                    && matches!(entry.transport, SocketTransport::LoopbackTcp { .. });
                g.readable = true;
                g.bytes = count as u32;
            }
        }
        Ok(true)
    }

    fn progress(
        &mut self,
        table: &mut Entries,
        ticket: u64,
        immediate: bool,
        wake: &mut Wakes,
        error: Option<i32>,
    ) -> bool {
        let mut g = progress_record(ticket, immediate);
        if let Some(code) = error {
            g.error = code as u32;
        } else {
            match self.transfer(table, &mut g, wake) {
                Ok(false) => return false,
                Ok(true) => {}
                Err(code) => g.error = code as u32,
            }
        }
        match wnio::wnio_ready(self.owner, self.socket, g) {
            0 => true,
            997 => false,
            code => {
                // A rejected cursor must never cause another buffer transfer.
                g.error = code;
                wnio::wnio_ready(self.owner, self.socket, g) == 0
            }
        }
    }
}

fn flush(table: &mut SocketTable, ticket: u64, wake: &mut Wakes) -> bool {
    let mut signals = wnio::WakeList {
        event: 0,
        signal: 0,
    };
    if wnio::wnio_flush_notifications(ticket, &mut signals) != 0 {
        wake.network = true;
        NET_NOTIFY_PENDING.store(true, Ordering::Release);
        return false;
    }
    let removed = table.requests.remove(&ticket);
    let owner = removed.as_ref().map_or_else(rt::pid, |r| r.owner);
    let held = removed.and_then(|r| r.event);
    wake.signals.push((owner, signals, held));
    true
}

fn claim(table: &mut SocketTable, selector: u64, wake: &mut Wakes) -> Option<Result<usize, i32>> {
    let action = wnio::wnio_claim(selector);
    if action.ticket == 0 {
        return None;
    }
    if let Some(request) = table.requests.get_mut(&action.ticket) {
        request.claimed = true;
    }
    if !action.retired && table.requests.contains_key(&action.ticket) {
        // Preserve unmapped errors as NTSTATUS_FROM_WIN32 for the result API.
        let status = if action.status == 0xc000014b && action.error <= 0xffff {
            0xc0070000 | u64::from(action.error)
        } else {
            action.status
        };
        put(action.over + 8, u64::from(action.bytes));
        put(action.over, status);
    }
    // A vanished guest destination does not invalidate the event or port.
    if !flush(table, action.ticket, wake) {
        table.retry.push(action.ticket);
    }
    Some(check(action.error).map(|_| action.bytes as usize))
}

// An admitted request must reset its event before any cancellation can
// claim it. Release SOCKETS across the runtime call so the network owner
// and unrelated completions keep running. Only submissions and operations
// that could cancel the new ticket need to wait for this interval.
static INITIALIZING: Mutex<()> = Mutex::new(());

pub(super) fn after_initialization() -> spin::MutexGuard<'static, SocketTable> {
    let _guard = INITIALIZING.lock();
    SOCKETS.lock()
}

fn submit(
    socket: u64,
    over: u64,
    op: Operation,
    connect: Option<ip::Destination>,
) -> Result<usize, i32> {
    let owner = rt::pid();
    let thread = rt::tid();
    let pins = Pins::new(owner, over, &op)?;
    if let Operation::Receive {
        sender: Some((_, len, needed)),
        ..
    } = &op
        && get::<i32>(*len).unwrap_or(0) < *needed
    {
        return Err(WSAEFAULT);
    }
    let raw = get::<u64>(over + 24).ok_or(87)?;
    let held = events::EventRef::retain(raw & !1)?;
    let event = held.as_ref().map_or(0, |h| h.handle) | (raw & 1);
    let (kind, length, target, generation) = op.descriptor();
    let mut wake = Wakes::default();
    let guard = INITIALIZING.lock();
    let mut table = SOCKETS.lock();
    let mut ticket = 0;
    check(wnio::wnio_begin(
        wnio::Request {
            pid: owner,
            tid: thread,
            socket,
            over,
            event,
            target,
            generation,
            op: kind,
            length,
        },
        &mut ticket,
    ))?;
    let mut request = Request {
        owner,
        thread,
        socket,
        over,
        op,
        event: held,
        claimed: false,
        _pins: pins,
    };
    let mut error = None;
    if event & !1 != 0 {
        drop(table);
        if !rt::reset_event(event & !1) {
            error = Some(6);
        }
        table = SOCKETS.lock();
    }
    drop(guard);
    put(over + 8, 0u64);
    put(over, PENDING);
    if let Some(dst) = connect {
        if let Some(client) = table.get_mut(&socket) {
            // wnio_begin already committed Connecting.
            client.state = SocketState::Connecting;
        }
        if error.is_none() {
            match start_stream(&mut table, socket, dst, true) {
                Ok(local) => {
                    wake.network = !local;
                    wake.peer = local;
                }
                Err(code) => error = Some(code),
            }
        }
        if let Some(code) = error
            && let Some(client) = table.get_mut(&socket)
        {
            if change(owner, socket, &mut client.state, SocketState::Failed(code)).is_ok() {
                client.options.set_last_error(code);
                client.connecting_failed = true;
                wake.peer = true;
            }
        }
    }
    let blocked = error.is_none() && request.op.writes() && writing(&table, socket);
    let ready = !blocked && request.progress(&mut table, ticket, true, &mut wake, error);
    table.requests.insert(ticket, request);
    let result = if ready {
        claim(&mut table, ticket, &mut wake).unwrap_or(Err(997))
    } else {
        Err(997)
    };
    drop(table);
    let peer = wake.peer;
    wake.deliver();
    if peer {
        notify_sockets();
    }
    result
}

pub(super) fn progress(table: &mut SocketTable, wake: &mut Wakes) {
    if table.requests.is_empty() {
        return;
    }
    for ticket in core::mem::take(&mut table.retry) {
        if !flush(table, ticket, wake) {
            table.retry.push(ticket);
        }
    }
    // Closing or retiring can have made requests ready. Consume these before
    // touching any payload or stack address, including attached accept targets.
    while claim(table, 0, wake).is_some() {}
    loop {
        wake.peer = false;
        let mut blocked = BTreeSet::new();
        let SocketTable {
            entries, requests, ..
        } = table;
        for (&ticket, request) in requests.iter_mut() {
            if request.claimed {
                continue;
            }
            let write = request.op.writes();
            if write && blocked.contains(&request.socket) {
                continue;
            }
            if !request.progress(entries, ticket, false, wake, None) && write {
                blocked.insert(request.socket);
            }
        }
        while claim(table, 0, wake).is_some() {}
        if !wake.peer || table.requests.is_empty() {
            break;
        }
    }
}

pub(crate) fn cancel(handle: u64, over: u64, thread: bool) -> Result<(), u32> {
    let table = after_initialization();
    let rc = bridge::wnio_cancel_io(rt::pid(), handle, over, if thread { rt::tid() } else { 0 });
    if rc != 0 {
        return Err(rc);
    }
    publish_ready(table);
    Ok(())
}

pub(crate) fn retire_thread(tid: u64) {
    let table = after_initialization();
    // A worker can retire another process's thread. Use the submitting PID.
    let owners: BTreeSet<_> = table
        .requests
        .values()
        .filter(|r| r.thread == tid as u32)
        .map(|r| r.owner)
        .collect();
    if owners.is_empty() {
        return;
    }
    for pid in owners {
        bridge::wnio_retire_thread(pid, tid as u32);
    }
    publish_ready(table);
}

pub(super) fn address_change(socket: u64, over: u64) -> Result<usize, i32> {
    submit(
        socket,
        over,
        Operation::AddressChange(namespace::generation()),
        None,
    )
}

pub(super) fn connect(
    socket: u64,
    over: u64,
    name: u64,
    namelen: i32,
    ptr: u64,
    len: u32,
) -> Result<usize, i32> {
    let dst = {
        let table = SOCKETS.lock();
        let entry = table
            .get(&socket)
            .filter(|s| s.owner == rt::pid())
            .ok_or(WSAENOTSOCK)?;
        read_sockaddr_ipv4(entry, name, namelen)?
    };
    let payload = read_send_payload_in_kernel(SendSource::Flat {
        ptr,
        len: len as usize,
    })?;
    submit(
        socket,
        over,
        Operation::Connect { payload, sent: 0 },
        Some(dst),
    )
}

pub(super) fn send(
    socket: u64,
    ptr: u64,
    count: u32,
    over: u64,
    dest: Option<ip::Destination>,
) -> Result<usize, i32> {
    let payload = read_send_payload_in_kernel(SendSource::WsaBufs { ptr, count })?;
    submit(
        socket,
        over,
        Operation::Send {
            payload,
            sent: 0,
            dest,
        },
        None,
    )
}

pub(super) fn accept(
    listener: u64,
    target: u64,
    output: u64,
    receive: u32,
    local: u32,
    remote: u32,
    over: u64,
) -> Result<usize, i32> {
    let owner = rt::pid();
    let minimum = {
        let table = SOCKETS.lock();
        let entry = table
            .get(&listener)
            .filter(|s| s.owner == owner)
            .ok_or(WSAENOTSOCK)?;
        if entry.family == AF_INET6 { 44 } else { 32 }
    };
    if local < minimum || remote < minimum || receive as usize > MAX_IO_CHUNK_BYTES {
        return Err(WSAEINVAL);
    }
    submit(
        listener,
        over,
        Operation::Accept {
            target,
            output,
            receive,
            local,
            remote,
            attached: false,
        },
        None,
    )
}

pub(super) fn read(
    socket: u64,
    ptr: u64,
    count: u32,
    flags: i32,
    over: u64,
    from: u64,
    fromlen: u64,
    message: Option<u64>,
) -> Result<usize, i32> {
    if flags & !MSG_PEEK != 0 {
        return Err(WSAEOPNOTSUPP);
    }
    if count == 0
        || count > 1024
        || ptr < 0x10000
        || ptr.checked_add(u64::from(count) * 16).is_none()
    {
        return Err(WSAEINVAL);
    }
    let owner = rt::pid();
    let mut buffers = Vec::new();
    buffers
        .try_reserve_exact(count as usize)
        .map_err(|_| 10055)?;
    for i in 0..count {
        let buf = get::<WsaBuf>(ptr + u64::from(i) * 16).ok_or(WSAEFAULT)?;
        buffers.push(buf);
    }
    let sender = if from == 0 {
        None
    } else {
        let (udp, needed) = {
            let table = SOCKETS.lock();
            let entry = table
                .get(&socket)
                .filter(|s| s.owner == owner)
                .ok_or(WSAENOTSOCK)?;
            (
                entry.sock_type == SOCK_DGRAM,
                if entry.family == AF_INET6 { 28 } else { 16 },
            )
        };
        udp.then_some((from, fromlen, needed))
    };
    submit(
        socket,
        over,
        Operation::Receive {
            buffers,
            sender,
            message,
            peek: flags & MSG_PEEK != 0,
        },
        None,
    )
}

pub(super) fn describe(table: &SocketTable, out: &mut impl core::fmt::Write) {
    let queue = &table.requests;
    let (mut n_acc, mut n_rcv, mut n_rcv0, mut n_snd, mut n_conn, mut n_addr) =
        (0usize, 0, 0, 0, 0, 0);
    for req in queue.values() {
        match &req.op {
            Operation::Accept { .. } => n_acc += 1,
            Operation::Receive { buffers, .. } if buffers.iter().all(|b| b.len == 0) => n_rcv0 += 1,
            Operation::Receive { .. } => n_rcv += 1,
            Operation::Send { .. } => n_snd += 1,
            Operation::Connect { .. } => n_conn += 1,
            Operation::AddressChange(_) => n_addr += 1,
        }
    }
    let _ = writeln!(
        out,
        "win64-wsa-overlapped count={} accept={n_acc} recv={n_rcv} recv0={n_rcv0} send={n_snd} connect={n_conn} addr={n_addr}",
        queue.len()
    );
    let mut shown = 0usize;
    for req in queue.values() {
        if matches!(req.op, Operation::Accept { .. }) {
            continue;
        }
        if shown >= 32 {
            break;
        }
        shown += 1;
        let kind = match &req.op {
            Operation::AddressChange(_) => "addr-change",
            Operation::Connect { .. } => "connect",
            Operation::Send { sent, payload, .. } => {
                if *sent > 0 {
                    "send-partial"
                } else if payload.is_empty() {
                    "send-0"
                } else {
                    "send"
                }
            }
            Operation::Accept { .. } => "accept",
            Operation::Receive { buffers, .. } => {
                if buffers.iter().all(|b| b.len == 0) {
                    "recv-0"
                } else {
                    "recv"
                }
            }
        };
        if let Some(entry) = table.get(&req.socket) {
            let (rx, tx, eof) = match &entry.transport {
                SocketTransport::NativeTcp {
                    rx_queue,
                    tx_queue,
                    peer_eof,
                    ..
                } => (rx_queue.len(), tx_queue.len(), *peer_eof),
                SocketTransport::LoopbackTcp {
                    rx_queue, peer_eof, ..
                } => (rx_queue.len(), 0, *peer_eof),
                _ => (0, 0, false),
            };
            let _ = writeln!(
                out,
                "win64-wsa-ov pid={} tid={} sock={:#x} over={:#x} op={kind} state={:?} peer={}.{}.{}.{}:{} rx={rx} tx={tx} eof={eof} modes={}",
                req.owner,
                req.thread,
                req.socket,
                req.over,
                entry.state,
                entry.peer_ip[0],
                entry.peer_ip[1],
                entry.peer_ip[2],
                entry.peer_ip[3],
                entry.peer_port,
                entry.modes
            );
        } else {
            let _ = writeln!(
                out,
                "win64-wsa-ov pid={} tid={} sock={:#x} over={:#x} op={kind} missing-sock",
                req.owner, req.thread, req.socket, req.over
            );
        }
    }
}

pub(crate) fn status(socket: u64, over: u64) -> Result<u32, i32> {
    let table = SOCKETS.lock();
    if !table.get(&socket).is_some_and(|s| s.owner == rt::pid()) {
        return Err(WSAENOTSOCK);
    }
    if over < 0x10000 || over.checked_add(16).is_none() {
        return Err(WSAEFAULT);
    }
    match get::<u64>(over) {
        Some(PENDING) => Err(996),
        Some(0) => Ok(get::<u64>(over + 8).unwrap_or(0) as u32),
        Some(0x80000005) => Err(WSAEMSGSIZE),
        Some(0xc0000120) => Err(CANCELLED as i32),
        Some(0xc0000241) => Err(10053),
        Some(0xc0000008) => Err(6),
        Some(0xc00000b0) => Err(233),
        Some(0xc000020d) => Err(WSAECONNRESET),
        Some(status) if status >> 16 == 0xc007 => Err((status & 0xffff) as i32),
        _ => Err(WSAECONNRESET),
    }
}
