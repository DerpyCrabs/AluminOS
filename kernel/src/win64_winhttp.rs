//! Native WINHTTP.dll bridge backed by AluminOS's kernel HTTPS stack.
#![forbid(unsafe_code)]
#![allow(non_snake_case)]

use crate::arch::win64::win64_fn;
use crate::browser_http::{self, KernelHttpError};
use crate::win64_extended::{copy, fail, get, kernel, put, read_bytes, wide};
use crate::win64_runtime::cp2077 as rt;
use alloc::{string::String, vec, vec::Vec};
use aluminos_win64::winhttp::{
    self, ERROR_INSUFFICIENT_BUFFER, ERROR_INVALID_HANDLE, ERROR_INVALID_PARAMETER,
    ERROR_WINHTTP_AUTODETECTION_FAILED, ERROR_WINHTTP_CANNOT_CONNECT,
    ERROR_WINHTTP_INVALID_SERVER_RESPONSE, ERROR_WINHTTP_INVALID_URL,
    ERROR_WINHTTP_NAME_NOT_RESOLVED, ERROR_WINHTTP_SECURE_FAILURE, ERROR_WINHTTP_TIMEOUT,
    HeaderQueryResult, PreparedRequest, WINHTTP_ACCESS_TYPE_NO_PROXY, WINHTTP_QUERY_CUSTOM,
    WINHTTP_QUERY_RAW_HEADERS, WinHttpHandleTable,
};
use spin::Mutex;

static HANDLES: Mutex<WinHttpHandleTable> = Mutex::new(WinHttpHandleTable::new());
static PUBLIC_ROOTS: spin::Once<Option<Vec<Vec<u8>>>> = spin::Once::new();

pub(crate) fn reset_process_state() {
    HANDLES.lock().clear();
}

/// Performs a synchronous native HTTPS GET from kernel/Win64 thread context
/// using AluminOS's native TLS 1.3 + DNS + HTTP/1.1 worker channel.
pub(crate) fn fetch_https_bytes(
    host: &str,
    path: &str,
    timeout_ms: u32,
) -> Result<Vec<u8>, &'static str> {
    let Some(channel) = browser_http::global() else {
        return Err("https-channel-unavailable");
    };
    let mut request = PreparedRequest {
        host: String::from(host),
        authority: String::from(host),
        port: 443,
        secure: true,
        method: String::from("GET"),
        path: String::from(path),
        headers: vec![
            (String::from("User-Agent"), String::from("Valve/Steam HTTP Client 1.0")),
            (String::from("Accept"), String::from("*/*")),
        ],
        body: Vec::new(),
        timeout_ms,
    };
    let submit = |req| match submit_prepared_in_kernel(req) {
        Ok(SubmitOutcome::Submitted { key, .. }) => Ok(key),
        Err(ERROR_WINHTTP_SECURE_FAILURE) => Err("https-roots-unavailable"),
        _ => Err("https-submit-failed"),
    };
    let mut key = submit(request.clone())?;
    let mut hops = 0;
    let deadline = rt::now_ns().saturating_add(u64::from(timeout_ms.max(10_000)) * 1_000_000);
    loop {
        if let Some(resp) = channel.poll_kernel(key) {
            if resp.error.is_some() {
                return Err("https-request-failed");
            }
            if request.follow_redirect(resp.status, &resp.headers, hops).map_err(|_| "https-redirect-failed")? {
                if rt::now_ns() >= deadline {
                    return Err("https-timeout");
                }
                hops += 1;
                key = submit(request.clone())?;
                continue;
            }
            if !(200..300).contains(&resp.status) {
                return Err("https-non-2xx");
            }
            return Ok(resp.body);
        }
        if channel.finished() {
            channel.abandon_kernel(key);
            return Err("https-channel-closed");
        }
        if rt::now_ns() >= deadline {
            channel.abandon_kernel(key);
            return Err("https-timeout");
        }
        rt::sleep(2);
    }
}

