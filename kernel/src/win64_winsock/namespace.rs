//! Guest lifetimes for address lists, thread buffers and namespace queries.
use super::*;

pub(super) fn table(mut encode: impl FnMut(&mut [u8]) -> WwsResult) -> Result<Vec<u8>, u32> {
    let mut b = Vec::new();
    loop {
        let r = encode(&mut b);
        if r.error == 0 {
            b.truncate(r.value as usize);
            return Ok(b);
        }
        if r.error != 122 || r.value as usize <= b.len() {
            return Err(r.error);
        }
        b.resize(r.value as usize, 0);
    }
}

fn output(buffer: u64, size: u64, encode: impl Fn(&mut [u8]) -> WwsResult) -> u32 {
    kernel(|_| {
        let Some(cap) = get::<u32>(size) else {
            return 87;
        };
        let mut b = Vec::new();
        let mut r = encode(&mut b);
        if buffer != 0 && r.value <= u64::from(cap) && matches!(r.error, 111 | 122) {
            b.resize(r.value as usize, 0);
            r = encode(&mut b);
        }
        put(size, r.value as u32);
        if r.error == 0 && !copy(buffer, &b[..r.value as usize]) {
            return 87;
        }
        r.error
    })
}

pub(super) fn thread_buffer(kind: u32) -> Result<u64, i32> {
    let pid = owner();
    let tid = rt::tid();
    let r = wws_thread_buffer(pid, tid, kind, 0);
    if r.error != 122 {
        return value(r);
    }
    let base = rt::alloc(r.value as usize, true);
    if base == 0 {
        return Err(10055);
    }
    let r = wws_thread_buffer(pid, tid, kind, base);
    if r.value != base {
        rt::free(base);
    }
    value(r)
}

pub(super) fn service(name: u64, n: u16, proto: u64) -> Result<u64, i32> {
    let base = thread_buffer(2)?;
    let mut out = [0; 64];
    let name = text(name, false)?;
    let proto = text(proto, false)?;
    value(wws_service(
        name.as_bytes(),
        n,
        proto.as_bytes(),
        base,
        &mut out,
    ))?;
    copy(base, &out);
    Ok(base)
}

struct Query {
    pid: u32,
    id: u64,
}
struct OwnedQuery(Query);

impl core::ops::Deref for OwnedQuery {
    type Target = Query;
    fn deref(&self) -> &Query {
        &self.0
    }
}

impl Drop for OwnedQuery {
    fn drop(&mut self) {
        wws_resolve_end(self.0.pid, self.0.id);
        wake_network_worker();
    }
}

impl Query {
    fn begin(node: u64, svc: u64, mut hints: WwsHints) -> Result<OwnedQuery, i32> {
        hints.node_null = node == 0;
        hints.service_null = svc == 0;
        let name = text(node, hints.wide)?;
        let service = text(svc, hints.wide)?;
        let pid = owner();
        let r = wws_resolve_begin(pid, hints, name.as_bytes(), service.as_bytes(), now_ms());
        if r.error != 997 {
            value(r)?;
        } else {
            wake_network_worker();
        }
        Ok(OwnedQuery(Self { pid, id: r.value }))
    }

    fn result(&self, flags: u32, base: u64, bytes: &mut [u8]) -> WwsResult {
        loop {
            let epoch = socket_epoch_in_kernel();
            let r = wws_resolve_next(self.pid, self.id, flags, base, bytes);
            if r.error != 997 {
                return r;
            }
            if rt::is_process_exiting() || browser_http::global().is_some_and(|ch| ch.finished()) {
                return WwsResult {
                    value: 0,
                    error: 11002,
                };
            }
            wait_for_socket_activity(epoch, 10_000_000);
        }
    }
}

