//! Real Win64 Winsock2 (`ws2_32.dll`) TCP/UDP, loopback TCP/UDP, and DNS subsystem
//! backed by AluminOS's native `aluminos_network::Network` stack.
#![forbid(unsafe_code)]
#![allow(non_snake_case)]
#![allow(dead_code)]

use crate::arch::win64::win64_fn;
use crate::browser_http;
use crate::derpl_bridge::{self as bridge, win64_net_io_ffi as wnio};
use crate::completion_event::Event;
use crate::win64_extended::{
    ansi, copy, get, kernel, put, read_bytes, wide, write_ansi, write_text,
};
use crate::win64_runtime::cp2077 as rt;
use alloc::{
    collections::{BTreeMap, VecDeque},
    format,
    string::String,
    sync::Arc,
    vec,
    vec::Vec,
};
use aluminos_acpi::host::Host;
use aluminos_network::{
    Connection, DNS_TIMEOUT_MS, DnsQuery, Endpoint, Error as NetError, Network, ReceiveStatus,
    State as NetTcpState, UdpSocket,
};
use aluminos_win64::winsock::{
    AF_INET, AF_INET6, AF_UNSPEC, AI_CANONNAME, AI_NUMERICHOST, AI_NUMERICSERV, AI_PASSIVE,
    AddrInfoA, AddrInfoW, FD_SETSIZE, FIONBIO, FIONREAD, HostEnt, INADDR_NONE, INVALID_SOCKET,
    IPPROTO_TCP, IPPROTO_UDP, MSG_PEEK, MSG_WAITALL, POLLERR, POLLHUP, POLLNVAL, POLLRDNORM,
    POLLWRNORM, ParsedAddr, SD_SEND, SOCK_DGRAM, SOCK_STREAM, SOCKET_ERROR, SockAddrIn,
    SockAddrIn6, SocketOptions, TimeVal, WSAEADDRINUSE, WSAEADDRNOTAVAIL, WSAEAFNOSUPPORT,
    WSAEALREADY, WSAECONNREFUSED, WSAECONNRESET, WSAEDESTADDRREQ, WSAEFAULT, WSAEINVAL, WSAEISCONN,
    WSAEMSGSIZE, WSAENETUNREACH, WSAENOTCONN, WSAENOTSOCK, WSAEOPNOTSUPP, WSAEPROTONOSUPPORT,
    WSAESHUTDOWN, WSAESOCKTNOSUPPORT, WSAETIMEDOUT, WSAEWOULDBLOCK, WSAHOST_NOT_FOUND,
    WSATRY_AGAIN, WSATYPE_NOT_FOUND, WsaBuf, WsaData, WsaPollFd, format_ipv4, format_ipv6,
    htonl as win_htonl, htons as win_htons, inet_addr as win_inet_addr, inet_ntoa as win_inet_ntoa,
    inet_ntop as win_inet_ntop, inet_pton as win_inet_pton, negotiate_wsa_version, ntohl as win_ntohl,
    ntohs as win_ntohs, parse_ipv4, parse_ipv6, parse_service_port,
};
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use spin::Mutex;

const TEB_LAST_ERROR_OFFSET: u64 = 0x68;
const FIRST_SOCKET_HANDLE: u64 = 0x2000;
const EPHEMERAL_PORT_START: u16 = 49152;
const DEFAULT_CONNECT_TIMEOUT_MS: u64 = 15_000;
const MAX_IO_CHUNK_BYTES: usize = 4 * 1024 * 1024;
const MAX_UDP_DATAGRAM_BYTES: usize = 65_507;
const MAX_UDP_QUEUE_LEN: usize = 64;
const MAX_WSAPOLL_ENTRIES: usize = 1024;
const HOSTENT_BLOCK_BYTES: usize = 512;
const MAX_RESOLVED_ADDRS: usize = 16;
const MAX_CANON_BYTES: usize = 256;
const FD_READ: i32 = 1 << 0;
const FD_WRITE: i32 = 1 << 1;
const FD_ACCEPT: i32 = 1 << 3;
const FD_CONNECT: i32 = 1 << 4;
const FD_CLOSE: i32 = 1 << 5;

// ---------------------------------------------------------------------------
// Socket & network bridge state
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SocketState {
    Unbound,
    Bound,
    Listening,
    Connecting,
    Connected,
    Closed,
    Failed(i32),
}

enum SocketTransport {
    Unattached,
    NativeTcp {
        conn: Option<Native<Connection>>,
        pending_connect: Option<Endpoint>,
        pending_close: bool,
        tx_queue: VecDeque<u8>,
        tx_writable: bool,
        rx_queue: VecDeque<u8>,
        peer_eof: bool,
    },
    NativeListener {
        port: u16,
        backlog: usize,
        native_listeners: Vec<Native<Connection>>,
        accepted_native: VecDeque<(Native<Connection>, [u8; 4], u16)>,
        accepted_loopback: VecDeque<u64>,
    },
    LoopbackTcp {
        peer_handle: Option<u64>,
        rx_queue: VecDeque<u8>,
        peer_eof: bool,
    },
    LoopbackUdp {
        rx_datagrams: VecDeque<([u8; 4], u16, Vec<u8>)>,
    },
    NativeUdp {
        handle: Option<Native<UdpSocket>>,
        local_port: u16,
        tx_datagrams: VecDeque<([u8; 4], u16, Vec<u8>)>,
        rx_datagrams: VecDeque<([u8; 4], u16, Vec<u8>)>,
    },
}

mod events;
mod native;
use native::{Native, Retired};
mod namespace;
pub(crate) use namespace::*;
pub(crate) mod overlapped;
pub(crate) fn range_pinned(addr: u64, len: usize) -> bool {
    overlapped::range_pinned(addr, len)
}

#[cfg(test)]
mod tests;

struct SocketEntry {
    owner: u32,
    accepted_from: Option<u64>,
    modes: u8, // Diagnostic mirror only. DerpL applies the completion policy.
    family: i32,
    sock_type: i32,
    protocol: i32,
    state: SocketState,
    options: SocketOptions,
    ip_options: ip::Options,
    peer_is_v4: bool,
    local_ip: [u8; 4],
    local_port: u16,
    peer_ip: [u8; 4],
    peer_port: u16,
    event_select: Option<events::Selection>,
    connecting_failed: bool,
    transport: SocketTransport,
}

type Entries = BTreeMap<u64, SocketEntry>;

// One owner serializes byte transfers, DerpL transitions and guest completion
// writes with cancellation, handle removal and thread/process retirement.
struct SocketTable {
    entries: Entries,
    requests: BTreeMap<u64, overlapped::Request>,
    retry: Vec<u64>,
    retired: BTreeMap<u64, Retired>,
}

impl core::ops::Deref for SocketTable {
    type Target = Entries;
    fn deref(&self) -> &Entries { &self.entries }
}

impl core::ops::DerefMut for SocketTable {
    fn deref_mut(&mut self) -> &mut Entries { &mut self.entries }
}

fn check(code: u32) -> Result<(), i32> {
    if code == 0 { Ok(()) } else { Err(code as i32) }
}

fn change(pid: u32, socket: u64, state: &mut SocketState, next: SocketState) -> Result<(), i32> {
    let code = match next {
        SocketState::Unbound => 1,
        SocketState::Bound => 2,
        SocketState::Listening => 3,
        SocketState::Connecting => 4,
        SocketState::Connected => 5,
        SocketState::Failed(_) => 6,
        SocketState::Closed => 7,
    };
    check(bridge::wnio_change(pid, socket, code))?;
    *state = next;
    Ok(())
}

fn open_socket(pid: u32, family: i32, udp: bool) -> Result<u64, i32> {
    let handle = NEXT_SOCKET_HANDLE.try_update(Ordering::AcqRel, Ordering::Acquire,
        |v| v.checked_add(1)).map_err(|_| 10055)?;
    check(bridge::wnio_open_socket(pid, handle, family as u32, udp))?;
    Ok(handle)
}

struct DnsSlot {
    owner: u32,
    host: String,
    dns_server: [u8; 4],
    query: Option<DnsQuery>,
    cancelled: bool,
    result: Option<Result<(Vec<String>, Vec<[u8; 4]>), i32>>,
}

/// Stack-only resolved address batch so no Rust heap allocation or drop ever
/// occurs while Win64 GS is active outside `kernel(|_| ...)`.
#[derive(Clone, Copy)]
struct ResolvedBatch {
    canon: [u8; MAX_CANON_BYTES],
    canon_len: usize,
    family: i32,
    v4: [[u8; 4]; MAX_RESOLVED_ADDRS],
    v6: [[u8; 16]; MAX_RESOLVED_ADDRS],
    count: usize,
}

impl ResolvedBatch {
    const fn empty(family: i32) -> Self {
        Self {
            canon: [0; MAX_CANON_BYTES],
            canon_len: 0,
            family,
            v4: [[0; 4]; MAX_RESOLVED_ADDRS],
            v6: [[0; 16]; MAX_RESOLVED_ADDRS],
            count: 0,
        }
    }

    fn set_canon(&mut self, text: &str) {
        let bytes = text.as_bytes();
        let n = bytes.len().min(MAX_CANON_BYTES - 1);
        self.canon[..n].copy_from_slice(&bytes[..n]);
        self.canon[n] = 0;
        self.canon_len = n;
    }

    fn canon_str(&self) -> &str {
        core::str::from_utf8(&self.canon[..self.canon_len]).unwrap_or("")
    }
}

static SOCKETS: Mutex<SocketTable> = Mutex::new(SocketTable {
    entries: BTreeMap::new(),
    requests: BTreeMap::new(),
    retry: Vec::new(),
    retired: BTreeMap::new(),
});
static DNS_QUERIES: Mutex<BTreeMap<u64, DnsSlot>> = Mutex::new(BTreeMap::new());
static ADDRINFO_CHAINS: Mutex<BTreeMap<u64, Vec<u64>>> = Mutex::new(BTreeMap::new());
static SERVICE_SLOTS: Mutex<BTreeMap<u32, u64>> = Mutex::new(BTreeMap::new());
static HOSTENT_SLOTS: Mutex<BTreeMap<u32, u64>> = Mutex::new(BTreeMap::new());

static NEXT_SOCKET_HANDLE: AtomicU64 = AtomicU64::new(FIRST_SOCKET_HANDLE);
static NEXT_DNS_ID: AtomicU64 = AtomicU64::new(1);
static NEXT_EPHEMERAL_PORT: AtomicU32 = AtomicU32::new(EPHEMERAL_PORT_START as u32);
static WSA_STARTUP_REFS: AtomicU32 = AtomicU32::new(0);
static NET_DRIVER_ATTACHED: AtomicBool = AtomicBool::new(false);
static NET_NOTIFY_PENDING: AtomicBool = AtomicBool::new(false);
use aluminos_win64::winsock::adapters::Adapter;
static ADAPTER: Mutex<Option<Adapter>> = Mutex::new(None);

pub(crate) fn adapter() -> Option<Adapter> {
    *ADAPTER.lock()
}

pub(crate) fn is_socket(handle: u64) -> bool {
    SOCKETS.lock().get(&handle).is_some_and(|s| s.owner == rt::pid())
}

static LOCAL_IPV4_PACKED: AtomicU32 = AtomicU32::new(0);

static SOCKET_EVENT: spin::Once<Option<Arc<Event>>> = spin::Once::new();

pub(crate) fn bind_port(pid: u32, handle: u64, port: u64, key: u64) -> Result<(), u32> {
    let table = SOCKETS.lock();
    if !table.get(&handle).is_some_and(|s| s.owner == pid) { return Err(6); }
    let code = bridge::wnio_bind_port(pid, handle, port, key);
    if code == 0 { Ok(()) } else { Err(code) }
}

fn detach(table: &mut SocketTable, socket: u64, process_exit: bool) {
    let Some(entry) = table.remove(&socket) else { return };
    match entry.transport {
        SocketTransport::LoopbackTcp { peer_handle: Some(h), .. } => {
            if let Some(peer) = table.get_mut(&h)
                && let SocketTransport::LoopbackTcp { peer_handle, peer_eof, .. } = &mut peer.transport
            {
                *peer_handle = None;
                *peer_eof = true;
            }
        }
        SocketTransport::NativeTcp { conn: Some(c), tx_queue, .. } => {
            table.retired.insert(c.token, Retired::tcp(c.id, tx_queue));
        }
        SocketTransport::NativeUdp { handle: Some(h), .. } => {
            table.retired.insert(h.token, Retired::Udp(h.id));
        }
        SocketTransport::NativeListener { native_listeners, accepted_native, accepted_loopback, .. } => {
            for c in native_listeners.into_iter().chain(accepted_native.into_iter().map(|(c, _, _)| c)) {
                table.retired.insert(c.token, Retired::tcp(c.id, VecDeque::new()));
            }
            for h in accepted_loopback {
                if table.contains_key(&h) {
                    if !process_exit {
                        let _ = bridge::wnio_close_socket(entry.owner, h);
                    }
                    detach(table, h, process_exit);
                }
            }
        }
        _ => {}
    }
}

fn retire(table: &mut SocketTable, pid: u32) {
    bridge::wnio_retire_process(pid);
    while let Some(h) = table.iter().find_map(|(&h, e)| (e.owner == pid).then_some(h)) {
        detach(table, h, true);
    }
}

pub(crate) fn retire_process(pid: u32) {
    let mut table = overlapped::after_initialization();
    retire(&mut table, pid);
    publish_ready(table);
    DNS_QUERIES.lock().retain(|_, slot| {
        if slot.owner != pid { return true; }
        slot.cancelled = true;
        slot.query.is_some()
    });
    namespace::retire_process(pid);
    wake_network_worker();
}

pub(crate) fn reset_process() {
    let mut table = overlapped::after_initialization();
    while let Some(owner) = table.values().next().map(|s| s.owner) {
        retire(&mut table, owner);
    }
    publish_ready(table);
    DNS_QUERIES.lock().retain(|_, slot| {
        slot.cancelled = true;
        slot.query.is_some()
    });
    wake_network_worker();
    namespace::reset();
    ADDRINFO_CHAINS.lock().clear();
    SERVICE_SLOTS.lock().clear();
    HOSTENT_SLOTS.lock().clear();
    NEXT_EPHEMERAL_PORT.store(EPHEMERAL_PORT_START as u32, Ordering::Release);
    WSA_STARTUP_REFS.store(0, Ordering::Release);
    notify_sockets();
}

pub(crate) fn reset_process_state() {
    reset_process();
}

/// Returns true while any native Winsock TCP/UDP socket, DNS lookup, or retirement
/// needs network owner polling.
pub(crate) fn has_pending_network_work() -> bool {
    if !DNS_QUERIES.lock().is_empty() {
        return true;
    }
    let Some(table) = SOCKETS.try_lock() else { return true };
    !table.retired.is_empty() || !table.retry.is_empty() || table.values().any(|entry| {
        match &entry.transport {
            SocketTransport::NativeTcp { conn, pending_connect, .. } => conn.is_some() || pending_connect.is_some(),
            SocketTransport::NativeListener { .. } => entry.local_ip != [127, 0, 0, 1],
            SocketTransport::NativeUdp { handle, .. } => handle.is_some()
                || !matches!(entry.state, SocketState::Closed | SocketState::Failed(_)),
            _ => false,
        }
    })
}

