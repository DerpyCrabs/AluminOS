#![no_std]
//! Exact browser-v1 service descriptors. No native POSIX or fabricated authority.
extern crate alloc;
pub mod flow;
use alloc::{
    string::String,
    vec::Vec,
};
use core::{
    ffi::c_void,
    sync::atomic::{AtomicPtr, Ordering},
};
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Bytes {
    pub data: *const u8,
    pub size: usize,
}
impl Bytes {
    pub fn from_slice(s: &[u8]) -> Self {
        Self {
            data: s.as_ptr(),
            size: s.len(),
        }
    }
}
#[repr(C)]
pub struct Header {
    pub name: Bytes,
    pub value: Bytes,
}
#[repr(C)]
pub struct Request {
    pub id: u64,
    pub method: Bytes,
    pub url: Bytes,
    pub body: Bytes,
    pub headers: *const Header,
    pub header_count: usize,
    pub cache_mode: u32,
}
#[repr(C)]
pub struct Frame {
    pub view_id: u64,
    pub pixels: *const u8,
    pub width: u32,
    pub height: u32,
    pub stride: usize,
    pub format: u32,
    pub alpha_type: u32,
    pub owner: *mut c_void,
    pub release: Option<unsafe extern "C" fn(*mut c_void)>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum Error {
    Other = 8,
    Unsupported = 7,
    FrameAllocation = 9,
    InvalidPixels = 10,
}
// Rust slices and allocations cannot span more thanisize::MAX bytes. Actual
// frame admission uses checked geometry and the fallible scene allocator;
// a fixture-sized byte or per-axis ceiling must not reject a valid display.
pub const PIXEL_ADDRESS_LIMIT: usize = isize::MAX as usize;
/// Finite authorized logical identity. No authority suffix, credentials, explicit
/// port or alternate hostname can select the fixture endpoint.
pub fn origin_path(url: &[u8]) -> Result<Vec<u8>, Error> {
    let suffix = url
        .strip_prefix(b"https://aluminos.test")
        .ok_or(Error::Unsupported)?;
    if !suffix.is_empty() && !matches!(suffix[0], b'/' | b'?' | b'#') {
        return Err(Error::Unsupported);
    }
    let suffix = suffix.split(|b| *b == b'#').next().unwrap();
    if !suffix.iter().all(|b| (33..=126).contains(b) && *b != b'\\') {
        return Err(Error::Unsupported);
    }
    let mut path = Vec::new();
    path.try_reserve(suffix.len().checked_add(1).ok_or(Error::Other)?).map_err(|_|Error::Other)?;
    if suffix.first() != Some(&b'/') {
        path.push(b'/');
    }
    path.extend_from_slice(suffix);
    Ok(path)
}
/// Parsed logical origin only; routing and authorization belong to the caller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedOrigin {
    pub server_name: String,
    pub authority: Vec<u8>,
    pub port: u16,
}
/// Parse HTTPS DNS origins without selecting a transport endpoint.
pub fn origin_request_path(url: &[u8]) -> Result<(ParsedOrigin, Vec<u8>), Error> {
    if !url.iter().all(|b| (33..=126).contains(b) && *b != b'\\') {
        return Err(Error::Unsupported);
    }
    let rest = url.strip_prefix(b"https://").ok_or(Error::Unsupported)?;
    let end = rest
        .iter()
        .position(|b| matches!(b, b'/' | b'?' | b'#'))
        .unwrap_or(rest.len());
    let authority = &rest[..end];
    let authority_text=core::str::from_utf8(authority).map_err(|_|Error::Unsupported)?;
    let parsed=aluminos_http::origin::HttpsOrigin::parse_authority(authority_text).map_err(|error|match error{
        aluminos_http::origin::Error::Capacity=>Error::Other,
        _=>Error::Unsupported,
    })?;
    let explicit_port=authority.contains(&b':');
    let (server_name,port)=parsed.into_parts();
    let mut canonical_authority = String::new();
    canonical_authority.try_reserve(server_name.len() + 6).map_err(|_| Error::Other)?;
    canonical_authority.push_str(&server_name);
    if explicit_port {
        use core::fmt::Write;
        write!(canonical_authority, ":{port}").map_err(|_| Error::Other)?;
    }
    let suffix = rest[end..].split(|b| *b == b'#').next().unwrap();
    let mut path = Vec::new();
    path.try_reserve(suffix.len().checked_add(1).ok_or(Error::Other)?).map_err(|_|Error::Other)?;
    if suffix.first() != Some(&b'/') {
        path.push(b'/');
    }
    path.extend_from_slice(suffix);
    Ok((
        ParsedOrigin {
            server_name,
            authority: canonical_authority.into_bytes(),
            port,
        },
        path,
    ))
}
unsafe fn bytes<'a>(b: Bytes) -> Result<&'a [u8], Error> {
    if b.size > isize::MAX as usize || (b.size != 0 && (b.data.is_null()
        || (b.data as usize).checked_add(b.size).is_none())) {
        return Err(Error::Other);
    }
    if b.size == 0 {
        return Ok(&[]);
    }
    Ok(unsafe { core::slice::from_raw_parts(b.data, b.size) })
}
/// # Safety
/// The caller supplies a readable host descriptor for the duration of this call.
pub unsafe fn copy_proxy_endpoint(host: Bytes, port: u16) -> Result<(String, u16), Error> {
    if port == 0 || host.size == 0 || host.size > 253 { return Err(Error::Other); }
    let name = core::str::from_utf8(unsafe { bytes(host)? }).map_err(|_| Error::Other)?;
    let mut owned = String::new();
    owned.try_reserve_exact(name.len()).map_err(|_| Error::Other)?;
    owned.push_str(name);
    Ok((owned, port))
}
fn owned_bytes(value:&[u8])->Result<Vec<u8>,Error> {
    let mut result=Vec::new();result.try_reserve_exact(value.len()).map_err(|_|Error::Other)?;
    result.extend_from_slice(value);Ok(result)
}
/// # Safety
/// Descriptor and all nonempty ranges are authentic readable immutable C++
/// borrows for this call. Caller holds native allocation mask. No pointers kept.
pub unsafe fn copy_request(r: &Request) -> Result<aluminos_http::client::Request, Error> {
    unsafe {
        copy_request_using(r, |url| {
            let path = origin_path(url)?;
            Ok((
                ParsedOrigin {
                    server_name: "aluminos.test".into(),
                    authority: b"aluminos.test".to_vec(),
                    port: 443,
                },
                path,
            ))
        })
    }
    .map(|(_, request)| request)
}
/// # Safety
/// Same immutable foreign descriptor and allocation-mask contract as copy_request.
pub unsafe fn copy_request_with_origin(
    r: &Request,
) -> Result<(ParsedOrigin, aluminos_http::client::Request), Error> {
    unsafe { copy_request_using(r, origin_request_path) }
}
unsafe fn copy_request_using(
    r: &Request,
    parse: impl FnOnce(&[u8]) -> Result<(ParsedOrigin, Vec<u8>), Error>,
) -> Result<(ParsedOrigin, aluminos_http::client::Request), Error> {
    if r.id == 0
        || r.cache_mode > 4
        || (r.header_count != 0 && r.headers.is_null())
    {
        return Err(Error::Unsupported);
    }
    let method = unsafe { bytes(r.method)? };
    let (origin, path) = parse(unsafe { bytes(r.url)? })?;
    let body = unsafe { bytes(r.body)? };
    let header_bytes=r.header_count.checked_mul(core::mem::size_of::<Header>()).filter(|size|*size<=isize::MAX as usize).ok_or(Error::Other)?;
    if r.header_count!=0 && ((r.headers as usize)%core::mem::align_of::<Header>()!=0
        || (r.headers as usize).checked_add(header_bytes).is_none()) {return Err(Error::Other);}
    let fields = if r.header_count == 0 {
        &[][..]
    } else {
        unsafe { core::slice::from_raw_parts(r.headers, r.header_count) }
    };
    let mut headers = Vec::new();
    headers.try_reserve(r.header_count).map_err(|_|Error::Other)?;
    let mut has_content_length=false;
    for h in fields {
        let name = unsafe { bytes(h.name)? };
        let value = unsafe { bytes(h.value)? };
        // Fetch supplies Content-Length for buffered POST/PUT bodies. The
        // native HTTP serializer owns framing: admit exactly one decimal value
        // agreeing with the copied bytes, then let it emit its canonical field.
        if name.eq_ignore_ascii_case(b"content-length") {
            if has_content_length || value.is_empty() || !value.iter().all(u8::is_ascii_digit) {
                return Err(Error::Unsupported);
            }
            let length=value.iter().try_fold(0usize,|length,digit|length.checked_mul(10)?.checked_add(usize::from(*digit-b'0')));
            if length!=Some(body.len()) {return Err(Error::Unsupported);}
            has_content_length=true;
            continue;
        }
        headers.push(aluminos_http::Header {name:owned_bytes(name)?,value:owned_bytes(value)?});
    }
    // Preserve actual HTTP method/path/header policy for every remaining field,
    // including forbidden/ambiguous framing rejection.
    aluminos_http::request(method, &path, &origin.authority, &headers, body)
        .map_err(|_| Error::Unsupported)?;
    Ok((
        origin,
        aluminos_http::client::Request {
            method: owned_bytes(method)?,
            path,
            headers,
            body: owned_bytes(body)?,
        },
    ))
}
/// # Safety
/// Immutable foreign snapshot contains stride*height readable bytes. Allocation
/// and resulting Image destruction require native mask. Does not release frame.
pub unsafe fn copy_image(f: &Frame) -> Result<aluminos_scene::Image, Error> {
    if f.format != 1
        || f.alpha_type != 1
        || f.width == 0
        || f.height == 0
    {
        return Err(Error::Unsupported);
    }
    let row = (f.width as usize).checked_mul(4).ok_or(Error::Other)?;
    let length = f
        .stride
        .checked_mul(f.height as usize)
        .ok_or(Error::Other)?;
    if f.stride < row || length > PIXEL_ADDRESS_LIMIT {
        return Err(Error::Other);
    }
    let src = unsafe {
        bytes(
            Bytes {
                data: f.pixels,
                size: length,
            },
        )?
    };
    let out = aluminos_scene::Frame::copy_rows(f.width, f.height, f.stride,
        aluminos_scene::PixelFormat::Bgra8Premultiplied, src).map_err(|_| Error::FrameAllocation)?;
    out.freeze().map_err(|_| Error::InvalidPixels)
}
/// Implementations validate owner/context; start copies before return and never
/// calls foreign completions inline. Present owns and releases once on owner.
/// # Safety
/// Enforce descriptor provenance and foreign lifetime contracts at activation.
pub unsafe trait Services: Sync {
    unsafe fn start(&self, r: *const Request) -> u32;
    fn cancel(&self, id: u64);
    /// Opt-in streaming starts paused. Unsupported backends fail before admission.
    unsafe fn start_streamed(&self, _r: *const Request, _proxy: Option<(String, u16)>, _policy: bool) -> u32 { 7 }
    fn allow_destination(&self, _id: u64) -> u32 { 7 }
    fn pause_response(&self, _id: u64, _paused: bool) -> u32 { 7 }
    unsafe fn present(&self, f: Frame);
}
pub struct Activation<S: Services + 'static> {
    pointer: AtomicPtr<S>,
    fatal: fn() -> !,
}
impl<S: Services> Activation<S> {
    pub const fn new(fatal: fn() -> !) -> Self {
        Self {
            pointer: AtomicPtr::new(core::ptr::null_mut()),
            fatal,
        }
    }
    pub fn install(&self, s: &'static S) {
        if self
            .pointer
            .compare_exchange(
                core::ptr::null_mut(),
                core::ptr::from_ref(s).cast_mut(),
                Ordering::Release,
                Ordering::Relaxed,
            )
            .is_err()
        {
            (self.fatal)()
        }
    }
    pub fn get(&self) -> &'static S {
        let p = self.pointer.load(Ordering::Acquire);
        if p.is_null() {
            (self.fatal)()
        }
        unsafe { &*p }
    }
}
#[macro_export]
macro_rules! export_browser_services {
    ($slot:ident,$backend:ty,$fatal:path) => {
        pub static $slot: $crate::Activation<$backend> = $crate::Activation::new($fatal);
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn aluminos_browser_v1_request_start(
            r: *const $crate::Request,
        ) -> u32 {
            unsafe { $crate::Services::start($slot.get(), r) }
        }
        #[unsafe(no_mangle)]
        pub extern "C" fn aluminos_browser_v1_request_cancel(id: u64) {
            $crate::Services::cancel($slot.get(), id)
        }
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn aluminos_browser_v2_request_start_streamed(r: *const $crate::Request) -> u32 {
            unsafe { $crate::Services::start_streamed($slot.get(), r, None, false) }
        }
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn aluminos_browser_v2_request_start_http_proxy(r: *const $crate::Request, host: $crate::Bytes, port: u16) -> u32 {
            let Ok(proxy) = (unsafe { $crate::copy_proxy_endpoint(host, port) }) else { return 8; };
            unsafe { $crate::Services::start_streamed($slot.get(), r, Some(proxy), false) }
        }
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn aluminos_browser_v2_request_start_with_policy(r: *const $crate::Request, host: $crate::Bytes, port: u16) -> u32 {
            let proxy = if port == 0 && host.size == 0 { None } else {
                let Ok(proxy) = (unsafe { $crate::copy_proxy_endpoint(host, port) }) else { return 8; };
                Some(proxy)
            };
            unsafe { $crate::Services::start_streamed($slot.get(), r, proxy, true) }
        }
        #[unsafe(no_mangle)]
        pub extern "C" fn aluminos_browser_v2_allow_destination(id: u64) -> u32 {
            $crate::Services::allow_destination($slot.get(), id)
        }
        #[unsafe(no_mangle)]
        pub extern "C" fn aluminos_browser_v2_response_pause(id: u64, paused: u32) -> u32 {
            if paused > 1 { return 7; }
            $crate::Services::pause_response($slot.get(), id, paused != 0)
        }
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn aluminos_browser_v1_present(f: $crate::Frame) {
            unsafe { $crate::Services::present($slot.get(), f) }
        }
    };
}

