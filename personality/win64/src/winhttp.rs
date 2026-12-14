//! Pure-Rust WinHTTP state machine, URL normalization, and header query logic.
#![forbid(unsafe_code)]

use alloc::{
    collections::BTreeMap,
    format,
    string::{String, ToString},
    vec::Vec,
};

pub const WINHTTP_FLAG_SECURE: u32 = 0x0080_0000;
pub const WINHTTP_ACCESS_TYPE_NO_PROXY: u32 = 1;

pub const INTERNET_SCHEME_HTTP: i32 = 1;
pub const INTERNET_SCHEME_HTTPS: i32 = 2;

pub const WINHTTP_QUERY_CONTENT_TYPE: u32 = 1;
pub const WINHTTP_QUERY_CONTENT_LENGTH: u32 = 5;
pub const WINHTTP_QUERY_ALLOW: u32 = 7;
pub const WINHTTP_QUERY_DATE: u32 = 9;
pub const WINHTTP_QUERY_EXPIRES: u32 = 10;
pub const WINHTTP_QUERY_LAST_MODIFIED: u32 = 11;
pub const WINHTTP_QUERY_PRAGMA: u32 = 17;
pub const WINHTTP_QUERY_STATUS_CODE: u32 = 19;
pub const WINHTTP_QUERY_STATUS_TEXT: u32 = 20;
pub const WINHTTP_QUERY_RAW_HEADERS: u32 = 21;
pub const WINHTTP_QUERY_RAW_HEADERS_CRLF: u32 = 22;
pub const WINHTTP_QUERY_CONTENT_ENCODING: u32 = 29;
pub const WINHTTP_QUERY_LOCATION: u32 = 33;
pub const WINHTTP_QUERY_RETRY_AFTER: u32 = 36;
pub const WINHTTP_QUERY_SERVER: u32 = 37;
pub const WINHTTP_QUERY_WWW_AUTHENTICATE: u32 = 40;
pub const WINHTTP_QUERY_SET_COOKIE: u32 = 43;
pub const WINHTTP_QUERY_CACHE_CONTROL: u32 = 49;
pub const WINHTTP_QUERY_ETAG: u32 = 54;
pub const WINHTTP_QUERY_CUSTOM: u32 = 65535;
pub const WINHTTP_QUERY_FLAG_NUMBER: u32 = 0x2000_0000;
pub const WINHTTP_QUERY_FLAG_REQUEST_HEADERS: u32 = 0x8000_0000;

pub const WINHTTP_OPTION_RESOLVE_TIMEOUT: u32 = 2;
pub const WINHTTP_OPTION_CONNECT_TIMEOUT: u32 = 3;
pub const WINHTTP_OPTION_SEND_TIMEOUT: u32 = 5;
pub const WINHTTP_OPTION_RECEIVE_TIMEOUT: u32 = 6;

pub const ERROR_INVALID_HANDLE: u32 = 6;
pub const ERROR_INVALID_PARAMETER: u32 = 87;
pub const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
pub const ERROR_WINHTTP_OUT_OF_HANDLES: u32 = 12001;
pub const ERROR_WINHTTP_TIMEOUT: u32 = 12002;
pub const ERROR_WINHTTP_INTERNAL_ERROR: u32 = 12004;
pub const ERROR_WINHTTP_INVALID_URL: u32 = 12005;
pub const ERROR_WINHTTP_UNRECOGNIZED_SCHEME: u32 = 12006;
pub const ERROR_WINHTTP_NAME_NOT_RESOLVED: u32 = 12007;
pub const ERROR_WINHTTP_INCORRECT_HANDLE_TYPE: u32 = 12018;
pub const ERROR_WINHTTP_INCORRECT_HANDLE_STATE: u32 = 12019;
pub const ERROR_WINHTTP_CANNOT_CONNECT: u32 = 12029;
pub const ERROR_WINHTTP_CONNECTION_ERROR: u32 = 12030;
pub const ERROR_WINHTTP_HEADER_NOT_FOUND: u32 = 12150;
pub const ERROR_WINHTTP_INVALID_SERVER_RESPONSE: u32 = 12152;
pub const ERROR_WINHTTP_SECURE_FAILURE: u32 = 12175;
pub const ERROR_WINHTTP_AUTODETECTION_FAILED: u32 = 12180;