/// Drives all pending Winsock2 native TCP/UDP sockets and DNS queries directly on
/// the `aluminos_network::Network` owner CPU. Returns an optional next poll
/// timestamp in milliseconds when work remains active.
pub(crate) fn drive_network(net: &mut Network, now_ms: u64) -> Option<u64> {
    NET_DRIVER_ATTACHED.store(true, Ordering::Release);
    let config = net.ipv4_configuration().map(|cfg| Adapter {
        ip: cfg.address,
        prefix: cfg.prefix_len,
        gateway: cfg.gateway,
        // Match native_http's resolver when DHCP supplies only a gateway.
        dns: net.dns_server().or_else(|| cfg.gateway.map(|gw| {
            if gw == [10, 0, 2, 2] { [10, 0, 2, 3] } else { gw }
        })),
    });
    let mut cached = ADAPTER.lock();
    let mut changed = *cached != config;
    if changed {
        *cached = config;
        namespace::changed();
    }
    drop(cached);
    LOCAL_IPV4_PACKED.store(config.map_or(0, |cfg| u32::from_be_bytes(cfg.ip)), Ordering::Release);
    let local_ip = cached_local_ipv4();
    let mut immediate_poll = false;
    let mut any_active = false;
    let mut udp_rx_buf: Option<Vec<u8>> = None;

    // 2. Drive DNS queries.
    {
        let mut dns = DNS_QUERIES.lock();
        let mut remove_ids = Vec::new();
        for (&id, slot) in dns.iter_mut() {
            if slot.cancelled {
                if let Some(q) = slot.query.take() {
                    let _ = net.cancel_resolve(q);
                }
                remove_ids.push(id);
                continue;
            }
            if slot.result.is_some() {
                continue;
            }
            if slot.query.is_none() {
                let server = net.dns_server().unwrap_or(slot.dns_server);
                match net.start_resolve_ipv4(server, &slot.host, now_ms) {
                    Ok(q) => {
                        slot.query = Some(q);
                        any_active = true;
                    }
                    Err(NetError::WouldBlock) => {
                        any_active = true;
                    }
                    Err(NetError::DnsTimeout) => {
                        slot.result = Some(Err(WSATRY_AGAIN));
                        changed = true;
                    }
                    Err(_) => {
                        slot.result = Some(Err(WSAHOST_NOT_FOUND));
                        changed = true;
                    }
                }
            }
            if let Some(q) = slot.query {
                match net.resolve_destination(q, now_ms) {
                    Ok(Some(answer)) => {
                        slot.query = None;
                        slot.result = Some(Ok((answer.aliases, answer.addresses)));
                        changed = true;
                    }
                    Ok(None) => {
                        any_active = true;
                    }
                    Err(NetError::DnsTimeout) => {
                        slot.query = None;
                        slot.result = Some(Err(WSATRY_AGAIN));
                        changed = true;
                    }
                    Err(_) => {
                        slot.query = None;
                        slot.result = Some(Err(WSAHOST_NOT_FOUND));
                        changed = true;
                    }
                }
            }
        }
        for id in remove_ids {
            dns.remove(&id);
        }
    }

    // 3. Drive native TCP connections and listeners.
    {
        // Never block the control path or other network clients on a PE
        // worker. The worker may itself be waiting for this CPU to run.
        let Some(mut table) = SOCKETS.try_lock() else {
            if changed { NET_NOTIFY_PENDING.store(true, Ordering::Release); }
            return Some(now_ms.saturating_add(1));
        };
        let SocketTable { entries, retired, retry, .. } = &mut *table;
        if !retry.is_empty() { changed = true; }
        any_active |= native::drain(net, retired, now_ms);
        for (&socket, entry) in entries.iter_mut() {
            let pid = entry.owner;
            let connecting = entry.state == SocketState::Connecting;
            let rcv_cap = (entry.options.rcv_buf as usize).max(256 * 1024);
            match &mut entry.transport {
                SocketTransport::NativeTcp {
                    conn,
                    pending_connect,
                    pending_close,
                    tx_queue,
                    tx_writable,
                    rx_queue,
                    peer_eof,
                } => {
                    if connecting && conn.is_none()
                        && let Some(ep) = *pending_connect
                    {
                        match net.connect(ep, now_ms) {
                            Ok(c) => {
                                if let Some((local, _)) = net.tcp_endpoints(c) {
                                    entry.local_ip = local.address;
                                    entry.local_port = local.port;
                                }
                                match Native::register(pid, socket, c) {
                                    Ok(native) => *conn = Some(native),
                                    Err(code) => {
                                        let _ = net.release(c);
                                        if change(pid, socket, &mut entry.state, SocketState::Failed(code)).is_ok() {
                                            entry.options.set_last_error(code);
                                            changed = true;
                                        }
                                    }
                                }
                                *pending_connect = None;
                                any_active = true;
                            }
                            Err(NetError::WouldBlock) => {
                                any_active = true;
                            }
                            Err(err) => {
                                let wsa = map_net_error(err);
                                *pending_connect = None;
                                if change(pid, socket, &mut entry.state, SocketState::Failed(wsa)).is_err() {
                                    any_active = true;
                                    continue;
                                }
                                entry.options.set_last_error(wsa);
                                *tx_writable = false;
                                changed = true;
                            }
                        }
                    }

                    if let Some(native) = *conn {
                        let c = native.id;
                        match net.state(c) {
                            Ok(NetTcpState::Connecting) => {
                                any_active = true;
                            }
                            Ok(NetTcpState::Connected) => {
                                if entry.state == SocketState::Connecting {
                                    if change(pid, socket, &mut entry.state, SocketState::Connected).is_err() {
                                        any_active = true;
                                        continue;
                                    }
                                    if entry.local_ip == [0; 4] && local_ip != [0; 4] {
                                        entry.local_ip = local_ip;
                                    }
                                    changed = true;
                                }
                                // Flush outbound TCP bytes from VecDeque slices without extra copies.
                                while !tx_queue.is_empty() {
                                    let (head, _) = tx_queue.as_slices();
                                    let chunk_len = head.len().min(65536);
                                    match net.write_some(c, &head[..chunk_len]) {
                                        Ok(0) => break,
                                        Ok(n) => {
                                            tx_queue.drain(..n);
                                            changed = true;
                                        }
                                        Err(NetError::WouldBlock) => break,
                                        Err(_) => {
                                            if change(pid, socket, &mut entry.state, SocketState::Failed(WSAECONNRESET)).is_ok() {
                                                retired.insert(native.token, Retired::tcp(c, VecDeque::new()));
                                                *conn = None;
                                            }
                                            entry.options.set_last_error(WSAECONNRESET);
                                            *tx_writable = false;
                                            changed = true;
                                            break;
                                        }
                                    }
                                }
                                if conn.is_none() { continue; }
                                if *pending_close && tx_queue.is_empty() {
                                    let _ = net.close(c);
                                    *pending_close = false;
                                }
                                let writable_now = net.write_ready(c, 1).unwrap_or(false);
                                if writable_now != *tx_writable {
                                    *tx_writable = writable_now;
                                    if writable_now {
                                        changed = true;
                                    }
                                }
                                let avail = rcv_cap.saturating_sub(rx_queue.len());
                                if avail > 0 && !*peer_eof {
                                    match net.receive_with(c, avail, |bytes| {
                                        rx_queue.extend(bytes);
                                        bytes.len()
                                    }) {
                                        Ok(ReceiveStatus::Bytes(n)) if n > 0 => {
                                            changed = true;
                                        }
                                        Ok(ReceiveStatus::End) => {
                                            *peer_eof = true;
                                            changed = true;
                                        }
                                        Ok(ReceiveStatus::Bytes(_) | ReceiveStatus::Pending) => {}
                                        Err(_) => {
                                            *peer_eof = true;
                                            changed = true;
                                        }
                                    }
                                }
                                any_active = true;
                            }
                            Ok(NetTcpState::Closing) => {
                                while !tx_queue.is_empty() {
                                    let (head, _) = tx_queue.as_slices();
                                    let chunk_len = head.len().min(65536);
                                    match net.write_some(c, &head[..chunk_len]) {
                                        Ok(0) => break,
                                        Ok(n) => {
                                            tx_queue.drain(..n);
                                            changed = true;
                                        }
                                        Err(NetError::WouldBlock) => break,
                                        Err(_) => break,
                                    }
                                }
                                if *pending_close && tx_queue.is_empty() {
                                    let _ = net.close(c);
                                    *pending_close = false;
                                }
                                let avail = rcv_cap.saturating_sub(rx_queue.len());
                                if avail > 0 && !*peer_eof {
                                    match net.receive_with(c, avail, |bytes| {
                                        rx_queue.extend(bytes);
                                        bytes.len()
                                    }) {
                                        Ok(ReceiveStatus::Bytes(n)) if n > 0 => {
                                            changed = true;
                                        }
                                        Ok(ReceiveStatus::End) => {
                                            *peer_eof = true;
                                            changed = true;
                                        }
                                        _ => {}
                                    }
                                }
                                any_active = true;
                            }
                            terminal => {
                                // A terminal TCP socket may still own unread bytes.
                                // Delay retirement until the application makes room.
                                *tx_writable = false;
                                let avail = rcv_cap.saturating_sub(rx_queue.len());
                                if avail == 0 && !entry.options.shutdown_recv {
                                    any_active = true;
                                    continue;
                                }
                                if let Ok(ReceiveStatus::Bytes(n)) = net.receive_with(c, avail, |bytes| {
                                    rx_queue.extend(bytes);
                                    bytes.len()
                                }) {
                                    changed |= n != 0;
                                    if n == avail && !entry.options.shutdown_recv {
                                        any_active = true;
                                        continue;
                                    }
                                }
                                // Pending and newly submitted WSARecv must both be
                                // able to consume the final staged bytes. DerpL
                                // refuses new receives after a terminal transition.
                                if !rx_queue.is_empty() && !entry.options.shutdown_recv {
                                    any_active = true;
                                    continue;
                                }
                                let next = if !connecting && (*peer_eof || matches!(terminal, Ok(NetTcpState::Closed))) {
                                    SocketState::Closed
                                } else {
                                    SocketState::Failed(if connecting { WSAECONNREFUSED } else { WSAECONNRESET })
                                };
                                changed = true;
                                if change(pid, socket, &mut entry.state, next).is_err() {
                                    // Attached AcceptEx with a pending initial read.
                                    *peer_eof = true;
                                    any_active = true;
                                    continue;
                                }
                                if let SocketState::Failed(code) = next {
                                    entry.options.set_last_error(code);
                                } else {
                                    *peer_eof = true;
                                }
                                retired.insert(native.token, Retired::tcp(c, VecDeque::new()));
                                *conn = None;
                            }
                        }
                    }
                }
                SocketTransport::NativeListener {
                    port, backlog, native_listeners, accepted_native, accepted_loopback,
                } => {
                    let target = (*backlog).min(4);
                    let mut listening = 0;
                    native_listeners.retain(|&listener| {
                        match net.state(listener.id) {
                            Ok(NetTcpState::Connecting) if listening < target => {
                                listening += 1;
                                return true;
                            }
                            Ok(NetTcpState::Connected) if accepted_native.len() + accepted_loopback.len() < *backlog => {
                                if let Some((_, remote)) = net.tcp_endpoints(listener.id) {
                                    accepted_native.push_back((listener, remote.address, remote.port));
                                    changed = true;
                                    return false;
                                }
                            }
                            _ => {}
                        }
                        if wnio::wnio_abandon(pid, socket, listener.token) != 0 { return true; }
                        retired.insert(listener.token, Retired::tcp(listener.id, VecDeque::new()));
                        false
                    });
                    if entry.local_ip != [127, 0, 0, 1] && *port != 0
                        && ip::accepts(entry.family, entry.options.ipv6_v6only, true)
                    {
                        any_active = true;
                        while native_listeners.len() < target {
                            match net.listen(*port) {
                                Ok(id) => match Native::register(pid, socket, id) {
                                    Ok(listener) => native_listeners.push(listener),
                                    Err(_) => {
                                        let _ = net.release(id);
                                        break;
                                    }
                                },
                                Err(_) => break,
                            }
                        }
                    }
                    if !native_listeners.is_empty() {
                        any_active = true;
                    }
                }
                SocketTransport::NativeUdp {
                    handle,
                    local_port,
                    tx_datagrams,
                    rx_datagrams,
                } => {
                    if handle.is_none()
                        && !matches!(entry.state, SocketState::Closed | SocketState::Failed(_))
                    {
                        match net.open_udp(*local_port) {
                            Ok((h, bound_port)) => {
                                let native = match Native::register(pid, socket, h) {
                                    Ok(native) => native,
                                    Err(code) => {
                                        let _ = net.close_udp(h);
                                        if change(pid, socket, &mut entry.state, SocketState::Failed(code)).is_ok() {
                                            entry.options.set_last_error(code);
                                            changed = true;
                                        }
                                        continue;
                                    }
                                };
                                *handle = Some(native);
                                *local_port = bound_port;
                                entry.local_port = bound_port;
                                if entry.local_ip == [0; 4] && local_ip != [0; 4] {
                                    entry.local_ip = local_ip;
                                }
                                any_active = true;
                            }
                            Err(NetError::WouldBlock) => {
                                any_active = true;
                            }
                            Err(err) => {
                                let wsa =
                                    if matches!(err, NetError::InvalidEndpoint) && *local_port != 0
                                    {
                                        WSAEADDRINUSE
                                    } else {
                                        map_net_error(err)
                                    };
                                if change(pid, socket, &mut entry.state, SocketState::Failed(wsa)).is_err() {
                                    any_active = true;
                                    continue;
                                }
                                entry.options.set_last_error(wsa);
                                changed = true;
                            }
                        }
                    }

                    if let Some(Native { id: h, .. }) = *handle {
                        let was_tx_full = tx_datagrams.len() >= MAX_UDP_QUEUE_LEN;
                        while let Some((dst_ip, dst_port, payload)) = tx_datagrams.pop_front() {
                            match net.udp_send_to(
                                h,
                                Endpoint {
                                    address: dst_ip,
                                    port: dst_port,
                                },
                                &payload,
                            ) {
                                Ok(()) => {
                                    immediate_poll = true;
                                }
                                Err(NetError::WouldBlock) => {
                                    tx_datagrams.push_front((dst_ip, dst_port, payload));
                                    break;
                                }
                                Err(_) => {
                                    // Drop invalid/unaddressable datagram without tearing down socket.
                                }
                            }
                        }
                        if was_tx_full && tx_datagrams.len() < MAX_UDP_QUEUE_LEN {
                            changed = true;
                        }

                        while rx_datagrams.len() < MAX_UDP_QUEUE_LEN
                            && net.udp_can_recv(h).unwrap_or(false)
                        {
                            if udp_rx_buf.is_none() {
                                let mut b = Vec::new();
                                if b.try_reserve_exact(MAX_UDP_DATAGRAM_BYTES).is_ok() {
                                    b.resize(MAX_UDP_DATAGRAM_BYTES, 0);
                                    udp_rx_buf = Some(b);
                                }
                            }
                            let Some(buf) = udp_rx_buf.as_mut() else {
                                break;
                            };
                            match net.udp_recv_from(h, buf) {
                                Ok(Some((ep, n))) => {
                                    if entry.state == SocketState::Connected
                                        && (entry.peer_ip, entry.peer_port) != (ep.address, ep.port)
                                    {
                                        continue;
                                    }
                                    rx_datagrams.push_back((
                                        ep.address,
                                        ep.port,
                                        buf[..n].to_vec(),
                                    ));
                                    changed = true;
                                }
                                Ok(None) | Err(_) => break,
                            }
                        }
                        any_active = true;
                    }
                }
                SocketTransport::Unattached
                | SocketTransport::LoopbackTcp { .. }
                | SocketTransport::LoopbackUdp { .. } => {}
            }
            if connecting && matches!(entry.state, SocketState::Failed(_)) {
                entry.connecting_failed = true;
            }
        }
        any_active |= !retired.is_empty();
    }
    if changed {
        NET_NOTIFY_PENDING.store(true, Ordering::Release);
        return Some(now_ms);
    }
    if immediate_poll {
        return Some(now_ms);
    }
    if any_active || NET_NOTIFY_PENDING.load(Ordering::Acquire) {
        Some(now_ms.saturating_add(5))
    } else {
        None
    }
}

/// Flushes deferred Winsock2 socket wakeups outside `native_operation::run_owned`.
pub(crate) fn flush_notifications() {
    if NET_NOTIFY_PENDING.swap(false, Ordering::AcqRel) {
        namespace::flush();
        let Some(table) = SOCKETS.try_lock() else {
            NET_NOTIFY_PENDING.store(true, Ordering::Release);
            return;
        };
        publish_ready(table);
    }
}

fn map_net_error(err: NetError) -> i32 {
    match err {
        NetError::InvalidEndpoint | NetError::InvalidConfig => WSAEADDRNOTAVAIL,
        NetError::WouldBlock => WSAEWOULDBLOCK,
        NetError::Capacity | NetError::Exhausted => 10055,
        NetError::Closed => WSAECONNRESET,
        NetError::DnsTimeout => WSAETIMEDOUT,
        NetError::InvalidName | NetError::DnsFailed => WSAHOST_NOT_FOUND,
        _ => WSAECONNREFUSED,
    }
}

fn cached_local_ipv4() -> [u8; 4] {
    LOCAL_IPV4_PACKED.load(Ordering::Acquire).to_be_bytes()
}

fn is_network_available() -> bool {
    NET_DRIVER_ATTACHED.load(Ordering::Acquire) || browser_http::global().is_some()
}

fn wake_network_worker() {
    if let Some(ch) = browser_http::global() {
        ch.irq_wake();
    }
}

fn socket_epoch_in_kernel() -> Option<u64> {
    if crate::application_runtime::services().is_none() || !crate::smp_runtime::admitted() {
        return None;
    }
    SOCKET_EVENT
        .call_once(Event::new)
        .as_ref()
        .map(|ev| ev.snapshot())
}

fn notify_sockets() {
    publish_ready(SOCKETS.lock());
}

fn publish_ready(mut table: spin::MutexGuard<'_, SocketTable>) {
    let mut wake = overlapped::Wakes::default();
    overlapped::progress(&mut table, &mut wake);
    let events = events::record(&mut table);
    drop(table);
    wake.deliver();
    events::signal(events);
}

/// Waits up to `remaining_ns` (clamped per step to 10ms) for a socket state change.
/// Must be called with Win64 GS active (outside `kernel(...)`).
fn wait_for_socket_activity(epoch: Option<u64>, remaining_ns: u64) {
    let wait_ns = remaining_ns.min(10_000_000);
    let parked = kernel(|_| {
        let (Some(ep), Some(Some(ev)), Some(services)) = (
            epoch,
            SOCKET_EVENT.get(),
            crate::application_runtime::services(),
        ) else {
            return false;
        };
        let now = Host::now_ns(services.host);
        ev.wait(ep, now.saturating_add(wait_ns));
        true
    });
    if parked {
        rt::sleep(0);
    } else {
        let ms = ((wait_ns / 1_000_000) as u32).clamp(1, 5);
        rt::sleep(ms);
    }
}

// ---------------------------------------------------------------------------
// Per-thread TEB last-error helpers (Win64 GS active)
// ---------------------------------------------------------------------------

fn set_last_error(code: i32) {
    let tid = rt::tid();
    kernel(|teb| {
        if teb != 0 {
            put(teb + TEB_LAST_ERROR_OFFSET, code as u32);
        } else {
            rt::socket_error(tid, Some(code));
        }
    });
}

fn get_last_error() -> i32 {
    let tid = rt::tid();
    kernel(|teb| {
        if teb != 0 {
            get::<u32>(teb + TEB_LAST_ERROR_OFFSET).unwrap_or(0) as i32
        } else {
            rt::socket_error(tid, None)
        }
    })
}

fn fail_i32(code: i32) -> i32 {
    set_last_error(code);
    SOCKET_ERROR
}

fn fail_socket(code: i32) -> u64 {
    set_last_error(code);
    INVALID_SOCKET
}

// ---------------------------------------------------------------------------
// Address parsing & serialization helpers
// ---------------------------------------------------------------------------

fn is_loopback_or_any(ip: [u8; 4]) -> bool {
    ip[0] == 127 || ip == [0, 0, 0, 0]
}

mod ip {
    use aluminos_win64::winsock::{
        AF_INET, AF_INET6, IPPROTO_IP, IPPROTO_IPV6, IPPROTO_TCP, OptValue, SockAddrIn6, WSAEFAULT,
        WSAEINVAL, WSAENETUNREACH, WSAENOPROTOOPT,
    };

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(super) struct Destination {
        pub ip: [u8; 4],
        pub port: u16,
        pub is_v4: bool,
    }

    pub(super) fn ipv6(sa: SockAddrIn6, v6only: bool) -> Result<Destination, i32> {
        let ip = sa.to_mapped_ipv4().ok_or(WSAENETUNREACH)?;
        // Keep :: and ::1 distinct from IPv4-mapped wildcard and loopback.
        let is_v4 = sa.sin6_addr[10..12] == [0xff, 0xff];
        if is_v4 && v6only {
            return Err(WSAENETUNREACH);
        }
        Ok(Destination {
            ip,
            port: sa.port(),
            is_v4,
        })
    }

    pub(super) fn accepts(family: i32, v6only: bool, is_v4: bool) -> bool {
        if is_v4 {
            family == AF_INET || !v6only
        } else {
            family == AF_INET6
        }
    }

    // Per-socket Winsock settings. The native transport currently exposes
    // neither per-packet header controls nor per-connection keepalive timers.
    #[derive(Clone, Copy)]
    pub(super) struct Options {
        ttl: i32,
        hops: i32,
        tos: i32,
        traffic_class: i32,
        dont_fragment: i32,
        dont_frag6: i32,
        keep_idle: i32,
        keep_count: i32,
        keep_interval: i32,
    }

    impl Default for Options {
        fn default() -> Self {
            Self {
                ttl: 128,
                hops: 128,
                tos: 0,
                traffic_class: 0,
                dont_fragment: 0,
                dont_frag6: 0,
                keep_idle: 7200,
                keep_count: 10,
                keep_interval: 1,
            }
        }
    }

