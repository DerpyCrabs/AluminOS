//! WinHTTP and WinINet calls using the kernel HTTP worker.
#![forbid(unsafe_code)]
#![allow(non_snake_case)]

use crate::arch::win64::{win64_fn, win64_fn_ty};
use crate::browser_http;
use crate::derpl_bridge::win64_winhttp::{
    self as http, ERROR_INSUFFICIENT_BUFFER, ERROR_INVALID_PARAMETER, ERROR_WINHTTP_CANNOT_CONNECT,
    ERROR_WINHTTP_INTERNAL_ERROR, ERROR_WINHTTP_INVALID_SERVER_RESPONSE,
    ERROR_WINHTTP_SECURE_FAILURE, ERROR_WINHTTP_TIMEOUT, WINHTTP_OPTION_CONNECT_TIMEOUT,
    WINHTTP_OPTION_RECEIVE_TIMEOUT, WINHTTP_OPTION_RESOLVE_TIMEOUT, WINHTTP_OPTION_SEND_TIMEOUT,
    WINHTTP_QUERY_CUSTOM,
};
use crate::win64_extended::{copy, fail, get, kernel, put, read_bytes, wide};
use crate::win64_runtime::cp2077 as rt;
use alloc::{string::String, vec, vec::Vec};
use aluminos_http::worker::{Destination, Key, Work};

const WINHTTP_OPTION_PARENT_HANDLE: u32 = 21;
const WINHTTP_OPTION_SECURITY_FLAGS: u32 = 31;
const WINHTTP_OPTION_USER_AGENT: u32 = 41;
const WINHTTP_OPTION_REDIRECT_POLICY: u32 = 88;
const ERROR_WINHTTP_INVALID_OPTION: u32 = 12009;
const ERROR_NOT_ENOUGH_MEMORY: u32 = 8;

static PUBLIC_ROOTS: spin::Once<Option<Vec<Vec<u8>>>> = spin::Once::new();

pub(crate) fn reset_process_state() {
    http::reset();
}

fn value(result: http::WhttpResult) -> Result<u64, u32> {
    if result.error == 0 {
        Ok(result.value)
    } else {
        Err(result.error)
    }
}

fn success(result: Result<(), u32>) -> u32 {
    result.map_or_else(fail, |()| 1)
}

fn buffer_bytes(len: usize) -> Result<Vec<u8>, u32> {
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(len)
        .map_err(|_| ERROR_NOT_ENOUGH_MEMORY)?;
    bytes.resize(len, 0);
    Ok(bytes)
}

fn input_bytes(ptr: u64, len: u32) -> Result<Vec<u8>, u32> {
    if len != 0 && ptr == 0 {
        return Err(ERROR_INVALID_PARAMETER);
    }
    let mut bytes = buffer_bytes(len as usize)?;
    if !read_bytes(ptr, &mut bytes) {
        return Err(ERROR_INVALID_PARAMETER);
    }
    Ok(bytes)
}

fn read_wide_counted(ptr: u64, len: u32) -> Result<String, u32> {
    let count = if len == u32::MAX {
        32768
    } else {
        len.min(65536)
    };
    let mut units = Vec::new();
    for i in 0..count {
        let unit = get::<u16>(ptr.wrapping_add(u64::from(i) * 2)).ok_or(ERROR_INVALID_PARAMETER)?;
        units.push(unit);
        if unit == 0 {
            break;
        }
    }
    let bytes = http::collect_bytes(|out| http::read_wide_counted(&units, count, out))?;
    String::from_utf8(bytes).map_err(|_| ERROR_INVALID_PARAMETER)
}

fn read_response(request: u64, limit: usize) -> Result<Vec<u8>, u32> {
    let available = value(http::available_bytes(request))? as usize;
    let mut bytes = buffer_bytes(available.min(limit))?;
    let count = value(http::read_data(request, &mut bytes))?;
    bytes.truncate(count as usize);
    Ok(bytes)
}

pub(crate) fn fetch_https_bytes(
    host: &str,
    path: &str,
    timeout_ms: u32,
) -> Result<Vec<u8>, &'static str> {
    if browser_http::global().is_none() {
        return Err("https-channel-unavailable");
    }
    let request =
        value(http::fetch_https(host, path, timeout_ms)).map_err(|_| "https-submit-failed")?;
    let result = execute(request, true)
        .map_err(|(_, message)| message)
        .and_then(|()| read_response(request, usize::MAX).map_err(|_| "https-request-failed"));
    http::close(request);
    result
}