/// Monotonic C++ identity admission independent of native allocator numbering.
/// Gaps are legitimate (requests can be cancelled before their start task runs).
pub struct IdMap<T> {
    last: u64,
    active: Vec<(u64, T, u64)>,
}
impl<T: Copy + PartialEq> Default for IdMap<T> {
    fn default() -> Self {
        Self {
            last: 0,
            active: Vec::new(),
        }
    }
}
impl<T: Copy + PartialEq> IdMap<T> {
    /// Reserve the mapping slot before starting any service operation. No
    /// foreign callback or other insertion may intervene before insert().
    pub fn reserve(&mut self) -> Result<(), Error> {
        self.active.try_reserve(1).map_err(|_| Error::Other)
    }
    pub fn admit(&mut self, cpp: u64) -> Result<(), Error> {
        if cpp <= self.last {
            return Err(Error::Unsupported);
        }
        self.reserve()?;
        self.last = cpp;
        Ok(())
    }
    pub fn insert(&mut self, cpp: u64, native: T) -> Result<(), Error> {
        if cpp != self.last
            || cpp == 0
            || self.active.iter().any(|(c, n, _)| *c == cpp || *n == native)
        {
            return Err(Error::Other);
        }
        self.active.push((cpp, native, 0));
        Ok(())
    }
    pub fn is_empty(&self) -> bool { self.active.is_empty() }
    pub fn native(&self, cpp: u64) -> Option<T> {
        self.active.iter().find(|(c, _, _)| *c == cpp).map(|(_, n, _)| *n)
    }
    pub fn cpp(&mut self, native: T, terminal: bool) -> Option<u64> {
        self.account_response(native, 0, terminal).map(|(cpp, _)| cpp)
    }
    pub fn account_response(&mut self, native: T, bytes: usize, terminal: bool) -> Option<(u64, u64)> {
        let index = self.active.iter().position(|(_, n, _)| *n == native)?;
        let total = self.active[index].2.saturating_add(bytes as u64);
        self.active[index].2 = total;
        let cpp = self.active[index].0;
        if terminal {
            self.active.remove(index);
        }
        Some((cpp, total))
    }
}
#[derive(Clone, Copy)]
pub struct Callbacks {
    pub headers: unsafe extern "C" fn(u64, u32, *const Header, usize),
    pub chunk: unsafe extern "C" fn(u64, Bytes),
    pub finish: unsafe extern "C" fn(u64, u32),
}
/// Owned completion representation; building/moving/dropping never invokes C++.
/// Caller must enqueue it; deliver only on engine owner outside masks/borrows.
pub enum Completion {
    Headers {
        cpp: u64,
        status: u32,
        fields: Vec<aluminos_http::Header>,
        descriptors: Vec<Header>,
    },
    Body {
        cpp: u64,
        bytes: Vec<u8>,
    },
    Finish {
        cpp: u64,
        error: u32,
    },
}
impl Completion {
    pub fn headers(cpp: u64, status: u32, fields: Vec<aluminos_http::Header>) -> Self {
        let descriptors = fields
            .iter()
            .map(|h| Header {
                name: Bytes::from_slice(&h.name),
                value: Bytes::from_slice(&h.value),
            })
            .collect();
        Self::Headers {
            cpp,
            status,
            fields,
            descriptors,
        }
    }
    /// # Safety
    /// Authentic callbacks, engine owner, no state borrow or IRQ mask; synchronous
    /// callback borrows must not escape. Caller guarantees exactly one delivery.
    pub unsafe fn deliver(&self, c: Callbacks) {
        unsafe {
            match self {
                Self::Headers {
                    cpp,
                    status,
                    descriptors,
                    ..
                } => (c.headers)(*cpp, *status, descriptors.as_ptr(), descriptors.len()),
                Self::Body { cpp, bytes } => (c.chunk)(*cpp, Bytes::from_slice(bytes)),
                Self::Finish { cpp, error } => (c.finish)(*cpp, *error),
            }
        }
    }
}

/// Consume the foreign snapshot. The processor must return after releasing all
/// state/IRQ borrows, including on rejection. No unwinding is permitted.
/// # Safety
/// Engine-owner call with authentic immutable snapshot and nonthrowing release;
/// processor must not itself release, retain foreign pixels, yield or unwind.
/// Caller has already checked the callback is present (invalid ABI is fatal).
pub unsafe fn consume_frame<R>(frame: Frame, processor: impl FnOnce(&Frame) -> R) -> R {
    let release = frame.release.expect("authenticated release callback");
    let result = processor(&frame);
    unsafe { release(frame.owner) };
    result
}
/// Absolute scheduler deadline, with a finite NIC poll even for an empty queue.
pub fn poll_deadline_ns(now_ms: u64, deadline_ms: Option<u64>) -> Option<u64> {
    let cap = now_ms.checked_add(10)?;
    deadline_ms.unwrap_or(cap).min(cap).checked_mul(1_000_000)
}