pub(super) fn addrinfo(
    node: u64,
    service: u64,
    hints: u64,
    res: u64,
    is_wide: bool,
) -> Result<u64, i32> {
    if !put(res, 0u64) {
        return Err(WSAEFAULT);
    }
    let [flags, family, socket_type, protocol] = get::<[u32; 4]>(hints).unwrap_or_default();
    let q = Query::begin(
        node,
        service,
        WwsHints {
            flags,
            family,
            socket_type,
            protocol,
            wide: is_wide,
            ..Default::default()
        },
    )?;
    let probe = q.result(0, 0, &mut []);
    if probe.error != 10014 || probe.value == 0 {
        return value(probe);
    }
    let mut output = vec![0; probe.value as usize];
    let base = rt::alloc(output.len(), false);
    if base == 0 {
        return Err(10055);
    }
    if let Err(e) = value(q.result(0, base, &mut output)) {
        rt::free(base);
        return Err(e);
    }
    copy(base, &output);
    put(res, base);
    Ok(0)
}

pub(super) fn free(head: u64) {
    let address = wws_freeaddrinfo(rt::pid(), head);
    if address != 0 {
        rt::free(address);
    }
}

pub(super) fn host(name: u64) -> Result<u64, i32> {
    let q = Query::begin(
        name,
        0,
        WwsHints {
            kind: 1,
            ..Default::default()
        },
    )?;
    let base = thread_buffer(1)?;
    let mut bytes = [0; 512];
    value(q.result(0, base, &mut bytes))?;
    copy(base, &bytes);
    Ok(base)
}

pub(super) fn nameinfo(
    sa: u64,
    len: i32,
    host: u64,
    hn: u32,
    svc: u64,
    sn: u32,
    wide: bool,
) -> Result<u64, i32> {
    let bytes = address(sa, len)?;
    let width = if wide { 2 } else { 1 };
    let mut h = [0; 128];
    let mut s = [0; 16];
    let field = |p: u64, n: u32, max: usize| -> Result<usize, i32> {
        if p == 0 {
            Ok(0)
        } else if n == 0 {
            Err(WSAEFAULT)
        } else {
            Ok(max.min(n as usize * width))
        }
    };
    let h = &mut h[..field(host, hn, 128)?];
    let s = &mut s[..field(svc, sn, 16)?];
    value(wws_getnameinfo(&bytes, wide, h, s))?;
    for (p, b) in [(host, h), (svc, s)] {
        if p != 0 {
            let end = b
                .chunks_exact(width)
                .position(|unit| unit.iter().all(|&x| x == 0))
                .ok_or(WSAEFAULT)?;
            copy(p, &b[..(end + 1) * width]);
        }
    }
    Ok(0)
}