    impl Options {
        pub(super) fn option(
            &mut self,
            level: i32,
            name: i32,
            value: Option<&[u8]>,
        ) -> Result<OptValue, i32> {
            let (field, range) = match (level, name) {
                (IPPROTO_IP, 4) => (&mut self.ttl, 1..=255),
                (IPPROTO_IPV6, 4) => (&mut self.hops, -1..=255),
                (IPPROTO_IP, 3) => (&mut self.tos, 0..=255),
                (IPPROTO_IPV6, 39) => (&mut self.traffic_class, -1..=255),
                (IPPROTO_IP, 14) => (&mut self.dont_fragment, 0..=1),
                (IPPROTO_IPV6, 14) => (&mut self.dont_frag6, 0..=1),
                (IPPROTO_TCP, 3) => (&mut self.keep_idle, 1..=i32::MAX),
                (IPPROTO_TCP, 16) => (&mut self.keep_count, 1..=255),
                (IPPROTO_TCP, 17) => (&mut self.keep_interval, 1..=i32::MAX),
                _ => return Err(WSAENOPROTOOPT),
            };
            if let Some(bytes) = value {
                let raw = bytes.first_chunk::<4>().ok_or(WSAEFAULT)?;
                let n = i32::from_le_bytes(*raw);
                if !range.contains(&n) {
                    return Err(WSAEINVAL);
                }
                *field = n;
            }
            Ok(OptValue::Int(*field))
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn ipv6_routes_and_dual_stack() {
            let route = |ip, only| ipv6(SockAddrIn6::new(ip, 443, 0, 0), only);
            let mut addr = [0; 16];
            assert_eq!(route(addr, true).unwrap().ip, [0; 4]);
            addr[15] = 1;
            assert_eq!(
                route(addr, true),
                Ok(Destination {
                    ip: [127, 0, 0, 1],
                    port: 443,
                    is_v4: false
                })
            );
            addr[10..12].fill(255);
            addr[12] = 127;
            assert_eq!(route(addr, true), Err(10051));
            assert_eq!(
                route(addr, false),
                Ok(Destination {
                    ip: [127, 0, 0, 1],
                    port: 443,
                    is_v4: true
                })
            );
            addr[0] = 0x26;
            assert_eq!(route(addr, false), Err(10051));
            assert!(!accepts(AF_INET6, true, true));
            assert!(accepts(AF_INET6, false, true));
            assert!(!accepts(AF_INET, true, false));
        }

        #[test]
        fn ip_options_round_trip_and_reject_invalid_values() {
            let mut opts = Options::default();
            for (level, name, n) in [
                (0, 4, 60i32),
                (41, 4, 12),
                (0, 3, 32),
                (41, 39, 2),
                (0, 14, 1),
                (41, 14, 1),
                (6, 3, 120),
                (6, 16, 5),
                (6, 17, 7),
            ] {
                opts.option(level, name, Some(&n.to_le_bytes())).unwrap();
                assert_eq!(opts.option(level, name, None), Ok(OptValue::Int(n)));
            }
            assert_eq!(opts.option(0, 4, Some(&[0; 2])), Err(WSAEFAULT));
            assert_eq!(opts.option(0, 4, Some(&[0; 4])), Err(WSAEINVAL));
            assert_eq!(opts.option(0, 4, None), Ok(OptValue::Int(60)));
            assert_eq!(opts.option(41, 999, None), Err(WSAENOPROTOOPT));
        }
    }
}

fn read_sockaddr_ipv4(entry: &SocketEntry, addr_ptr: u64, addr_len: i32) -> Result<ip::Destination, i32> {
    if addr_ptr == 0 || addr_len < 2 {
        return Err(WSAEFAULT);
    }
    let family = get::<u16>(addr_ptr).ok_or(WSAEFAULT)? as i32;
    if family != entry.family { return Err(WSAEAFNOSUPPORT); }
    match family {
        AF_INET => {
            if addr_len < 16 {
                return Err(WSAEFAULT);
            }
            let sa = get::<SockAddrIn>(addr_ptr).ok_or(WSAEFAULT)?;
            Ok(ip::Destination { ip: sa.sin_addr, port: sa.port(), is_v4: true })
        }
        AF_INET6 => {
            if addr_len < 28 {
                return Err(WSAEFAULT);
            }
            let sa6 = get::<SockAddrIn6>(addr_ptr).ok_or(WSAEFAULT)?;
            ip::ipv6(sa6, entry.options.ipv6_v6only)
        }
        _ => Err(WSAEAFNOSUPPORT),
    }
}

fn ipv4_to_sockaddr_in6(ip: [u8; 4], port: u16) -> SockAddrIn6 {
    SockAddrIn6::new(aluminos_win64::winsock::tcp_table::address6(ip), port, 0, 0)
}

/// Take one consistent snapshot, then release SOCKETS before sorting and
/// writing the caller's buffer. Both ends of a loopback connection are real
/// sockets and can belong to different Win64 processes.
pub(crate) fn tcp_table(family: i32, class: u32, order: bool) -> Result<Vec<u8>, u32> {
    use aluminos_win64::winsock::tcp_table::*;
    let rows = SOCKETS.lock().values().filter_map(|s| {
        if s.sock_type != SOCK_STREAM || s.family != family { return None; }
        let state = match s.state {
            SocketState::Listening => LISTEN,
            SocketState::Connecting => SYN_SENT,
            SocketState::Connected if is_socket_hup(s) => CLOSE_WAIT,
            SocketState::Connected => ESTABLISHED,
            _ => return None,
        };
        Some(Row {
            state,
            local: (s.local_ip, s.local_port),
            remote: (s.peer_ip, s.peer_port),
            pid: s.owner,
        })
    }).collect();
    encode(family, class, order, rows)
}

fn sockaddr_size(address: u64) -> u32 {
    if get::<u16>(address) == Some(AF_INET6 as u16) { 28 } else { 16 }
}

pub(crate) fn notification_modes(handle: u64, flags: u8) -> Result<(), u32> {
    if flags & !3 != 0 { return Err(87); }
    let mut table = SOCKETS.lock();
    let socket = table.get_mut(&handle).filter(|s| s.owner == rt::pid()).ok_or(6u32)?;
    let code = bridge::wnio_set_modes(socket.owner, handle, u32::from(flags));
    if code != 0 { return Err(code); }
    socket.modes |= flags;
    drop(table);
    trace_io("notification", handle, 0);
    Ok(())
}

pub(crate) fn describe_local_sockets(out: &mut impl core::fmt::Write) {

    let Some(table) = SOCKETS.try_lock() else {
        let _ = writeln!(out, "win64-local busy");
        return;
    };
    let closing = table.retired.len();
    let _ = writeln!(out, "win64-winsock total={} closing={closing}", table.len());
    for (h, entry) in table.iter().filter(|(_, s)| matches!(
        s.transport, SocketTransport::NativeListener { .. } | SocketTransport::LoopbackTcp { .. }
    )).take(32) {
        let (queued, peer) = match &entry.transport {
            SocketTransport::NativeListener { accepted_loopback, .. } => (accepted_loopback.len(), 0),
            SocketTransport::LoopbackTcp { peer_handle, rx_queue, .. } =>
                (rx_queue.len(), peer_handle.unwrap_or(0)),
            _ => continue,
        };
        let _ = writeln!(out,
            "win64-local pid={} h={h:#x} state={:?} port={} peer={peer:#x} queued={queued} events={:#x}",
            entry.owner, entry.state, entry.local_port, entry.event_select.as_ref().map_or(0, |s| s.mask));
    }
    for (h, entry) in table.iter().filter(|(_, s)| matches!(
        &s.transport,
        SocketTransport::NativeTcp { rx_queue, tx_queue, pending_connect, .. }
            if !rx_queue.is_empty() || !tx_queue.is_empty() || pending_connect.is_some()
    )).take(32) {
        if let SocketTransport::NativeTcp { rx_queue, tx_queue, peer_eof, pending_connect, .. } = &entry.transport {
            let _ = writeln!(out,
                "win64-tcp pid={} h={h:#x} state={:?} peer={}.{}.{}.{}:{} rx={} tx={} eof={} pconn={}",
                entry.owner, entry.state,
                entry.peer_ip[0], entry.peer_ip[1], entry.peer_ip[2], entry.peer_ip[3], entry.peer_port,
                rx_queue.len(), tx_queue.len(), peer_eof, pending_connect.is_some());
        }
    }
    overlapped::describe(&table, out);
    drop(table);
}

fn trace_io(op: &str, handle: u64, error: i32) {
    trace_io_detail(op, handle, error, format_args!(""));
}

fn trace_io_detail(op: &str, handle: u64, error: i32, detail: core::fmt::Arguments<'_>) {
    static COUNT: AtomicU32 = AtomicU32::new(0);
    if crate::browser_guest::wait_tracing::enabled() && COUNT.fetch_add(1, Ordering::Relaxed) < 120 {
        crate::application_runtime::log_line(format_args!(
            "AluminOS: win64-socket pid={} h={handle:#x} op={op} error={error}{detail}", rt::pid()
        ));
    }
}

fn write_sockaddr_out(
    family: i32,
    ip: [u8; 4],
    port: u16,
    out_ptr: u64,
    out_len_ptr: u64,
) -> Result<(), i32> {
    if out_ptr == 0 || out_len_ptr == 0 {
        return Err(WSAEFAULT);
    }
    let cap = get::<i32>(out_len_ptr).ok_or(WSAEFAULT)?;
    if family == AF_INET6 {
        if cap < 28 {
            put(out_len_ptr, 28i32);
            return Err(WSAEFAULT);
        }
        put(out_ptr, ipv4_to_sockaddr_in6(ip, port));
        put(out_len_ptr, 28i32);
    } else {
        if cap < 16 {
            put(out_len_ptr, 16i32);
            return Err(WSAEFAULT);
        }
        put(out_ptr, SockAddrIn::new(ip, port));
        put(out_len_ptr, 16i32);
    }
    Ok(())
}

fn allocate_ephemeral_port(table: &BTreeMap<u64, SocketEntry>, sock_type: i32) -> Result<u16, i32> {
    for _ in 0..16384u32 {
        let raw = NEXT_EPHEMERAL_PORT.fetch_add(1, Ordering::AcqRel);
        let port = EPHEMERAL_PORT_START
            .wrapping_add((raw.wrapping_sub(EPHEMERAL_PORT_START as u32) % 16384) as u16);
        let occupied = table
            .values()
            .any(|s| s.sock_type == sock_type && s.local_port == port);
        if !occupied {
            return Ok(port);
        }
    }
    Err(WSAEADDRINUSE)
}

fn socket_readable_len(entry: &SocketEntry) -> usize {
    match &entry.transport {
        SocketTransport::NativeTcp { rx_queue, .. }
        | SocketTransport::LoopbackTcp { rx_queue, .. } => rx_queue.len(),
        SocketTransport::LoopbackUdp { rx_datagrams }
        | SocketTransport::NativeUdp { rx_datagrams, .. } => {
            rx_datagrams.front().map_or(0, |d| d.2.len())
        }
        SocketTransport::NativeListener { .. } | SocketTransport::Unattached => 0,
    }
}

fn is_socket_readable(entry: &SocketEntry) -> bool {
    match &entry.transport {
        SocketTransport::NativeTcp {
            rx_queue, peer_eof, ..
        }
        | SocketTransport::LoopbackTcp {
            rx_queue, peer_eof, ..
        } => {
            !rx_queue.is_empty()
                || *peer_eof
                || matches!(entry.state, SocketState::Closed | SocketState::Failed(_))
        }
        SocketTransport::LoopbackUdp { rx_datagrams }
        | SocketTransport::NativeUdp { rx_datagrams, .. } => !rx_datagrams.is_empty(),
        SocketTransport::NativeListener {
            accepted_native,
            accepted_loopback,
            ..
        } => !accepted_native.is_empty() || !accepted_loopback.is_empty(),
        SocketTransport::Unattached => false,
    }
}

fn is_socket_writable(table: &SocketTable, socket: u64, entry: &SocketEntry) -> bool {
    if entry.options.shutdown_send || overlapped::writing(table, socket) {
        return false;
    }
    match &entry.transport {
        SocketTransport::NativeTcp {
            tx_queue,
            tx_writable,
            ..
        } => {
            entry.state == SocketState::Connected
                && *tx_writable
                && tx_queue.len() < (entry.options.snd_buf as usize).max(64 * 1024)
        }
        SocketTransport::LoopbackTcp { peer_handle, .. } => {
            entry.state == SocketState::Connected && peer_handle.and_then(|h| table.get(&h))
                .is_some_and(|peer| !peer.options.shutdown_recv
                    && socket_readable_len(peer) < (entry.options.snd_buf as usize).max(64 * 1024))
        }
        SocketTransport::NativeUdp { tx_datagrams, .. } => {
            tx_datagrams.len() < MAX_UDP_QUEUE_LEN
                && !matches!(
                    entry.state,
                    SocketState::Connecting | SocketState::Closed | SocketState::Failed(_)
                )
        }
        SocketTransport::LoopbackUdp { .. } | SocketTransport::Unattached => entry.sock_type == SOCK_DGRAM && !matches!(
            entry.state,
            SocketState::Connecting | SocketState::Closed | SocketState::Failed(_)
        ),
        SocketTransport::NativeListener { .. } => false,
    }
}

fn is_socket_hup(entry: &SocketEntry) -> bool {
    match &entry.transport {
        SocketTransport::NativeTcp { peer_eof, .. }
        | SocketTransport::LoopbackTcp { peer_eof, .. } => {
            *peer_eof || entry.state == SocketState::Closed
        }
        _ => entry.state == SocketState::Closed,
    }
}

fn is_socket_error(entry: &SocketEntry) -> bool {
    matches!(entry.state, SocketState::Failed(_))
}

// ---------------------------------------------------------------------------
// Native DNS resolution helper (callable with Win64 GS active, stack-only return)
// ---------------------------------------------------------------------------

enum DnsInit {
    Immediate(ResolvedBatch),
    Pending { id: u64, deadline: u64 },
}

fn resolve_host_ipv4_batch(host_ptr: u64, is_wide: bool, default_local: bool) -> Result<ResolvedBatch, i32> {
    let init = kernel(|_| {
        let host = if host_ptr == 0 {
            if default_local {
                String::from("AluminOS")
            } else {
                return Err(WSAEFAULT);
            }
        } else {
            let opt = if is_wide { wide(host_ptr) } else { ansi(host_ptr) };
            opt.ok_or(WSAEFAULT)?
        };
        let trimmed = host.trim();
        if trimmed.is_empty() {
            return Err(WSAHOST_NOT_FOUND);
        }
        if let Some(ip) = parse_ipv4(trimmed) {
            let mut batch = ResolvedBatch::empty(AF_INET);
            batch.set_canon(&format_ipv4(ip));
            batch.v4[0] = ip;
            batch.count = 1;
            return Ok(DnsInit::Immediate(batch));
        }
        if trimmed.eq_ignore_ascii_case("localhost")
            || trimmed.eq_ignore_ascii_case("localhost.")
            || trimmed.eq_ignore_ascii_case("aluminos")
        {
            let mut batch = ResolvedBatch::empty(AF_INET);
            let local = trimmed.eq_ignore_ascii_case("aluminos");
            batch.set_canon(if local { "AluminOS" } else { "localhost" });
            batch.v4[0] = if local {
                adapter().map_or([127, 0, 0, 1], |a| a.ip)
            } else {
                [127, 0, 0, 1]
            };
            batch.count = 1;
            return Ok(DnsInit::Immediate(batch));
        }
        if !is_network_available() {
            return Err(WSAHOST_NOT_FOUND);
        }
        let id = NEXT_DNS_ID.fetch_add(1, Ordering::AcqRel);
        let server = browser_http::active_dns_server();
        DNS_QUERIES.lock().insert(
            id,
            DnsSlot {
                owner: rt::pid(),
                host: String::from(trimmed),
                dns_server: server,
                query: None,
                cancelled: false,
                result: None,
            },
        );
        wake_network_worker();
        let deadline = rt::now_ns().saturating_add(DNS_TIMEOUT_MS.saturating_mul(1_000_000));
        Ok(DnsInit::Pending { id, deadline })
    })?;

    let (id, deadline) = match init {
        DnsInit::Immediate(batch) => return Ok(batch),
        DnsInit::Pending { id, deadline } => (id, deadline),
    };

    loop {
        enum DnsStep {
            Done(Result<ResolvedBatch, i32>),
            Wait(Option<u64>, u64),
        }
        let step = kernel(|_| {
            let epoch = socket_epoch_in_kernel();
            let mut dns = DNS_QUERIES.lock();
            if let Some(slot) = dns.get_mut(&id) {
                if let Some(res) = slot.result.take() {
                    let orig_host = core::mem::take(&mut slot.host);
                    dns.remove(&id);
                    drop(dns);
                    return match res {
                        Ok((aliases, addrs)) if !addrs.is_empty() => {
                            let mut batch = ResolvedBatch::empty(AF_INET);
                            let canon = aliases.last().map(String::as_str).unwrap_or(&orig_host);
                            batch.set_canon(canon);
                            let count = addrs.len().min(MAX_RESOLVED_ADDRS);
                            for (i, &ip) in addrs.iter().take(count).enumerate() {
                                batch.v4[i] = ip;
                            }
                            batch.count = count;
                            DnsStep::Done(Ok(batch))
                        }
                        Ok(_) => DnsStep::Done(Err(WSAHOST_NOT_FOUND)),
                        Err(code) => DnsStep::Done(Err(code)),
                    };
                }
            } else {
                return DnsStep::Done(Err(WSAHOST_NOT_FOUND));
            }
            let now = rt::now_ns();
            if now >= deadline || browser_http::global().is_some_and(|ch| ch.finished()) {
                if let Some(slot) = dns.get_mut(&id) {
                    slot.cancelled = true;
                }
                drop(dns);
                wake_network_worker();
                return DnsStep::Done(Err(WSATRY_AGAIN));
            }
            DnsStep::Wait(epoch, deadline.saturating_sub(now))
        });
        match step {
            DnsStep::Done(res) => return res,
            DnsStep::Wait(epoch, rem) => wait_for_socket_activity(epoch, rem),
        }
    }
}

// ---------------------------------------------------------------------------
// Internal core TCP/UDP send & recv (all Rust heap work runs inside `kernel`)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
enum SendSource {
    Flat { ptr: u64, len: usize },
    WsaBufs { ptr: u64, count: u32 },
}

fn read_send_payload_in_kernel(src: SendSource) -> Result<Vec<u8>, i32> {
    match src {
        SendSource::Flat { ptr, len } => {
            if len > MAX_IO_CHUNK_BYTES {
                return Err(WSAEMSGSIZE);
            }
            if len > 0 && (ptr < 0x10000 || ptr.checked_add(len as u64).is_none()) {
                return Err(WSAEFAULT);
            }
            let mut bytes = Vec::new();
            bytes.try_reserve_exact(len).map_err(|_| 10055)?;
            bytes.resize(len, 0);
            if len > 0 && !read_bytes(ptr, &mut bytes) {
                return Err(WSAEFAULT);
            }
            Ok(bytes)
        }
        SendSource::WsaBufs { ptr, count } => {
            if count == 0 {
                return Ok(Vec::new());
            }
            if ptr == 0 {
                return Err(WSAEFAULT);
            }
            if count > 1024 || ptr.checked_add(u64::from(count) * 16).is_none() {
                return Err(WSAEINVAL);
            }
            let mut slices = Vec::new();
            slices.try_reserve_exact(count as usize).map_err(|_| 10055)?;
            let mut total = 0usize;
            for i in 0..count {
                let wb = get::<WsaBuf>(ptr.wrapping_add(u64::from(i) * 16)).ok_or(WSAEFAULT)?;
                let len = wb.len as usize;
                if len > 0 && (wb.buf < 0x10000 || wb.buf.checked_add(len as u64).is_none()) {
                    return Err(WSAEFAULT);
                }
                total = total.saturating_add(len);
                if total > MAX_IO_CHUNK_BYTES {
                    return Err(WSAEMSGSIZE);
                }
                slices.push((wb.buf, len));
            }
            let mut flat = Vec::new();
            flat.try_reserve_exact(total).map_err(|_| 10055)?;
            flat.resize(total, 0);
            let mut offset = 0usize;
            for (bptr, len) in slices {
                if len > 0 && !read_bytes(bptr, &mut flat[offset..offset + len]) {
                    return Err(WSAEFAULT);
                }
                offset += len;
            }
            Ok(flat)
        }
    }
}

fn validate_option(entry: &SocketEntry, level: i32) -> Result<(), i32> {
    use aluminos_win64::winsock::{IPPROTO_IP, IPPROTO_IPV6, WSAENOPROTOOPT};
    match level {
        IPPROTO_IPV6 if entry.family != AF_INET6 => Err(WSAENOPROTOOPT),
        IPPROTO_IP if entry.family == AF_INET6 && entry.options.ipv6_v6only => Err(WSAENOPROTOOPT),
        IPPROTO_TCP if entry.sock_type != SOCK_STREAM => Err(WSAENOPROTOOPT),
        _ => Ok(()),
    }
}

fn send_destination(sock: u64, addr: u64, len: i32) -> Result<ip::Destination, i32> {
    kernel(|_| {
        let table = SOCKETS.lock();
        read_sockaddr_ipv4(table.get(&sock).filter(|s| s.owner == rt::pid()).ok_or(WSAENOTSOCK)?, addr, len)
    })
}

// The same staging operation drives blocking send, WSASend and the initial
// ConnectEx payload. Report the pre-copy depth and window to DerpL unchanged.
struct Staged {
    bytes: u32,
    queued: u32,
    window: u32,
    network: bool,
}

fn stage_send(table: &mut Entries, socket: u64, payload: &mut Vec<u8>, offset: u32,
    dest: Option<ip::Destination>) -> Result<Option<Staged>, i32>
{
    let entry = table.get(&socket).ok_or(WSAENOTSOCK)?;
    if entry.options.shutdown_send { return Err(WSAESHUTDOWN); }
    match entry.state {
        SocketState::Failed(code) => return Err(code),
        SocketState::Closed => return Err(WSAECONNRESET),
        SocketState::Connecting => return Ok(None),
        _ => {}
    }
    let total = payload.len() as u32;
    if entry.sock_type == SOCK_DGRAM {
        if payload.len() > MAX_UDP_DATAGRAM_BYTES { return Err(WSAEMSGSIZE); }
        let (ip, port, v4) = match dest {
            Some(d) => (d.ip, d.port, d.is_v4),
            None if entry.state == SocketState::Connected => (entry.peer_ip, entry.peer_port, entry.peer_is_v4),
            None => return Err(WSAEDESTADDRREQ),
        };
        if port == 0 { return Err(WSAEADDRNOTAVAIL); }
        let network = !is_loopback_or_any(ip);
        if network && !is_network_available() { return Err(WSAENETUNREACH); }
        let src = if !network && entry.local_port == 0 {
            allocate_ephemeral_port(table, SOCK_DGRAM)?
        } else { entry.local_port };
        let entry = table.get_mut(&socket).ok_or(WSAENOTSOCK)?;
        if entry.state == SocketState::Unbound {
            change(entry.owner, socket, &mut entry.state, SocketState::Bound)?;
        }
        if network {
            if let SocketTransport::LoopbackUdp { rx_datagrams } = &mut entry.transport {
                entry.transport = SocketTransport::NativeUdp {
                    handle: None, local_port: src, tx_datagrams: VecDeque::new(),
                    rx_datagrams: core::mem::take(rx_datagrams),
                };
                if entry.local_ip == [0; 4] { entry.local_ip = cached_local_ipv4(); }
            }
            let SocketTransport::NativeUdp { tx_datagrams, .. } = &mut entry.transport else {
                return Err(WSAEOPNOTSUPP);
            };
            if tx_datagrams.len() >= MAX_UDP_QUEUE_LEN { return Ok(None); }
            tx_datagrams.push_back((ip, port, core::mem::take(payload)));
        } else {
            if entry.local_port == 0 {
                entry.local_port = src;
                entry.local_ip = [127, 0, 0, 1];
            }
            if let Some(receiver) = table.values_mut().find(|s| {
                s.sock_type == SOCK_DGRAM && ip::accepts(s.family, s.options.ipv6_v6only, v4)
                    && s.local_port == port
                    && (s.state != SocketState::Connected
                        || (s.peer_ip == [127, 0, 0, 1] && s.peer_port == src))
                    && (s.local_ip == [0; 4] || s.local_ip == [127, 0, 0, 1] || s.local_ip == ip)
            }) && let SocketTransport::LoopbackUdp { rx_datagrams }
                | SocketTransport::NativeUdp { rx_datagrams, .. } = &mut receiver.transport
                && rx_datagrams.len() < MAX_UDP_QUEUE_LEN
            {
                rx_datagrams.push_back(([127, 0, 0, 1], src, core::mem::take(payload)));
            }
        }
        // Datagrams are staged atomically, never split across calls.
        return Ok(Some(Staged { bytes: total, queued: 0, window: total, network }));
    }
    if entry.state != SocketState::Connected { return Err(WSAENOTCONN); }
    let window = (entry.options.snd_buf as u32).max(64 * 1024);
    let (queue, network) = match entry.transport {
        SocketTransport::LoopbackTcp { peer_handle, .. } => {
            let peer = table.get_mut(&peer_handle.ok_or(WSAECONNRESET)?).ok_or(WSAECONNRESET)?;
            if peer.options.shutdown_recv { return Err(WSAECONNRESET); }
            let SocketTransport::LoopbackTcp { rx_queue, .. } = &mut peer.transport else {
                return Err(WSAECONNRESET);
            };
            (rx_queue, false)
        }
        SocketTransport::NativeTcp { .. } => {
            let entry = table.get_mut(&socket).ok_or(WSAENOTSOCK)?;
            let SocketTransport::NativeTcp { tx_queue, .. } = &mut entry.transport else {
                return Err(WSAENOTCONN);
            };
            (tx_queue, true)
        }
        _ => return Err(WSAENOTCONN),
    };
    let queued = u32::try_from(queue.len()).map_err(|_| 10055)?;
    let next = bridge::wnio_send_cursor(offset, total, queued, window).ok_or(WSAEINVAL)?;
    if offset == next && offset < total { return Ok(None); }
    queue.try_reserve((next - offset) as usize).map_err(|_| 10055)?;
    queue.extend(&payload[offset as usize..next as usize]);
    Ok(Some(Staged { bytes: next - offset, queued, window, network }))
}

fn send_core(
    sock: u64,
    src: SendSource,
    to_addr: Option<ip::Destination>,
) -> Result<i32, i32> {
    let start_deadline = kernel(|_| {
        let table = SOCKETS.lock();
        let entry = table.get(&sock).filter(|s| s.owner == rt::pid()).ok_or(WSAENOTSOCK)?;
        let timeout_ms = entry.options.send_timeout_ms;
        let deadline = if timeout_ms > 0 {
            Some(rt::now_ns().saturating_add(u64::from(timeout_ms).saturating_mul(1_000_000)))
        } else {
            None
        };
        Ok::<_, i32>(deadline)
    })?;

    loop {
        enum SendStep {
            Done(i32),
            Wait(Option<u64>, u64),
            Err(i32),
        }
        let step = kernel(|_| {
            let epoch = socket_epoch_in_kernel();
            let mut payload = match read_send_payload_in_kernel(src) {
                Ok(p) => p,
                Err(code) => return SendStep::Err(code),
            };
            let mut table = SOCKETS.lock();
            let Some(entry) = table.get(&sock).filter(|s| s.owner == rt::pid()) else {
                return SendStep::Err(WSAENOTSOCK);
            };
            let non_blocking = entry.options.non_blocking;
            if !overlapped::writing(&table, sock) {
                match stage_send(&mut table, sock, &mut payload, 0, to_addr) {
                    Err(e) => return SendStep::Err(e),
                    Ok(Some(staged)) => {
                        drop(table);
                        if staged.network { wake_network_worker(); } else { notify_sockets(); }
                        return SendStep::Done(staged.bytes as i32);
                    }
                    Ok(None) => {}
                }
            }
            if non_blocking { return SendStep::Err(WSAEWOULDBLOCK); }
            let remaining = start_deadline.map_or(10_000_000, |dl| dl.saturating_sub(rt::now_ns()));
            if remaining == 0 { return SendStep::Err(WSAETIMEDOUT); }
            SendStep::Wait(epoch, remaining)
        });

        match step {
            SendStep::Done(n) => return Ok(n),
            SendStep::Err(code) => {
                if code == WSAEWOULDBLOCK {
                    kernel(|_| events::rearm(sock, FD_WRITE));
                }
                return Err(code);
            }
            SendStep::Wait(epoch, rem) => wait_for_socket_activity(epoch, rem),
        }
    }
}

#[derive(Clone, Copy)]
enum RecvSink {
    Flat { ptr: u64, cap: usize },
    WsaBufs { ptr: u64, count: u32 },
}

fn write_recv_sink_in_kernel(sink: RecvSink, offset: usize, bytes: &[u8]) -> Result<usize, i32> {
    if bytes.is_empty() {
        return Ok(0);
    }
    match sink {
        RecvSink::Flat { ptr, cap } => {
            if ptr == 0 {
                return Err(WSAEFAULT);
            }
            let avail = cap.saturating_sub(offset);
            let n = bytes.len().min(avail);
            if n > 0 && !copy(ptr.wrapping_add(offset as u64), &bytes[..n]) {
                return Err(WSAEFAULT);
            }
            Ok(n)
        }
        RecvSink::WsaBufs { ptr, count } => {
            let mut skip = offset;
            let mut written = 0usize;
            for i in 0..count {
                if written >= bytes.len() {
                    break;
                }
                let wb = get::<WsaBuf>(ptr.wrapping_add(u64::from(i) * 16)).ok_or(WSAEFAULT)?;
                let len = wb.len as usize;
                if skip >= len {
                    skip -= len;
                    continue;
                }
                if wb.buf == 0 {
                    return Err(WSAEFAULT);
                }
                let space = len - skip;
                let take = (bytes.len() - written).min(space);
                if take > 0
                    && !copy(
                        wb.buf.wrapping_add(skip as u64),
                        &bytes[written..written + take],
                    )
                {
                    return Err(WSAEFAULT);
                }
                written += take;
                skip = 0;
            }
            Ok(written)
        }
    }
}

fn sink_capacity_in_kernel(sink: RecvSink) -> Result<usize, i32> {
    match sink {
        RecvSink::Flat { ptr, cap } => {
            if cap > 0 && ptr == 0 {
                return Err(WSAEFAULT);
            }
            Ok(cap.min(MAX_IO_CHUNK_BYTES))
        }
        RecvSink::WsaBufs { ptr, count } => {
            if count == 0 {
                return Ok(0);
            }
            if ptr == 0 {
                return Err(WSAEFAULT);
            }
            let mut total = 0usize;
            for i in 0..count {
                let wb = get::<WsaBuf>(ptr.wrapping_add(u64::from(i) * 16)).ok_or(WSAEFAULT)?;
                let len = wb.len as usize;
                if len > 0 && (wb.buf < 0x10000 || wb.buf.checked_add(len as u64).is_none()) {
                    return Err(WSAEFAULT);
                }
                total = total.saturating_add(len).min(MAX_IO_CHUNK_BYTES);
            }
            Ok(total)
        }
    }
}

fn recv_core(
    sock: u64,
    sink: RecvSink,
    flags: i32,
    want_from: bool,
) -> Result<(usize, Option<(i32, [u8; 4], u16)>), i32> {
    let result = recv_inner(sock, sink, flags, want_from);
    kernel(|_| events::rearm(sock, FD_READ));
    result
}

fn recv_inner(
    sock: u64,
    sink: RecvSink,
    flags: i32,
    want_from: bool,
) -> Result<(usize, Option<(i32, [u8; 4], u16)>), i32> {
    let peek = (flags & MSG_PEEK) != 0;
    let wait_all = (flags & MSG_WAITALL) != 0 && !peek;

    let (limit, deadline, sock_type, non_blocking) = kernel(|_| {
        let cap = sink_capacity_in_kernel(sink)?;
        let table = SOCKETS.lock();
        let entry = table.get(&sock).filter(|s| s.owner == rt::pid()).ok_or(WSAENOTSOCK)?;
        if entry.options.shutdown_recv {
            return Err(WSAESHUTDOWN);
        }
        let timeout_ms = entry.options.recv_timeout_ms;
        let dl = if timeout_ms > 0 {
            Some(rt::now_ns().saturating_add(u64::from(timeout_ms).saturating_mul(1_000_000)))
        } else {
            None
        };
        Ok::<_, i32>((cap, dl, entry.sock_type, entry.options.non_blocking))
    })?;

    let mut total_written = 0usize;
    loop {
        enum RecvStep {
            Got(usize, Option<(i32, [u8; 4], u16)>, bool),
            Wait(Option<u64>, u64),
            Err(i32),
        }
        let need = limit.saturating_sub(total_written);
        let step = kernel(|_| {
            let epoch = socket_epoch_in_kernel();
            let mut table = SOCKETS.lock();
            let Some(entry) = table.get_mut(&sock).filter(|s| s.owner == rt::pid()) else {
                return RecvStep::Err(WSAENOTSOCK);
            };
            let family = entry.family;

            if sock_type == SOCK_DGRAM {
                if !matches!(
                    entry.transport,
                    SocketTransport::LoopbackUdp { .. }
                        | SocketTransport::NativeUdp { .. }
                        | SocketTransport::Unattached
                ) {
                    return RecvStep::Err(WSAEOPNOTSUPP);
                }
                if let SocketState::Failed(err) = entry.state {
                    return RecvStep::Err(err);
                }
                let mut wake_for_attach = false;
                if matches!(
                    entry.transport,
                    SocketTransport::LoopbackUdp { .. } | SocketTransport::Unattached
                ) && entry.local_port != 0
                    && entry.local_ip[0] != 127
                    && is_network_available()
                {
                    let existing_rx = match &mut entry.transport {
                        SocketTransport::LoopbackUdp { rx_datagrams } => {
                            core::mem::take(rx_datagrams)
                        }
                        _ => VecDeque::new(),
                    };
                    entry.transport = SocketTransport::NativeUdp {
                        handle: None,
                        local_port: entry.local_port,
                        tx_datagrams: VecDeque::new(),
                        rx_datagrams: existing_rx,
                    };
                    wake_for_attach = true;
                }
                let is_native = matches!(entry.transport, SocketTransport::NativeUdp { .. });
                if let SocketTransport::LoopbackUdp { rx_datagrams }
                | SocketTransport::NativeUdp { rx_datagrams, .. } = &mut entry.transport
                    && let Some((src_ip, src_port, data)) = rx_datagrams.front()
                {
                    let truncated = data.len() > limit;
                    let n = data.len().min(limit);
                    let from = want_from.then_some((family, *src_ip, *src_port));
                    if let Err(code) = write_recv_sink_in_kernel(sink, 0, &data[..n]) {
                        return RecvStep::Err(code);
                    }
                    if !peek {
                        rx_datagrams.pop_front();
                    }
                    if (is_native && !peek) || wake_for_attach {
                        drop(table);
                        wake_network_worker();
                    }
                    if truncated {
                        return RecvStep::Err(WSAEMSGSIZE);
                    }
                    return RecvStep::Got(n, from, true);
                }
                let is_non_blocking = entry.options.non_blocking;
                if wake_for_attach {
                    drop(table);
                    wake_network_worker();
                }
                if is_non_blocking {
                    return RecvStep::Err(WSAEWOULDBLOCK);
                }
                let rem = match deadline {
                    Some(dl) => {
                        let now = rt::now_ns();
                        if now >= dl {
                            return RecvStep::Err(WSAETIMEDOUT);
                        }
                        dl.saturating_sub(now)
                    }
                    None => 10_000_000,
                };
                return RecvStep::Wait(epoch, rem);
            }

            // SOCK_STREAM
            let from = want_from.then_some((family, entry.peer_ip, entry.peer_port));
            match &mut entry.transport {
                SocketTransport::NativeTcp {
                    rx_queue, peer_eof, ..
                } => {
                    if !rx_queue.is_empty() && need > 0 {
                        let take = rx_queue.len().min(need);
                        let (s1, s2) = rx_queue.as_slices();
                        let n1 = s1.len().min(take);
                        let n2 = take - n1;
                        if let Err(code) =
                            write_recv_sink_in_kernel(sink, total_written, &s1[..n1])
                        {
                            return RecvStep::Err(code);
                        }
                        if n2 > 0
                            && let Err(code) = write_recv_sink_in_kernel(
                                sink,
                                total_written + n1,
                                &s2[..n2],
                            )
                        {
                            return RecvStep::Err(code);
                        }
                        if !peek {
                            rx_queue.drain(..take);
                        }
                        let done = !wait_all || non_blocking || take == need || *peer_eof;
                        if !peek {
                            drop(table);
                            wake_network_worker();
                        }
                        return RecvStep::Got(take, from, done);
                    }
                    if *peer_eof || entry.state == SocketState::Closed {
                        return RecvStep::Got(0, from, true);
                    }
                    if let SocketState::Failed(err) = entry.state {
                        return RecvStep::Err(err);
                    }
                    if !matches!(entry.state, SocketState::Connected | SocketState::Connecting) {
                        return RecvStep::Err(WSAENOTCONN);
                    }
                }
                SocketTransport::LoopbackTcp {
                    rx_queue, peer_eof, ..
                } => {
                    if !rx_queue.is_empty() && need > 0 {
                        let take = rx_queue.len().min(need);
                        let chunk: Vec<u8> = if peek {
                            rx_queue.iter().take(take).copied().collect()
                        } else {
                            rx_queue.drain(..take).collect()
                        };
                        let done = !wait_all || non_blocking || take == need || *peer_eof;
                        if let Err(code) = write_recv_sink_in_kernel(sink, total_written, &chunk) {
                            return RecvStep::Err(code);
                        }
                        if !peek {
                            drop(table);
                            notify_sockets();
                        }
                        return RecvStep::Got(take, from, done);
                    }
                    if *peer_eof || entry.state == SocketState::Closed {
                        return RecvStep::Got(0, from, true);
                    }
                    if entry.state != SocketState::Connected {
                        return RecvStep::Err(WSAENOTCONN);
                    }
                }
                _ => return RecvStep::Err(WSAENOTCONN),
            }

            if total_written > 0 && (!wait_all || non_blocking) {
                return RecvStep::Got(0, from, true);
            }
            if entry.options.non_blocking {
                return RecvStep::Err(WSAEWOULDBLOCK);
            }
            let rem = match deadline {
                Some(dl) => {
                    let now = rt::now_ns();
                    if now >= dl {
                        return RecvStep::Err(WSAETIMEDOUT);
                    }
                    dl.saturating_sub(now)
                }
                None => 10_000_000,
            };
            RecvStep::Wait(epoch, rem)
        });

        match step {
            RecvStep::Got(n, from, done) => {
                total_written += n;
                if done || total_written >= limit || limit == 0 {
                    return Ok((total_written, from));
                }
            }
            RecvStep::Err(code) => {
                if total_written > 0 {
                    return Ok((total_written, None));
                }
                return Err(code);
            }
            RecvStep::Wait(epoch, rem) => wait_for_socket_activity(epoch, rem),
        }
    }
}

// ---------------------------------------------------------------------------
// getaddrinfo / GetAddrInfoW shared implementation (Win64 GS active)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
struct AddrInfoParams {
    ai_flags: i32,
    req_family: i32,
    sock_type: i32,
    protocol: i32,
    port: u16,
    needs_dns: bool,
    immediate: ResolvedBatch,
}

fn parse_getaddrinfo_in_kernel(
    node_ptr: u64,
    service_ptr: u64,
    hints_ptr: u64,
    is_wide: bool,
) -> Result<AddrInfoParams, i32> {
    let node_str = if node_ptr != 0 {
        if is_wide { wide(node_ptr) } else { ansi(node_ptr) }
    } else {
        None
    };
    let service_str = if service_ptr != 0 {
        if is_wide {
            wide(service_ptr)
        } else {
            ansi(service_ptr)
        }
    } else {
        None
    };
    if node_str.is_none() && service_str.is_none() {
        return Err(WSAHOST_NOT_FOUND);
    }
    let hints = if hints_ptr != 0 {
        get::<AddrInfoA>(hints_ptr)
    } else {
        None
    };
    let (ai_flags, req_family, req_socktype, req_proto) = match hints {
        Some(h) => (h.ai_flags, h.ai_family, h.ai_socktype, h.ai_protocol),
        None => (0, AF_UNSPEC, 0, 0),
    };
    if !matches!(req_family, AF_UNSPEC | AF_INET | AF_INET6) {
        return Err(WSAEAFNOSUPPORT);
    }
    let (sock_type, protocol) = match (req_socktype, req_proto) {
        (0, 0) => (SOCK_STREAM, IPPROTO_TCP),
        (0 | SOCK_STREAM, IPPROTO_TCP) | (SOCK_STREAM, 0) => (SOCK_STREAM, IPPROTO_TCP),
        (0 | SOCK_DGRAM, IPPROTO_UDP) | (SOCK_DGRAM, 0) => (SOCK_DGRAM, IPPROTO_UDP),
        _ => return Err(WSAESOCKTNOSUPPORT),
    };
    let numeric_serv = (ai_flags & AI_NUMERICSERV) != 0;
    let port = match service_str.as_deref() {
        None | Some("") => 0u16,
        Some(s) => parse_service_port(s, numeric_serv).ok_or(WSATYPE_NOT_FOUND)?,
    };
    let numeric_host = (ai_flags & AI_NUMERICHOST) != 0;
    let passive = (ai_flags & AI_PASSIVE) != 0;

    let mut batch = ResolvedBatch::empty(if req_family == AF_INET6 {
        AF_INET6
    } else {
        AF_INET
    });
    let mut needs_dns = false;

    match node_str.as_deref() {
        None | Some("") => {
            if req_family == AF_INET6 {
                batch.family = AF_INET6;
                batch.v6[0] = if passive {
                    [0u8; 16]
                } else {
                    [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1]
                };
                batch.count = 1;
            } else {
                batch.family = AF_INET;
                batch.v4[0] = if passive { [0, 0, 0, 0] } else { [127, 0, 0, 1] };
                batch.count = 1;
            }
        }
        Some(host) => {
            if let Some(ip4) = parse_ipv4(host) {
                if req_family == AF_INET6 {
                    return Err(WSAHOST_NOT_FOUND);
                }
                batch.family = AF_INET;
                batch.set_canon(&format_ipv4(ip4));
                batch.v4[0] = ip4;
                batch.count = 1;
            } else if let Some(ip6) = parse_ipv6(host) {
                if req_family == AF_INET {
                    return Err(WSAHOST_NOT_FOUND);
                }
                batch.family = AF_INET6;
                batch.set_canon(&format_ipv6(ip6));
                batch.v6[0] = ip6;
                batch.count = 1;
            } else if numeric_host {
                return Err(WSAHOST_NOT_FOUND);
            } else if req_family == AF_INET6 {
                if host.eq_ignore_ascii_case("localhost") {
                    batch.family = AF_INET6;
                    batch.set_canon("localhost");
                    batch.v6[0] = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1];
                    batch.count = 1;
                } else {
                    return Err(WSAHOST_NOT_FOUND);
                }
            } else {
                needs_dns = true;
            }
        }
    }