pub const DEFAULT_TIMEOUT_MS: u32 = 30_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CrackedUrl {
    pub scheme: String,
    pub scheme_id: i32,
    pub host: String,
    pub port: u16,
    pub path: String,
    pub extra: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HeaderQueryResult {
    Number(u32),
    Text(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedRequest {
    pub host: String,
    pub authority: String,
    pub port: u16,
    pub secure: bool,
    pub method: String,
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub timeout_ms: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StoredResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub read_offset: usize,
    pub received: bool,
}

#[derive(Clone, Debug)]
enum HandleEntry {
    Session {
        user_agent: String,
        timeout_ms: u32,
    },
    Connection {
        user_agent: String,
        host: String,
        port: u16,
        timeout_ms: u32,
    },
    Request(RequestHandle),
}

#[derive(Clone, Debug)]
struct RequestHandle {
    user_agent: String,
    host: String,
    port: u16,
    secure: bool,
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
    timeout_ms: u32,
    redirect: Option<PreparedRequest>,
    sent: bool,
    response: Option<StoredResponse>,
}

pub struct WinHttpHandleTable {
    next: u64,
    handles: BTreeMap<u64, HandleEntry>,
}

impl Default for WinHttpHandleTable {
    fn default() -> Self {
        Self::new()
    }
}

impl WinHttpHandleTable {
    pub const fn new() -> Self {
        Self {
            next: 0x4700_0001,
            handles: BTreeMap::new(),
        }
    }

    pub fn clear(&mut self) {
        self.handles.clear();
        self.next = 0x4700_0001;
    }

    fn alloc(&mut self, entry: HandleEntry) -> Result<u64, u32> {
        let handle = self.next;
        let next = handle
            .checked_add(1)
            .ok_or(ERROR_WINHTTP_OUT_OF_HANDLES)?;
        self.next = next;
        self.handles.insert(handle, entry);
        Ok(handle)
    }

    pub fn open_session(&mut self, user_agent: Option<&str>) -> Result<u64, u32> {
        let ua = user_agent
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("AluminOS-WinHTTP/1.0")
            .to_string();
        self.alloc(HandleEntry::Session {
            user_agent: ua,
            timeout_ms: DEFAULT_TIMEOUT_MS,
        })
    }

    pub fn connect(&mut self, session: u64, host: &str, port: u16) -> Result<u64, u32> {
        let host = host.trim();
        if host.is_empty() {
            return Err(ERROR_INVALID_PARAMETER);
        }
        let (user_agent, timeout_ms) = match self.handles.get(&session) {
            Some(HandleEntry::Session {
                user_agent,
                timeout_ms,
            }) => (user_agent.clone(), *timeout_ms),
            Some(_) => return Err(ERROR_WINHTTP_INCORRECT_HANDLE_TYPE),
            None => return Err(ERROR_INVALID_HANDLE),
        };
        self.alloc(HandleEntry::Connection {
            user_agent,
            host: host.to_string(),
            port,
            timeout_ms,
        })
    }

    pub fn open_request(
        &mut self,
        connection: u64,
        verb: Option<&str>,
        object_name: Option<&str>,
        flags: u32,
    ) -> Result<u64, u32> {
        let (user_agent, host, raw_port, timeout_ms) = match self.handles.get(&connection) {
            Some(HandleEntry::Connection {
                user_agent,
                host,
                port,
                timeout_ms,
            }) => (user_agent.clone(), host.clone(), *port, *timeout_ms),
            Some(_) => return Err(ERROR_WINHTTP_INCORRECT_HANDLE_TYPE),
            None => return Err(ERROR_INVALID_HANDLE),
        };
        let secure = (flags & WINHTTP_FLAG_SECURE) != 0 || raw_port == 443;
        let port = normalize_port(raw_port, secure);
        let method = verb
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("GET")
            .to_ascii_uppercase();
        let path = normalize_object_path(object_name);
        self.alloc(HandleEntry::Request(RequestHandle {
            user_agent,
            host,
            port,
            secure,
            method,
            path,
            headers: Vec::new(),
            body: Vec::new(),
            timeout_ms,
            redirect: None,
            sent: false,
            response: None,
        }))
    }

    pub fn add_request_headers(&mut self, request: u64, raw: &str) -> Result<(), u32> {
        let req = self.request_mut(request)?;
        for pair in parse_header_block(raw) {
            req.headers.push(pair);
        }
        Ok(())
    }

    pub fn stage_send(
        &mut self,
        request: u64,
        extra_headers: Option<&str>,
        optional_body: &[u8],
        total_len: u32,
    ) -> Result<Option<PreparedRequest>, u32> {
        let req = self.request_mut(request)?;
        req.redirect = None;
        req.sent = false;
        req.response = None;
        req.body.clear();
        if let Some(raw) = extra_headers {
            for pair in parse_header_block(raw) {
                req.headers.push(pair);
            }
        }
        if !optional_body.is_empty() {
            req.body.extend_from_slice(optional_body);
        }
        if total_len as usize <= req.body.len() {
            Ok(Some(req.prepare()))
        } else {
            Ok(None)
        }
    }

    pub fn write_data(&mut self, request: u64, chunk: &[u8]) -> Result<usize, u32> {
        let req = self.request_mut(request)?;
        req.body.extend_from_slice(chunk);
        Ok(chunk.len())
    }

    pub fn prepare_pending_send(&mut self, request: u64) -> Result<Option<PreparedRequest>, u32> {
        let req = self.request_mut(request)?;
        if req.sent {
            Ok(None)
        } else {
            Ok(Some(req.prepare()))
        }
    }

    /// Keep the original URL and headers intact for a subsequent SendRequest.
    pub fn redirect_download(
        &mut self,
        request: u64,
        status: u16,
        headers: &[(String, String)],
        hops: usize,
    ) -> Result<Option<PreparedRequest>, u32> {
        let req = self.request_mut(request)?;
        if !matches!(req.method.as_str(), "GET" | "HEAD") || !req.body.is_empty() {
            return Ok(None);
        }
        let mut next = req.redirect.take().unwrap_or_else(|| req.prepare());
        if !next.follow_redirect(status, headers, hops)? {
            return Ok(None);
        }
        req.redirect = Some(next.clone());
        Ok(Some(next))
    }

    pub fn complete_send(
        &mut self,
        request: u64,
        status: u16,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    ) -> Result<(), u32> {
        let req = self.request_mut(request)?;
        req.redirect = None;
        req.sent = true;
        req.response = Some(StoredResponse {
            status,
            headers,
            body,
            read_offset: 0,
            received: false,
        });
        Ok(())
    }

    pub fn mark_received(&mut self, request: u64) -> Result<(), u32> {
        let req = self.request_mut(request)?;
        let Some(resp) = req.response.as_mut() else {
            return Err(ERROR_WINHTTP_INCORRECT_HANDLE_STATE);
        };
        resp.received = true;
        Ok(())
    }

    /// WinHttpQueryHeaders iterates individual fields, including Set-Cookie
    /// values containing a comma in the Expires attribute.
    pub fn query_headers_at(
        &self,
        request: u64,
        level: u32,
        custom: Option<&str>,
        index: u32,
    ) -> Result<HeaderQueryResult, u32> {
        let id = level & 0xffff;
        let name = if id == WINHTTP_QUERY_CUSTOM {
            Some(custom.map(str::trim).filter(|n| !n.is_empty()).ok_or(ERROR_INVALID_PARAMETER)?)
        } else {
            header_name_for_query_id(id)
        };
        if let Some(name) = name {
            let req = self.request_ref(request)?;
            let merged;
            let fields = if level & WINHTTP_QUERY_FLAG_REQUEST_HEADERS != 0 {
                merged = merge_request_headers(Some(&req.user_agent), &req.headers, &[]);
                &merged
            } else {
                &req.response.as_ref().ok_or(ERROR_WINHTTP_INCORRECT_HANDLE_STATE)?.headers
            };
            if let Some((_, value)) = fields.iter().filter(|(k,_)| k.eq_ignore_ascii_case(name)).nth(index as usize) {
                return if level & WINHTTP_QUERY_FLAG_NUMBER != 0 {
                    value.trim().parse().map(HeaderQueryResult::Number).map_err(|_| ERROR_INVALID_PARAMETER)
                } else {
                    Ok(HeaderQueryResult::Text(value.clone()))
                };
            }
            if id != WINHTTP_QUERY_CONTENT_LENGTH {
                return Err(ERROR_WINHTTP_HEADER_NOT_FOUND);
            }
        }
        if index != 0 {
            return Err(ERROR_WINHTTP_HEADER_NOT_FOUND);
        }
        self.query_headers(request, level, custom)
    }

    pub fn query_headers(
        &self,
        request: u64,
        info_level: u32,
        custom_name: Option<&str>,
    ) -> Result<HeaderQueryResult, u32> {
        let req = self.request_ref(request)?;
        if (info_level & WINHTTP_QUERY_FLAG_REQUEST_HEADERS) != 0 {
            let merged = merge_request_headers(Some(&req.user_agent), &req.headers, &[]);
            return query_response_header(
                info_level & !WINHTTP_QUERY_FLAG_REQUEST_HEADERS,
                custom_name,
                0,
                &merged,
                req.body.len(),
            );
        }
        let Some(resp) = req.response.as_ref() else {
            return Err(ERROR_WINHTTP_INCORRECT_HANDLE_STATE);
        };
        query_response_header(
            info_level,
            custom_name,
            resp.status,
            &resp.headers,
            resp.body.len(),
        )
    }

    pub fn available_bytes(&self, request: u64) -> Result<usize, u32> {
        let req = self.request_ref(request)?;
        let Some(resp) = req.response.as_ref() else {
            return Err(ERROR_WINHTTP_INCORRECT_HANDLE_STATE);
        };
        Ok(resp.body.len().saturating_sub(resp.read_offset))
    }

    pub fn read_body(&mut self, request: u64, max_bytes: usize) -> Result<Vec<u8>, u32> {
        let req = self.request_mut(request)?;
        let Some(resp) = req.response.as_mut() else {
            return Err(ERROR_WINHTTP_INCORRECT_HANDLE_STATE);
        };
        let remaining = resp.body.len().saturating_sub(resp.read_offset);
        let take = remaining.min(max_bytes);
        let out = resp.body[resp.read_offset..resp.read_offset + take].to_vec();
        resp.read_offset += take;
        Ok(out)
    }

    pub fn set_timeout_option(&mut self, handle: u64, option: u32, value_ms: u32) -> Result<(), u32> {
        if !matches!(
            option,
            WINHTTP_OPTION_RESOLVE_TIMEOUT
                | WINHTTP_OPTION_CONNECT_TIMEOUT
                | WINHTTP_OPTION_SEND_TIMEOUT
                | WINHTTP_OPTION_RECEIVE_TIMEOUT
        ) {
            return Ok(());
        }
        let clamped = if value_ms == 0 {
            DEFAULT_TIMEOUT_MS
        } else {
            value_ms.clamp(1_000, 120_000)
        };
        match self.handles.get_mut(&handle) {
            Some(HandleEntry::Session { timeout_ms, .. })
            | Some(HandleEntry::Connection { timeout_ms, .. }) => {
                *timeout_ms = (*timeout_ms).max(clamped);
                Ok(())
            }
            Some(HandleEntry::Request(req)) => {
                req.timeout_ms = req.timeout_ms.max(clamped);
                Ok(())
            }
            None => Err(ERROR_INVALID_HANDLE),
        }
    }

    pub fn close(&mut self, handle: u64) -> bool {
        self.handles.remove(&handle).is_some()
    }

    fn request_ref(&self, handle: u64) -> Result<&RequestHandle, u32> {
        match self.handles.get(&handle) {
            Some(HandleEntry::Request(req)) => Ok(req),
            Some(_) => Err(ERROR_WINHTTP_INCORRECT_HANDLE_TYPE),
            None => Err(ERROR_INVALID_HANDLE),
        }
    }

    fn request_mut(&mut self, handle: u64) -> Result<&mut RequestHandle, u32> {
        match self.handles.get_mut(&handle) {
            Some(HandleEntry::Request(req)) => Ok(req),
            Some(_) => Err(ERROR_WINHTTP_INCORRECT_HANDLE_TYPE),
            None => Err(ERROR_INVALID_HANDLE),
        }
    }
}

impl RequestHandle {
    fn prepare(&self) -> PreparedRequest {
        PreparedRequest {
            host: self.host.clone(),
            authority: normalize_authority(&self.host, self.port, self.secure),
            port: self.port,
            secure: self.secure,
            method: self.method.clone(),
            path: self.path.clone(),
            headers: merge_request_headers(Some(&self.user_agent), &self.headers, &[]),
            body: self.body.clone(),
            timeout_ms: self.timeout_ms,
        }
    }
}

pub fn normalize_port(port: u16, secure: bool) -> u16 {
    if port == 0 {
        if secure { 443 } else { 80 }
    } else {
        port
    }
}

pub fn normalize_authority(host: &str, port: u16, secure: bool) -> String {
    let default = if secure { 443 } else { 80 };
    if port == default {
        host.to_string()
    } else {
        format!("{host}:{port}")
    }
}

pub fn normalize_object_path(object_name: Option<&str>) -> String {
    let raw = object_name.unwrap_or("").trim();
    let without_fragment = raw.split('#').next().unwrap_or("");
    let path = if let Some(rest) = without_fragment
        .strip_prefix("https://")
        .or_else(|| without_fragment.strip_prefix("http://"))
    {
        match rest.find('/') {
            Some(idx) => &rest[idx..],
            None => "/",
        }
    } else if without_fragment.is_empty() {
        "/"
    } else {
        without_fragment
    };

    let mut out = String::with_capacity(path.len() + 1);
    if !path.starts_with('/') {
        out.push('/');
    }
    for byte in path.bytes() {
        if (33..=126).contains(&byte) && byte != b'#' {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

pub fn parse_header_block(raw: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for line in raw.split('\n') {
        let line = line.trim_end_matches('\r').trim();
        if line.is_empty() {
            continue;
        }
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let name = name.trim();
        let value = value.trim();
        if !name.is_empty() {
            out.push((name.to_string(), value.to_string()));
        }
    }
    out
}

pub fn is_managed_http_header(name: &str) -> bool {
    [
        "host",
        "connection",
        "content-length",
        "transfer-encoding",
        "upgrade",
        "trailer",
        "te",
        "accept-encoding",
    ]
    .iter()
    .any(|managed| name.eq_ignore_ascii_case(managed))
}

fn is_valid_header_token(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
}

fn sanitize_header_value(value: &str) -> String {
    value
        .bytes()
        .filter(|b| *b == b'\t' || (32..=126).contains(b))
        .map(|b| b as char)
        .collect()
}

pub fn merge_request_headers(
    user_agent: Option<&str>,
    base: &[(String, String)],
    extra: &[(String, String)],
) -> Vec<(String, String)> {
    let mut merged: Vec<(String, String)> = Vec::new();
    for (name, value) in base.iter().chain(extra.iter()) {
        if !is_valid_header_token(name) || is_managed_http_header(name) {
            continue;
        }
        let clean_value = sanitize_header_value(value);
        if let Some(existing) = merged
            .iter_mut()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
        {
            existing.1 = clean_value;
        } else {
            merged.push((name.clone(), clean_value));
        }
    }
    if let Some(ua) = user_agent.map(str::trim).filter(|s| !s.is_empty()) {
        if !merged
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case("user-agent"))
        {
            merged.push((String::from("User-Agent"), sanitize_header_value(ua)));
        }
    }
    merged
}

pub fn status_reason(status: u16) -> &'static str {
    match status {
        100 => "Continue",
        101 => "Switching Protocols",
        200 => "OK",
        201 => "Created",
        202 => "Accepted",
        204 => "No Content",
        206 => "Partial Content",
        301 => "Moved Permanently",
        302 => "Found",
        303 => "See Other",
        304 => "Not Modified",
        307 => "Temporary Redirect",
        308 => "Permanent Redirect",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        422 => "Unprocessable Entity",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => "OK",
    }
}

pub fn format_raw_headers(status: u16, headers: &[(String, String)], crlf: bool) -> String {
    let sep = if crlf { "\r\n" } else { "\0" };
    let mut out = format!("HTTP/1.1 {status} {}{sep}", status_reason(status));
    for (name, value) in headers {
        out.push_str(name);
        out.push_str(": ");
        out.push_str(value);
        out.push_str(sep);
    }
    out.push_str(sep);
    out
}

fn header_name_for_query_id(query_id: u32) -> Option<&'static str> {
    Some(match query_id {
        WINHTTP_QUERY_CONTENT_TYPE => "content-type",
        WINHTTP_QUERY_CONTENT_LENGTH => "content-length",
        WINHTTP_QUERY_ALLOW => "allow",
        WINHTTP_QUERY_DATE => "date",
        WINHTTP_QUERY_EXPIRES => "expires",
        WINHTTP_QUERY_LAST_MODIFIED => "last-modified",
        WINHTTP_QUERY_PRAGMA => "pragma",
        WINHTTP_QUERY_CONTENT_ENCODING => "content-encoding",
        WINHTTP_QUERY_LOCATION => "location",
        WINHTTP_QUERY_RETRY_AFTER => "retry-after",
        WINHTTP_QUERY_SERVER => "server",
        WINHTTP_QUERY_WWW_AUTHENTICATE => "www-authenticate",
        WINHTTP_QUERY_SET_COOKIE => "set-cookie",
        WINHTTP_QUERY_CACHE_CONTROL => "cache-control",
        WINHTTP_QUERY_ETAG => "etag",
        _ => return None,
    })
}

fn find_header_value(headers: &[(String, String)], target: &str) -> Option<String> {
    let mut joined = String::new();
    for (name, value) in headers {
        if name.eq_ignore_ascii_case(target) {
            if !joined.is_empty() {
                joined.push_str(", ");
            }
            joined.push_str(value);
        }
    }
    (!joined.is_empty()).then_some(joined)
}

pub fn query_response_header(
    info_level: u32,
    custom_name: Option<&str>,
    status: u16,
    headers: &[(String, String)],
    body_len: usize,
) -> Result<HeaderQueryResult, u32> {
    let as_number = (info_level & WINHTTP_QUERY_FLAG_NUMBER) != 0;
    let id = info_level & 0xffff;
    match id {
        WINHTTP_QUERY_STATUS_CODE => {
            if as_number {
                Ok(HeaderQueryResult::Number(u32::from(status)))
            } else {
                Ok(HeaderQueryResult::Text(format!("{status}")))
            }
        }
        WINHTTP_QUERY_STATUS_TEXT => Ok(HeaderQueryResult::Text(status_reason(status).to_string())),
        WINHTTP_QUERY_RAW_HEADERS_CRLF => Ok(HeaderQueryResult::Text(format_raw_headers(
            status, headers, true,
        ))),
        WINHTTP_QUERY_RAW_HEADERS => Ok(HeaderQueryResult::Text(format_raw_headers(
            status, headers, false,
        ))),
        WINHTTP_QUERY_CONTENT_LENGTH => {
            let text = find_header_value(headers, "content-length")
                .unwrap_or_else(|| format!("{body_len}"));
            if as_number {
                let parsed = text.trim().parse::<u32>().unwrap_or(body_len as u32);
                Ok(HeaderQueryResult::Number(parsed))
            } else {
                Ok(HeaderQueryResult::Text(text))
            }
        }
        WINHTTP_QUERY_CUSTOM => {
            let name = custom_name
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or(ERROR_INVALID_PARAMETER)?;
            let value = find_header_value(headers, name).ok_or(ERROR_WINHTTP_HEADER_NOT_FOUND)?;
            if as_number {
                let parsed = value
                    .trim()
                    .parse::<u32>()
                    .map_err(|_| ERROR_INVALID_PARAMETER)?;
                Ok(HeaderQueryResult::Number(parsed))
            } else {
                Ok(HeaderQueryResult::Text(value))
            }
        }
        _ => {
            let name = header_name_for_query_id(id).ok_or(ERROR_WINHTTP_HEADER_NOT_FOUND)?;
            let value = find_header_value(headers, name).ok_or(ERROR_WINHTTP_HEADER_NOT_FOUND)?;
            if as_number {
                let parsed = value
                    .trim()
                    .parse::<u32>()
                    .map_err(|_| ERROR_INVALID_PARAMETER)?;
                Ok(HeaderQueryResult::Number(parsed))
            } else {
                Ok(HeaderQueryResult::Text(value))
            }
        }
    }
}

pub fn crack_url(url: &str) -> Result<CrackedUrl, u32> {
    let url = url.trim();
    let (scheme, scheme_id, default_port, rest) = if let Some(r) = url
        .get(..8)
        .filter(|p| p.eq_ignore_ascii_case("https://"))
        .map(|_| &url[8..])
    {
        ("https", INTERNET_SCHEME_HTTPS, 443u16, r)
    } else if let Some(r) = url
        .get(..7)
        .filter(|p| p.eq_ignore_ascii_case("http://"))
        .map(|_| &url[7..])
    {
        ("http", INTERNET_SCHEME_HTTP, 80u16, r)
    } else {
        return Err(ERROR_WINHTTP_UNRECOGNIZED_SCHEME);
    };

    let (authority, tail) = match rest.find(|c| matches!(c, '/' | '?' | '#')) {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, ""),
    };
    if authority.is_empty() {
        return Err(ERROR_WINHTTP_INVALID_URL);
    }

    let (host, port) = if let Some((h, p)) = authority.rsplit_once(':') {
        let parsed = p.parse::<u16>().map_err(|_| ERROR_WINHTTP_INVALID_URL)?;
        if parsed == 0 || h.is_empty() {
            return Err(ERROR_WINHTTP_INVALID_URL);
        }
        (h, parsed)
    } else {
        (authority, default_port)
    };

    let (path_raw, extra) = match tail.find(|c| matches!(c, '?' | '#')) {
        Some(idx) => (&tail[..idx], &tail[idx..]),
        None => (tail, ""),
    };
    let path = if path_raw.is_empty() { "/" } else { path_raw };

    Ok(CrackedUrl {
        scheme: scheme.to_string(),
        scheme_id,
        host: host.to_string(),
        port,
        path: path.to_string(),
        extra: extra.to_string(),
    })
}

impl PreparedRequest {
    /// Follow download redirects without forwarding caller-specific headers to another origin.
    pub fn follow_redirect(
        &mut self,
        status: u16,
        headers: &[(String, String)],
        hops: usize,
    ) -> Result<bool, u32> {
        if !matches!(status, 301 | 302 | 303 | 307 | 308) {
            return Ok(false);
        }
        let Some((_, raw)) = headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("location"))
        else {
            return Ok(false);
        };
        let location = raw.trim().split('#').next().unwrap_or("");
        if location.is_empty() {
            return Ok(false);
        }
        if hops >= 10 || location.contains(['\r', '\n', '\\', '\0']) {
            return Err(12156); // ERROR_WINHTTP_REDIRECT_FAILED
        }
        let scheme = if self.secure { "https" } else { "http" };
        let path = self.path.split('?').next().unwrap_or("/");
        let url = if location.starts_with("//") {
            format!("{scheme}:{location}")
        } else if location
            .split(['/', '?'])
            .next()
            .unwrap_or("")
            .contains(':')
        {
            location.to_string()
        } else {
            let prefix = if location.starts_with('/') {
                ""
            } else if location.starts_with('?') {
                path
            } else {
                &path[..path.rfind('/').map_or(0, |i| i + 1)]
            };
            format!("{scheme}://{}{prefix}{location}", self.authority)
        };
        let target = crack_url(&url)?;
        let secure = target.scheme_id == INTERNET_SCHEME_HTTPS;
        if (self.secure && !secure)
            || target.host.contains('@')
            || target.host.bytes().any(|b| b <= 32)
        {
            return Err(12156);
        }
        if secure != self.secure
            || target.port != self.port
            || !target.host.eq_ignore_ascii_case(&self.host)
        {
            self.headers.retain(|(k, _)| {
                ["accept", "user-agent", "range", "if-range"]
                    .iter()
                    .any(|h| k.eq_ignore_ascii_case(h))
            });
        }
        let mut parts = Vec::new();
        for part in target.path[1..].split('/') {
            match part {
                "." => {}
                ".." => {
                    parts.pop();
                }
                _ => parts.push(part),
            }
        }
        if target.path.ends_with("/.") || target.path.ends_with("/..") {
            parts.push("");
        }
        self.path = normalize_object_path(Some(&format!("/{}{}", parts.join("/"), target.extra)));
        self.host = target.host;
        self.secure = secure;
        self.port = target.port;
        self.authority = normalize_authority(&self.host, self.port, secure);
        Ok(true)
    }
}

#[cfg(test)]
mod download_tests {
    use super::*;

    #[test]
    fn download_redirects_preserve_queries_and_strip_private_headers_across_origins() {
        let mut table = WinHttpHandleTable::new();
        let session = table.open_session(None).unwrap();
        let connection = table.connect(session, "update.example", 443).unwrap();
        let req = table
            .open_request(connection, None, Some("/a/b/file?old"), WINHTTP_FLAG_SECURE)
            .unwrap();
        table
            .stage_send(
                req,
                Some("Cookie: private\r\nAuthorization: private"),
                &[],
                0,
            )
            .unwrap();
        let location = |s: &str| [(String::from("Location"), String::from(s))];
        let first = table
            .redirect_download(req, 302, &location("../pkg?x=1#fragment"), 0)
            .unwrap()
            .unwrap();
        assert_eq!(first.path, "/a/pkg?x=1");
        assert!(first.headers.iter().any(|(k, _)| k == "Cookie"));
        let mut next = table
            .redirect_download(req, 307, &location("//cdn.example:8443/pkg"), 1)
            .unwrap()
            .unwrap();
        assert_eq!(next.authority, "cdn.example:8443");
        assert!(next.headers.iter().all(|(_, v)| v != "private"));
        assert!(next.follow_redirect(308, &location("?new=2"), 2).unwrap());
        assert_eq!(next.path, "/pkg?new=2");
        assert_eq!(
            next.follow_redirect(301, &location("http://cdn.example/"), 3),
            Err(12156)
        );
        assert_eq!(
            next.follow_redirect(302, &location("/loop"), 10),
            Err(12156)
        );
        assert_eq!(
            table.stage_send(req, None, &[], 0).unwrap().unwrap().path,
            "/a/b/file?old"
        );
    }

    #[test]
    fn cookie_enumeration_ends_after_last_field() {
        let mut table = WinHttpHandleTable::new();
        let s = table.open_session(None).unwrap();
        let c = table.connect(s, "example.com", 443).unwrap();
        let r = table
            .open_request(c, None, None, WINHTTP_FLAG_SECURE)
            .unwrap();
        let fields = alloc::vec![
            ("Set-Cookie".into(), "a=1; Expires=Wed, 01 Jan 2031".into()),
            ("set-cookie".into(), "b=2".into())
        ];
        table.complete_send(r, 200, fields, Vec::new()).unwrap();
        assert_eq!(
            table.query_headers_at(r, WINHTTP_QUERY_SET_COOKIE, None, 1),
            Ok(HeaderQueryResult::Text("b=2".into()))
        );
        assert_eq!(
            table.query_headers_at(r, WINHTTP_QUERY_CUSTOM, Some("SET-cookie"), 2),
            Err(ERROR_WINHTTP_HEADER_NOT_FOUND)
        );
    }
}