fn cached_public_roots() -> Option<Vec<Vec<u8>>> {
    PUBLIC_ROOTS
        .call_once(|| aluminos_tls::public_roots().ok())
        .clone()
}

fn read_wide_counted(ptr: u64, len: u32) -> Option<String> {
    if ptr == 0 || len == 0 {
        return None;
    }
    if len == u32::MAX {
        return wide(ptr);
    }
    let count = (len as usize).min(65536);
    let mut units = Vec::with_capacity(count);
    for i in 0..count {
        let Some(unit) = get::<u16>(ptr.wrapping_add((i * 2) as u64)) else {
            return None;
        };
        if unit == 0 {
            break;
        }
        units.push(unit);
    }
    Some(String::from_utf16_lossy(&units))
}

fn map_kernel_http_error(error: KernelHttpError) -> u32 {
    match error {
        KernelHttpError::CannotConnect => ERROR_WINHTTP_CANNOT_CONNECT,
        KernelHttpError::NameNotResolved => ERROR_WINHTTP_NAME_NOT_RESOLVED,
        KernelHttpError::Timeout => ERROR_WINHTTP_TIMEOUT,
        KernelHttpError::SecureFailure => ERROR_WINHTTP_SECURE_FAILURE,
        KernelHttpError::InvalidUrl => ERROR_WINHTTP_INVALID_URL,
        KernelHttpError::InvalidServerResponse => ERROR_WINHTTP_INVALID_SERVER_RESPONSE,
    }
}

#[derive(Clone, Copy)]
enum SubmitOutcome {
    Deferred,
    Submitted {
        key: aluminos_http::worker::Key,
        timeout_ms: u32,
    },
}

#[derive(Clone, Copy)]
enum PollOutcome {
    Pending,
    Redirect(aluminos_http::worker::Key),
    Done(Result<(), u32>),
}

fn submit_prepared_in_kernel(req: PreparedRequest) -> Result<SubmitOutcome, u32> {
    let Some(channel) = browser_http::global() else {
        return Err(ERROR_WINHTTP_CANNOT_CONNECT);
    };
    let roots = if req.secure {
        let Some(roots) = cached_public_roots() else {
            return Err(ERROR_WINHTTP_SECURE_FAILURE);
        };
        roots
    } else {
        Vec::new()
    };
    let timeout_ms = req.timeout_ms.max(5_000);
    let method_log = req.method.clone();
    let authority_log = req.authority.clone();
    let path_log = String::from(req.path.split('?').next().unwrap_or("/"));
    let dns_server = browser_http::active_dns_server();
    let destination = if req.secure {
        aluminos_http::worker::Destination::Resolve {
            server_name: req.host,
            authority: req.authority.into_bytes(),
            port: req.port,
            dns_server,
        }
    } else {
        aluminos_http::worker::Destination::ResolvePlain {
            server_name: req.host,
            authority: req.authority.into_bytes(),
            port: req.port,
            dns_server,
        }
    };
    let work = aluminos_http::worker::Work {
        destination,
        request: aluminos_http::client::Request {
            method: req.method.into_bytes(),
            path: req.path.into_bytes(),
            headers: req
                .headers
                .iter()
                .map(|(k, v)| aluminos_http::Header::new(k.as_bytes(), v.as_bytes()))
                .collect(),
            body: req.body,
        },
        roots,
        limits: aluminos_http::client::Limits::unbounded(),
    };
    crate::application_runtime::log_line(format_args!(
        "AluminOS: winhttp-send scheme={} method={method_log} host={authority_log} path={path_log}",
        if req.secure { "https" } else { "http" }
    ));
    let key = channel
        .submit_kernel(work)
        .map_err(|_| ERROR_WINHTTP_CANNOT_CONNECT)?;
    Ok(SubmitOutcome::Submitted { key, timeout_ms })
}