fn submit_prepared_in_kernel(request: u64) -> Result<(Key, u32), u32> {
    let (meta, mut data) = http::prepared_bytes(request)?;
    let channel = browser_http::global();
    let secure = meta.secure != 0;
    let roots = if secure && channel.is_some() {
        PUBLIC_ROOTS
            .call_once(|| aluminos_tls::public_roots().ok())
            .clone()
    } else {
        None
    };
    let timeout_ms = value(http::submit_timeout(
        channel.is_some(),
        secure,
        roots.is_some(),
        meta.timeout_ms,
    ))? as u32;
    let channel = channel.ok_or(ERROR_WINHTTP_CANNOT_CONNECT)?;

    // The packed request ends with CRLF fields followed by the binary body.
    let body_start = meta.required - meta.body;
    let text = &data[..body_start];
    let text = core::str::from_utf8(text).map_err(|_| ERROR_WINHTTP_INTERNAL_ERROR)?;
    let (host, text) = text.split_at(meta.host);
    let (authority, text) = text.split_at(meta.authority);
    let (method, text) = text.split_at(meta.method);
    let (path, fields) = text.split_at(meta.path);
    let headers = fields
        .split_terminator("\r\n")
        .map(|field| {
            let (name, value) = field.split_once(": ").ok_or(ERROR_WINHTTP_INTERNAL_ERROR)?;
            Ok(aluminos_http::Header::new(
                name.as_bytes(),
                value.as_bytes(),
            ))
        })
        .collect::<Result<Vec<_>, u32>>()?;
    crate::application_runtime::log_line(format_args!(
        "AluminOS: winhttp-send scheme={} method={method} host={authority} path={}",
        if secure { "https" } else { "http" },
        path.split('?').next().unwrap_or("/")
    ));
    let dns_server = browser_http::active_dns_server();
    let server_name = String::from(host);
    let authority = authority.as_bytes().to_vec();
    let destination = if secure {
        Destination::Resolve {
            server_name,
            authority,
            port: meta.service,
            dns_server,
        }
    } else {
        Destination::ResolvePlain {
            server_name,
            authority,
            port: meta.service,
            dns_server,
        }
    };
    let method = method.as_bytes().to_vec();
    let path = path.as_bytes().to_vec();
    let body = if meta.body == 0 {
        Vec::new()
    } else {
        data.copy_within(body_start.., 0);
        data.truncate(meta.body);
        data
    };
    let work = Work {
        destination,
        request: aluminos_http::client::Request {
            method,
            path,
            headers,
            body,
        },
        roots: roots.unwrap_or_default(),
        limits: aluminos_http::client::Limits::unbounded(),
    };
    let key = channel
        .submit_kernel(work)
        .map_err(|_| ERROR_WINHTTP_CANNOT_CONNECT)?;
    Ok((key, timeout_ms))
}

fn poll_in_kernel(
    request: u64,
    key: Key,
    timeout_ms: u32,
    mut event: http::WhttpPoll,
) -> Result<http::WhttpStep, (u32, &'static str)> {
    let channel = browser_http::global();
    event.channel = channel.is_some();
    event.exiting = !event.fetch && rt::is_process_exiting();
    let response = channel
        .as_ref()
        .filter(|_| !event.exiting)
        .and_then(|ch| ch.poll_kernel(key));
    event.finished = channel.as_ref().is_some_and(|ch| ch.finished());
    event.now_ns = rt::now_ns();
    let mut fields = Vec::new();
    let mut data = Vec::new();
    let mut body = &[][..];
    if let Some(resp) = &response {
        event.complete = true;
        event.status = resp.status;
        // The worker ABI numbers KernelHttpError variants from one.
        event.worker_error = resp.error.map_or(0, |error| error as u32 + 1);
        for (name, value) in &resp.headers {
            fields.push(http::WhttpField {
                name: name.len(),
                value: value.len(),
            });
            data.extend_from_slice(name.as_bytes());
            data.extend_from_slice(value.as_bytes());
        }
        body = &resp.body;
    }
    let step = http::poll(request, event, &fields, &data, body);
    if step.abandon
        && let Some(ch) = channel
    {
        ch.abandon_kernel(key);
    }
    if step.error != 0 {
        let message = if let Some(err) = response.and_then(|r| r.error) {
            crate::application_runtime::log_line(format_args!(
                "AluminOS: winhttp-err key={} err={err:?} win32={}",
                key.get(),
                step.error
            ));
            "https-request-failed"
        } else if step.error == ERROR_WINHTTP_TIMEOUT {
            crate::application_runtime::log_line(format_args!(
                "AluminOS: winhttp-timeout key={} timeout_ms={timeout_ms}",
                key.get()
            ));
            "https-timeout"
        } else if !event.complete {
            "https-channel-closed"
        } else if step.error == ERROR_WINHTTP_INVALID_SERVER_RESPONSE {
            "https-non-2xx"
        } else {
            "https-redirect-failed"
        };
        return Err((step.error, message));
    }
    if event.complete && !step.submit {
        crate::application_runtime::log_line(format_args!(
            "AluminOS: winhttp-ok key={} status={} bytes={}",
            key.get(),
            event.status,
            body.len()
        ));
    }
    Ok(step)
}