    Ok(AddrInfoParams {
        ai_flags,
        req_family,
        sock_type,
        protocol,
        port,
        needs_dns,
        immediate: batch,
    })
}

fn getaddrinfo_impl(
    node_ptr: u64,
    service_ptr: u64,
    hints_ptr: u64,
    res_ptr: u64,
    is_wide: bool,
) -> i32 {
    if res_ptr == 0 {
        set_last_error(WSAEFAULT);
        return WSAEFAULT;
    }
    put(res_ptr, 0u64);

    let params = match kernel(|_| parse_getaddrinfo_in_kernel(node_ptr, service_ptr, hints_ptr, is_wide)) {
        Ok(p) => p,
        Err(code) => {
            set_last_error(code);
            return code;
        }
    };

    let batch = if params.needs_dns {
        match resolve_host_ipv4_batch(node_ptr, is_wide, false) {
            Ok(b) => b,
            Err(code) => {
                set_last_error(code);
                return code;
            }
        }
    } else {
        params.immediate
    };

    if batch.count == 0 {
        set_last_error(WSAHOST_NOT_FOUND);
        return WSAHOST_NOT_FOUND;
    }

    let want_canon = (params.ai_flags & AI_CANONNAME) != 0 && batch.canon_len > 0;
    let count = batch.count.min(MAX_RESOLVED_ADDRS);
    let mut node_ptrs = [0u64; MAX_RESOLVED_ADDRS];

    // Allocate contiguous Win64 heap blocks outside `kernel(...)`:
    // [0..48]: AddrInfoA/AddrInfoW, [48..80]: SockAddrIn/SockAddrIn6, [80..]: optional canonname.
    for (idx, slot_ptr) in node_ptrs.iter_mut().take(count).enumerate() {
        let include_canon = idx == 0 && want_canon;
        let canon_bytes = if include_canon {
            if is_wide {
                (batch.canon_len + 1) * 2
            } else {
                batch.canon_len + 1
            }
        } else {
            0
        };
        let ptr = rt::alloc(80 + canon_bytes, true);
        if ptr == 0 {
            for &prev in &node_ptrs[..idx] {
                rt::free(prev);
            }
            set_last_error(WSAEFAULT);
            return WSAEFAULT;
        }
        let sockaddr_ptr = ptr + 48;
        let (family, addrlen) = if batch.family == AF_INET6 {
            put(sockaddr_ptr, SockAddrIn6::new(batch.v6[idx], params.port, 0, 0));
            (AF_INET6, 28u64)
        } else {
            put(sockaddr_ptr, SockAddrIn::new(batch.v4[idx], params.port));
            (AF_INET, 16u64)
        };
        let canon_ptr = if include_canon {
            let dst = ptr + 80;
            let text = batch.canon_str();
            if is_wide {
                write_text(text, dst, (batch.canon_len + 1) as u32);
            } else {
                write_ansi(text, dst, (batch.canon_len + 1) as u32);
            }
            dst
        } else {
            0
        };
        if is_wide {
            put(
                ptr,
                AddrInfoW {
                    ai_flags: params.ai_flags,
                    ai_family: family,
                    ai_socktype: params.sock_type,
                    ai_protocol: params.protocol,
                    ai_addrlen: addrlen,
                    ai_canonname: canon_ptr,
                    ai_addr: sockaddr_ptr,
                    ai_next: 0,
                },
            );
        } else {
            put(
                ptr,
                AddrInfoA {
                    ai_flags: params.ai_flags,
                    ai_family: family,
                    ai_socktype: params.sock_type,
                    ai_protocol: params.protocol,
                    ai_addrlen: addrlen,
                    ai_canonname: canon_ptr,
                    ai_addr: sockaddr_ptr,
                    ai_next: 0,
                },
            );
        }
        *slot_ptr = ptr;
    }

    for i in 0..count.saturating_sub(1) {
        // `ai_next` is at offset 40 in both AddrInfoA and AddrInfoW.
        put(node_ptrs[i] + 40, node_ptrs[i + 1]);
    }
    let head = node_ptrs[0];
    kernel(|_| {
        ADDRINFO_CHAINS
            .lock()
            .insert(head, node_ptrs[..count].to_vec());
    });
    put(res_ptr, head);
    set_last_error(0);
    0
}