fn await_submitted(
    request: u64,
    mut key: aluminos_http::worker::Key,
    timeout_ms: u32,
) -> Result<(), u32> {
    let mut hops = 0;
    let deadline = kernel(|_| rt::now_ns().saturating_add(u64::from(timeout_ms) * 1_000_000));
    loop {
        let outcome = kernel(|_| {
            let Some(channel) = browser_http::global() else {
                return PollOutcome::Done(Err(ERROR_WINHTTP_CANNOT_CONNECT));
            };
            if rt::is_process_exiting() {
                channel.abandon_kernel(key);
                return PollOutcome::Done(Err(12017)); // ERROR_WINHTTP_OPERATION_CANCELLED
            }
            if let Some(resp) = channel.poll_kernel(key) {
                if let Some(err) = resp.error {
                    let code = map_kernel_http_error(err);
                    crate::application_runtime::log_line(format_args!(
                        "AluminOS: winhttp-err key={} err={err:?} win32={code}",
                        key.get()
                    ));
                    return PollOutcome::Done(Err(code));
                }
                let status = resp.status;
                if matches!(status, 301 | 302 | 303 | 307 | 308) {
                    let next = HANDLES.lock().redirect_download(request, status, &resp.headers, hops);
                    match next {
                        Ok(Some(req)) => return match submit_prepared_in_kernel(req) {
                            Ok(SubmitOutcome::Submitted { key, .. }) => PollOutcome::Redirect(key),
                            Ok(SubmitOutcome::Deferred) => PollOutcome::Done(Err(ERROR_WINHTTP_INVALID_SERVER_RESPONSE)),
                            Err(code) => PollOutcome::Done(Err(code)),
                        },
                        Err(code) => return PollOutcome::Done(Err(code)),
                        Ok(None) => {}
                    }
                }
                let body_len = resp.body.len();
                crate::application_runtime::log_line(format_args!(
                    "AluminOS: winhttp-ok key={} status={status} bytes={body_len}",
                    key.get()
                ));
                let res = HANDLES
                    .lock()
                    .complete_send(request, resp.status, resp.headers, resp.body);
                return PollOutcome::Done(res);
            }
            if channel.finished() {
                channel.abandon_kernel(key);
                return PollOutcome::Done(Err(ERROR_WINHTTP_CANNOT_CONNECT));
            }
            if rt::now_ns() >= deadline {
                channel.abandon_kernel(key);
                crate::application_runtime::log_line(format_args!(
                    "AluminOS: winhttp-timeout key={} timeout_ms={timeout_ms}",
                    key.get()
                ));
                return PollOutcome::Done(Err(ERROR_WINHTTP_TIMEOUT));
            }
            PollOutcome::Pending
        });
        match outcome {
            PollOutcome::Done(res) => return res,
            PollOutcome::Pending => rt::sleep(2),
            PollOutcome::Redirect(next) => {
                key = next;
                hops += 1;
            }
        }
    }
}

fn write_wide_query_value(
    text: &str,
    already_nul_terminated: bool,
    buffer: u64,
    buffer_len_ptr: u64,
    index_ptr: u64,
) -> Result<(), u32> {
    let Some(cap) = get::<u32>(buffer_len_ptr) else {
        return Err(ERROR_INVALID_PARAMETER);
    };
    let mut units: Vec<u16> = text.encode_utf16().collect();
    if !already_nul_terminated {
        units.push(0);
    }
    let required_bytes = (units.len() * 2) as u32;
    if buffer == 0 || cap < required_bytes {
        put(buffer_len_ptr, required_bytes);
        return Err(ERROR_INSUFFICIENT_BUFFER);
    }
    copy(buffer, &units);
    let written_bytes = units.len().saturating_sub(1).saturating_mul(2) as u32;
    put(buffer_len_ptr, written_bytes);
    if let Some(idx) = get::<u32>(index_ptr) {
        put(index_ptr, idx.wrapping_add(1));
    }
    Ok(())
}

