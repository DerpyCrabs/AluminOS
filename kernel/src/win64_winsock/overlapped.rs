//! Pending stream and datagram reads and TCP accepts. Submit, readiness, cancellation and close
//! serialize on SOCKETS, then QUEUE. No worker sleeps on behalf of an I/O.
use super::*;
use crate::win64_overlapped::{CANCELLED, Completion, PENDING, WakeList};

type Table = BTreeMap<u64, SocketEntry>;
static QUEUE: Mutex<VecDeque<Request>> = Mutex::new(VecDeque::new());
static ACTIVE: AtomicBool = AtomicBool::new(false);

enum Operation {
    AddressChange(u64),
    Connect {
        payload: Vec<u8>,
    },
    Send {
        payload: Vec<u8>,
        sent: usize,
    },
    Accept {
        target: u64,
        output: u64,
        receive: u32,
        local: u32,
        attached: bool,
    },
    Receive {
        buffers: Vec<WsaBuf>,
        sender: Option<(u64, u64)>,
        peek: bool,
    },
}

struct Request {
    owner: u32,
    thread: u32,
    socket: u64,
    over: u64,
    completion: Completion,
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
fn attach(table: &mut Table, listener: u64, target: u64) -> Result<bool, i32> {
    let source = table.get_mut(&listener).ok_or(WSAENOTSOCK)?;
    let SocketTransport::NativeListener {
        accepted_loopback,
        accepted_native,
        ..
    } = &mut source.transport
    else {
        return Err(WSAEINVAL);
    };
    let (transport, local_ip, port, remote_ip, remote_port) =
        if let Some(queued) = accepted_loopback.pop_front() {
            let accepted = table.remove(&queued).ok_or(WSAECONNRESET)?;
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
        total = total.saturating_add(spans.first_len).saturating_add(spans.second_len);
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
    sender: Option<(u64, u64)>,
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
        if let Some((address, len)) = sender {
            write_sockaddr_out(entry.family, *ip, *port, address, len)?;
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

fn send_stream(
    table: &mut Table,
    socket: u64,
    payload: &[u8],
    sent: &mut usize,
    wake_net: &mut bool,
    notify_peer: &mut bool,
) -> Result<Option<usize>, i32> {
    let entry = table.get(&socket).ok_or(WSAENOTSOCK)?;
    if entry.options.shutdown_send {
        return Err(WSAESHUTDOWN);
    }
    match entry.state {
        SocketState::Failed(code) => return Err(code),
        SocketState::Closed => return Err(WSAECONNRESET),
        SocketState::Connecting => return Ok(None),
        SocketState::Connected => {}
        _ => return Err(WSAENOTCONN),
    }
    let snd_buf = (entry.options.snd_buf as usize).max(64 * 1024);
    let peer_handle = match &entry.transport {
        SocketTransport::LoopbackTcp { peer_handle, .. } => Some(*peer_handle),
        SocketTransport::NativeTcp { .. } => None,
        _ => return Err(WSAENOTCONN),
    };
    if let Some(peer_opt) = peer_handle {
        let peer_h = peer_opt.ok_or(WSAECONNRESET)?;
        let peer = table.get_mut(&peer_h).ok_or(WSAECONNRESET)?;
        if peer.options.shutdown_recv {
            return Err(WSAECONNRESET);
        }
        let SocketTransport::LoopbackTcp { rx_queue, .. } = &mut peer.transport else {
            return Err(WSAECONNRESET);
        };
        if *sent < payload.len() {
            rx_queue.extend(&payload[*sent..]);
            *sent = payload.len();
            *notify_peer = true;
        }
        return Ok(Some(*sent));
    }
    let entry = table.get_mut(&socket).ok_or(WSAENOTSOCK)?;
    let SocketTransport::NativeTcp { tx_queue, .. } = &mut entry.transport else {
        return Err(WSAENOTCONN);
    };
    let rem = payload.len().saturating_sub(*sent);
    if rem == 0 {
        return Ok(Some(*sent));
    }
    let next = crate::derpl_bridge::wnio_send_cursor(
        (*sent).min(u32::MAX as usize) as u32,
        payload.len().min(u32::MAX as usize) as u32,
        tx_queue.len().min(u32::MAX as usize) as u32,
        snd_buf.min(u32::MAX as usize) as u32,
    )
    .map(|v| v as usize)
    .unwrap_or_else(|| *sent + rem.min(snd_buf.saturating_sub(tx_queue.len())));
    let take = next.saturating_sub(*sent);
    if take == 0 {
        *wake_net = true;
        return Ok(None);
    }
    tx_queue.extend(&payload[*sent..*sent + take]);
    *sent += take;
    *wake_net = true;
    if *sent == payload.len() {
        Ok(Some(*sent))
    } else {
        Ok(None)
    }
}

impl Request {
    fn progress(
        &mut self,
        table: &mut Table,
        wake_net: &mut bool,
        notify_peer: &mut bool,
    ) -> Result<Option<usize>, i32> {
        match &mut self.op {
            Operation::AddressChange(start) => Ok((*start != namespace::generation()).then_some(0)),
            Operation::Connect { payload } => {
                let entry = table.get_mut(&self.socket).ok_or(WSAENOTSOCK)?;
                match entry.state {
                    SocketState::Connecting => return Ok(None),
                    SocketState::Failed(code) => return Err(code),
                    SocketState::Connected => {}
                    _ => return Err(WSAECONNREFUSED),
                }
                let SocketTransport::NativeTcp { tx_queue, .. } = &mut entry.transport else {
                    return Err(WSAENOTCONN);
                };
                let n = payload.len();
                tx_queue.extend(payload.drain(..));
                if n > 0 {
                    *wake_net = true;
                }
                Ok(Some(n))
            }
            Operation::Send { payload, sent } => {
                send_stream(table, self.socket, payload, sent, wake_net, notify_peer)
            }
            Operation::Accept {
                target,
                output,
                receive: n,
                local,
                attached,
            } => {
                if !*attached {
                    if !attach(table, self.socket, *target)? {
                        return Ok(None);
                    }
                    *attached = true;
                }
                let entry = table.get_mut(target).ok_or(WSAENOTSOCK)?;
                let count = if *n == 0 {
                    0
                } else {
                    let buffer = WsaBuf {
                        buf: *output,
                        len: *n,
                        _pad: 0,
                    };
                    let Some(count) = receive(entry, &[buffer], false, None, wake_net)? else {
                        return Ok(None);
                    };
                    count
                };
                let addr = *output + u64::from(*n);
                address(addr, entry.family, entry.local_ip, entry.local_port);
                address(
                    addr + u64::from(*local),
                    entry.family,
                    entry.peer_ip,
                    entry.peer_port,
                );
                Ok(Some(count))
            }
            Operation::Receive {
                buffers,
                peek,
                sender,
            } => receive(
                table.get_mut(&self.socket).ok_or(WSAENOTSOCK)?,
                buffers,
                *peek,
                *sender,
                wake_net,
            ),
        }
    }

    fn uses(&self, handle: u64) -> bool {
        self.socket == handle
            || matches!(&self.op, Operation::Accept { target, .. } if *target == handle)
    }
}

fn submit(
    table: &mut Table,
    socket: u64,
    over: u64,
    op: Operation,
    wake: &mut WakeList,
    wake_net: &mut bool,
    notify_peer: &mut bool,
) -> Result<usize, i32> {
    let mut queue = QUEUE.lock();
    let owner = rt::pid();
    let entry = table
        .get(&socket)
        .filter(|e| e.owner == owner)
        .ok_or(WSAENOTSOCK)?;
    if queue.iter().any(|r| r.owner == owner && r.over == over) {
        return Err(WSAEINVAL);
    }
    if let Operation::Accept { target, .. } = &op
        && queue.iter().any(|r| r.uses(*target))
    {
        return Err(WSAEINVAL);
    }
    let completion = Completion::begin(owner, socket, entry.modes, over).map_err(|e| e as i32)?;
    let mut request = Request {
        owner,
        thread: rt::tid(),
        socket,
        over,
        op,
        completion,
    };
    match request.progress(table, wake_net, notify_peer) {
        Ok(None) => {
            queue.push_back(request);
            ACTIVE.store(true, Ordering::Release);
            Err(997)
        }
        result => {
            let count = result.map(Option::unwrap);
            request
                .completion
                .finish(count.map_err(|e| e as u32), true, wake);
            count
        }
    }
}

pub(super) fn address_change(socket: u64, over: u64) -> Result<usize, i32> {
    let mut wake = WakeList::default();
    let (mut wake_net, mut notify_peer) = (false, false);
    let mut table = SOCKETS.lock();
    let op = Operation::AddressChange(namespace::generation());
    let res = submit(&mut table, socket, over, op, &mut wake, &mut wake_net, &mut notify_peer);
    drop(table);
    drop(wake);
    res
}

pub(super) fn connect(socket: u64, over: u64, ptr: u64, len: u32) -> Result<usize, i32> {
    let payload = read_send_payload_in_kernel(SendSource::Flat {
        ptr,
        len: len as usize,
    })?;
    let mut wake = WakeList::default();
    let (mut wake_net, mut notify_peer) = (false, false);
    let mut table = SOCKETS.lock();
    let res = submit(
        &mut table,
        socket,
        over,
        Operation::Connect { payload },
        &mut wake,
        &mut wake_net,
        &mut notify_peer,
    );
    drop(table);
    drop(wake);
    if wake_net {
        wake_network_worker();
    }
    res
}

pub(super) fn send(socket: u64, ptr: u64, count: u32, over: u64) -> Result<usize, i32> {
    let payload = read_send_payload_in_kernel(SendSource::WsaBufs { ptr, count })?;
    let mut wake = WakeList::default();
    let (mut wake_net, mut notify_peer) = (false, false);
    let mut table = SOCKETS.lock();
    let res = submit(
        &mut table,
        socket,
        over,
        Operation::Send { payload, sent: 0 },
        &mut wake,
        &mut wake_net,
        &mut notify_peer,
    );
    drop(table);
    drop(wake);
    if wake_net {
        wake_network_worker();
    }
    if notify_peer {
        notify_sockets();
    }
    res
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
    let mut wake = WakeList::default();
    let (mut wake_net, mut notify_peer) = (false, false);
    let mut table = SOCKETS.lock();
    let entry = table.get(&listener).ok_or(WSAENOTSOCK)?;
    let dest = table.get(&target).ok_or(WSAENOTSOCK)?;
    let minimum = if entry.family == AF_INET6 { 44 } else { 32 };
    if entry.state != SocketState::Listening
        || dest.state != SocketState::Unbound
        || dest.owner != entry.owner
        || dest.family != entry.family
        || dest.sock_type != SOCK_STREAM
        || output < 0x10000
        || local < minimum
        || remote < minimum
        || over == 0
        || output
            .checked_add(u64::from(receive) + u64::from(local) + u64::from(remote))
            .is_none()
    {
        return Err(WSAEINVAL);
    }
    let res = submit(
        &mut table,
        listener,
        over,
        Operation::Accept {
            target,
            output,
            receive,
            local,
            attached: false,
        },
        &mut wake,
        &mut wake_net,
        &mut notify_peer,
    );
    drop(table);
    drop(wake);
    if wake_net {
        wake_network_worker();
    }
    res
}

pub(super) fn read(
    socket: u64,
    ptr: u64,
    count: u32,
    flags: i32,
    over: u64,
    from: u64,
    fromlen: u64,
) -> Result<usize, i32> {
    if flags & !MSG_PEEK != 0 {
        return Err(WSAEOPNOTSUPP);
    }
    if count == 0 || count > 1024 || ptr.checked_add(u64::from(count) * 16).is_none() {
        return Err(WSAEINVAL);
    }
    // Winsock captures WSABUF descriptors before returning WSA_IO_PENDING.
    sink_capacity_in_kernel(RecvSink::WsaBufs { ptr, count })?;
    let buffers = (0..count)
        .map(|i| get::<WsaBuf>(ptr + u64::from(i) * 16).ok_or(WSAEFAULT))
        .collect::<Result<Vec<_>, _>>()?;
    let mut wake = WakeList::default();
    let (mut wake_net, mut notify_peer) = (false, false);
    let mut table = SOCKETS.lock();
    let entry = table.get(&socket).ok_or(WSAENOTSOCK)?;
    let mut sender = None;
    if entry.sock_type == SOCK_DGRAM {
        if entry.state == SocketState::Unbound {
            return Err(WSAEINVAL);
        }
        if from != 0 {
            let needed = if entry.family == AF_INET6 { 28 } else { 16 };
            if from < 0x10000 || fromlen < 0x10000 || get::<i32>(fromlen).unwrap_or(0) < needed {
                return Err(WSAEFAULT);
            }
            sender = Some((from, fromlen));
        }
    }
    let res = submit(
        &mut table,
        socket,
        over,
        Operation::Receive {
            buffers,
            sender,
            peek: flags & MSG_PEEK != 0,
        },
        &mut wake,
        &mut wake_net,
        &mut notify_peer,
    );
    drop(table);
    drop(wake);
    if wake_net {
        wake_network_worker();
    }
    res
}

pub(super) fn immediate(socket: u64, over: u64, n: usize) -> Result<(), i32> {
    if over == 0 {
        return Ok(());
    }
    let mut wake = WakeList::default();
    let table = SOCKETS.lock();
    let pid = rt::pid();
    let entry = table
        .get(&socket)
        .filter(|e| e.owner == pid)
        .ok_or(WSAENOTSOCK)?;
    Completion::begin(pid, socket, entry.modes, over)
        .map_err(|e| e as i32)?
        .finish(Ok(n), true, &mut wake);
    Ok(())
}

pub(super) fn progress(table: &mut Table, wake: &mut WakeList) -> bool {
    if !ACTIVE.load(Ordering::Acquire) {
        return false;
    }
    let mut wake_net = false;
    let mut notify_peer = false;
    let mut queue = QUEUE.lock();
    for _ in 0..queue.len() {
        let mut request = queue.pop_front().unwrap();
        match request.progress(table, &mut wake_net, &mut notify_peer) {
            Ok(None) => queue.push_back(request),
            result => request.completion.finish(
                result.map(Option::unwrap).map_err(|e| e as u32),
                false,
                wake,
            ),
        }
    }
    ACTIVE.store(!queue.is_empty(), Ordering::Release);
    wake_net
}

fn cancel_matching(wake: &mut WakeList, predicate: impl Fn(&Request) -> bool) -> bool {
    let mut queue = QUEUE.lock();
    let before = queue.len();
    for _ in 0..before {
        let request = queue.pop_front().unwrap();
        if predicate(&request) {
            request.completion.finish(Err(CANCELLED), false, wake);
        } else {
            queue.push_back(request);
        }
    }
    ACTIVE.store(!queue.is_empty(), Ordering::Release);
    before != queue.len()
}

pub(crate) fn cancel(handle: u64, over: u64, thread: bool) -> Result<(), u32> {
    let mut wake = WakeList::default();
    let (pid, tid) = (rt::pid(), rt::tid());
    let table = SOCKETS.lock();
    if !table.get(&handle).is_some_and(|s| s.owner == pid) {
        return Err(6);
    }
    let found = cancel_matching(&mut wake, |r| {
        r.socket == handle && (!thread || tid == r.thread) && (over == 0 || r.over == over)
    });
    if found || thread { Ok(()) } else { Err(1168) }
}

pub(super) fn closing(handle: u64, owner: u32, wake: &mut WakeList) {
    cancel_matching(wake, |r| r.uses(handle));
    crate::win64_sync_once::forget_association(owner, handle);
}

pub(crate) fn retire_thread(tid: u64) {
    let _ = crate::derpl_bridge::wnio_retire_thread(rt::pid(), tid as u32);
    if ACTIVE.load(Ordering::Acquire) {
        // The retiring thread may have used its stack for OVERLAPPED and
        // buffers. As for pipe teardown, discard those pointers without I/O.
        // All progress paths hold QUEUE while accessing the request buffers.
        let mut queue = QUEUE.lock();
        queue.retain(|r| u64::from(r.thread) != tid);
        ACTIVE.store(!queue.is_empty(), Ordering::Release);
    }
}

pub(super) fn reset() {
    QUEUE.lock().clear();
    ACTIVE.store(false, Ordering::Release);
}

pub(super) fn describe(table: &Table, out: &mut impl core::fmt::Write) {
    let Some(queue) = QUEUE.try_lock() else {
        let _ = writeln!(out, "win64-wsa-overlapped busy");
        return;
    };
    let (mut n_acc, mut n_rcv, mut n_rcv0, mut n_snd, mut n_conn, mut n_addr) = (0usize, 0, 0, 0, 0, 0);
    for req in queue.iter() {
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
    for req in queue.iter() {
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
            Operation::Send { sent, payload } => if *sent > 0 { "send-partial" } else if payload.is_empty() { "send-0" } else { "send" },
            Operation::Accept { .. } => "accept",
            Operation::Receive { buffers, .. } => if buffers.iter().all(|b| b.len == 0) { "recv-0" } else { "recv" },
        };
        if let Some(entry) = table.get(&req.socket) {
            let (rx, tx, eof) = match &entry.transport {
                SocketTransport::NativeTcp { rx_queue, tx_queue, peer_eof, .. } => {
                    (rx_queue.len(), tx_queue.len(), *peer_eof)
                }
                SocketTransport::LoopbackTcp { rx_queue, peer_eof, .. } => {
                    (rx_queue.len(), 0, *peer_eof)
                }
                _ => (0, 0, false),
            };
            let _ = writeln!(
                out,
                "win64-wsa-ov pid={} tid={} sock={:#x} over={:#x} op={kind} state={:?} peer={}.{}.{}.{}:{} rx={rx} tx={tx} eof={eof} modes={}",
                req.owner, req.thread, req.socket, req.over, entry.state,
                entry.peer_ip[0], entry.peer_ip[1], entry.peer_ip[2], entry.peer_ip[3], entry.peer_port,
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
    match get::<u64>(over) {
        Some(PENDING) => Err(996),
        Some(0) => Ok(get::<u64>(over + 8).unwrap_or(0) as u32),
        Some(0x80000005) => Err(WSAEMSGSIZE),
        Some(0xc0000120) => Err(CANCELLED as i32),
        _ => Err(WSAECONNRESET),
    }
}