fn execute(request: u64, fetch: bool) -> Result<(), (u32, &'static str)> {
    let submit = || {
        kernel(|_| submit_prepared_in_kernel(request)).map_err(|code| {
            let message = if code == ERROR_WINHTTP_SECURE_FAILURE {
                "https-roots-unavailable"
            } else {
                "https-submit-failed"
            };
            (code, message)
        })
    };
    let (mut key, timeout_ms) = submit()?;
    let mut event = http::WhttpPoll {
        deadline_ns: http::deadline(rt::now_ns(), timeout_ms, fetch),
        fetch,
        ..Default::default()
    };
    loop {
        let step = kernel(|_| poll_in_kernel(request, key, timeout_ms, event))?;
        if step.submit {
            event.hops = step.hops;
            key = submit()?.0;
        } else if step.sleep_ms != 0 {
            rt::sleep(step.sleep_ms);
        } else {
            return Ok(());
        }
    }
}

fn submit_if_ready(request: u64, ready: Result<u64, u32>) -> Result<(), u32> {
    if ready? != 0 {
        execute(request, false).map_err(|(code, _)| code)?;
    }
    Ok(())
}

fn write_proxy_config(ptr: u64, current_user: bool, for_url: bool) -> u32 {
    let mut bytes = [0; 32];
    let out = if ptr == 0 {
        &mut [][..]
    } else {
        &mut bytes[..]
    };
    success(
        value(http::proxy_config(out, current_user, for_url)).map(|len| {
            copy(ptr, &bytes[..len as usize]);
        }),
    )
}

win64_fn! {
pub(crate) fn WinHttpOpen(
    agent: u64,
    _access_type: u32,
    _proxy_name: u64,
    _proxy_bypass: u64,
    _flags: u32,
) -> u64 {
    let result = kernel(|_| http::open_session(&wide(agent).unwrap_or_default()));
    value(result).unwrap_or_else(|code| u64::from(fail(code)))
}

pub(crate) fn WinHttpConnect(
    session: u64,
    server_name: u64,
    service: u16,
    _reserved: u32,
) -> u64 {
    let result = kernel(|_| {
        let host = wide(server_name).ok_or(ERROR_INVALID_PARAMETER)?;
        value(http::open_connection(session, &host, service))
    });
    result.unwrap_or_else(|code| u64::from(fail(code)))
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
        let verb = wide(verb).unwrap_or_default();
        let path = wide(object_name).unwrap_or_default();
        http::open_request(connect, &verb, &path, flags)
    });
    value(result).unwrap_or_else(|code| u64::from(fail(code)))
}

pub(crate) fn WinHttpAddRequestHeaders(
    request: u64,
    headers: u64,
    headers_len: u32,
    modifiers: u32,
) -> u32 {
    success(kernel(|_| {
        let raw = read_wide_counted(headers, headers_len)?;
        value(http::add_request_headers(request, &raw, modifiers))?;
        Ok(())
    }))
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
    let ready = kernel(|_| {
        let extra = if headers == 0 || headers_len == 0 {
            String::new()
        } else {
            read_wide_counted(headers, headers_len)?
        };
        let body = input_bytes(optional, optional_len)?;
        value(http::send_request(request, &extra, &body, total_len))
    });
    success(submit_if_ready(request, ready))
}

pub(crate) fn WinHttpWriteData(
    request: u64,
    buffer: u64,
    to_write: u32,
    written_out: u64,
) -> u32 {
    success(kernel(|_| {
        let chunk = input_bytes(buffer, to_write)?;
        let written = value(http::write_data(request, &chunk))?;
        put(written_out, written as u32);
        Ok(())
    }))
}

pub(crate) fn WinHttpReceiveResponse(request: u64, _reserved: u64) -> u32 {
    let ready = kernel(|_| value(http::prepare_pending_send(request)));
    success(submit_if_ready(request, ready).and_then(|()| {
        kernel(|_| value(http::mark_received(request))).map(|_| ())
    }))
}