fn freeaddrinfo_impl(head: u64) {
    if head == 0 {
        return;
    }
    let (ptrs, count) = kernel(|_| {
        let mut out = [0u64; MAX_RESOLVED_ADDRS];
        let mut n = 0usize;
        if let Some(list) = ADDRINFO_CHAINS.lock().remove(&head) {
            n = list.len().min(MAX_RESOLVED_ADDRS);
            out[..n].copy_from_slice(&list[..n]);
        }
        (out, n)
    });
    for &ptr in &ptrs[..count] {
        rt::free(ptr);
    }
}

fn service_lookup(name: u64, port: Option<u16>, proto: u64) -> u64 {
    let service = kernel(|_| {
        let name = if name == 0 { None } else { Some(ansi(name)?) };
        let protocol = if proto == 0 { None } else { Some(ansi(proto)?) };
        aluminos_win64::winsock::service_entry(name.as_deref(), port, protocol.as_deref())
    });
    let Some((name, port, proto)) = service else {
        set_last_error(aluminos_win64::winsock::WSANO_DATA);
        return 0;
    };
    let tid = rt::tid();
    let block = match kernel(|_| SERVICE_SLOTS.lock().get(&tid).copied()) {
        Some(block) => block,
        None => {
            let block = rt::alloc(64, true);
            if block == 0 {
                set_last_error(WSAEFAULT);
                return 0;
            }
            kernel(|_| { SERVICE_SLOTS.lock().insert(tid, block); });
            block
        }
    };
    // Win64 SERVENT places s_proto before s_port. Keep the alias array terminated.
    put(block, block + 40);
    put(block + 8, block + 32);
    put(block + 16, block + 56);
    put(block + 24, win_htons(port));
    put(block + 32, 0u64);
    write_ansi(name, block + 40, 16);
    write_ansi(proto, block + 56, 8);
    set_last_error(0);
    block
}

fn read_fd_set_fixed(ptr: u64) -> Result<([u64; FD_SETSIZE], usize, bool), i32> {
    if ptr == 0 {
        return Ok(([0; FD_SETSIZE], 0, false));
    }
    let count = get::<u32>(ptr).ok_or(WSAEFAULT)? as usize;
    if count > FD_SETSIZE {
        return Err(WSAEINVAL);
    }
    let mut handles = [0u64; FD_SETSIZE];
    for (i, slot) in handles[..count].iter_mut().enumerate() {
        *slot = get::<u64>(ptr + 8 + (i as u64) * 8).ok_or(WSAEFAULT)?;
    }
    Ok((handles, count, true))
}

// ---------------------------------------------------------------------------
// Exported Win64 Winsock2 API entry points (`ws2_32.dll`)
// ---------------------------------------------------------------------------

win64_fn! {
pub(crate) fn WSAStartup(version_requested: u16, wsa_data_ptr: u64) -> i32 {
    if wsa_data_ptr == 0 {
        return WSAEFAULT;
    }
    let negotiated = match negotiate_wsa_version(version_requested) {
        Ok(v) => v,
        Err(code) => return code,
    };
    let data = WsaData::new(negotiated, b"AluminOS WinSock 2.0", b"Running");
    if !put(wsa_data_ptr, data) {
        return WSAEFAULT;
    }
    WSA_STARTUP_REFS.fetch_add(1, Ordering::AcqRel);
    0
}

pub(crate) fn WSACleanup() -> i32 {
    let _ = WSA_STARTUP_REFS.try_update(Ordering::AcqRel, Ordering::Acquire, |n| {
        Some(n.saturating_sub(1))
    });
    0
}

pub(crate) fn WSAGetLastError() -> i32 {
    get_last_error()
}

pub(crate) fn WSASetLastError(err: i32) {
    set_last_error(err);
}

pub(crate) fn htons(hostshort: u16) -> u16 {
    win_htons(hostshort)
}

pub(crate) fn ntohs(netshort: u16) -> u16 {
    win_ntohs(netshort)
}

pub(crate) fn htonl(hostlong: u32) -> u32 {
    win_htonl(hostlong)
}

pub(crate) fn ntohl(netlong: u32) -> u32 {
    win_ntohl(netlong)
}

pub(crate) fn socket(af: i32, sock_type: i32, protocol: i32) -> u64 {
    if !matches!(af, AF_INET | AF_INET6) {
        return fail_socket(WSAEAFNOSUPPORT);
    }
    if !matches!(sock_type, SOCK_STREAM | SOCK_DGRAM) {
        return fail_socket(WSAESOCKTNOSUPPORT);
    }
    let resolved_proto = match (sock_type, protocol) {
        (SOCK_STREAM, 0 | IPPROTO_TCP) => IPPROTO_TCP,
        (SOCK_DGRAM, 0 | IPPROTO_UDP) => IPPROTO_UDP,
        _ => return fail_socket(WSAEPROTONOSUPPORT),
    };
    let handle = kernel(|_| {
        let mut table = SOCKETS.lock();
        let transport = if sock_type == SOCK_DGRAM {
            SocketTransport::LoopbackUdp {
                rx_datagrams: VecDeque::new(),
            }
        } else {
            SocketTransport::Unattached
        };
        let owner = rt::pid();
        let handle = open_socket(owner, af, sock_type == SOCK_DGRAM)?;
        table.insert(
            handle,
            SocketEntry {
                owner,
                accepted_from: None,
                modes: 0,
                family: af,
                sock_type,
                protocol: resolved_proto,
                state: SocketState::Unbound,
                options: SocketOptions::new(),
                ip_options: ip::Options::default(),
                peer_is_v4: af == AF_INET,
                local_ip: [0; 4],
                local_port: 0,
                peer_ip: [0; 4],
                peer_port: 0,
                event_select: None,
                connecting_failed: false,
                transport,
            },
        );
        Ok::<_, i32>(handle)
    });
    match handle {
        Ok(h) => { set_last_error(0); h }
        Err(code) => fail_socket(code),
    }
}

pub(crate) fn WSASocketA(
    af: i32,
    sock_type: i32,
    protocol: i32,
    _proto_info: u64,
    _group: u32,
    _flags: u32,
) -> u64 {
    socket(af, sock_type, protocol)
}

pub(crate) fn WSASocketW(
    af: i32,
    sock_type: i32,
    protocol: i32,
    _proto_info: u64,
    _group: u32,
    _flags: u32,
) -> u64 {
    socket(af, sock_type, protocol)
}

pub(crate) fn closesocket(sock: u64) -> i32 {
    let result = kernel(|_| {
        let mut table = overlapped::after_initialization();
        let pid = rt::pid();
        if !table.get(&sock).is_some_and(|s| s.owner == pid) { return Err(WSAENOTSOCK); }
        check(bridge::wnio_close_socket(pid, sock))?;
        detach(&mut table, sock, false);
        let wake = !table.retired.is_empty();
        publish_ready(table);
        if wake { wake_network_worker(); }
        Ok(())
    });
    match result {
        Ok(()) => { set_last_error(0); 0 }
        Err(code) => fail_i32(code),
    }
}

pub(crate) fn shutdown(sock: u64, how: i32) -> i32 {
    let res = kernel(|_| {
        let mut table = SOCKETS.lock();
        let entry = table.get_mut(&sock).filter(|s| s.owner == rt::pid()).ok_or(WSAENOTSOCK)?;
        entry.options.apply_shutdown(how)?;
        let mut wake_net = false;
        let mut peer_to_eof = None;
        if how >= SD_SEND {
            match &mut entry.transport {
                SocketTransport::NativeTcp { pending_close, .. } => {
                    *pending_close = true;
                    wake_net = true;
                }
                SocketTransport::LoopbackTcp { peer_handle, .. } => {
                    peer_to_eof = *peer_handle;
                }
                _ => {}
            }
        }
        if let Some(peer_h) = peer_to_eof
            && let Some(peer) = table.get_mut(&peer_h)
            && let SocketTransport::LoopbackTcp { peer_eof, .. } = &mut peer.transport
        {
            *peer_eof = true;
        }
        drop(table);
        if wake_net {
            wake_network_worker();
        }
        notify_sockets();
        Ok::<_, i32>(())
    });
    match res {
        Ok(()) => {
            set_last_error(0);
            0
        }
        Err(code) => fail_i32(code),
    }
}

pub(crate) fn bind(sock: u64, addr: u64, addrlen: i32) -> i32 {
    let res = kernel(|_| {
        let mut table = SOCKETS.lock();
        let entry = table.get(&sock).filter(|s| s.owner == rt::pid()).ok_or(WSAENOTSOCK)?;
        let ip::Destination { ip, port: req_port, .. } = read_sockaddr_ipv4(entry, addr, addrlen)?;
        if entry.state != SocketState::Unbound {
            return Err(WSAEINVAL);
        }
        let sock_type = entry.sock_type;
        let reuse = entry.options.reuse_addr;
        let port = if req_port == 0 {
            allocate_ephemeral_port(&table, sock_type)?
        } else {
            let conflict = !reuse
                && table
                    .values()
                    .any(|s| {
                        s.sock_type == sock_type && s.local_port == req_port
                            && (s.family == entry.family
                                || (ip::accepts(s.family, s.options.ipv6_v6only, true)
                                    && ip::accepts(entry.family, entry.options.ipv6_v6only, true)))
                    });
            if conflict {
                return Err(WSAEADDRINUSE);
            }
            req_port
        };
        let entry = table.get_mut(&sock).filter(|s| s.owner == rt::pid()).ok_or(WSAENOTSOCK)?;
        change(entry.owner, sock, &mut entry.state, SocketState::Bound)?;
        entry.local_ip = ip;
        entry.local_port = port;
        let mut wake_net = false;
        if sock_type == SOCK_DGRAM && ip[0] != 127 && is_network_available()
            && ip::accepts(entry.family, entry.options.ipv6_v6only, true)
        {
            if !matches!(entry.transport, SocketTransport::NativeUdp { .. }) {
                let existing_rx = match &mut entry.transport {
                    SocketTransport::LoopbackUdp { rx_datagrams } => core::mem::take(rx_datagrams),
                    _ => VecDeque::new(),
                };
                entry.transport = SocketTransport::NativeUdp {
                    handle: None,
                    local_port: port,
                    tx_datagrams: VecDeque::new(),
                    rx_datagrams: existing_rx,
                };
                wake_net = true;
            }
        }
        drop(table);
        if wake_net {
            wake_network_worker();
        }
        Ok::<_, i32>(())
    });
    kernel(|_| trace_io("bind", sock, res.as_ref().err().copied().unwrap_or(0)));
    match res {
        Ok(()) => {
            set_last_error(0);
            0
        }
        Err(code) => fail_i32(code),
    }
}

pub(crate) fn listen(sock: u64, backlog: i32) -> i32 {
    let res = kernel(|_| {
        let mut table = SOCKETS.lock();
        let entry = table.get_mut(&sock).filter(|s| s.owner == rt::pid()).ok_or(WSAENOTSOCK)?;
        if entry.sock_type != SOCK_STREAM {
            return Err(WSAEOPNOTSUPP);
        }
        if entry.state != SocketState::Bound && entry.state != SocketState::Listening {
            return Err(WSAEINVAL);
        }
        let capped = backlog.clamp(1, 64) as usize;
        let port = entry.local_port;
        change(entry.owner, sock, &mut entry.state, SocketState::Listening)?;
        if let SocketTransport::NativeListener { backlog, .. } = &mut entry.transport {
            *backlog = capped;
        } else {
            entry.transport = SocketTransport::NativeListener {
                port,
                backlog: capped,
                native_listeners: Vec::new(),
                accepted_native: VecDeque::new(),
                accepted_loopback: VecDeque::new(),
            };
        }
        drop(table);
        wake_network_worker();
        Ok::<_, i32>(())
    });
    kernel(|_| trace_io("listen", sock, res.as_ref().err().copied().unwrap_or(0)));
    match res {
        Ok(()) => {
            set_last_error(0);
            0
        }
        Err(code) => fail_i32(code),
    }
}

pub(crate) fn accept(sock: u64, addr_out: u64, addrlen_out: u64) -> u64 {
    let result = accept_inner(sock, addr_out, addrlen_out);
    kernel(|_| events::rearm(sock, FD_ACCEPT));
    result
}

fn accept_inner(sock: u64, addr_out: u64, addrlen_out: u64) -> u64 {
    let deadline = kernel(|_| {
        let table = SOCKETS.lock();
        let entry = table.get(&sock).filter(|s| s.owner == rt::pid()).ok_or(WSAENOTSOCK)?;
        if entry.state != SocketState::Listening {
            return Err(WSAEINVAL);
        }
        let timeout_ms = entry.options.recv_timeout_ms;
        Ok::<_, i32>(if timeout_ms > 0 {
            Some(rt::now_ns().saturating_add(u64::from(timeout_ms).saturating_mul(1_000_000)))
        } else {
            None
        })
    });
    let deadline = match deadline {
        Ok(dl) => dl,
        Err(code) => return fail_socket(code),
    };

    loop {
        enum AcceptStep {
            Accepted(u64, i32, [u8; 4], u16),
            Wait(Option<u64>, u64),
            Err(i32),
        }
        let step = kernel(|_| {
            let epoch = socket_epoch_in_kernel();
            let mut table = SOCKETS.lock();
            let Some(listener) = table.get_mut(&sock).filter(|s| s.owner == rt::pid()) else {
                return AcceptStep::Err(WSAENOTSOCK);
            };
            if listener.state != SocketState::Listening {
                return AcceptStep::Err(WSAEINVAL);
            }
            let family = listener.family;
            let protocol = listener.protocol;
            let local_ip = listener.local_ip;
            let local_port = listener.local_port;
            let non_blocking = listener.options.non_blocking;
            let tcp_nodelay = listener.options.tcp_nodelay;
            let v6only = listener.options.ipv6_v6only;
            let ip_options = listener.ip_options;

            let mut popped_loopback = None;
            let mut popped_native = None;
            if let SocketTransport::NativeListener {
                accepted_loopback,
                accepted_native,
                ..
            } = &mut listener.transport
            {
                if let Some(h) = accepted_loopback.pop_front() {
                    popped_loopback = Some(h);
                } else if let Some(&native) = accepted_native.front() {
                    let owner = listener.owner;
                    let h = match open_socket(owner, family, false) {
                        Ok(h) => h,
                        Err(code) => return AcceptStep::Err(code),
                    };
                    if let Err(code) = overlapped::accept_native(owner, sock, h, native.0.token) {
                        let _ = bridge::wnio_close_socket(owner, h);
                        return AcceptStep::Err(code);
                    }
                    accepted_native.pop_front();
                    popped_native = Some((h, native));
                }
            }

            if let Some(h) = popped_loopback
                && let Some(accepted) = table.get_mut(&h)
            {
                accepted.options.non_blocking = non_blocking;
                accepted.options.tcp_nodelay = tcp_nodelay;
                return AcceptStep::Accepted(h, accepted.family, accepted.peer_ip, accepted.peer_port);
            }
            if let Some((new_handle, (conn, peer_ip, peer_port))) = popped_native {
                let resolved_local = if local_ip == [0; 4] {
                    cached_local_ipv4()
                } else {
                    local_ip
                };
                let mut accepted_opts = SocketOptions::new();
                accepted_opts.ipv6_v6only = v6only;
                accepted_opts.non_blocking = non_blocking;
                accepted_opts.tcp_nodelay = tcp_nodelay;
                table.insert(
                    new_handle,
                    SocketEntry {
                        owner: rt::pid(),
                        accepted_from: Some(sock),
                        modes: 0,
                        family,
                        sock_type: SOCK_STREAM,
                        protocol,
                        state: SocketState::Connected,
                        options: accepted_opts,
                        ip_options,
                        peer_is_v4: true,
                        local_ip: resolved_local,
                        local_port,
                        peer_ip,
                        peer_port,
                        event_select: None,
                        connecting_failed: false,
                        transport: SocketTransport::NativeTcp {
                            conn: Some(conn),
                            pending_connect: None,
                            pending_close: false,
                            tx_queue: VecDeque::new(),
                            tx_writable: true,
                            rx_queue: VecDeque::new(),
                            peer_eof: false,
                        },
                    },
                );
                return AcceptStep::Accepted(new_handle, family, peer_ip, peer_port);
            }

            if non_blocking {
                return AcceptStep::Err(WSAEWOULDBLOCK);
            }
            let rem = match deadline {
                Some(dl) => {
                    let now = rt::now_ns();
                    if now >= dl {
                        return AcceptStep::Err(WSAETIMEDOUT);
                    }
                    dl.saturating_sub(now)
                }
                None => 10_000_000,
            };
            AcceptStep::Wait(epoch, rem)
        });

        match step {
            AcceptStep::Accepted(new_h, family, peer_ip, peer_port) => {
                if addr_out != 0 && addrlen_out != 0 {
                    let _ = write_sockaddr_out(family, peer_ip, peer_port, addr_out, addrlen_out);
                }
                set_last_error(0);
                return new_h;
            }
            AcceptStep::Err(code) => return fail_socket(code),
            AcceptStep::Wait(epoch, rem) => wait_for_socket_activity(epoch, rem),
        }
    }
}

pub(crate) fn connect(sock: u64, addr: u64, addrlen: i32) -> i32 {
    connect_inner(sock, addr, addrlen)
}
}