win64_fn! {
pub(crate) fn GetAdaptersAddresses(
    family: u32,
    flags: u32,
    reserved: u64,
    buffer: u64,
    size: u64,
) -> u32 {
    output(buffer, size, |b| {
        wws_get_adapters_addresses(family, flags, reserved, buffer, b)
    })
}
pub(crate) fn GetAdaptersInfo(buffer: u64, size: u64) -> u32 {
    output(buffer, size, wws_get_adapters_info)
}
pub(crate) fn GetNetworkParams(buffer: u64, size: u64) -> u32 {
    output(buffer, size, |b| wws_get_network_params(buffer, b))
}
pub(crate) fn GetTcpTable2(buffer: u64, size: u64, order: i32) -> u32 {
    output(buffer, size, |b| wws_get_tcp_table2(order != 0, b))
}
pub(crate) fn GetIpAddrTable(buffer: u64, size: u64, order: i32) -> u32 {
    output(buffer, size, |b| wws_get_ip_addr_table(order != 0, b))
}
pub(crate) fn GetBestRoute(dest: u32, src: u32, out: u64) -> u32 {
    if out == 0 {
        return 87;
    }
    let mut b = [0; 56];
    let r = kernel(|_| wws_get_best_route(dest, src, &mut b));
    if r.error == 0 {
        copy(out, &b);
    }
    r.error
}
pub(crate) fn NotifyAddrChange(handle: u64, over: u64) -> u32 {
    kernel(|_| {
        let generation = wws_generation();
        if over == 0 {
            if handle != 0 {
                return 87;
            }
            loop {
                let epoch = socket_epoch_in_kernel();
                let r = wws_wait_addr_change(generation, rt::is_process_exiting());
                if r.error != 997 {
                    return r.error;
                }
                wait_for_socket_activity(epoch, 10_000_000);
            }
        }
        if handle == 0 {
            return 87;
        }
        let request = overlapped::request(0, over, 6);
        let result = overlapped::submit(request, |r| {
            wws_notify_addr_change(r.pid, r.tid, r.over, r.event, generation)
        });
        if result == Err(997) {
            put(handle, get::<u64>(over + 24).unwrap_or(0) & !1);
        }
        result.err().unwrap_or(0) as u32
    })
}
pub(crate) fn CancelIPChangeNotify(over: u64) -> i32 {
    finish(
        kernel(|_| value(publish(wws_cancel_ip_change(rt::pid(), over))).map(|_| 1)),
        0,
    ) as i32
}
pub(crate) fn WSALookupServiceBeginW(query: u64, flags: u32, out: u64) -> i32 {
    call(|| {
        if out == 0 || query == 0 || query.checked_add(120).is_none() {
            return Err(WSAEFAULT);
        }
        let name = get::<u64>(query + 8).unwrap_or(0);
        let class = get::<[u8; 16]>(get(query + 16).unwrap_or(0));
        let kind = value(wws_lookup_provider(
            get(query + 40).unwrap_or(0),
            class.as_ref().map_or(&[][..], |c| &c[..]),
            name != 0,
            get(query).unwrap_or(0),
        ))?;
        let q = Query::begin(
            name,
            0,
            WwsHints {
                kind: kind as u32,
                wide: true,
                flags,
                ..Default::default()
            },
        )?;
        if kind == 2 {
            let probe = q.result(flags, 0, &mut []);
            if probe.error != 10014 {
                value(probe)?;
            }
        }
        if !put(out, q.id) {
            return Err(WSAEFAULT);
        }
        // WSALookupServiceEnd now owns the query.
        core::mem::forget(q);
        Ok(0)
    })
}
pub(crate) fn WSALookupServiceNextW(handle: u64, flags: u32, size: u64, buffer: u64) -> i32 {
    call(|| {
        let cap = get::<u32>(size).ok_or(WSAEFAULT)? as usize;
        let q = Query { pid: rt::pid(), id: handle };
        let probe = q.result(flags, 0, &mut []);
        if probe.error != 10014 || probe.value == 0 {
            return value(probe);
        }
        put(size, probe.value as u32);
        if buffer == 0 || cap < probe.value as usize {
            return value(probe);
        }
        let mut bytes = vec![0; probe.value as usize];
        let n = value(q.result(flags, buffer, &mut bytes))?;
        copy(buffer, &bytes[..n as usize]);
        Ok(0)
    })
}
pub(crate) fn WSANSPIoctl(
    handle: u64,
    code: u32,
    _input: u64,
    _in_len: u32,
    _output: u64,
    _out_len: u32,
    written: u64,
    completion: u64,
) -> i32 {
    call(|| {
        let mode = get::<u32>(completion).ok_or(WSAEFAULT)?;
        let over = get::<u64>(completion.checked_add(8).ok_or(WSAEFAULT)?).ok_or(WSAEFAULT)?;
        let r = overlapped::request(handle, over, 7);
        let result = overlapped::submit(r, |req| wws_nsp_ioctl(req, code, mode));
        if result == Err(997) {
            put(written, 0u32);
        }
        result
    })
}
pub(crate) fn WSALookupServiceEnd(handle: u64) -> i32 {
    call(|| value(publish(wws_resolve_end(rt::pid(), handle))))
}
}