pub(crate) fn WinHttpQueryHeaders(
    request: u64,
    info_level: u32,
    name: u64,
    buffer: u64,
    buffer_len_ptr: u64,
    index_ptr: u64,
) -> u32 {
    success(kernel(|_| {
        let capacity = get::<u32>(buffer_len_ptr).ok_or(ERROR_INVALID_PARAMETER)?;
        let index = get::<u32>(index_ptr).unwrap_or(0);
        let custom = if info_level & 0xffff == WINHTTP_QUERY_CUSTOM {
            wide(name).unwrap_or_default()
        } else {
            String::new()
        };
        let query = |out: &mut [u8]| http::query_headers(request, info_level, &custom, index, out);
        let size = query(&mut []);
        if size.error != ERROR_INSUFFICIENT_BUFFER {
            return Err(size.error);
        }
        if buffer == 0 || u64::from(capacity) < size.value {
            put(buffer_len_ptr, size.value as u32);
            return Err(ERROR_INSUFFICIENT_BUFFER);
        }
        let mut bytes = buffer_bytes(size.value as usize)?;
        let result = query(&mut bytes);
        if result.error == ERROR_INSUFFICIENT_BUFFER {
            put(buffer_len_ptr, result.value as u32);
        }
        let written = value(result)?;
        // Text lengths exclude the trailing UTF-16 zero on success.
        bytes.truncate(written as usize + 2);
        copy(buffer, &bytes);
        put(buffer_len_ptr, written as u32);
        put(index_ptr, result.index);
        Ok(())
    }))
}

pub(crate) fn WinHttpQueryDataAvailable(request: u64, avail_out: u64) -> u32 {
    if avail_out == 0 {
        return fail(ERROR_INVALID_PARAMETER);
    }
    success(value(kernel(|_| http::available_bytes(request))).map(|count| {
        put(avail_out, count.min(u64::from(u32::MAX)) as u32);
    }))
}

pub(crate) fn WinHttpReadData(
    request: u64,
    buffer: u64,
    to_read: u32,
    read_out: u64,
) -> u32 {
    if to_read != 0 && buffer == 0 {
        return fail(ERROR_INVALID_PARAMETER);
    }
    success(kernel(|_| {
        let bytes = read_response(request, to_read as usize)?;
        copy(buffer, &bytes);
        put(read_out, bytes.len() as u32);
        Ok(())
    }))
}

pub(crate) fn WinHttpSetOption(
    handle: u64,
    option: u32,
    buffer: u64,
    buffer_len: u32,
) -> u32 {
    success(kernel(|_| {
        if handle != 0 && option == WINHTTP_OPTION_USER_AGENT {
            let count = if buffer_len == u32::MAX { u32::MAX } else { buffer_len / 2 };
            let agent = read_wide_counted(buffer, count)?;
            value(http::set_user_agent(handle, &agent))?;
        } else {
            let data = if handle != 0 && buffer_len >= 4 {
                get::<u32>(buffer).unwrap_or(0)
            } else {
                0
            };
            value(http::set_option(handle, option, data))?;
        }
        Ok(())
    }))
}

pub(crate) fn WinHttpQueryOption(
    handle: u64,
    option: u32,
    buffer: u64,
    buffer_len_ptr: u64,
) -> u32 {
    success(kernel(|_| {
        let capacity = get::<u32>(buffer_len_ptr).ok_or(ERROR_INVALID_PARAMETER)?;
        let (data, size) = if option == WINHTTP_OPTION_PARENT_HANDLE {
            (value(http::parent(handle))?, 8u32)
        } else {
            let mut opts = http::WhttpOptions::default();
            value(http::options(handle, &mut opts))?;
            let data = match option {
                WINHTTP_OPTION_RESOLVE_TIMEOUT => opts.resolve,
                WINHTTP_OPTION_CONNECT_TIMEOUT => opts.connect,
                WINHTTP_OPTION_SEND_TIMEOUT => opts.send,
                WINHTTP_OPTION_RECEIVE_TIMEOUT => opts.receive,
                WINHTTP_OPTION_SECURITY_FLAGS => opts.security_flags,
                WINHTTP_OPTION_REDIRECT_POLICY => opts.redirect_policy,
                _ => return Err(ERROR_WINHTTP_INVALID_OPTION),
            };
            (u64::from(data), 4u32)
        };
        put(buffer_len_ptr, size);
        if buffer == 0 || capacity < size {
            return Err(ERROR_INSUFFICIENT_BUFFER);
        }
        copy(buffer, &data.to_le_bytes()[..size as usize]);
        Ok(())
    }))
}