// ConnectEx has already atomically admitted the request and entered Connecting.
fn start_stream(table: &mut Entries, sock: u64, dst: ip::Destination, admitted: bool) -> Result<bool, i32> {
    let (dst_ip, dst_port) = (dst.ip, dst.port);
    if dst_port == 0 { return Err(WSAEADDRNOTAVAIL); }
    let protocol = table.get(&sock).filter(|s| s.owner == rt::pid()).ok_or(WSAENOTSOCK)?.protocol;
    // Loopback TCP can connect distinct Win64 processes.
    let local = is_loopback_or_any(dst_ip);
    if local {
        let target_ip = if dst_ip == [0; 4] {
            [127, 0, 0, 1]
        } else {
            dst_ip
        };
        let listener_handle = table
            .iter()
            .find(|(_, s)| {
                s.sock_type == SOCK_STREAM
                    && s.state == SocketState::Listening
                    && ip::accepts(s.family, s.options.ipv6_v6only, dst.is_v4)
                    && s.local_port == dst_port
                    && (s.local_ip == [0; 4]
                        || s.local_ip == [127, 0, 0, 1]
                        || s.local_ip == target_ip)
            })
            .map(|(&h, _)| h);
        let Some(listener_h) = listener_handle else {
            return Err(WSAECONNREFUSED);
        };
        let client_port = {
            let c = table.get(&sock).filter(|s| s.owner == rt::pid()).ok_or(WSAENOTSOCK)?;
            if c.local_port != 0 {
                c.local_port
            } else {
                match allocate_ephemeral_port(table, SOCK_STREAM) {
                    Ok(p) => p,
                    Err(e) => return Err(e),
                }
            }
        };
        let listener = &table[&listener_h];
        let SocketTransport::NativeListener { accepted_loopback, accepted_native, backlog, .. } = &listener.transport else {
            return Err(WSAECONNREFUSED);
        };
        if accepted_loopback.len() + accepted_native.len() >= *backlog {
            return Err(WSAECONNREFUSED);
        }
        let listener_owner = listener.owner;
        let listener_family = listener.family;
        let ip_options = listener.ip_options;
        let mut server_opts = SocketOptions::new();
        server_opts.ipv6_v6only = listener.options.ipv6_v6only;
        server_opts.non_blocking = listener.options.non_blocking;
        server_opts.tcp_nodelay = listener.options.tcp_nodelay;
        let server_h = open_socket(listener_owner, listener_family, false)?;
        let mut state = SocketState::Unbound;
        let admitted = change(listener_owner, server_h, &mut state, SocketState::Connecting)
            .and_then(|_| change(listener_owner, server_h, &mut state, SocketState::Connected))
            .and_then(|_| {
                let client = table.get_mut(&sock).filter(|s| s.owner == rt::pid()).ok_or(WSAENOTSOCK)?;
                if !admitted {
                    change(client.owner, sock, &mut client.state, SocketState::Connecting)?;
                }
                change(client.owner, sock, &mut client.state, SocketState::Connected)
            });
        if let Err(code) = admitted {
            let _ = bridge::wnio_close_socket(listener_owner, server_h);
            return Err(code);
        }
        table.insert(
            server_h,
            SocketEntry {
                owner: listener_owner,
                accepted_from: Some(listener_h),
                modes: 0,
                family: listener_family,
                sock_type: SOCK_STREAM,
                protocol,
                state,
                options: server_opts,
                ip_options,
                peer_is_v4: dst.is_v4,
                local_ip: [127, 0, 0, 1],
                local_port: dst_port,
                peer_ip: [127, 0, 0, 1],
                peer_port: client_port,
                event_select: None,
                connecting_failed: false,
                transport: SocketTransport::LoopbackTcp {
                    peer_handle: Some(sock),
                    rx_queue: VecDeque::new(),
                    peer_eof: false,
                },
            },
        );
        if let Some(listener) = table.get_mut(&listener_h)
            && let SocketTransport::NativeListener {
                accepted_loopback, ..
            } = &mut listener.transport
        {
            accepted_loopback.push_back(server_h);
        }
        let client = table.get_mut(&sock).filter(|s| s.owner == rt::pid()).ok_or(WSAENOTSOCK)?;
        client.local_ip = [127, 0, 0, 1];
        client.local_port = client_port;
        client.peer_ip = target_ip;
        client.peer_port = dst_port;
        client.transport = SocketTransport::LoopbackTcp {
            peer_handle: Some(server_h),
            rx_queue: VecDeque::new(),
            peer_eof: false,
        };
        return Ok(true);
    }

    // External IPv4 TCP connection over AluminOS `aluminos_network::Network`.
    if !is_network_available() {
        return Err(WSAENETUNREACH);
    }
    let client = table.get_mut(&sock).filter(|s| s.owner == rt::pid()).ok_or(WSAENOTSOCK)?;
    if !admitted {
        change(client.owner, sock, &mut client.state, SocketState::Connecting)?;
    }
    client.peer_ip = dst_ip;
    client.peer_port = dst_port;
    if client.local_ip == [0; 4] {
        client.local_ip = cached_local_ipv4();
    }
    client.connecting_failed = false;
    client.transport = SocketTransport::NativeTcp {
        conn: None,
        pending_connect: Some(Endpoint {
            address: dst_ip,
            port: dst_port,
        }),
        pending_close: false,
        tx_queue: VecDeque::new(),
        tx_writable: false,
        rx_queue: VecDeque::new(),
        peer_eof: false,
    };
    Ok(false)
}

fn connect_inner(sock: u64, addr: u64, addrlen: i32) -> i32 {
    enum ConnectInit {
        Done,
        NonBlockingPending,
        WaitNative(u64),
        Err(i32),
    }
    let mut local = false;
    let init = kernel(|_| {
        let mut table = SOCKETS.lock();
        let Some(entry) = table.get(&sock).filter(|s| s.owner == rt::pid()) else {
            return ConnectInit::Err(WSAENOTSOCK);
        };
        let dst = match read_sockaddr_ipv4(entry, addr, addrlen) {
            Ok(v) => v,
            Err(code) => return ConnectInit::Err(code),
        };
        let (dst_ip, dst_port) = (dst.ip, dst.port);
        if dst_port == 0 {
            return ConnectInit::Err(WSAEADDRNOTAVAIL);
        }
        let sock_type = entry.sock_type;
        let non_blocking = entry.options.non_blocking;
        let timeout_ms = if entry.options.send_timeout_ms > 0 {
            u64::from(entry.options.send_timeout_ms)
        } else {
            DEFAULT_CONNECT_TIMEOUT_MS
        };

        if sock_type == SOCK_DGRAM {
            let mut wake_net = false;
            if !is_loopback_or_any(dst_ip) {
                if !is_network_available() {
                    return ConnectInit::Err(WSAENETUNREACH);
                }
                let entry = table.get_mut(&sock).unwrap();
                if let Err(code) = change(entry.owner, sock, &mut entry.state, SocketState::Connected) {
                    return ConnectInit::Err(code);
                }
                entry.peer_is_v4 = dst.is_v4;
                entry.peer_ip = dst_ip;
                entry.peer_port = dst_port;
                if entry.local_ip == [0; 4] {
                    entry.local_ip = cached_local_ipv4();
                }
                if !matches!(entry.transport, SocketTransport::NativeUdp { .. }) {
                    let existing_rx = match &mut entry.transport {
                        SocketTransport::LoopbackUdp { rx_datagrams } => {
                            core::mem::take(rx_datagrams)
                        }
                        _ => VecDeque::new(),
                    };
                    entry.transport = SocketTransport::NativeUdp {
                        handle: None,
                        local_port: entry.local_port,
                        tx_datagrams: VecDeque::new(),
                        rx_datagrams: existing_rx,
                    };
                    wake_net = true;
                }
            } else {
                let entry = table.get_mut(&sock).unwrap();
                if let Err(code) = change(entry.owner, sock, &mut entry.state, SocketState::Connected) {
                    return ConnectInit::Err(code);
                }
                entry.peer_is_v4 = dst.is_v4;
                entry.peer_ip = dst_ip;
                entry.peer_port = dst_port;
            }
            publish_ready(table);
            if wake_net { wake_network_worker(); }
            return ConnectInit::Done;
        }

        // SOCK_STREAM
        match entry.state {
            SocketState::Connected => return ConnectInit::Err(WSAEISCONN),
            SocketState::Connecting => return ConnectInit::Err(WSAEALREADY),
            SocketState::Listening | SocketState::Closed => return ConnectInit::Err(WSAEINVAL),
            SocketState::Failed(code) => return ConnectInit::Err(code),
            _ => {}
        }

        local = match start_stream(&mut table, sock, dst, false) {
            Ok(local) => local,
            Err(code) => return ConnectInit::Err(code),
        };
        if local {
            publish_ready(table);
            return ConnectInit::Done;
        }
        drop(table);
        wake_network_worker();
        if non_blocking {
            ConnectInit::NonBlockingPending
        } else {
            let deadline = rt::now_ns().saturating_add(timeout_ms.saturating_mul(1_000_000));
            ConnectInit::WaitNative(deadline)
        }
    });

    kernel(|_| {
        let op = if local {
            "connect-local"
        } else {
            "connect"
        };
        trace_io(op, sock, match init {
            ConnectInit::Err(code) => code,
            ConnectInit::NonBlockingPending => WSAEWOULDBLOCK,
            _ => 0,
        });
    });
    match init {
        ConnectInit::Done => {
            set_last_error(0);
            0
        }
        ConnectInit::NonBlockingPending => fail_i32(WSAEWOULDBLOCK),
        ConnectInit::Err(code) => fail_i32(code),
        ConnectInit::WaitNative(deadline) => loop {
            enum ConnectWait {
                Connected,
                Failed(i32),
                Wait(Option<u64>, u64),
            }
            let step = kernel(|_| {
                let epoch = socket_epoch_in_kernel();
                let mut table = SOCKETS.lock();
                let Some(entry) = table.get_mut(&sock).filter(|s| s.owner == rt::pid()) else {
                    return ConnectWait::Failed(WSAENOTSOCK);
                };
                match entry.state {
                    SocketState::Connected => ConnectWait::Connected,
                    SocketState::Failed(err) => ConnectWait::Failed(err),
                    SocketState::Closed => ConnectWait::Failed(WSAECONNREFUSED),
                    SocketState::Connecting => {
                        let now = rt::now_ns();
                        if now >= deadline {
                            if let Err(code) = change(entry.owner, sock, &mut entry.state, SocketState::Failed(WSAETIMEDOUT)) {
                                return ConnectWait::Failed(code);
                            }
                            entry.connecting_failed = true;
                            entry.options.set_last_error(WSAETIMEDOUT);
                            if let SocketTransport::NativeTcp { conn, pending_connect, .. } = &mut entry.transport {
                                *pending_connect = None;
                                if let Some(c) = conn.take() {
                                    table.retired.insert(c.token, Retired::tcp(c.id, VecDeque::new()));
                                }
                            }
                            publish_ready(table);
                            wake_network_worker();
                            return ConnectWait::Failed(WSAETIMEDOUT);
                        }
                        ConnectWait::Wait(epoch, deadline.saturating_sub(now))
                    }
                    _ => ConnectWait::Failed(WSAECONNREFUSED),
                }
            });
            match step {
                ConnectWait::Connected => {
                    set_last_error(0);
                    return 0;
                }
                ConnectWait::Failed(code) => return fail_i32(code),
                ConnectWait::Wait(epoch, rem) => wait_for_socket_activity(epoch, rem),
            }
        },
    }
}

