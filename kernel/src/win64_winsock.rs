//! Win64 socket entry points and guest memory transfers.
#![forbid(unsafe_code)]
#![allow(non_snake_case)]

use crate::{
    arch::win64::win64_fn,
    browser_http,
    completion_event::Event,
    win64_extended::{ansi, copy, get, kernel, put, read_bytes, wide},
    win64_runtime::cp2077 as rt,
};
use alloc::{
    collections::{BTreeMap, BTreeSet},
    string::String,
    sync::Arc,
    vec,
    vec::Vec,
};
use aluminos_network::Network;
use aluminos_win64::{
    derpl_ffi::winsock_net::*,
    winsock::{
        AF_INET, AF_INET6, INVALID_SOCKET, WSAEFAULT, WSAEINVAL, WSAEMSGSIZE,
        adapters::{self, Adapter},
    },
};
use spin::Mutex;

mod events;
mod namespace;
mod native;
pub(crate) mod overlapped;
pub(crate) use namespace::*;

const MAX_IO: usize = 4 * 1024 * 1024;
static SOCKET_EVENT: spin::Once<Option<Arc<Event>>> = spin::Once::new();
static OWNERS: Mutex<BTreeSet<u32>> = Mutex::new(BTreeSet::new());

fn owner() -> u32 {
    let pid = rt::pid();
    OWNERS.lock().insert(pid);
    pid
}
pub(crate) fn range_pinned(addr: u64, len: usize) -> bool {
    overlapped::range_pinned(addr, len)
}
pub(crate) fn adapter() -> Option<Adapter> {
    Adapter::current()
}
pub(crate) fn is_socket(handle: u64) -> bool {
    wws_is_socket(rt::pid(), handle)
}
pub(crate) fn bind_port(pid: u32, handle: u64, queue: u64, key: u64) -> Result<(), u32> {
    overlapped::associate(pid, handle, queue, key)
}
pub(crate) fn retire_process(pid: u32) {
    OWNERS.lock().remove(&pid);
    overlapped::retire(pid);
    wake_network_worker();
}
pub(crate) fn reset_process_state() {
    let owners = core::mem::take(&mut *OWNERS.lock());
    for pid in owners {
        overlapped::retire(pid);
    }
    wake_network_worker();
}
pub(crate) fn reset_process() {
    reset_process_state()
}
pub(crate) fn has_pending_network_work() -> bool {
    wws_has_pending_network_work()
}
pub(crate) fn drive_network(net: &mut Network, now_ms: u64) -> Option<u64> {
    native::drive(net, now_ms)
}
pub(crate) fn flush_notifications() {
    overlapped::flush();
    notify_waiters();
}
fn notify_waiters() {
    if let Some(Some(event)) = SOCKET_EVENT.get() {
        event.notify();
    }
}
fn publish(result: WwsResult) -> WwsResult {
    flush_notifications();
    if wws_has_pending_network_work() {
        wake_network_worker();
    }
    result
}
pub(crate) fn tcp_table(family: i32, class: u32, order: bool) -> Result<Vec<u8>, u32> {
    namespace::table(|b| wws_get_extended_tcp_table(family as u32, class, order, 0, b))
}
pub(crate) fn notification_modes(handle: u64, flags: u8) -> Result<(), u32> {
    let r = wws_notification_modes(rt::pid(), handle, flags.into());
    if r.error == 0 { Ok(()) } else { Err(r.error) }
}
pub(crate) fn describe_local_sockets(out: &mut impl core::fmt::Write) {
    for af in [AF_INET, AF_INET6] {
        if let Ok(rows) = tcp_table(af, 5, false) {
            if let Some(count) = rows.first_chunk::<4>() {
                let _ = write!(out, " af={af} tcp={}", u32::from_le_bytes(*count));
            }
        }
    }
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
/// Waits up to `remaining_ns` (clamped per step to 10ms) for a socket state change.
fn wait_for_socket_activity(epoch: Option<u64>, remaining_ns: u64) {
    let wait_ns = remaining_ns.min(10_000_000);
    let parked = kernel(|_| {
        let (Some(ep), Some(Some(ev)), Some(_)) = (
            epoch,
            SOCKET_EVENT.get(),
            crate::application_runtime::services(),
        ) else {
            return false;
        };
        let now = rt::now_ns();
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

fn set_last_error(code: i32) {
    kernel(|teb| {
        wws_last_error(owner(), rt::tid(), true, code as u32);
        if teb != 0 {
            put(teb + 0x68, code as u32);
        }
    });
}
fn value(r: WwsResult) -> Result<u64, i32> {
    if r.error == 0 {
        Ok(r.value)
    } else {
        Err(r.error as i32)
    }
}
fn finish(r: Result<u64, i32>, failure: u64) -> u64 {
    set_last_error(r.as_ref().err().copied().unwrap_or(0));
    r.unwrap_or(failure)
}
fn call(f: impl FnOnce() -> Result<u64, i32>) -> i32 {
    finish(kernel(|_| f()), u64::MAX) as i32
}
fn code(f: impl FnOnce() -> Result<u64, i32>) -> i32 {
    let e = kernel(|_| f()).err().unwrap_or(0);
    set_last_error(e);
    e
}
fn now_ms() -> u64 {
    rt::now_ns() / 1_000_000
}
fn wait(ns: u64, mut poll: impl FnMut(bool) -> WwsResult) -> Result<u64, i32> {
    let deadline = rt::now_ns().saturating_add(ns);
    loop {
        let epoch = socket_epoch_in_kernel();
        let remaining = deadline.saturating_sub(rt::now_ns());
        let r = poll(remaining == 0);
        if r.error != 997 {
            return value(r);
        }
        if rt::is_process_exiting() {
            return Err(10004);
        }
        wait_for_socket_activity(epoch, remaining);
    }
}
fn read(p: u64, n: usize) -> Result<Vec<u8>, i32> {
    if n == 0 {
        return Ok(Vec::new());
    }
    if p < 65536 || p.checked_add(n as u64).is_none() {
        return Err(WSAEFAULT);
    }
    let mut b = vec![0; n];
    if !read_bytes(p, &mut b) {
        return Err(WSAEFAULT);
    }
    Ok(b)
}
fn text(p: u64, is_wide: bool) -> Result<String, i32> {
    if p == 0 {
        return Ok(String::new());
    }
    if is_wide { wide(p) } else { ansi(p) }.ok_or(WSAEFAULT)
}
fn address(p: u64, n: i32) -> Result<Vec<u8>, i32> {
    if n < 2 {
        return Err(WSAEFAULT);
    }
    read(p, (n as usize).min(28))
}
fn name(h: u64, p: u64, size: u64, peer: bool) -> Result<u64, i32> {
    if p == 0 {
        return Err(WSAEFAULT);
    }
    let cap = get::<u32>(size).ok_or(WSAEFAULT)? as usize;
    let mut b = [0; 28];
    let b = &mut b[..cap.min(28)];
    let r = if peer {
        wws_getpeername(rt::pid(), h, b)
    } else {
        wws_getsockname(rt::pid(), h, b)
    };
    if r.value != 0 {
        put(size, r.value as i32);
    }
    let n = value(r)?;
    copy(p, &b[..n as usize]);
    Ok(0)
}

fn source_size(h: u64, p: u64, size: u64) -> Result<usize, i32> {
    if p == 0 {
        return Ok(0);
    }
    let cap = get::<i32>(size).ok_or(WSAEFAULT)?;
    let n = value(wws_getsockname(rt::pid(), h, &mut [0; 28]))? as usize;
    if cap < n as i32 {
        put(size, n as i32);
        return Err(WSAEFAULT);
    }
    Ok(n)
}

fn blocking(h: u64, sending: bool, mut attempt: impl FnMut(usize) -> WwsResult) -> WwsResult {
    let start = now_ms();
    let mut offset = 0;
    loop {
        let epoch = socket_epoch_in_kernel();
        let mut r = attempt(offset);
        if r.error != 10035 && r.error != 997 {
            if r.error == 0 || r.error == 10040 {
                r.value += offset as u64;
            }
            return publish(r);
        }
        if r.error == 997 {
            offset += r.value as usize;
            publish(r);
        } else if wws_has_pending_network_work() {
            wake_network_worker();
        }
        let next = wws_wait_io(rt::pid(), h, sending, start, now_ms(), offset);
        if next.error != 997 {
            return next;
        }
        if rt::is_process_exiting() {
            return WwsResult {
                value: 0,
                error: 10004,
            };
        }
        wait_for_socket_activity(epoch, next.value * 1_000_000);
    }
}
fn transmit(h: u64, b: &[u8], dst: &[u8]) -> Result<u64, i32> {
    value(blocking(h, true, |at| {
        let mut r = wws_send(rt::pid(), h, &b[at..], dst);
        if r.error == 0 && at + (r.value as usize) < b.len() {
            r.error = 997;
        }
        r
    }))
}
fn receive(
    h: u64,
    b: &mut [u8],
    flags: u32,
    from: u64,
    size: u64,
    write: impl FnOnce(&[u8]),
) -> Result<u64, i32> {
    let n = source_size(h, from, size)?;
    let mut src = [0; 28];
    let r = blocking(h, false, |at| {
        wws_recv(rt::pid(), h, &mut b[at..], flags, &mut src[..n])
    });
    if matches!(r.error, 0 | 10040) {
        write(&b[..r.value as usize]);
    }
    if r.error == 0 && n != 0 {
        copy(from, &src[..n]);
        put(size, n as u32);
    }
    value(r)
}
fn buffers(mut r: WwsRequest, count: u32, done: u64) -> Result<u64, i32> {
    if count > 1024 {
        return Err(WSAEINVAL);
    }
    let spans = read(r.output, count as usize * 16)?;
    let sending = r.kind == 3;
    r.length = value(wws_wsabufs(&spans, sending))? as u32;
    let mut bytes = Vec::new();
    let mut dst = Vec::new();
    if sending {
        if r.sender != 0 {
            dst = address(r.sender, r.remote as i32)?;
        }
        bytes.resize(r.length as usize, 0);
        for i in 0..count as usize {
            let a = wws_buffer_action(&spans, i, bytes.len());
            if a.length != 0
                && !read_bytes(a.destination, &mut bytes[a.offset..a.offset + a.length])
            {
                return Err(WSAEFAULT);
            }
        }
        r.sender = 0;
        r.sender_len = 0;
        r.message = 0;
    }
    let n = if r.over != 0 {
        overlapped::transfer(r, &dst, &bytes, &spans)?
    } else if sending {
        transmit(r.socket, &bytes, &dst)?
    } else {
        bytes.resize(r.length as usize, 0);
        let n = receive(
            r.socket,
            &mut bytes,
            r.flags,
            r.sender,
            r.sender_len,
            |data| {
                for i in 0..count as usize {
                    let a = wws_buffer_action(&spans, i, data.len());
                    if a.length != 0 {
                        copy(a.destination, &data[a.offset..a.offset + a.length]);
                    }
                }
            },
        )?;
        if r.message != 0 {
            put(r.message + 48, 0u32);
            put(r.message + 32, 0u32);
        }
        n
    };
    if done != 0 {
        put(done, n as u32);
    }
    Ok(0)
}
fn pton(family: i32, src: u64, dst: u64, wide: bool) -> Result<u64, i32> {
    if src == 0 || dst == 0 {
        return Err(WSAEFAULT);
    }
    let mut b = [0; 16];
    let n = value(wws_inet_pton(
        family as u32,
        text(src, wide)?.as_bytes(),
        &mut b,
    ))?;
    if n == 1 {
        copy(dst, &b[..if family == AF_INET { 4 } else { 16 }]);
    }
    Ok(n)
}
fn ntop(family: i32, src: u64, dst: u64, size: usize, wide: bool) -> Result<u64, i32> {
    if dst == 0 {
        return Err(WSAEFAULT);
    }
    let ip = read(
        src,
        match family {
            AF_INET => 4,
            AF_INET6 => 16,
            _ => 0,
        },
    )?;
    let unit = if wide { 2 } else { 1 };
    let mut b = [0; 128];
    let n = value(wws_inet_ntop(
        family as u32,
        &ip,
        wide,
        &mut b[..size.saturating_mul(unit).min(128)],
    ))?;
    copy(dst, &b[..n as usize * unit]);
    Ok(dst)
}
win64_fn! {
pub(crate) fn WSAStartup(version_requested: u16, wsa_data_ptr: u64) -> i32 {
    code(|| {
        if wsa_data_ptr == 0 {
            return Err(WSAEFAULT);
        }
        let mut data = [0; 408];
        value(wws_startup(owner(), version_requested, &mut data))?;
        copy(wsa_data_ptr, &data);
        Ok(0)
    })
}

pub(crate) fn WSACleanup() -> i32 {
    call(|| value(wws_cleanup(rt::pid())))
}

pub(crate) fn WSAGetLastError() -> i32 {
    kernel(|teb| {
        let r = wws_last_error(owner(), rt::tid(), false, 0);
        if teb != 0 {
            get::<i32>(teb + 0x68).unwrap_or_default()
        } else {
            r.value as i32
        }
    })
}

pub(crate) fn WSASetLastError(err: i32) {
    set_last_error(err)
}

pub(crate) fn htons(hostshort: u16) -> u16 {
    wws_htons(hostshort)
}

pub(crate) fn ntohs(netshort: u16) -> u16 {
    wws_ntohs(netshort)
}

pub(crate) fn htonl(hostlong: u32) -> u32 {
    wws_htonl(hostlong)
}

pub(crate) fn ntohl(netlong: u32) -> u32 {
    wws_ntohl(netlong)
}

pub(crate) fn socket(af: i32, sock_type: i32, protocol: i32) -> u64 {
    finish(
        kernel(|_| {
            value(wws_socket(
                owner(),
                af as u32,
                sock_type as u32,
                protocol as u32,
            ))
        }),
        INVALID_SOCKET,
    )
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
    call(|| value(publish(overlapped::close(sock))))
}

pub(crate) fn shutdown(sock: u64, how: i32) -> i32 {
    call(|| value(publish(wws_shutdown(rt::pid(), sock, how as u32))))
}

pub(crate) fn bind(sock: u64, addr: u64, addrlen: i32) -> i32 {
    call(|| value(publish(wws_bind(rt::pid(), sock, &address(addr, addrlen)?))))
}

pub(crate) fn listen(sock: u64, backlog: i32) -> i32 {
    call(|| value(publish(wws_listen(rt::pid(), sock, backlog))))
}

pub(crate) fn accept(sock: u64, addr_out: u64, addrlen_out: u64) -> u64 {
    finish(
        kernel(|_| {
            let n = source_size(sock, addr_out, addrlen_out)?;
            let mut b = [0; 28];
            let h = value(blocking(sock, false, |_| {
                wws_accept(rt::pid(), sock, &mut b[..n])
            }))?;
            if n != 0 {
                copy(addr_out, &b[..n]);
                put(addrlen_out, n as i32);
            }
            Ok(h)
        }),
        INVALID_SOCKET,
    )
}

pub(crate) fn connect(sock: u64, addr: u64, addrlen: i32) -> i32 {
    call(|| {
        let pid = rt::pid();
        let r = publish(wws_connect(pid, sock, &address(addr, addrlen)?, now_ms()));
        if r.error != 997 {
            return value(r);
        }
        let result = wait(u64::MAX, |_| wws_connect_result(pid, sock, now_ms()));
        flush_notifications();
        result
    })
}

pub(crate) fn send(sock: u64, buf: u64, len: i32, _flags: i32) -> i32 {
    sendto(sock, buf, len, _flags, 0, 0)
}

pub(crate) fn sendto(sock: u64, buf: u64, len: i32, _flags: i32, to: u64, tolen: i32) -> i32 {
    call(|| {
        if len < 0 {
            return Err(WSAEINVAL);
        }
        if len as usize > MAX_IO {
            return Err(WSAEMSGSIZE);
        }
        let dst = if to != 0 {
            address(to, tolen)?
        } else {
            Vec::new()
        };
        transmit(sock, &read(buf, len as usize)?, &dst)
    })
}

pub(crate) fn recv(sock: u64, buf: u64, len: i32, flags: i32) -> i32 {
    recvfrom(sock, buf, len, flags, 0, 0)
}

pub(crate) fn recvfrom(sock: u64, buf: u64, len: i32, flags: i32, from: u64, fromlen: u64) -> i32 {
    call(|| {
        if len < 0 {
            return Err(WSAEINVAL);
        }
        if buf == 0 && len != 0 {
            return Err(WSAEFAULT);
        }
        let mut b = vec![0; (len as usize).min(MAX_IO)];
        receive(sock, &mut b, flags as u32, from, fromlen, |data| {
            copy(buf, data);
        })
    })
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
    WSASendTo(
        sock, bufs, buf_count, sent_out, flags, 0, 0, overlapped, completion,
    )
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
    call(|| {
        let mut r = overlapped::request(sock, overlapped, 3);
        r.flags = _flags;
        r.callback = _completion;
        r.output = bufs;
        r.sender = to;
        r.remote = tolen as u32;
        buffers(r, buf_count, sent_out)
    })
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
        sock, bufs, buf_count, recvd_out, flags_ptr, 0, 0, overlapped, completion,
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
    call(|| {
        let mut r = overlapped::request(sock, overlapped, 4);
        r.flags = get(flags_ptr).unwrap_or(0);
        r.callback = _completion;
        r.output = bufs;
        r.sender = from;
        r.sender_len = fromlen;
        let n = buffers(r, buf_count, recvd_out)?;
        if flags_ptr != 0 {
            put(flags_ptr, 0u32);
        }
        Ok(n)
    })
}

pub(crate) fn WSASendDisconnect(sock: u64, _out_buf: u64) -> i32 {
    shutdown(sock, 1)
}

pub(crate) fn __WSAFDIsSet(sock: u64, set_ptr: u64) -> i32 {
    kernel(|_| events::contains(set_ptr, sock) as i32)
}

pub(crate) fn select(
    _nfds: i32,
    read_ptr: u64,
    write_ptr: u64,
    except_ptr: u64,
    timeout_ptr: u64,
) -> i32 {
    call(|| events::select_sets(read_ptr, write_ptr, except_ptr, timeout_ptr))
}

pub(crate) fn WSAPoll(entries_ptr: u64, count: u32, timeout_ms: i32) -> i32 {
    call(|| events::poll(entries_ptr, count, timeout_ms))
}

pub(crate) fn setsockopt(sock: u64, level: i32, optname: i32, optval: u64, optlen: i32) -> i32 {
    call(|| {
        value(wws_setsockopt(
            rt::pid(),
            sock,
            level as u32,
            optname as u32,
            &read(optval, optlen.clamp(0, 9) as usize)?,
        ))
    })
}

pub(crate) fn getsockopt(sock: u64, level: i32, optname: i32, optval: u64, optlen_ptr: u64) -> i32 {
    call(|| {
        if optval == 0 {
            return Err(WSAEFAULT);
        }
        let mut b = [0; 4];
        let n = get::<i32>(optlen_ptr).ok_or(WSAEFAULT)?.clamp(0, 4);
        let r = wws_getsockopt(
            rt::pid(),
            sock,
            level as u32,
            optname as u32,
            &mut b[..n as usize],
        );
        if r.value != 0 {
            put(optlen_ptr, r.value as i32);
        }
        value(r)?;
        copy(optval, &b);
        Ok(0)
    })
}

pub(crate) fn ioctlsocket(sock: u64, cmd: i32, argp: u64) -> i32 {
    call(|| {
        let mut b = [0; 4];
        let n = value(wws_ioctlsocket(
            rt::pid(),
            sock,
            cmd as u32,
            &read(argp, 4)?,
            &mut b,
        ))?;
        if n != 0 {
            copy(argp, &b);
        }
        Ok(0)
    })
}

pub(crate) fn WSAIoctl(
    sock: u64,
    code: u32,
    in_buf: u64,
    in_len: u32,
    out_buf: u64,
    out_len: u32,
    bytes_out: u64,
    overlapped: u64,
    completion: u64,
) -> i32 {
    call(|| {
        if overlapped != 0 {
            let mut r = overlapped::request(sock, overlapped, 5);
            r.callback = completion;
            return overlapped::submit(r, |req| wws_ioctl_overlapped(req, code));
        }
        let functions = [
            WSARecvMsg as *const () as u64,
            WSASendMsg as *const () as u64,
            ConnectEx as *const () as u64,
            AcceptEx as *const () as u64,
            DisconnectEx as *const () as u64,
            GetAcceptExSockaddrs as *const () as u64,
        ];
        let input = read(in_buf, in_len.min(16) as usize)?;
        let mut b = [0; 152];
        let cap = if out_buf == 0 {
            0
        } else {
            out_len.min(152) as usize
        };
        let r = wws_wsa_ioctl(
            rt::pid(),
            sock,
            code,
            &input,
            out_buf,
            &mut b[..cap],
            &functions,
        );
        if bytes_out != 0 {
            put(bytes_out, r.value as u32);
        }
        let n = value(r)?;
        if n > 0 {
            copy(out_buf, &b[..n as usize]);
        }
        Ok(0)
    })
}

pub(crate) fn getsockname(sock: u64, addr_out: u64, addrlen_out: u64) -> i32 {
    call(|| name(sock, addr_out, addrlen_out, false))
}

pub(crate) fn getpeername(sock: u64, addr_out: u64, addrlen_out: u64) -> i32 {
    call(|| name(sock, addr_out, addrlen_out, true))
}

pub(crate) fn getaddrinfo(node: u64, service: u64, hints: u64, res: u64) -> i32 {
    code(|| namespace::addrinfo(node, service, hints, res, false))
}

pub(crate) fn freeaddrinfo(ai: u64) {
    kernel(|_| namespace::free(ai))
}

pub(crate) fn GetAddrInfoW(node: u64, service: u64, hints: u64, res: u64) -> i32 {
    code(|| namespace::addrinfo(node, service, hints, res, true))
}

pub(crate) fn FreeAddrInfoW(ai: u64) {
    kernel(|_| namespace::free(ai))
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
    code(|| namespace::nameinfo(sa, salen, host, hostlen, serv, servlen, false))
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
    code(|| namespace::nameinfo(sa, salen, host, hostlen, serv, servlen, true))
}

pub(crate) fn gethostbyname(name_ptr: u64) -> u64 {
    finish(kernel(|_| namespace::host(name_ptr)), 0)
}

pub(crate) fn gethostbyaddr(_addr: u64, _len: i32, _kind: i32) -> u64 {
    finish(value(wws_gethostbyaddr()), 0)
}

pub(crate) fn gethostname(name_out: u64, name_len: i32) -> i32 {
    call(|| {
        if name_out == 0 {
            return Err(WSAEFAULT);
        }
        let mut b = [0; 64];
        let n = value(wws_gethostname(&mut b[..name_len.clamp(0, 64) as usize]))?;
        copy(name_out, &b[..n as usize]);
        Ok(0)
    })
}

pub(crate) fn inet_addr(src: u64) -> u32 {
    kernel(|_| ansi(src).map_or(u32::MAX, |s| wws_inet_addr(s.as_bytes())))
}

pub(crate) fn inet_ntoa(ip: u32) -> u64 {
    finish(
        kernel(|_| {
            let ptr = namespace::thread_buffer(3)?;
            let mut b = [0; 16];
            value(wws_inet_ntoa(ip, &mut b))?;
            copy(ptr, &b);
            Ok(ptr)
        }),
        0,
    )
}

pub(crate) fn inet_pton(family: i32, src: u64, dst: u64) -> i32 {
    call(|| pton(family, src, dst, false))
}

pub(crate) fn InetPtonW(family: i32, src: u64, dst: u64) -> i32 {
    call(|| pton(family, src, dst, true))
}

pub(crate) fn inet_ntop(family: i32, src: u64, dst: u64, size: usize) -> u64 {
    finish(kernel(|_| ntop(family, src, dst, size, false)), 0)
}

pub(crate) fn InetNtopW(family: i32, src: u64, dst: u64, size_wchars: usize) -> u64 {
    finish(kernel(|_| ntop(family, src, dst, size_wchars, true)), 0)
}

pub(crate) fn WSAAddressToStringW(
    addr: u64,
    addr_len: u32,
    _proto: u64,
    out: u64,
    out_len: u64,
) -> i32 {
    call(|| {
        let cap = get::<u32>(out_len).ok_or(WSAEFAULT)?;
        let mut b = [0; 128];
        let n = if out == 0 {
            0
        } else {
            cap.min(64) as usize * 2
        };
        let r = wws_address_to_string(&address(addr, addr_len as i32)?, true, &mut b[..n]);
        if r.value != 0 {
            put(out_len, r.value as u32);
        }
        let n = value(r)?;
        copy(out, &b[..n as usize * 2]);
        Ok(0)
    })
}

pub(crate) fn WSAStringToAddressW(
    str_ptr: u64,
    af: i32,
    _proto: u64,
    addr: u64,
    addr_len: u64,
) -> i32 {
    call(|| {
        let cap = get::<u32>(addr_len).ok_or(WSAEFAULT)?;
        let text = wide(str_ptr).ok_or(WSAEFAULT)?;
        let mut b = [0; 28];
        let n = if addr == 0 { 0 } else { cap.min(28) as usize };
        let r = wws_string_to_address(af as u32, text.as_bytes(), &mut b[..n]);
        if r.value != 0 {
            put(addr_len, r.value as u32);
        }
        let n = value(r)?;
        copy(addr, &b[..n as usize]);
        Ok(0)
    })
}

pub(crate) fn WSAGetOverlappedResult(
    sock: u64,
    over: u64,
    transferred: u64,
    wait: u32,
    flags: u64,
) -> u32 {
    if over < 0x10000 || over.checked_add(32).is_none() {
        set_last_error(WSAEFAULT);
        return 0;
    }
    loop {
        let (epoch, status) =
            kernel(|_| (socket_epoch_in_kernel(), overlapped::status(sock, over)));
        match status {
            Ok(n) => {
                if transferred != 0 {
                    put(transferred, n);
                }
                if flags != 0 {
                    put(flags, 0u32);
                }
                set_last_error(0);
                return 1;
            }
            Err(996) if wait != 0 && !rt::is_process_exiting() => {
                wait_for_socket_activity(epoch, 10_000_000)
            }
            Err(error) => {
                set_last_error(error);
                return 0;
            }
        }
    }
}

pub(crate) fn WSADuplicateSocketW(_sock: u64, _pid: u32, _info: u64) -> i32 {
    call(|| value(wws_duplicate_socket()))
}

pub(crate) fn WSADuplicateSocketA(_sock: u64, _pid: u32, _info: u64) -> i32 {
    call(|| value(wws_duplicate_socket()))
}

pub(crate) fn WSACreateEvent() -> u64 {
    finish(kernel(|_| events::create()), 0)
}

pub(crate) fn WSACloseEvent(event: u64) -> i32 {
    events::change(event, 3)
}

pub(crate) fn WSAEventSelect(sock: u64, event: u64, network_events: i32) -> i32 {
    call(|| overlapped::event_update(|| {
        if network_events != 0 {
            events::ensure(event)?;
        }
        value(wws_event_select(rt::pid(), sock, event, network_events as u32))
    }))
}

pub(crate) fn WSAEnumNetworkEvents(sock: u64, event: u64, out_events: u64) -> i32 {
    call(|| overlapped::event_update(|| {
        if out_events == 0 {
            return Err(WSAEFAULT);
        }
        let mut b = [0; 44];
        value(wws_enum_network_events(rt::pid(), sock, event, &mut b))?;
        copy(out_events, &b);
        Ok(0)
    }))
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
    finish(kernel(|_| namespace::service(name, 0, proto)), 0)
}

pub(crate) fn getservbyport(number: i32, proto: u64) -> u64 {
    finish(
        kernel(|_| namespace::service(0, wws_ntohs(number as u16), proto)),
        0,
    )
}

pub(crate) fn WSAResetEvent(event: u64) -> i32 {
    events::change(event, 2)
}

pub(crate) fn WSASetEvent(event: u64) -> i32 {
    events::change(event, 1)
}

pub(crate) fn WSAWaitForMultipleEvents(
    count: u32,
    events_ptr: u64,
    wait_all: i32,
    timeout_ms: u32,
    _alertable: i32,
) -> u32 {
    finish(
        kernel(|_| events::multiple(events_ptr, count, wait_all != 0, timeout_ms)),
        u64::MAX,
    ) as u32
}

pub(crate) fn WSARecvMsg(
    sock: u64,
    msg_ptr: u64,
    recvd_out: u64,
    overlapped: u64,
    _completion: u64,
) -> i32 {
    call(|| {
        let mut r = overlapped::request(sock, overlapped, 4);
        let count = value(wws_wsamsg(&read(msg_ptr, 56)?, msg_ptr, &mut r))?;
        r.callback = _completion;
        buffers(r, count as u32, recvd_out)
    })
}

pub(crate) fn WSASendMsg(
    sock: u64,
    msg_ptr: u64,
    flags: u32,
    sent_out: u64,
    overlapped: u64,
    completion: u64,
) -> i32 {
    call(|| {
        let mut r = overlapped::request(sock, overlapped, 3);
        let count = value(wws_wsamsg(&read(msg_ptr, 56)?, msg_ptr, &mut r))?;
        r.callback = completion;
        r.flags = flags;
        buffers(r, count as u32, sent_out)
    })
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
    finish(
        kernel(|_| {
            if send_len as usize > MAX_IO {
                return Err(WSAEMSGSIZE);
            }
            let r = overlapped::request(sock, overlapped, 2);
            let n = overlapped::transfer(
                r,
                &address(name, namelen)?,
                &read(send_buf, send_len as usize)?,
                &[],
            )?;
            if sent_out != 0 {
                put(sent_out, n as u32);
            }
            Ok(1)
        }),
        0,
    ) as i32
}

pub(crate) fn DisconnectEx(sock: u64, _overlapped: u64, _flags: u32, _reserved: u32) -> i32 {
    finish(
        kernel(|_| value(publish(wws_disconnect_ex(rt::pid(), sock))).map(|_| 1)),
        0,
    ) as i32
}

pub(crate) fn AcceptEx(
    listener: u64,
    target: u64,
    output: u64,
    receive: u32,
    local: u32,
    remote: u32,
    received_out: u64,
    over: u64,
) -> i32 {
    finish(
        kernel(|_| {
            let mut r = overlapped::request(listener, over, 1);
            r.target = target;
            r.output = output;
            r.length = receive;
            r.local = local;
            r.remote = remote;
            let n = overlapped::transfer(r, &[], &[], &[])?;
            if received_out != 0 {
                put(received_out, n as u32);
            }
            Ok(1)
        }),
        0,
    ) as i32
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
    kernel(|_| {
        let len = recv_len as usize + local_len as usize + remote_len as usize;
        if len > MAX_IO + 2 * 65536 {
            return;
        }
        let Ok(data) = read(out_buf, len) else { return };
        let mut b = [0; 32];
        if wws_get_accept_ex_sockaddrs(&data, out_buf, recv_len, local_len, remote_len, &mut b)
            .error
            != 0
        {
            return;
        }
        copy(local_sa_out, &b[..8]);
        copy(local_len_out, &b[8..12]);
        copy(remote_sa_out, &b[16..24]);
        copy(remote_len_out, &b[24..28]);
    })
}
}

pub(crate) fn resolve_winsock_symbol(dll: &str, name: &str) -> Option<u64> {
    let canonical = aluminos_win64::extended_abi::canonical_system_dll(dll);
    if canonical.eq_ignore_ascii_case("iphlpapi") {
        match name {
            "GetAdaptersAddresses" => return Some(GetAdaptersAddresses as *const () as u64),
            "GetTcpTable2" => return Some(GetTcpTable2 as *const () as u64),
            "GetIpAddrTable" => return Some(GetIpAddrTable as *const () as u64),
            "GetBestRoute" => return Some(GetBestRoute as *const () as u64),
            _ => {}
        }
    }
    aluminos_win64::win64_winsock_exports!(native_address, canonical, name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use aluminos_win64::winsock::{
        SOCK_DGRAM, SOCK_STREAM, SockAddrIn, SockAddrIn6, TimeVal, WsaBuf,
    };
    static SERIAL: Mutex<()> = Mutex::new(());
    fn ptr<T>(v: &mut T) -> u64 {
        core::ptr::from_mut(v) as u64
    }

    #[test]
    fn startup_and_error_state() {
        let _guard = SERIAL.lock();
        let mut data = [0u8; 408];
        assert_eq!(WSAStartup(0x0202, ptr(&mut data)), 0);
        assert_eq!(&data[..4], &[2, 2, 2, 2]);
        assert_eq!(wws_startup_refs(rt::pid()).value, 1);
        WSASetLastError(10022);
        assert_eq!(WSAGetLastError(), 10022);
        assert_eq!(WSACleanup(), 0);
        assert_eq!(wws_startup_refs(rt::pid()).value, 0);
    }

    #[test]
    fn mapped_address_and_ip_options() {
        let _guard = SERIAL.lock();
        let h = socket(AF_INET6, SOCK_STREAM, 0);
        let mut mapped = SockAddrIn6::new(
            core::net::Ipv4Addr::LOCALHOST.to_ipv6_mapped().octets(),
            0,
            0,
            0,
        );
        assert_eq!(bind(h, ptr(&mut mapped), 28), -1);
        assert_eq!(WSAGetLastError(), 10051);
        for (level, key, mut v) in [
            (41, 27, 0i32),
            (0, 4, 60),
            (41, 4, 12),
            (0, 3, 32),
            (41, 39, 2),
            (0, 14, 1),
            (41, 14, 1),
            (6, 3, 120),
            (6, 16, 5),
            (6, 17, 7),
        ] {
            assert_eq!(setsockopt(h, level, key, ptr(&mut v), 4), 0);
            let mut out = -1i32;
            assert_eq!(getsockopt(h, level, key, ptr(&mut out), ptr(&mut 4i32)), 0);
            assert_eq!(out, v);
        }
        assert_eq!(setsockopt(h, 0, 4, ptr(&mut 0i32), 4), -1);
        assert_eq!(WSAGetLastError(), 10022);
        assert_eq!(bind(h, ptr(&mut mapped), 28), 0);
        assert_eq!(closesocket(h), 0);
    }

    #[test]
    fn select_poll_and_events_observe_the_same_datagram() {
        let _guard = SERIAL.lock();
        let rx = socket(AF_INET, SOCK_DGRAM, 0);
        let tx = socket(AF_INET, SOCK_DGRAM, 0);
        let mut dst = SockAddrIn::new([127, 0, 0, 1], 49011);
        assert_eq!(bind(rx, ptr(&mut dst), 16), 0);
        let mut event = WSACreateEvent();
        assert_eq!(WSAEventSelect(rx, event, 1), 0);
        assert_eq!(WSAWaitForMultipleEvents(1, ptr(&mut event), 0, 0, 0), 258);
        assert_eq!(
            sendto(tx, b"abc".as_ptr() as u64, 3, 0, ptr(&mut dst), 16),
            3
        );
        assert_eq!(WSAWaitForMultipleEvents(1, ptr(&mut event), 0, 0, 0), 0);
        let mut set = [1u64, rx];
        let mut time = TimeVal {
            tv_sec: 0,
            tv_usec: 0,
        };
        assert_eq!(select(0, ptr(&mut set), 0, 0, ptr(&mut time)), 1);
        assert_eq!(__WSAFDIsSet(rx, ptr(&mut set)), 1);
        let mut poll = [rx, 256];
        assert_eq!(WSAPoll(ptr(&mut poll), 1, 0), 1);
        let mut record = [0u32; 11];
        assert_eq!(WSAEnumNetworkEvents(rx, event, ptr(&mut record)), 0);
        assert_eq!(record[0], 1);
        let mut data = [0u8; 3];
        let mut n = 16u32;
        assert_eq!(
            recvfrom(rx, ptr(&mut data), 3, 0, ptr(&mut dst), ptr(&mut n)),
            3
        );
        assert_eq!(&data, b"abc");
        assert_eq!(WSAPoll(ptr(&mut poll), 1, 0), 0);
        assert_eq!(WSACloseEvent(event), 1);
        assert_eq!(closesocket(rx), 0);
        assert_eq!(closesocket(tx), 0);
    }

    #[test]
    fn completion_pins_scatter_buffers_until_cancel() {
        let _guard = SERIAL.lock();
        let h = socket(AF_INET, SOCK_DGRAM, 0);
        let mut addr = SockAddrIn::new([127, 0, 0, 1], 49012);
        assert_eq!(bind(h, ptr(&mut addr), 16), 0);
        let mut event = WSACreateEvent();
        let mut storage = [0, 0, 0, event];
        let over = ptr(&mut storage);
        let mut data = [0u8; 8];
        let mut buf = WsaBuf {
            buf: ptr(&mut data),
            len: 8,
            _pad: 0,
        };
        assert_eq!(WSARecv(h, ptr(&mut buf), 1, 0, ptr(&mut 0u32), over, 0), -1);
        assert_eq!(WSAGetLastError(), 997);
        assert!(range_pinned(buf.buf, 8));
        assert_eq!(overlapped::cancel(h, over, false), Ok(()));
        assert_eq!(overlapped::status(h, over), Err(995));
        assert_eq!(storage[0], wws_nt_status(995));
        assert!(!range_pinned(buf.buf, 8));
        assert_eq!(WSAWaitForMultipleEvents(1, ptr(&mut event), 0, 0, 0), 0);
        assert_eq!(WSACloseEvent(event), 1);
        assert_eq!(closesocket(h), 0);
    }

    #[test]
    fn linked_address_and_service_records() {
        let _guard = SERIAL.lock();
        let mut head = 0u64;
        assert_eq!(
            getaddrinfo(
                c"localhost".as_ptr() as u64,
                c"https".as_ptr() as u64,
                0,
                ptr(&mut head)
            ),
            0
        );
        let sa = get::<u64>(head + 32).unwrap();
        let mut name = [0u8; 32];
        let mut service = [0u8; 8];
        assert_eq!(
            getnameinfo(sa, 16, ptr(&mut name), 32, ptr(&mut service), 8, 0),
            0
        );
        assert_eq!(&name[..10], b"127.0.0.1\0");
        assert_eq!(&service[..4], b"443\0");
        freeaddrinfo(head);
        assert_eq!(wws_freeaddrinfo(rt::pid(), head), 0);
        let s = getservbyname(c"https".as_ptr() as u64, 0);
        assert_ne!(s, 0);
        assert_eq!(get::<u16>(s + 24), Some(htons(443)));
        assert_eq!(getservbyport(htons(443) as i32, 0), s);
        assert_ne!(gethostbyname(c"localhost".as_ptr() as u64), 0);
    }

    #[test]
    fn namespace_query_and_table_sizing() {
        let _guard = SERIAL.lock();
        let mut query = [0u64; 15];
        let mut name: Vec<u16> = "localhost\0".encode_utf16().collect();
        query[0] = 120;
        query[1] = name.as_mut_ptr() as u64;
        query[5] = 12;
        let mut handle = 0u64;
        assert_eq!(
            WSALookupServiceBeginW(ptr(&mut query), 272, ptr(&mut handle)),
            0
        );
        let mut n = 0u32;
        assert_eq!(WSALookupServiceNextW(handle, 0, ptr(&mut n), 0), -1);
        assert_eq!(WSAGetLastError(), 10014);
        let mut data = vec![0u8; n as usize];
        assert_eq!(
            WSALookupServiceNextW(handle, 0, ptr(&mut n), data.as_mut_ptr() as u64),
            0
        );
        assert_eq!(data[88], 1);
        assert_eq!(WSALookupServiceEnd(handle), 0);
        assert_eq!(GetAdaptersAddresses(0, 0, 0, 0, ptr(&mut n)), 111);
        data.resize(n as usize, 0);
        assert_eq!(
            GetAdaptersAddresses(0, 0, 0, data.as_mut_ptr() as u64, ptr(&mut n)),
            0
        );
        let h = socket(AF_INET, SOCK_STREAM, 0);
        let mut sa = SockAddrIn::new([127, 0, 0, 1], 49013);
        assert_eq!(bind(h, ptr(&mut sa), 16), 0);
        assert_eq!(listen(h, 1), 0);
        assert_eq!(GetTcpTable2(0, ptr(&mut n), 1), 122);
        assert!(n >= 32);
        data.resize(n as usize, 0);
        assert_eq!(GetTcpTable2(data.as_mut_ptr() as u64, ptr(&mut n), 1), 0);
        assert_eq!(data[4], 2);
        assert_eq!(closesocket(h), 0);
    }

    #[test]
    fn extension_lookup_returns_the_guest_entry_point() {
        let _guard = SERIAL.lock();
        let h = socket(AF_INET, SOCK_STREAM, 0);
        let mut guid = [0x4660ddf325a207b9u64, 0x3e06748ce576e98eu64];
        let mut address = 0u64;
        let mut size = 0u32;
        let mut lookup = |n| {
            WSAIoctl(
                h,
                0xc8000006,
                ptr(&mut guid),
                16,
                ptr(&mut address),
                n,
                ptr(&mut size),
                0,
                0,
            )
        };
        assert_eq!(lookup(7), -1);
        assert_eq!(WSAGetLastError(), WSAEFAULT);
        assert_eq!(lookup(8), 0);
        assert_eq!(size, 8);
        assert_eq!(address, ConnectEx as *const () as u64);
        assert_eq!(closesocket(h), 0);
    }
}
