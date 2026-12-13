//! Pending stream and datagram reads and TCP accepts. Submit, readiness, cancellation and close
//! serialize on SOCKETS, then QUEUE. No worker sleeps on behalf of an I/O.
use super::*;
use crate::win64_overlapped::{CANCELLED, Completion, PENDING, WakeList};

type Table = BTreeMap<u64, SocketEntry>;
static QUEUE: Mutex<VecDeque<Request>> = Mutex::new(VecDeque::new());
static ACTIVE: AtomicBool = AtomicBool::new(false);

enum Operation {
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

fn scatter(bytes: &[u8], buffers: &[WsaBuf]) -> Result<usize, i32> {
    let mut total = 0;
    for buf in buffers {
        let n = (buf.len as usize)
            .min(bytes.len() - total)
            .min(MAX_IO_CHUNK_BYTES - total);
        if n != 0 && !copy(buf.buf, &bytes[total..total + n]) {
            return Err(WSAEFAULT);
        }
        total += n;
        if total == bytes.len() || total == MAX_IO_CHUNK_BYTES {
            break;
        }
    }
    Ok(total)
}

fn receive(
    entry: &mut SocketEntry,
    buffers: &[WsaBuf],
    peek: bool,
    sender: Option<(u64, u64)>,
) -> Result<Option<usize>, i32> {
    if entry.options.shutdown_recv {
        return Err(WSAESHUTDOWN);
    }
    if let SocketState::Failed(code) = entry.state {
        return Err(code);
    }
    if let SocketTransport::LoopbackUdp { rx_datagrams }
    | SocketTransport::NativeUdp { rx_datagrams, .. } = &mut entry.transport
    {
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
    let (rx, eof) = match &mut entry.transport {
        SocketTransport::LoopbackTcp {
            rx_queue, peer_eof, ..
        }
        | SocketTransport::NativeTcp {
            rx_queue, peer_eof, ..
        } => (rx_queue, *peer_eof),
        _ => return Err(WSAENOTCONN),
    };
    if rx.is_empty() && !eof {
        return Ok(None);
    }
    // A zero-size WSARecv is a readiness request and consumes no data.
    let bytes = rx.make_contiguous();
    let total = scatter(bytes, buffers)?;
    if !peek {
        rx.drain(..total);
    }
    Ok(Some(total))
}

impl Request {
    fn progress(&mut self, table: &mut Table) -> Result<Option<usize>, i32> {
        match &mut self.op {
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
                    let Some(count) = receive(entry, &[buffer], false, None)? else {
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
    match request.progress(table) {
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
    submit(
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
    submit(
        &mut table,
        socket,
        over,
        Operation::Receive {
            buffers,
            sender,
            peek: flags & MSG_PEEK != 0,
        },
        &mut wake,
    )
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

pub(super) fn progress(table: &mut Table, wake: &mut WakeList) {
    if !ACTIVE.load(Ordering::Acquire) {
        return;
    }
    let mut queue = QUEUE.lock();
    for _ in 0..queue.len() {
        let mut request = queue.pop_front().unwrap();
        match request.progress(table) {
            Ok(None) => queue.push_back(request),
            result => request.completion.finish(
                result.map(Option::unwrap).map_err(|e| e as u32),
                false,
                wake,
            ),
        }
    }
    ACTIVE.store(!queue.is_empty(), Ordering::Release);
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