pub(crate) fn WinHttpSetTimeouts(
    handle: u64,
    resolve: i32,
    connect: i32,
    send: i32,
    receive: i32,
) -> u32 {
    let timeouts = [
        (WINHTTP_OPTION_RESOLVE_TIMEOUT, resolve),
        (WINHTTP_OPTION_CONNECT_TIMEOUT, connect),
        (WINHTTP_OPTION_SEND_TIMEOUT, send),
        (WINHTTP_OPTION_RECEIVE_TIMEOUT, receive),
    ];
    if timeouts.iter().any(|&(_, ms)| ms < -1) {
        return fail(ERROR_INVALID_PARAMETER);
    }
    success(kernel(|_| {
        for (option, ms) in timeouts {
            value(http::set_option(handle, option, ms.max(0) as u32))?;
        }
        Ok(())
    }))
}

pub(crate) fn WinHttpCloseHandle(handle: u64) -> u32 {
    success(value(kernel(|_| http::close(handle))).map(|_| ()))
}

pub(crate) fn WinHttpDetectAutoProxyConfigUrl(_flags: u32, out_url: u64) -> u32 {
    let mut bytes = [0; 8];
    let out = if out_url == 0 { &mut [][..] } else { &mut bytes[..] };
    let result = http::detect_auto_proxy(out);
    copy(out_url, out);
    success(value(result).map(|_| ()))
}

pub(crate) fn WinHttpGetDefaultProxyConfiguration(proxy_info: u64) -> u32 {
    write_proxy_config(proxy_info, false, false)
}

pub(crate) fn WinHttpGetIEProxyConfigForCurrentUser(proxy_config: u64) -> u32 {
    write_proxy_config(proxy_config, true, false)
}

pub(crate) fn WinHttpGetProxyForUrl(
    _session: u64,
    _url: u64,
    _auto_opts: u64,
    proxy_info: u64,
) -> u32 {
    write_proxy_config(proxy_info, false, true)
}

pub(crate) fn WinHttpCrackUrl(
    url_ptr: u64,
    url_len: u32,
    _flags: u32,
    comp_ptr: u64,
) -> u32 {
    success(kernel(|_| {
        let size = get::<u32>(comp_ptr).ok_or(ERROR_INVALID_PARAMETER)?;
        if size < 104 || url_ptr == 0 {
            return Err(ERROR_INVALID_PARAMETER);
        }
        let len = if url_len == 0 { u32::MAX } else { url_len };
        let url = read_wide_counted(url_ptr, len)?;
        // Each URL_COMPONENTS pointer is followed by its UTF-16 capacity.
        let offsets = [8, 24, 40, 56, 72, 88];
        let mut fields = offsets.map(|offset| {
            let dst = get::<u64>(comp_ptr + offset).unwrap_or(0);
            let cap = get::<u32>(comp_ptr + offset + 8).unwrap_or(0);
            let n = if dst == 0 { 0 } else { (cap as usize).min(url.len() + 1) };
            (dst, cap, vec![0u16; n])
        });
        let [scheme, host, user, password, path, extra] = &mut fields;
        let parts = http::crack_url(
            &url, size, &mut scheme.2, &mut host.2, &mut user.2, &mut password.2,
            &mut path.2, &mut extra.2,
        );
        if parts.error != 0 {
            return Err(parts.error);
        }
        put(comp_ptr + 20, parts.scheme_id);
        put(comp_ptr + 36, parts.service);
        let lengths = [parts.scheme, parts.host, parts.username, parts.password, parts.path, parts.extra];
        for ((offset, (dst, cap, units)), n) in offsets.into_iter().zip(fields).zip(lengths) {
            if cap != 0 {
                if dst != 0 {
                    copy(dst, &units[..=n as usize]);
                }
                put(comp_ptr + offset + 8, n);
            }
        }
        Ok(())
    }))
}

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
    service: u16,
    _username: u64,
    _password: u64,
    _service: u32,
    _flags: u32,
    _context: usize,
) -> u64 {
    WinHttpConnect(session, server_name, service, 0)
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

const _: win64_fn_ty!((u64, u32, u64, u64) -> u32) = WinHttpQueryOption;
const _: win64_fn_ty!((u64, i32, i32, i32, i32) -> u32) = WinHttpSetTimeouts;