win64_fn! {
pub(crate) fn WinHttpOpen(
    agent: u64,
    _access_type: u32,
    _proxy_name: u64,
    _proxy_bypass: u64,
    _flags: u32,
) -> u64 {
    let result = kernel(|_| {
        let ua = if agent != 0 { wide(agent) } else { None };
        HANDLES.lock().open_session(ua.as_deref())
    });
    match result {
        Ok(h) => h,
        Err(code) => fail(code) as u64,
    }
}

pub(crate) fn WinHttpConnect(
    session: u64,
    server_name: u64,
    server_port: u16,
    _reserved: u32,
) -> u64 {
    let result = kernel(|_| {
        let Some(host) = wide(server_name) else {
            return Err(ERROR_INVALID_PARAMETER);
        };
        HANDLES.lock().connect(session, &host, server_port)
    });
    match result {
        Ok(h) => h,
        Err(code) => fail(code) as u64,
    }
}

pub(crate) fn WinHttpOpenRequest(
    connect: u64,
    verb: u64,
    object_name: u64,
    _version: u64,
    _referrer: u64,
    _accept_types: u64,
    flags: u32,
) -> u64 {
    let result = kernel(|_| {
        let verb = if verb != 0 { wide(verb) } else { None };
        let object = if object_name != 0 {
            wide(object_name)
        } else {
            None
        };
        HANDLES
            .lock()
            .open_request(connect, verb.as_deref(), object.as_deref(), flags)
    });
    match result {
        Ok(h) => h,
        Err(code) => fail(code) as u64,
    }
}

pub(crate) fn WinHttpAddRequestHeaders(
    request: u64,
    headers: u64,
    headers_len: u32,
    _modifiers: u32,
) -> u32 {
    let result = kernel(|_| {
        let Some(raw) = read_wide_counted(headers, headers_len) else {
            return Err(ERROR_INVALID_PARAMETER);
        };
        HANDLES.lock().add_request_headers(request, &raw)
    });
    match result {
        Ok(()) => 1,
        Err(code) => fail(code),
    }
}

pub(crate) fn WinHttpSendRequest(
    request: u64,
    headers: u64,
    headers_len: u32,
    optional: u64,
    optional_len: u32,
    total_len: u32,
    _context: usize,
) -> u32 {
    let outcome = kernel(|_| {
        let extra = read_wide_counted(headers, headers_len);
        let mut body = vec![0u8; optional_len as usize];
        if optional_len > 0 && !read_bytes(optional, &mut body) {
            return Err(ERROR_INVALID_PARAMETER);
        }
        let staged = HANDLES
            .lock()
            .stage_send(request, extra.as_deref(), &body, total_len)?;
        match staged {
            Some(prepared) => submit_prepared_in_kernel(prepared),
            None => Ok(SubmitOutcome::Deferred),
        }
    });
    match outcome {
        Ok(SubmitOutcome::Deferred) => 1,
        Ok(SubmitOutcome::Submitted { key, timeout_ms }) => {
            match await_submitted(request, key, timeout_ms) {
                Ok(()) => 1,
                Err(code) => fail(code),
            }
        }
        Err(code) => fail(code),
    }
}

pub(crate) fn WinHttpWriteData(
    request: u64,
    buffer: u64,
    to_write: u32,
    written_out: u64,
) -> u32 {
    let result = kernel(|_| {
        let mut chunk = vec![0u8; to_write as usize];
        if to_write > 0 && !read_bytes(buffer, &mut chunk) {
            return Err(ERROR_INVALID_PARAMETER);
        }
        HANDLES.lock().write_data(request, &chunk)
    });
    match result {
        Ok(n) => {
            put(written_out, n as u32);
            1
        }
        Err(code) => fail(code),
    }
}

pub(crate) fn WinHttpReceiveResponse(request: u64, _reserved: u64) -> u32 {
    let outcome = kernel(|_| {
        let pending = HANDLES.lock().prepare_pending_send(request)?;
        match pending {
            Some(prepared) => submit_prepared_in_kernel(prepared),
            None => Ok(SubmitOutcome::Deferred),
        }
    });
    match outcome {
        Ok(SubmitOutcome::Submitted { key, timeout_ms }) => {
            if let Err(code) = await_submitted(request, key, timeout_ms) {
                return fail(code);
            }
        }
        Ok(SubmitOutcome::Deferred) => {}
        Err(code) => return fail(code),
    }
    match kernel(|_| HANDLES.lock().mark_received(request)) {
        Ok(()) => 1,
        Err(code) => fail(code),
    }
}

pub(crate) fn WinHttpQueryHeaders(
    request: u64,
    info_level: u32,
    name: u64,
    buffer: u64,
    buffer_len_ptr: u64,
    index_ptr: u64,
) -> u32 {
    if buffer_len_ptr == 0 {
        return fail(ERROR_INVALID_PARAMETER);
    }
    let query_id = info_level & 0xffff;
    let result = kernel(|_| {
        let custom = if query_id == WINHTTP_QUERY_CUSTOM && name != 0 {
            wide(name)
        } else {
            None
        };
        let queried = HANDLES
            .lock()
            .query_headers_at(request, info_level, custom.as_deref(), get::<u32>(index_ptr).unwrap_or(0))?;
        match queried {
            HeaderQueryResult::Number(value) => {
                let Some(cap) = get::<u32>(buffer_len_ptr) else {
                    return Err(ERROR_INVALID_PARAMETER);
                };
                put(buffer_len_ptr, 4u32);
                if buffer == 0 || cap < 4 {
                    return Err(ERROR_INSUFFICIENT_BUFFER);
                }
                put(buffer, value);
                if let Some(idx) = get::<u32>(index_ptr) {
                    put(index_ptr, idx.wrapping_add(1));
                }
                Ok(())
            }
            HeaderQueryResult::Text(text) => write_wide_query_value(
                &text,
                query_id == WINHTTP_QUERY_RAW_HEADERS,
                buffer,
                buffer_len_ptr,
                index_ptr,
            ),
        }
    });
    match result {
        Ok(()) => 1,
        Err(code) => fail(code),
    }
}

pub(crate) fn WinHttpQueryDataAvailable(request: u64, avail_out: u64) -> u32 {
    if avail_out == 0 {
        return fail(ERROR_INVALID_PARAMETER);
    }
    match kernel(|_| HANDLES.lock().available_bytes(request)) {
        Ok(avail) => {
            put(avail_out, avail.min(u32::MAX as usize) as u32);
            1
        }
        Err(code) => fail(code),
    }
}

pub(crate) fn WinHttpReadData(
    request: u64,
    buffer: u64,
    to_read: u32,
    read_out: u64,
) -> u32 {
    if to_read > 0 && buffer == 0 {
        return fail(ERROR_INVALID_PARAMETER);
    }
    let result = kernel(|_| {
        let bytes = HANDLES.lock().read_body(request, to_read as usize)?;
        if !bytes.is_empty() {
            copy(buffer, &bytes);
        }
        Ok(bytes.len() as u32)
    });
    match result {
        Ok(n) => {
            put(read_out, n);
            1
        }
        Err(code) => fail(code),
    }
}

pub(crate) fn WinHttpSetOption(
    handle: u64,
    option: u32,
    buffer: u64,
    buffer_len: u32,
) -> u32 {
    if handle == 0 {
        return 1;
    }
    let timeout_ms = if buffer != 0 && buffer_len >= 4 {
        get::<u32>(buffer).unwrap_or(0)
    } else {
        0
    };
    match kernel(|_| HANDLES.lock().set_timeout_option(handle, option, timeout_ms)) {
        Ok(()) => 1,
        Err(code) => fail(code),
    }
}

pub(crate) fn WinHttpCloseHandle(handle: u64) -> u32 {
    if kernel(|_| HANDLES.lock().close(handle)) {
        1
    } else {
        fail(ERROR_INVALID_HANDLE)
    }
}

pub(crate) fn WinHttpDetectAutoProxyConfigUrl(_flags: u32, out_url: u64) -> u32 {
    if out_url != 0 {
        put(out_url, 0u64);
    }
    fail(ERROR_WINHTTP_AUTODETECTION_FAILED)
}

pub(crate) fn WinHttpGetDefaultProxyConfiguration(proxy_info: u64) -> u32 {
    if proxy_info == 0 {
        return fail(ERROR_INVALID_PARAMETER);
    }
    put(proxy_info, [0u8; 24]);
    put(proxy_info, WINHTTP_ACCESS_TYPE_NO_PROXY);
    1
}

pub(crate) fn WinHttpGetIEProxyConfigForCurrentUser(proxy_config: u64) -> u32 {
    if proxy_config == 0 {
        return fail(ERROR_INVALID_PARAMETER);
    }
    // WINHTTP_CURRENT_USER_IE_PROXY_CONFIG (32 bytes on x64): direct connection, no proxy.
    put(proxy_config, [0u8; 32]);
    1
}

pub(crate) fn WinHttpGetProxyForUrl(
    _session: u64,
    _url: u64,
    _auto_opts: u64,
    proxy_info: u64,
) -> u32 {
    if proxy_info == 0 {
        return fail(ERROR_WINHTTP_AUTODETECTION_FAILED);
    }
    // WINHTTP_PROXY_INFO (24 bytes on x64): WINHTTP_ACCESS_TYPE_NO_PROXY.
    put(proxy_info, [0u8; 24]);
    put(proxy_info, WINHTTP_ACCESS_TYPE_NO_PROXY);
    1
}

pub(crate) fn WinHttpCrackUrl(
    url_ptr: u64,
    url_len: u32,
    _flags: u32,
    comp_ptr: u64,
) -> u32 {
    if url_ptr == 0 || comp_ptr == 0 {
        return fail(ERROR_INVALID_PARAMETER);
    }
    let struct_size = get::<u32>(comp_ptr).unwrap_or(0);
    if struct_size < 104 {
        return fail(ERROR_INVALID_PARAMETER);
    }
    let result = kernel(|_| {
        let len = if url_len == 0 { u32::MAX } else { url_len };
        let Some(url) = read_wide_counted(url_ptr, len) else {
            return Err(ERROR_INVALID_PARAMETER);
        };
        let cracked = winhttp::crack_url(&url)?;
        // URL_COMPONENTS offsets on x64 (104 bytes):
        // +0  dwStructSize (u32)
        // +8  lpszScheme (u64), +16 dwSchemeLength (u32), +20 nScheme (i32)
        // +24 lpszHostName (u64), +32 dwHostNameLength (u32), +36 nPort (u16)
        // +40 lpszUserName (u64), +48 dwUserNameLength (u32)
        // +56 lpszPassword (u64), +64 dwPasswordLength (u32)
        // +72 lpszUrlPath (u64), +80 dwUrlPathLength (u32)
        // +88 lpszExtraInfo (u64), +96 dwExtraInfoLength (u32)
        let write_field = |dst_off: u64, len_off: u64, val: &str| {
            let dst = get::<u64>(comp_ptr + dst_off).unwrap_or(0);
            let cap = get::<u32>(comp_ptr + len_off).unwrap_or(0);
            let units: Vec<u16> = val.encode_utf16().collect();
            if dst != 0 && cap > 0 {
                let n = units.len().min((cap - 1) as usize);
                copy(dst, &units[..n]);
                put(dst + (n * 2) as u64, 0u16);
                put(comp_ptr + len_off, n as u32);
            } else if cap != 0 {
                put(comp_ptr + len_off, units.len() as u32);
            }
        };
        put(comp_ptr + 20, cracked.scheme_id);
        put(comp_ptr + 36, cracked.port);
        write_field(8, 16, &cracked.scheme);
        write_field(24, 32, &cracked.host);
        write_field(40, 48, "");
        write_field(56, 64, "");
        write_field(72, 80, &cracked.path);
        write_field(88, 96, &cracked.extra);
        Ok(())
    });
    match result {
        Ok(()) => 1,
        Err(code) => fail(code),
    }
}

// --- WinINet (wininet.dll) bridge backed by the same kernel HTTP/HTTPS stack ---

pub(crate) fn InternetOpenW(
    agent: u64,
    access_type: u32,
    proxy_name: u64,
    proxy_bypass: u64,
    flags: u32,
) -> u64 {
    WinHttpOpen(agent, access_type, proxy_name, proxy_bypass, flags)
}

pub(crate) fn InternetConnectW(
    session: u64,
    server_name: u64,
    server_port: u16,
    _username: u64,
    _password: u64,
    _service: u32,
    _flags: u32,
    _context: usize,
) -> u64 {
    WinHttpConnect(session, server_name, server_port, 0)
}

pub(crate) fn HttpOpenRequestW(
    connect: u64,
    verb: u64,
    object_name: u64,
    version: u64,
    referrer: u64,
    accept_types: u64,
    flags: u32,
    _context: usize,
) -> u64 {
    // INTERNET_FLAG_SECURE (0x0080_0000) matches WINHTTP_FLAG_SECURE (0x0080_0000).
    WinHttpOpenRequest(connect, verb, object_name, version, referrer, accept_types, flags)
}

pub(crate) fn HttpAddRequestHeadersW(
    request: u64,
    headers: u64,
    headers_len: u32,
    modifiers: u32,
) -> u32 {
    WinHttpAddRequestHeaders(request, headers, headers_len, modifiers)
}

pub(crate) fn HttpSendRequestW(
    request: u64,
    headers: u64,
    headers_len: u32,
    optional: u64,
    optional_len: u32,
) -> u32 {
    if WinHttpSendRequest(request, headers, headers_len, optional, optional_len, optional_len, 0) == 0 {
        return 0;
    }
    WinHttpReceiveResponse(request, 0)
}

pub(crate) fn HttpQueryInfoW(
    request: u64,
    info_level: u32,
    buffer: u64,
    buffer_len: u64,
    index: u64,
) -> u32 {
    // WinINet HTTP_QUERY_* numeric constants match WinHTTP WINHTTP_QUERY_*.
    WinHttpQueryHeaders(request, info_level, 0, buffer, buffer_len, index)
}

pub(crate) fn InternetQueryDataAvailable(
    file: u64,
    bytes_available_out: u64,
    _flags: u32,
    _context: usize,
) -> u32 {
    WinHttpQueryDataAvailable(file, bytes_available_out)
}

pub(crate) fn InternetReadFile(
    file: u64,
    buffer: u64,
    to_read: u32,
    read_out: u64,
) -> u32 {
    WinHttpReadData(file, buffer, to_read, read_out)
}

pub(crate) fn InternetCloseHandle(handle: u64) -> u32 {
    WinHttpCloseHandle(handle)
}

pub(crate) fn InternetCrackUrlW(
    url_ptr: u64,
    url_len: u32,
    flags: u32,
    comp_ptr: u64,
) -> u32 {
    WinHttpCrackUrl(url_ptr, url_len, flags, comp_ptr)
}

pub(crate) fn InternetSetOptionW(
    handle: u64,
    option: u32,
    buffer: u64,
    buffer_len: u32,
) -> u32 {
    WinHttpSetOption(handle, option, buffer, buffer_len)
}
}