win64_fn! {
pub(crate) fn send(sock: u64, buf: u64, len: i32, _flags: i32) -> i32 {
    if len < 0 {
        return fail_i32(WSAEINVAL);
    }
    if len > 0 && buf == 0 {
        return fail_i32(WSAEFAULT);
    }
    match send_core(
        sock,
        SendSource::Flat {
            ptr: buf,
            len: len as usize,
        },
        None,
    ) {
        Ok(n) => {
            set_last_error(0);
            n
        }
        Err(code) => fail_i32(code),
    }
}

pub(crate) fn sendto(
    sock: u64,
    buf: u64,
    len: i32,
    flags: i32,
    to: u64,
    tolen: i32,
) -> i32 {
    if to == 0 {
        return send(sock, buf, len, flags);
    }
    if len < 0 {
        return fail_i32(WSAEINVAL);
    }
    if len > 0 && buf == 0 {
        return fail_i32(WSAEFAULT);
    }
    let dest = match send_destination(sock, to, tolen) {
        Ok(dst) => dst,
        Err(code) => return fail_i32(code),
    };
    match send_core(
        sock,
        SendSource::Flat {
            ptr: buf,
            len: len as usize,
        },
        Some(dest),
    ) {
        Ok(n) => {
            set_last_error(0);
            n
        }
        Err(code) => fail_i32(code),
    }
}

pub(crate) fn recv(sock: u64, buf: u64, len: i32, flags: i32) -> i32 {
    if len < 0 {
        return fail_i32(WSAEINVAL);
    }
    if len > 0 && buf == 0 {
        return fail_i32(WSAEFAULT);
    }
    match recv_core(
        sock,
        RecvSink::Flat {
            ptr: buf,
            cap: len as usize,
        },
        flags,
        false,
    ) {
        Ok((n, _)) => {
            set_last_error(0);
            n as i32
        }
        Err(code) => fail_i32(code),
    }
}

pub(crate) fn recvfrom(
    sock: u64,
    buf: u64,
    len: i32,
    flags: i32,
    from: u64,
    fromlen: u64,
) -> i32 {
    if len < 0 {
        return fail_i32(WSAEINVAL);
    }
    if len > 0 && buf == 0 {
        return fail_i32(WSAEFAULT);
    }
    let want_from = from != 0 && fromlen != 0;
    match recv_core(
        sock,
        RecvSink::Flat {
            ptr: buf,
            cap: len as usize,
        },
        flags,
        want_from,
    ) {
        Ok((n, sender)) => {
            if let Some((family, ip, port)) = sender
                && let Err(code) = write_sockaddr_out(family, ip, port, from, fromlen)
            {
                return fail_i32(code);
            }
            set_last_error(0);
            n as i32
        }
        Err(code) => fail_i32(code),
    }
}

pub(crate) fn WSASend(
    sock: u64,
    bufs: u64,
    buf_count: u32,
    sent_out: u64,
    flags: u32,
    overlapped: u64,
    completion: u64,
) -> i32 {
    WSASendTo(sock, bufs, buf_count, sent_out, flags, 0, 0, overlapped, completion)
}

pub(crate) fn WSASendTo(
    sock: u64,
    bufs: u64,
    buf_count: u32,
    sent_out: u64,
    _flags: u32,
    to: u64,
    tolen: i32,
    overlapped: u64,
    _completion: u64,
) -> i32 {
    if overlapped != 0 && _completion != 0 { return fail_i32(WSAEOPNOTSUPP); }
    let dest = if to != 0 {
        match send_destination(sock, to, tolen) {
            Ok(dst) => Some(dst),
            Err(code) => return fail_i32(code),
        }
    } else {
        None
    };
    if overlapped != 0 {
        return match kernel(|_| overlapped::send(sock, bufs, buf_count, overlapped, dest)) {
            Ok(n) => {
                if sent_out != 0 { put(sent_out, n as u32); }
                set_last_error(0);
                0
            }
            Err(code) => fail_i32(code),
        };
    }
    match send_core(
        sock,
        SendSource::WsaBufs {
            ptr: bufs,
            count: buf_count,
        },
        dest,
    ) {
        Ok(n) => {
            if sent_out != 0 {
                put(sent_out, n as u32);
            }
            set_last_error(0);
            0
        }
        Err(code) => fail_i32(code),
    }
}

pub(crate) fn WSARecv(
    sock: u64,
    bufs: u64,
    buf_count: u32,
    recvd_out: u64,
    flags_ptr: u64,
    overlapped: u64,
    completion: u64,
) -> i32 {
    WSARecvFrom(
        sock,
        bufs,
        buf_count,
        recvd_out,
        flags_ptr,
        0,
        0,
        overlapped,
        completion,
    )
}

pub(crate) fn WSARecvFrom(
    sock: u64,
    bufs: u64,
    buf_count: u32,
    recvd_out: u64,
    flags_ptr: u64,
    from: u64,
    fromlen: u64,
    overlapped: u64,
    _completion: u64,
) -> i32 {
    let Some(flags) = get::<u32>(flags_ptr) else {
        return fail_i32(WSAEFAULT);
    };
    if overlapped != 0 {
        if _completion != 0 { return fail_i32(WSAEOPNOTSUPP); }
        let result = kernel(|_| {
            let result = overlapped::read(sock, bufs, buf_count, flags as i32, overlapped, from, fromlen, None);
            events::rearm(sock, FD_READ);
            result
        });
        return match result {
            Ok(n) => {
                put(flags_ptr, 0u32);
                if recvd_out != 0 { put(recvd_out, n as u32); }
                set_last_error(0);
                0
            }
            Err(code) => fail_i32(code),
        };
    }
    let want_from = from != 0 && fromlen != 0;
    match recv_core(
        sock,
        RecvSink::WsaBufs {
            ptr: bufs,
            count: buf_count,
        },
        flags as i32,
        want_from,
    ) {
        Ok((n, sender)) => {
            if let Some((family, ip, port)) = sender
                && let Err(code) = write_sockaddr_out(family, ip, port, from, fromlen)
            {
                return fail_i32(code);
            }
            put(flags_ptr, 0u32);
            if recvd_out != 0 {
                put(recvd_out, n as u32);
            }
            set_last_error(0);
            0
        }
        Err(code) => fail_i32(code),
    }
}

pub(crate) fn WSASendDisconnect(sock: u64, _out_buf: u64) -> i32 {
    shutdown(sock, SD_SEND)
}

pub(crate) fn __WSAFDIsSet(sock: u64, set_ptr: u64) -> i32 {
    read_fd_set_fixed(set_ptr)
        .is_ok_and(|(handles, count, present)| present && handles[..count].contains(&sock))
        as i32
}

pub(crate) fn select(
    _nfds: i32,
    read_ptr: u64,
    write_ptr: u64,
    except_ptr: u64,
    timeout_ptr: u64,
) -> i32 {
    let (r_set, r_len, r_ok) = match read_fd_set_fixed(read_ptr) {
        Ok(v) => v,
        Err(code) => return fail_i32(code),
    };
    let (w_set, w_len, w_ok) = match read_fd_set_fixed(write_ptr) {
        Ok(v) => v,
        Err(code) => return fail_i32(code),
    };
    let (e_set, e_len, e_ok) = match read_fd_set_fixed(except_ptr) {
        Ok(v) => v,
        Err(code) => return fail_i32(code),
    };
    if r_len + w_len + e_len == 0 {
        return fail_i32(WSAEINVAL);
    }
    let deadline = match kernel(|_| {
        if timeout_ptr == 0 {
            Ok(None)
        } else {
            let tv = get::<TimeVal>(timeout_ptr).ok_or(WSAEFAULT)?;
            let micros = tv.to_micros()?;
            Ok(Some(
                rt::now_ns().saturating_add(micros.saturating_mul(1_000)),
            ))
        }
    }) {
        Ok(dl) => dl,
        Err(code) => return fail_i32(code),
    };
    let sets = [r_set, w_set, e_set];
    let lens = [r_len, w_len, e_len];
    let present = [r_ok, w_ok, e_ok];
    let ptrs = [read_ptr, write_ptr, except_ptr];

    loop {
        enum SelectStep {
            Ready(i32),
            Wait(Option<u64>, u64),
            Err(i32),
        }
        let step = kernel(|_| {
            let epoch = socket_epoch_in_kernel();
            let table = SOCKETS.lock();
            let mut out = [[0u64; FD_SETSIZE]; 3];
            let mut out_lens = [0usize; 3];
            for idx in 0..3 {
                for &h in &sets[idx][..lens[idx]] {
                    let Some(entry) = table.get(&h).filter(|s| s.owner == rt::pid()) else {
                        return SelectStep::Err(WSAENOTSOCK);
                    };
                    let ready = match idx {
                        0 => is_socket_readable(entry),
                        1 => is_socket_writable(&table, h, entry),
                        _ => is_socket_error(entry),
                    };
                    if ready {
                        out[idx][out_lens[idx]] = h;
                        out_lens[idx] += 1;
                    }
                }
            }
            drop(table);
            let total = out_lens[0] + out_lens[1] + out_lens[2];
            let expired = deadline.is_some_and(|dl| rt::now_ns() >= dl);
            if total > 0 || expired {
                for i in 0..3 {
                    if present[i] {
                        if out_lens[i] > 0 {
                            copy(ptrs[i] + 8, &out[i][..out_lens[i]]);
                        }
                        put(ptrs[i], out_lens[i] as u32);
                    }
                }
                return SelectStep::Ready(total as i32);
            }
            let rem = match deadline {
                Some(dl) => dl.saturating_sub(rt::now_ns()),
                None => 10_000_000,
            };
            SelectStep::Wait(epoch, rem)
        });
        match step {
            SelectStep::Ready(count) => {
                set_last_error(0);
                return count;
            }
            SelectStep::Err(code) => return fail_i32(code),
            SelectStep::Wait(epoch, rem) => wait_for_socket_activity(epoch, rem),
        }
    }
}

pub(crate) fn WSAPoll(entries_ptr: u64, count: u32, timeout_ms: i32) -> i32 {
    let n = count as usize;
    if n > MAX_WSAPOLL_ENTRIES {
        return fail_i32(WSAEINVAL);
    }
    if n > 0 && entries_ptr == 0 {
        return fail_i32(WSAEFAULT);
    }
    if n == 0 {
        if timeout_ms > 0 {
            rt::sleep(timeout_ms as u32);
        }
        set_last_error(0);
        return 0;
    }

    let deadline = kernel(|_| {
        if timeout_ms < 0 {
            None
        } else {
            Some(rt::now_ns().saturating_add(u64::from(timeout_ms as u32).saturating_mul(1_000_000)))
        }
    });

    loop {
        enum PollStep {
            Ready(i32),
            Wait(Option<u64>, u64),
            Err(i32),
        }
        let step = kernel(|_| {
            let epoch = socket_epoch_in_kernel();
            let mut items = Vec::with_capacity(n);
            for i in 0..n {
                let Some(item) = get::<WsaPollFd>(entries_ptr.wrapping_add((i * 16) as u64)) else {
                    return PollStep::Err(WSAEFAULT);
                };
                items.push(item);
            }
            let table = SOCKETS.lock();
            let mut ready_count = 0i32;
            for item in &mut items {
                item.revents = 0;
                if item.socket == INVALID_SOCKET {
                    continue;
                }
                let Some(entry) = table.get(&item.socket).filter(|s| s.owner == rt::pid()) else {
                    item.revents = POLLNVAL;
                    ready_count += 1;
                    continue;
                };
                let mut revents: i16 = 0;
                if (item.events & POLLRDNORM) != 0 && is_socket_readable(entry) {
                    revents |= POLLRDNORM;
                }
                if (item.events & POLLWRNORM) != 0 && is_socket_writable(&table, item.socket, entry) {
                    revents |= POLLWRNORM;
                }
                if is_socket_error(entry) {
                    if entry.connecting_failed {
                        revents |= POLLHUP | (item.events & POLLWRNORM);
                    }
                    revents |= POLLERR;
                }
                if is_socket_hup(entry) {
                    revents |= POLLHUP;
                }
                item.revents = revents;
                if revents != 0 {
                    ready_count += 1;
                }
            }
            drop(table);
            let expired = deadline.is_some_and(|dl| rt::now_ns() >= dl);
            if ready_count > 0 || expired {
                for (i, item) in items.iter().enumerate() {
                    put(entries_ptr.wrapping_add((i * 16) as u64), *item);
                }
                return PollStep::Ready(ready_count);
            }
            let rem = match deadline {
                Some(dl) => dl.saturating_sub(rt::now_ns()),
                None => 10_000_000,
            };
            PollStep::Wait(epoch, rem)
        });
        match step {
            PollStep::Ready(cnt) => {
                set_last_error(0);
                return cnt;
            }
            PollStep::Err(code) => return fail_i32(code),
            PollStep::Wait(epoch, rem) => wait_for_socket_activity(epoch, rem),
        }
    }
}

pub(crate) fn setsockopt(sock: u64, level: i32, optname: i32, optval: u64, optlen: i32) -> i32 {
    if optlen < 0 || (optlen > 0 && optval == 0) {
        return fail_i32(WSAEFAULT);
    }
    let res = kernel(|_| {
        let len = (optlen as usize).min(256);
        let mut bytes = [0u8; 256];
        if len > 0 && !read_bytes(optval, &mut bytes[..len]) {
            return Err(WSAEFAULT);
        }
        let mut table = SOCKETS.lock();
        let entry = table.get_mut(&sock).filter(|s| s.owner == rt::pid()).ok_or(WSAENOTSOCK)?;
        if level == 0xffff && optname == 0x700b { // SO_UPDATE_ACCEPT_CONTEXT
            let listener = u64::from_le_bytes(bytes[..8].try_into().unwrap());
            if len != 8 || entry.accepted_from != Some(listener) { return Err(WSAEINVAL); }
            let source = table.get(&listener).filter(|s| s.owner == rt::pid()).ok_or(WSAENOTSOCK)?;
            if source.state != SocketState::Listening { return Err(WSAEINVAL); }
            let options = source.options.clone();
            let ip_options = source.ip_options;
            let accepted = table.get_mut(&sock).unwrap();
            accepted.options = options;
            accepted.ip_options = ip_options;
            return Ok(());
        }
        if level == 0xffff && optname == 0x7010 { // SO_UPDATE_CONNECT_CONTEXT
            return if entry.state == SocketState::Connected { Ok(()) } else { Err(WSAENOTCONN) };
        }
        use aluminos_win64::winsock::{IPPROTO_IPV6, IPV6_V6ONLY, WSAENOPROTOOPT};
        validate_option(entry, level)?;
        if (level, optname) == (IPPROTO_IPV6, IPV6_V6ONLY) && entry.state != SocketState::Unbound {
            return Err(WSAEINVAL);
        }
        match entry.options.set_option(level, optname, &bytes[..len]) {
            Err(WSAENOPROTOOPT) => entry.ip_options.option(level, optname, Some(&bytes[..len])).map(|_| ()),
            result => result,
        }
    });
    kernel(|_| trace_io_detail(
        "setsockopt", sock, res.as_ref().err().copied().unwrap_or(0),
        format_args!(" level={level} name={optname} len={optlen}"),
    ));
    match res {
        Ok(()) => {
            set_last_error(0);
            0
        }
        Err(code) => fail_i32(code),
    }
}

pub(crate) fn getsockopt(sock: u64, level: i32, optname: i32, optval: u64, optlen_ptr: u64) -> i32 {
    if optval == 0 || optlen_ptr == 0 {
        return fail_i32(WSAEFAULT);
    }
    let res = kernel(|_| {
        let cap = get::<i32>(optlen_ptr).ok_or(WSAEFAULT)?;
        let mut table = SOCKETS.lock();
        let entry = table.get_mut(&sock).filter(|s| s.owner == rt::pid()).ok_or(WSAENOTSOCK)?;
        let listening = entry.state == SocketState::Listening;
        let sock_type = entry.sock_type;
        validate_option(entry, level)?;
        let val = match entry.options.get_option(level, optname, sock_type, listening) {
            Err(aluminos_win64::winsock::WSAENOPROTOOPT) => entry.ip_options.option(level, optname, None)?,
            result => result?,
        };
        let needed = val.byte_len() as i32;
        if cap < needed {
            put(optlen_ptr, needed);
            return Err(WSAEFAULT);
        }
        let raw = val.to_le_bytes();
        copy(optval, &raw);
        put(optlen_ptr, needed);
        Ok::<_, i32>(())
    });
    match res {
        Ok(()) => {
            set_last_error(0);
            0
        }
        Err(code) => fail_i32(code),
    }
}

pub(crate) fn ioctlsocket(sock: u64, cmd: i32, argp: u64) -> i32 {
    if argp == 0 {
        return fail_i32(WSAEFAULT);
    }
    let res = kernel(|_| {
        let mut table = SOCKETS.lock();
        let entry = table.get_mut(&sock).filter(|s| s.owner == rt::pid()).ok_or(WSAENOTSOCK)?;
        match cmd as u32 {
            FIONBIO => {
                let val = get::<u32>(argp).ok_or(WSAEFAULT)?;
                if val == 0 && entry.event_select.is_some() { return Err(WSAEINVAL); }
                entry.options.non_blocking = val != 0;
                Ok(())
            }
            FIONREAD => {
                let avail = socket_readable_len(entry).min(u32::MAX as usize) as u32;
                if !put(argp, avail) {
                    return Err(WSAEFAULT);
                }
                Ok(())
            }
            _ => Err(WSAEINVAL),
        }
    });
    match res {
        Ok(()) => {
            set_last_error(0);
            0
        }
        Err(code) => fail_i32(code),
    }
}

pub(crate) fn WSAIoctl(
    sock: u64,
    code: u32,
    in_buf: u64,
    in_len: u32,
    out_buf: u64,
    out_len: u32,
    bytes_out: u64,
    _overlapped: u64,
    _completion: u64,
) -> i32 {
    if code == 0x2800_0017 && _overlapped != 0 { // SIO_ADDRESS_LIST_CHANGE
        if _completion != 0 { return fail_i32(WSAEOPNOTSUPP); }
        return match kernel(|_| overlapped::address_change(sock, _overlapped)) {
            Ok(_) => {
                if bytes_out != 0 { put(bytes_out, 0u32); }
                set_last_error(0);
                0
            }
            Err(code) => fail_i32(code),
        };
    }
    let res = kernel(|_| {
        let mut table = SOCKETS.lock();
        let entry = table.get_mut(&sock).filter(|s| s.owner == rt::pid()).ok_or(WSAENOTSOCK)?;
        let written = match code {
            FIONBIO => {
                if in_len < 4 { return Err(WSAEFAULT); }
                let val = get::<u32>(in_buf).ok_or(WSAEFAULT)?;
                if val == 0 && entry.event_select.is_some() { return Err(WSAEINVAL); }
                entry.options.non_blocking = val != 0;
                0u32
            }
            FIONREAD => {
                if out_buf == 0 || out_len < 4 {
                    return Err(WSAEFAULT);
                }
                let avail = socket_readable_len(entry).min(u32::MAX as usize) as u32;
                put(out_buf, avail);
                4u32
            }
            0x9800_0004 => { // SIO_KEEPALIVE_VALS
                if entry.sock_type != SOCK_STREAM { return Err(WSAEOPNOTSUPP); }
                if in_len < 12 { return Err(WSAEFAULT); }
                entry.options.keep_alive = get::<u32>(in_buf).ok_or(WSAEFAULT)? != 0;
                0
            }
            0x9800_000c | 0x9800_000f | 0x9800_0010 => 0u32, // UDP reset controls and loopback fast path
            0xC800_0006 => {
                // SIO_GET_EXTENSION_FUNCTION_POINTER
                if in_buf == 0 || in_len < 16 || out_buf == 0 || out_len < 8 {
                    return Err(WSAEFAULT);
                }
                let mut guid = [0u8; 16];
                if !read_bytes(in_buf, &mut guid) {
                    return Err(WSAEFAULT);
                }
                const WSAID_WSARECVMSG: [u8; 16] = [
                    0xc8, 0xd7, 0x89, 0xf6, 0x1f, 0x6f, 0x6b, 0x43, 0x8a, 0x53, 0xe5, 0x4f,
                    0xe3, 0x51, 0xc3, 0x22,
                ];
                const WSAID_WSASENDMSG: [u8; 16] = [
                    0x12, 0xe7, 0x41, 0xa4, 0x4f, 0x75, 0xca, 0x43, 0x84, 0xa7, 0x0d, 0xee,
                    0x44, 0xcf, 0x60, 0x6d,
                ];
                const WSAID_CONNECTEX: [u8; 16] = [
                    0xb9, 0x07, 0xa2, 0x25, 0xf3, 0xdd, 0x60, 0x46, 0x8e, 0xe9, 0x76, 0xe5,
                    0x8c, 0x74, 0x06, 0x3e,
                ];
                const WSAID_ACCEPTEX: [u8; 16] = [
                    0xf1, 0x7d, 0x36, 0xb5, 0xac, 0xcb, 0xcf, 0x11, 0x95, 0xca, 0x00, 0x80,
                    0x5f, 0x48, 0xa1, 0x92,
                ];
                const WSAID_DISCONNECTEX: [u8; 16] = [
                    0x11, 0x2e, 0xda, 0x7f, 0x30, 0x86, 0x6f, 0x43, 0xa0, 0x31, 0xf5, 0x36,
                    0xa6, 0xee, 0xc1, 0x57,
                ];
                const WSAID_GETACCEPTEXSOCKADDRS: [u8; 16] = [
                    0xf2, 0x7d, 0x36, 0xb5, 0xac, 0xcb, 0xcf, 0x11, 0x95, 0xca, 0x00, 0x80,
                    0x5f, 0x48, 0xa1, 0x92,
                ];
                let fn_ptr: *const () = match guid {
                    WSAID_WSARECVMSG => WSARecvMsg as *const (),
                    WSAID_WSASENDMSG => WSASendMsg as *const (),
                    WSAID_CONNECTEX => ConnectEx as *const (),
                    WSAID_ACCEPTEX => AcceptEx as *const (),
                    WSAID_DISCONNECTEX => DisconnectEx as *const (),
                    WSAID_GETACCEPTEXSOCKADDRS => GetAcceptExSockaddrs as *const (),
                    _ => {
                        crate::application_runtime::log_line(format_args!(
                            "AluminOS: winsock-ioctl-guid-unsupported guid={guid:02x?}"
                        ));
                        return Err(WSAEOPNOTSUPP);
                    }
                };
                put(out_buf, fn_ptr as u64);
                8u32
            }
            0x4004_747F => {
                // SIO_GET_INTERFACE_LIST: array of INTERFACE_INFO (76 bytes each)
                let mut ifaces: Vec<(u32, [u8; 4], [u8; 4], [u8; 4])> = Vec::new();
                if let Some(a) = adapter() {
                    ifaces.push((0x13, a.ip, a.broadcast(), a.netmask()));
                }
                // IFF_UP (0x1) | IFF_LOOPBACK (0x4) | IFF_MULTICAST (0x10)
                ifaces.push((0x15, [127, 0, 0, 1], [127, 255, 255, 255], [255, 0, 0, 0]));
                let needed = (ifaces.len() * 76) as u32;
                if bytes_out != 0 {
                    put(bytes_out, needed);
                }
                if out_buf == 0 || out_len < needed {
                    return Err(WSAEFAULT);
                }
                for (idx, (flags, addr, bcast, mask)) in ifaces.iter().enumerate() {
                    let mut rec = [0u8; 76];
                    rec[0..4].copy_from_slice(&flags.to_le_bytes());
                    let write_sa = |dst: &mut [u8], ip: [u8; 4]| {
                        dst[0..2].copy_from_slice(&(AF_INET as u16).to_le_bytes());
                        dst[4..8].copy_from_slice(&ip);
                    };
                    write_sa(&mut rec[4..28], *addr);
                    write_sa(&mut rec[28..52], *bcast);
                    write_sa(&mut rec[52..76], *mask);
                    if !copy(out_buf + (idx * 76) as u64, &rec) {
                        return Err(WSAEFAULT);
                    }
                }
                needed
            }
            0x4800_0016 => {
                // SIO_ADDRESS_LIST_QUERY: SOCKET_ADDRESS_LIST
                let local_ip = cached_local_ipv4();
                let mut addrs: Vec<[u8; 4]> = Vec::new();
                if local_ip != [0, 0, 0, 0] && local_ip != [127, 0, 0, 1] {
                    addrs.push(local_ip);
                }
                addrs.push([127, 0, 0, 1]);
                let header_bytes = 8 + addrs.len() * 16;
                let needed = (header_bytes + addrs.len() * 16) as u32;
                if bytes_out != 0 {
                    put(bytes_out, needed);
                }
                if out_buf == 0 || out_len < needed {
                    return Err(WSAEFAULT);
                }
                put(out_buf, addrs.len() as i32);
                put(out_buf + 4, 0u32);
                for (idx, ip) in addrs.iter().enumerate() {
                    let sa_ptr = out_buf + (header_bytes + idx * 16) as u64;
                    let entry_ptr = out_buf + (8 + idx * 16) as u64;
                    put(entry_ptr, sa_ptr);
                    put(entry_ptr + 8, 16i32);
                    put(entry_ptr + 12, 0u32);
                    let mut sa = [0u8; 16];
                    sa[0..2].copy_from_slice(&(AF_INET as u16).to_le_bytes());
                    sa[4..8].copy_from_slice(ip);
                    if !copy(sa_ptr, &sa) {
                        return Err(WSAEFAULT);
                    }
                }
                needed
            }
            0xC800_0014 => {
                // SIO_ROUTING_INTERFACE_QUERY
                if out_buf == 0 || out_len < 16 {
                    return Err(WSAEFAULT);
                }
                let mut target_loopback = false;
                if in_buf != 0 && in_len >= 8 {
                    let mut sa = [0u8; 8];
                    if read_bytes(in_buf, &mut sa) && sa[4] == 127 {
                        target_loopback = true;
                    }
                }
                let ip = if target_loopback {
                    [127, 0, 0, 1]
                } else {
                    let local = cached_local_ipv4();
                    if local == [0, 0, 0, 0] {
                        [127, 0, 0, 1]
                    } else {
                        local
                    }
                };
                let mut sa = [0u8; 16];
                sa[0..2].copy_from_slice(&(AF_INET as u16).to_le_bytes());
                sa[4..8].copy_from_slice(&ip);
                if !copy(out_buf, &sa) {
                    return Err(WSAEFAULT);
                }
                16u32
            }
            _ => {
                crate::application_runtime::log_line(format_args!(
                    "AluminOS: winsock-ioctl-unsupported code={code:#x}"
                ));
                return Err(WSAEOPNOTSUPP);
            }
        };
        if bytes_out != 0 {
            put(bytes_out, written);
        }
        Ok::<_, i32>(())
    });
    kernel(|_| trace_io("WSAIoctl", sock, res.as_ref().err().copied().unwrap_or(0)));
    match res {
        Ok(()) => {
            set_last_error(0);
            0
        }
        Err(code) => fail_i32(code),
    }
}

pub(crate) fn getsockname(sock: u64, addr_out: u64, addrlen_out: u64) -> i32 {
    let res = kernel(|_| {
        let table = SOCKETS.lock();
        let entry = table.get(&sock).filter(|s| s.owner == rt::pid()).ok_or(WSAENOTSOCK)?;
        if entry.state == SocketState::Unbound && entry.local_port == 0 {
            return Err(WSAEINVAL);
        }
        let ip = if entry.local_ip == [0; 4] && entry.state == SocketState::Connected {
            cached_local_ipv4()
        } else {
            entry.local_ip
        };
        write_sockaddr_out(entry.family, ip, entry.local_port, addr_out, addrlen_out)
    });
    match res {
        Ok(()) => {
            set_last_error(0);
            0
        }
        Err(code) => fail_i32(code),
    }
}

pub(crate) fn getpeername(sock: u64, addr_out: u64, addrlen_out: u64) -> i32 {
    let res = kernel(|_| {
        let table = SOCKETS.lock();
        let entry = table.get(&sock).filter(|s| s.owner == rt::pid()).ok_or(WSAENOTSOCK)?;
        if entry.state != SocketState::Connected {
            return Err(WSAENOTCONN);
        }
        write_sockaddr_out(entry.family, entry.peer_ip, entry.peer_port, addr_out, addrlen_out)
    });
    match res {
        Ok(()) => {
            set_last_error(0);
            0
        }
        Err(code) => fail_i32(code),
    }
}

pub(crate) fn getaddrinfo(node: u64, service: u64, hints: u64, res: u64) -> i32 {
    getaddrinfo_impl(node, service, hints, res, false)
}

pub(crate) fn freeaddrinfo(ai: u64) {
    freeaddrinfo_impl(ai);
}

pub(crate) fn GetAddrInfoW(node: u64, service: u64, hints: u64, res: u64) -> i32 {
    getaddrinfo_impl(node, service, hints, res, true)
}

pub(crate) fn FreeAddrInfoW(ai: u64) {
    freeaddrinfo_impl(ai);
}

pub(crate) fn getnameinfo(
    sa: u64,
    salen: i32,
    host: u64,
    hostlen: u32,
    serv: u64,
    servlen: u32,
    _flags: i32,
) -> i32 {
    let res = kernel(|_| {
        if sa == 0 || salen < 2 {
            return Err(WSAEFAULT);
        }
        let family = get::<u16>(sa).ok_or(WSAEFAULT)? as i32;
        let (host_text, port) = match family {
            AF_INET => {
                if salen < 16 {
                    return Err(WSAEFAULT);
                }
                let s4 = get::<SockAddrIn>(sa).ok_or(WSAEFAULT)?;
                (format_ipv4(s4.sin_addr), s4.port())
            }
            AF_INET6 => {
                if salen < 28 {
                    return Err(WSAEFAULT);
                }
                let s6 = get::<SockAddrIn6>(sa).ok_or(WSAEFAULT)?;
                (format_ipv6(s6.sin6_addr), s6.port())
            }
            _ => return Err(WSAEAFNOSUPPORT),
        };
        if host != 0 && (hostlen == 0 || write_ansi(&host_text, host, hostlen) == 0) {
            return Err(WSAEFAULT);
        }
        if serv != 0 && (servlen == 0 || write_ansi(&format!("{port}"), serv, servlen) == 0) {
            return Err(WSAEFAULT);
        }
        Ok::<_, i32>(())
    });
    match res {
        Ok(()) => {
            set_last_error(0);
            0
        }
        Err(code) => {
            set_last_error(code);
            code
        }
    }
}

pub(crate) fn GetNameInfoW(
    sa: u64,
    salen: i32,
    host: u64,
    hostlen: u32,
    serv: u64,
    servlen: u32,
    _flags: i32,
) -> i32 {
    let res = kernel(|_| {
        if sa == 0 || salen < 2 {
            return Err(WSAEFAULT);
        }
        let family = get::<u16>(sa).ok_or(WSAEFAULT)? as i32;
        let (host_text, port) = match family {
            AF_INET => {
                if salen < 16 {
                    return Err(WSAEFAULT);
                }
                let s4 = get::<SockAddrIn>(sa).ok_or(WSAEFAULT)?;
                (format_ipv4(s4.sin_addr), s4.port())
            }
            AF_INET6 => {
                if salen < 28 {
                    return Err(WSAEFAULT);
                }
                let s6 = get::<SockAddrIn6>(sa).ok_or(WSAEFAULT)?;
                (format_ipv6(s6.sin6_addr), s6.port())
            }
            _ => return Err(WSAEAFNOSUPPORT),
        };
        if host != 0 && (hostlen == 0 || write_text(&host_text, host, hostlen) == 0) {
            return Err(WSAEFAULT);
        }
        if serv != 0 && (servlen == 0 || write_text(&format!("{port}"), serv, servlen) == 0) {
            return Err(WSAEFAULT);
        }
        Ok::<_, i32>(())
    });
    match res {
        Ok(()) => {
            set_last_error(0);
            0
        }
        Err(code) => {
            set_last_error(code);
            code
        }
    }
}

pub(crate) fn gethostbyname(name_ptr: u64) -> u64 {
    let batch = match resolve_host_ipv4_batch(name_ptr, false, true) {
        Ok(b) if b.count > 0 => b,
        Ok(_) => {
            set_last_error(WSAHOST_NOT_FOUND);
            return 0;
        }
        Err(code) => {
            set_last_error(code);
            return 0;
        }
    };

    let tid = rt::tid();
    let existing = kernel(|_| HOSTENT_SLOTS.lock().get(&tid).copied());
    let block = match existing {
        Some(ptr) => ptr,
        None => {
            let ptr = rt::alloc(HOSTENT_BLOCK_BYTES, true);
            if ptr == 0 {
                set_last_error(WSAEFAULT);
                return 0;
            }
            kernel(|_| {
                HOSTENT_SLOTS.lock().insert(tid, ptr);
            });
            ptr
        }
    };

    // Layout inside the 512-byte per-thread HostEnt block:
    // +0..32:    HostEnt
    // +32..288:  canonical name (up to 255 bytes + NUL)
    // +288..296: h_aliases [NULL]
    // +296..432: h_addr_list [ptr0, ptr1, ..., NULL] (up to 16 entries + NULL)
    // +432..496: IPv4 4-byte slots (up to 16 entries)
    let name_va = block + 32;
    let aliases_va = block + 288;
    let addr_list_va = block + 296;
    let addr_data_va = block + 432;

    write_ansi(batch.canon_str(), name_va, MAX_CANON_BYTES as u32);
    put(aliases_va, 0u64);
    let count = batch.count.min(MAX_RESOLVED_ADDRS);
    for (i, ip) in batch.v4.iter().take(count).enumerate() {
        let slot_va = addr_data_va + (i as u64) * 4;
        put(slot_va, *ip);
        put(addr_list_va + (i as u64) * 8, slot_va);
    }
    put(addr_list_va + (count as u64) * 8, 0u64);
    put(
        block,
        HostEnt {
            h_name: name_va,
            h_aliases: aliases_va,
            h_addrtype: AF_INET as i16,
            h_length: 4,
            _pad: 0,
            h_addr_list: addr_list_va,
        },
    );
    set_last_error(0);
    block
}

pub(crate) fn gethostbyaddr(_addr: u64, _len: i32, _kind: i32) -> u64 {
    set_last_error(WSAHOST_NOT_FOUND);
    0
}

pub(crate) fn gethostname(name_out: u64, name_len: i32) -> i32 {
    if name_out == 0 || name_len < 9 {
        return fail_i32(WSAEFAULT);
    }
    if copy(name_out, b"AluminOS\0") {
        set_last_error(0);
        0
    } else {
        fail_i32(WSAEFAULT)
    }
}

pub(crate) fn inet_addr(src: u64) -> u32 {
    if src == 0 {
        return INADDR_NONE;
    }
    kernel(|_| ansi(src).map_or(INADDR_NONE, |s| win_inet_addr(&s)))
}

pub(crate) fn inet_ntoa(ip: u32) -> u64 {
    let tid = rt::tid();
    kernel(|_| {
        let text = win_inet_ntoa(ip);
        rt::address_string(tid, &text)
    })
}

pub(crate) fn inet_pton(family: i32, src: u64, dst: u64) -> i32 {
    if src == 0 || dst == 0 {
        return fail_i32(WSAEFAULT);
    }
    let res = kernel(|_| {
        let text = ansi(src).ok_or(WSAEFAULT)?;
        match win_inet_pton(family, &text)? {
            Some(ParsedAddr::V4(bytes)) => {
                if !put(dst, bytes) {
                    return Err(WSAEFAULT);
                }
                Ok(1)
            }
            Some(ParsedAddr::V6(bytes)) => {
                if !put(dst, bytes) {
                    return Err(WSAEFAULT);
                }
                Ok(1)
            }
            None => Ok(0),
        }
    });
    match res {
        Ok(v) => v,
        Err(code) => fail_i32(code),
    }
}

pub(crate) fn InetPtonW(family: i32, src: u64, dst: u64) -> i32 {
    if src == 0 || dst == 0 {
        return fail_i32(WSAEFAULT);
    }
    let res = kernel(|_| {
        let text = wide(src).ok_or(WSAEFAULT)?;
        match win_inet_pton(family, &text)? {
            Some(ParsedAddr::V4(bytes)) => {
                if !put(dst, bytes) {
                    return Err(WSAEFAULT);
                }
                Ok(1)
            }
            Some(ParsedAddr::V6(bytes)) => {
                if !put(dst, bytes) {
                    return Err(WSAEFAULT);
                }
                Ok(1)
            }
            None => Ok(0),
        }
    });
    match res {
        Ok(v) => v,
        Err(code) => fail_i32(code),
    }
}

pub(crate) fn inet_ntop(family: i32, src: u64, dst: u64, size: usize) -> u64 {
    if src == 0 || dst == 0 {
        set_last_error(WSAEFAULT);
        return 0;
    }
    let res = kernel(|_| {
        let mut raw = [0u8; 16];
        let needed = match family {
            AF_INET => 4,
            AF_INET6 => 16,
            _ => return Err(WSAEAFNOSUPPORT),
        };
        if !read_bytes(src, &mut raw[..needed]) {
            return Err(WSAEFAULT);
        }
        let text = win_inet_ntop(family, &raw[..needed])?;
        if size <= text.len() {
            return Err(WSAEINVAL);
        }
        if !copy(dst, text.as_bytes()) || !put(dst.wrapping_add(text.len() as u64), 0u8) {
            return Err(WSAEFAULT);
        }
        Ok::<_, i32>(dst)
    });
    match res {
        Ok(ptr) => ptr,
        Err(code) => {
            set_last_error(code);
            0
        }
    }
}

pub(crate) fn InetNtopW(family: i32, src: u64, dst: u64, size_wchars: usize) -> u64 {
    if src == 0 || dst == 0 {
        set_last_error(WSAEFAULT);
        return 0;
    }
    let res = kernel(|_| {
        let mut raw = [0u8; 16];
        let needed = match family {
            AF_INET => 4,
            AF_INET6 => 16,
            _ => return Err(WSAEAFNOSUPPORT),
        };
        if !read_bytes(src, &mut raw[..needed]) {
            return Err(WSAEFAULT);
        }
        let text = win_inet_ntop(family, &raw[..needed])?;
        let units: Vec<u16> = text.encode_utf16().collect();
        if size_wchars <= units.len() {
            return Err(WSAEINVAL);
        }
        if !copy(dst, &units) || !put(dst.wrapping_add((units.len() * 2) as u64), 0u16) {
            return Err(WSAEFAULT);
        }
        Ok::<_, i32>(dst)
    });
    match res {
        Ok(ptr) => ptr,
        Err(code) => {
            set_last_error(code);
            0
        }
    }
}

pub(crate) fn WSAAddressToStringW(
    addr: u64,
    addr_len: u32,
    _proto: u64,
    out: u64,
    out_len: u64,
) -> i32 {
    if out_len == 0 {
        return fail_i32(WSAEFAULT);
    }
    let res = kernel(|_| {
        let cap = get::<u32>(out_len).ok_or(WSAEFAULT)?;
        if addr == 0 || addr_len < 2 {
            return Err(WSAEFAULT);
        }
        let family = get::<u16>(addr).ok_or(WSAEFAULT)? as i32;
        let text = match family {
            AF_INET => {
                if addr_len < 16 {
                    return Err(WSAEFAULT);
                }
                let s4 = get::<SockAddrIn>(addr).ok_or(WSAEFAULT)?;
                let ip = format_ipv4(s4.sin_addr);
                if s4.port() == 0 {
                    ip
                } else {
                    format!("{ip}:{}", s4.port())
                }
            }
            AF_INET6 => {
                if addr_len < 28 {
                    return Err(WSAEFAULT);
                }
                let s6 = get::<SockAddrIn6>(addr).ok_or(WSAEFAULT)?;
                let ip = format_ipv6(s6.sin6_addr);
                if s6.port() == 0 {
                    ip
                } else {
                    format!("[{ip}]:{}", s6.port())
                }
            }
            _ => return Err(WSAEAFNOSUPPORT),
        };
        let req = write_text(&text, 0, 0);
        put(out_len, req);
        if out == 0 || cap < req {
            return Err(WSAEFAULT);
        }
        write_text(&text, out, cap);
        Ok::<_, i32>(())
    });
    match res {
        Ok(()) => {
            set_last_error(0);
            0
        }
        Err(code) => fail_i32(code),
    }
}

pub(crate) fn WSAStringToAddressW(
    str_ptr: u64,
    af: i32,
    _proto: u64,
    addr: u64,
    addr_len: u64,
) -> i32 {
    if str_ptr == 0 || addr_len == 0 {
        return fail_i32(WSAEFAULT);
    }
    let res = kernel(|_| {
        let text = wide(str_ptr).ok_or(WSAEFAULT)?;
        let cap = get::<i32>(addr_len).ok_or(WSAEFAULT)?;
        match af {
            AF_INET => {
                let (host, port) = match text.split_once(':') {
                    Some((h, p)) => (h, p.parse::<u16>().map_err(|_| WSAEINVAL)?),
                    None => (text.as_str(), 0),
                };
                let ip = parse_ipv4(host).ok_or(WSAEINVAL)?;
                if addr == 0 || cap < 16 {
                    put(addr_len, 16i32);
                    return Err(WSAEFAULT);
                }
                put(addr, SockAddrIn::new(ip, port));
                put(addr_len, 16i32);
                Ok(())
            }
            AF_INET6 => {
                let (host, port) = if let Some(rest) = text.strip_prefix('[') {
                    let (h, tail) = rest.split_once(']').ok_or(WSAEINVAL)?;
                    let port = if let Some(p) = tail.strip_prefix(':') {
                        p.parse::<u16>().map_err(|_| WSAEINVAL)?
                    } else if tail.is_empty() {
                        0
                    } else {
                        return Err(WSAEINVAL);
                    };
                    (h, port)
                } else {
                    (text.as_str(), 0)
                };
                let ip6 = parse_ipv6(host).ok_or(WSAEINVAL)?;
                if addr == 0 || cap < 28 {
                    put(addr_len, 28i32);
                    return Err(WSAEFAULT);
                }
                put(addr, SockAddrIn6::new(ip6, port, 0, 0));
                put(addr_len, 28i32);
                Ok(())
            }
            _ => Err(WSAEAFNOSUPPORT),
        }
    });
    match res {
        Ok(()) => {
            set_last_error(0);
            0
        }
        Err(code) => fail_i32(code),
    }
}

pub(crate) fn WSAGetOverlappedResult(
    sock: u64, over: u64, transferred: u64, wait: u32, flags: u64,
) -> u32 {
    if over < 0x10000 || over.checked_add(32).is_none() {
        set_last_error(WSAEFAULT);
        return 0;
    }
    loop {
        let (epoch, status) = kernel(|_| (socket_epoch_in_kernel(), overlapped::status(sock, over)));
        match status {
            Ok(n) => {
                if transferred != 0 { put(transferred, n); }
                if flags != 0 { put(flags, 0u32); }
                set_last_error(0);
                return 1;
            }
            Err(996) if wait != 0 && !rt::is_process_exiting() => wait_for_socket_activity(epoch, 10_000_000),
            Err(error) => { set_last_error(error); return 0; }
        }
    }
}

pub(crate) fn WSADuplicateSocketW(_sock: u64, _pid: u32, _info: u64) -> i32 {
    fail_i32(WSAEOPNOTSUPP)
}

pub(crate) fn WSADuplicateSocketA(_sock: u64, _pid: u32, _info: u64) -> i32 {
    fail_i32(WSAEOPNOTSUPP)
}

pub(crate) fn WSACreateEvent() -> u64 {
    let h = rt::event(0, 0, 1); // manual-reset, initially non-signaled
    if h == 0 {
        set_last_error(WSAEINVAL);
    } else {
        set_last_error(0);
    }
    h
}

pub(crate) fn WSACloseEvent(event: u64) -> i32 {
    if event == 0 {
        set_last_error(WSAEINVAL);
        return 0;
    }
    kernel(|_| rt::close_sync_handle(event));
    set_last_error(0);
    1
}

pub(crate) fn WSAEventSelect(sock: u64, event: u64, network_events: i32) -> i32 {
    match kernel(|_| events::select(sock, event, network_events)) {
        Ok(()) => { set_last_error(0); 0 }
        Err(code) => fail_i32(code),
    }
}

pub(crate) fn WSAEnumNetworkEvents(sock: u64, event: u64, out_events: u64) -> i32 {
    if out_events == 0 {
        return fail_i32(WSAEFAULT);
    }
    match kernel(|_| events::take(sock, event)) {
        Ok(record) => {
            put(out_events, record);
            set_last_error(0);
            0
        }
        Err(code) => fail_i32(code),
    }
}

pub(crate) fn WSAConnect(
    sock: u64,
    name: u64,
    namelen: i32,
    _caller_data: u64,
    _callee_data: u64,
    _sqos: u64,
    _gqos: u64,
) -> i32 {
    connect(sock, name, namelen)
}

pub(crate) fn WSAAccept(
    sock: u64,
    addr: u64,
    addrlen: u64,
    _cond: u64,
    _callback_data: u64,
) -> u64 {
    accept(sock, addr, addrlen)
}

pub(crate) fn getservbyname(name: u64, proto: u64) -> u64 {
    service_lookup(name, None, proto)
}

pub(crate) fn getservbyport(port: i32, proto: u64) -> u64 {
    service_lookup(0, Some(win_ntohs(port as u16)), proto)
}

pub(crate) fn WSAResetEvent(event: u64) -> i32 {
    if rt::reset_event(event) {
        set_last_error(0);
        1
    } else {
        set_last_error(WSAEINVAL);
        0
    }
}

pub(crate) fn WSASetEvent(event: u64) -> i32 {
    if rt::set_event(event) {
        set_last_error(0);
        1
    } else {
        set_last_error(WSAEINVAL);
        0
    }
}

pub(crate) fn WSAWaitForMultipleEvents(
    count: u32,
    events_ptr: u64,
    wait_all: i32,
    timeout_ms: u32,
    _alertable: i32,
) -> u32 {
    if count == 0 || count > 64 || events_ptr == 0 {
        set_last_error(WSAEINVAL);
        return u32::MAX; // WSA_WAIT_FAILED
    }
    rt::wait_for_multiple_objects(count, events_ptr, wait_all != 0, timeout_ms)
}

pub(crate) fn WSARecvMsg(
    sock: u64,
    msg_ptr: u64,
    recvd_out: u64,
    overlapped: u64,
    _completion: u64,
) -> i32 {
    if msg_ptr < 0x10000 || msg_ptr.checked_add(56).is_none() {
        return fail_i32(WSAEFAULT);
    }
    let Some(name_ptr) = get::<u64>(msg_ptr) else {
        return fail_i32(WSAEFAULT);
    };
    let Some(namelen) = get::<i32>(msg_ptr + 8) else {
        return fail_i32(WSAEFAULT);
    };
    let Some(bufs_ptr) = get::<u64>(msg_ptr + 16) else {
        return fail_i32(WSAEFAULT);
    };
    let Some(buf_count) = get::<u32>(msg_ptr + 24) else {
        return fail_i32(WSAEFAULT);
    };
    // WSAMSG embeds the same WSABUF array and in/out flags used by
    // WSARecvFrom. Capture them before returning WSA_IO_PENDING.
    let from = if namelen > 0 { name_ptr } else { 0 };
    if overlapped != 0 {
        if _completion != 0 { return fail_i32(WSAEOPNOTSUPP); }
        let Some(flags) = get::<i32>(msg_ptr + 48) else { return fail_i32(WSAEFAULT) };
        let result = kernel(|_| {
            let result = overlapped::read(sock, bufs_ptr, buf_count, flags, overlapped,
                from, msg_ptr + 8, Some(msg_ptr));
            events::rearm(sock, FD_READ);
            result
        });
        return match result {
            Ok(n) => {
                if recvd_out != 0 { put(recvd_out, n as u32); }
                set_last_error(0);
                0
            }
            Err(code) => fail_i32(code),
        };
    }
    put(msg_ptr + 32, 0u32);
    WSARecvFrom(sock, bufs_ptr, buf_count, recvd_out, msg_ptr + 48,
        from, msg_ptr + 8, overlapped, _completion)
}

pub(crate) fn WSASendMsg(
    sock: u64,
    msg_ptr: u64,
    flags: u32,
    sent_out: u64,
    overlapped: u64,
    completion: u64,
) -> i32 {
    if msg_ptr < 0x10000 || msg_ptr.checked_add(56).is_none() {
        return fail_i32(WSAEFAULT);
    }
    let Some(name_ptr) = get::<u64>(msg_ptr) else {
        return fail_i32(WSAEFAULT);
    };
    let Some(namelen) = get::<i32>(msg_ptr + 8) else {
        return fail_i32(WSAEFAULT);
    };
    let Some(bufs_ptr) = get::<u64>(msg_ptr + 16) else {
        return fail_i32(WSAEFAULT);
    };
    let Some(buf_count) = get::<u32>(msg_ptr + 24) else {
        return fail_i32(WSAEFAULT);
    };
    WSASendTo(
        sock, bufs_ptr, buf_count, sent_out, flags, name_ptr, namelen, overlapped, completion,
    )
}

pub(crate) fn ConnectEx(
    sock: u64,
    name: u64,
    namelen: i32,
    send_buf: u64,
    send_len: u32,
    sent_out: u64,
    overlapped: u64,
) -> i32 {
    if overlapped < 0x10000 || overlapped.checked_add(32).is_none() || (send_len > 0 && send_buf == 0) {
        set_last_error(WSAEFAULT);
        return 0;
    }
    if send_len as usize > MAX_IO_CHUNK_BYTES {
        set_last_error(WSAEMSGSIZE);
        return 0;
    }
    match kernel(|_| overlapped::connect(sock, overlapped, name, namelen, send_buf, send_len)) {
        Ok(n) => {
            if sent_out != 0 { put(sent_out, n as u32); }
            set_last_error(0);
            1
        }
        Err(code) => { set_last_error(code); 0 }
    }
}

pub(crate) fn DisconnectEx(sock: u64, _overlapped: u64, _flags: u32, _reserved: u32) -> i32 {
    if shutdown(sock, 2) == 0 {
        set_last_error(0);
        1
    } else {
        0
    }
}

pub(crate) fn AcceptEx(
    listener: u64, target: u64, output: u64, receive: u32,
    local: u32, remote: u32, received_out: u64, over: u64,
) -> i32 {
    let result = kernel(|_| {
        let result = overlapped::accept(listener, target, output, receive, local, remote, over);
        events::rearm(listener, FD_ACCEPT);
        trace_io("AcceptEx", listener, result.err().unwrap_or(0));
        result
    });
    match result {
        Ok(n) => {
            if received_out != 0 { put(received_out, n as u32); }
            set_last_error(0);
            1
        }
        Err(code) => { set_last_error(code); 0 }
    }
}

pub(crate) fn GetAcceptExSockaddrs(
    out_buf: u64,
    recv_len: u32,
    local_len: u32,
    remote_len: u32,
    local_sa_out: u64,
    local_len_out: u64,
    remote_sa_out: u64,
    remote_len_out: u64,
) {
    let local_ptr = out_buf.wrapping_add(u64::from(recv_len));
    let remote_ptr = local_ptr.wrapping_add(u64::from(local_len));
    if local_sa_out != 0 {
        put(local_sa_out, local_ptr);
    }
    if local_len_out != 0 {
        put(local_len_out, local_len.min(sockaddr_size(local_ptr)) as i32);
    }
    if remote_sa_out != 0 {
        put(remote_sa_out, remote_ptr);
    }
    if remote_len_out != 0 {
        put(remote_len_out, remote_len.min(sockaddr_size(remote_ptr)) as i32);
    }
}
}

// ---------------------------------------------------------------------------
// Symbol resolver for `ws2_32.dll` / `wsock32.dll`
// ---------------------------------------------------------------------------

pub(crate) fn resolve_winsock_symbol(dll: &str, name: &str) -> Option<u64> {
    aluminos_win64::win64_winsock_exports!(native_address, aluminos_win64::extended_abi::canonical_system_dll(dll), name)
}
