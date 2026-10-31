//! Copied frontend HTTP/JSON/SSE boundary over direct typed native operations.
//! Unknown operations fail honestly; this never proxies a network request.
pub use crate::web_json::Error as WebError;
use crate::web_json::{Error, Object, Output, Scalar};
use alloc::{string::String, vec::Vec};
use aluminos_derp::{
    Kind,
    local::{Body, Reply},
    native_backend::{BackendError, Library},
};
use aluminos_filesystem::AtomicReplace;
use aluminos_filesystem::{ReadSnapshot,FileReader};
use aluminos_http::{Header, client::Request};
type Result<T> = core::result::Result<T, Error>;
fn reply(status: u16, kind: &[u8], body: Body) -> Result<Reply> {
    let mut headers = Vec::new();
    headers.try_reserve(1).map_err(|_| Error::Capacity)?;
    let mut name = Output::new();
    name.bytes(b"content-type")?;
    let mut value = Output::new();
    value.bytes(kind)?;
    headers.push(Header {
        name: name.0,
        value: value.0,
    });
    Ok(Reply {
        status,
        headers,
        body,
    })
}
pub(crate) fn json(body: Output) -> Result<Reply> {
    reply(200, b"application/json", Body::Finite(body.0))
}
pub(crate) fn failure(status: u16, message: &str) -> Result<Reply> {
    let mut body = Output::new();
    body.bytes(b"{\"error\":")?;
    body.quote(message)?;
    body.bytes(b"}")?;
    reply(status, b"application/json", Body::Finite(body.0))
}
pub(crate) fn backend(error: BackendError) -> Result<Reply> {
    match error {
        BackendError::Capacity => Err(Error::Capacity),
        BackendError::Missing => failure(404, "File not found"),
        BackendError::ReadOnly => failure(403, "Path is not editable"),
        BackendError::Conflict => failure(409, "File changed since it was opened"),
        BackendError::Storage(_) | BackendError::Exhausted => {
            failure(500, "Native storage failure")
        }
        _ => failure(400, "Invalid file or text document"),
    }
}
fn kind(value: Kind) -> &'static str {
    match value {
        Kind::Directory => "folder",
        Kind::Image => "image",
        Kind::Text => "text",
        Kind::Audio => "audio",
        Kind::Video => "video",
        Kind::Pdf => "pdf",
        Kind::Document => "document",
        Kind::Reader => "book",
        Kind::Other => "other",
    }
}
fn decode(value: &[u8], form: bool) -> Result<String> {
    let mut output = Output::new();
    let mut at = 0;
    while at < value.len() {
        match value[at] {
            b'%' => {
                let pair = value.get(at + 1..at + 3).ok_or(Error::Invalid)?;
                let hi = (pair[0] as char).to_digit(16).ok_or(Error::Invalid)?;
                let lo = (pair[1] as char).to_digit(16).ok_or(Error::Invalid)?;
                output.bytes(&[(hi * 16 + lo) as u8])?;
                at += 3;
            }
            b'+' if form => {
                output.bytes(b" ")?;
                at += 1;
            }
            byte => {
                output.bytes(&[byte])?;
                at += 1;
            }
        }
    }
    String::from_utf8(output.0).map_err(|_| Error::Invalid)
}
fn parameter<'a>(query: &'a [u8], name: &[u8]) -> Result<Option<String>> {
    let mut result = None;
    for part in query.split(|byte| *byte == b'&') {
        let mut parts = part.splitn(2, |byte| *byte == b'=');
        let key = decode(parts.next().unwrap(), true)?;
        let value = parts.next().unwrap_or(b"");
        if key.as_bytes() == name {
            if result.is_some() {
                return Err(Error::Invalid);
            }
            result = Some(decode(value, true)?);
        }
    }
    Ok(result)
}
fn hash(value: &str) -> Result<[u8; 32]> {
    if value.len() != 64 {
        return Err(Error::Invalid);
    }
    let mut result = [0; 32];
    for (index, pair) in value.as_bytes().chunks_exact(2).enumerate() {
        let hi = (pair[0] as char).to_digit(16).ok_or(Error::Invalid)?;
        let lo = (pair[1] as char).to_digit(16).ok_or(Error::Invalid)?;
        result[index] = (hi * 16 + lo) as u8;
    }
    Ok(result)
}
pub fn dispatch<F: AtomicReplace>(library: &mut Library<F>, request: &Request) -> Result<Reply> {
    match handle(library, request) {
        Err(Error::Invalid) => failure(400, "Invalid request"),
        result => result,
    }
}
fn handle<F: AtomicReplace>(library: &mut Library<F>, request: &Request) -> Result<Reply> {
    let mut parts = request.path.splitn(2, |byte| *byte == b'?');
    let path = parts.next().unwrap();
    let query = parts.next().unwrap_or(b"");
    match (request.method.as_slice(), path) {
        (b"GET", b"/api/config") => {
            let mut body=Output::new();
            body.bytes(b"{\"desktopMode\":false,\"filesystemRoot\":false,\"trashAvailable\":false,\"writeAccess\":\"editableFolders\",\"editableFolders\":")?;
            body.bytes(if library.editable(){b"[\"\"]"}else{b"[]"})?;
            body.bytes(b",\"mediaRoots\":[{\"id\":\"native-library\",\"name\":\"AluminOS Library\",\"namespaced\":false,\"editableFolders\":")?;
            body.bytes(if library.editable(){b"[\"\"]"}else{b"[]"})?;body.bytes(b"}]}")?;json(body)
        }
        (b"GET", b"/api/events/stream") => {
            let mut body = Output::new();
            body.bytes(b"data: {\"type\":\"connected\"}\n\n")?;
            reply(200, b"text/event-stream", Body::Stream(body.0))
        }
        (b"GET", b"/api/files") => {
            let directory = parameter(query, b"dir")?.unwrap_or_default();
            let entries = match library.list(&directory) {
                Ok(entries) => entries,
                Err(error) => return backend(error),
            };
            let mut body = Output::new();
            body.bytes(b"{\"files\":[")?;
            for (index, entry) in entries.iter().enumerate() {
                if index != 0 {
                    body.bytes(b",")?;
                }
                body.bytes(b"{\"path\":")?;
                body.quote(&entry.path)?;
                body.bytes(b",\"name\":")?;
                body.quote(&entry.name)?;
                body.bytes(b",\"type\":")?;
                body.quote(kind(entry.kind))?;
                body.bytes(b",\"extension\":")?;
                body.quote(&extension(&entry.name)?)?;
                body.bytes(b",\"isDirectory\":")?;
                body.bytes(if entry.kind == Kind::Directory {
                    b"true"
                } else {
                    b"false"
                })?;
                body.bytes(b",\"size\":")?;
                body.number(entry.size)?;
                body.bytes(b"}")?;
            }
            body.bytes(b"]}")?;
            json(body)
        }
        (b"GET", b"/api/files/text") => {
            let path = parameter(query, b"path")?.ok_or(Error::Invalid)?;
            let text = match library.read_text(&path) {
                Ok(text) => text,
                Err(error) => return backend(error),
            };
            let mut body = Output::new();
            body.bytes(b"{\"content\":")?;
            body.quote(&text.content)?;
            body.bytes(b",\"version\":\"")?;
            body.hash(text.hash)?;
            body.bytes(b"\"}")?;
            json(body)
        }
        (b"POST", b"/api/desktop/resolve") => {
            let object = Object::parse(&request.body)?;
            if !matches!(object.get("absolute"), None | Some(Scalar::Bool(false))) {
                return failure(400, "Native logical paths required");
            }
            let target = match library.resolve(object.string("path")?, false) {
                Ok(target) => target,
                Err(error) => return backend(error),
            };
            let mut body = Output::new();
            body.bytes(b"{\"path\":")?;
            body.quote(&target.path)?;
            body.bytes(b",\"isDirectory\":")?;
            body.bytes(if target.kind == Kind::Directory {
                b"true"
            } else {
                b"false"
            })?;
            body.bytes(b",\"mediaType\":")?;
            body.quote(kind(target.kind))?;
            body.bytes(b",\"editable\":")?;
            body.bytes(if library.editable() {
                b"true"
            } else {
                b"false"
            })?;
            body.bytes(b"}")?;
            json(body)
        }
        (b"POST", b"/api/files/edit") => {
            let object = Object::parse(&request.body)?;
            let path = object.string("path")?;
            let content = object.string("content")?;
            if object.get("base64Content").is_some() || object.get("expectedVersion").is_some() {
                return failure(
                    400,
                    "Native text save requires content and optional expectedHash",
                );
            }
            let expected = match object.get("expectedHash") {
                None | Some(Scalar::Null) => None,
                Some(Scalar::String(value)) => Some(hash(value)?),
                _ => return Err(Error::Invalid),
            };
            // Reserve the entire successful wire response BEFORE mutation.
            let mut body = Output::new();
            body.bytes(b"{\"success\":true,\"message\":\"File saved\",\"version\":\"")?;
            let offset = body.0.len();
            body.bytes(&[b'0'; 64])?;
            body.bytes(b"\"}")?;
            let mut response = json(body)?;
            let saved = match library.save_text(path, content, expected) {
                Ok(saved) => saved,
                Err(error) => return backend(error),
            };
            let Body::Finite(bytes) = &mut response.body else {
                unreachable!()
            };
            let hex = b"0123456789abcdef";
            for (index, byte) in saved.iter().enumerate() {
                bytes[offset + index * 2] = hex[(byte >> 4) as usize];
                bytes[offset + index * 2 + 1] = hex[(byte & 15) as usize];
            }
            Ok(response)
        }
        (b"GET", path) if path.starts_with(b"/api/media/") => media(
            library,
            &decode(&path[b"/api/media/".len()..], false)?,
            request,
        ),
        _ => failure(501, "Operation is not yet available in the native service"),
    }
}
fn media<F: AtomicReplace>(
    library: &mut Library<F>,
    path: &str,
    request: &Request,
) -> Result<Reply> {
    let entry = match library.entry(path) {
        Ok(entry) => entry,
        Err(error) => return backend(error),
    };
    if entry.kind == Kind::Directory {
        return failure(400, "Expected file");
    }
    let (mut response,selected)=range_response(path,entry.size,request)?;
    let Some((start,end))=selected else{return Ok(response);};
    let size = usize::try_from(end - start).map_err(|_| Error::Capacity)?;
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(size).map_err(|_| Error::Capacity)?;
    bytes.resize(size, 0);
    let mut offset = 0;
    while offset < size {
        let count = match library.read_media(path, start + offset as u64, &mut bytes[offset..]) {
            Ok(count) => count,
            Err(error) => return backend(error),
        };
        if count == 0 || count > size - offset {
            return failure(500, "Incomplete native file read");
        }
        offset += count;
    }
    response.body=Body::Finite(bytes);Ok(response)
}
pub(crate) struct MediaPlan<R>{pub reply:Reply,pub reader:Option<(R,u64,u64)>}
pub(crate) fn media_plan<F:AtomicReplace+ReadSnapshot>(library:&mut Library<F>,request:&Request)->Result<MediaPlan<F::Reader>>{
    match media_plan_inner(library,request){Err(Error::Invalid)=>Ok(MediaPlan{reply:failure(400,"Invalid request")?,reader:None}),result=>result}
}
fn media_plan_inner<F:AtomicReplace+ReadSnapshot>(library:&mut Library<F>,request:&Request)->Result<MediaPlan<F::Reader>>{
    let path=request.path.split(|byte|*byte==b'?').next().unwrap_or(b"");let path=decode(path.strip_prefix(b"/api/media/").ok_or(Error::Invalid)?,false)?;
    let reader=match library.reader(&path){Ok(reader)=>reader,Err(error)=>return Ok(MediaPlan{reply:backend(error)?,reader:None})};
    let (reply,selected)=range_response(&path,reader.len(),request)?;
    Ok(MediaPlan{reply,reader:selected.map(|(start,end)|(reader,start,end))})
}
fn range_response(path:&str,size:u64,request:&Request)->Result<(Reply,Option<(u64,u64)>)>{
    let mut ranges = request
        .headers
        .iter()
        .filter(|header| header.name.eq_ignore_ascii_case(b"range"));
    let range = ranges.next();
    let duplicate = ranges.next().is_some();
    let selected = if duplicate {
        None
    } else if let Some(range) = range {
        range_bytes(&range.value, size)
    } else {
        Some((0, size))
    };
    let Some((start, end)) = selected else {
        let mut response = reply(416, b"application/octet-stream", Body::Finite(Vec::new()))?;
        content_range(&mut response, None, size)?;
        return Ok((response,None));
    };
    let mime: &[u8] = if suffix(path,".png") {
        b"image/png"
    } else if suffix(path,".jpg") || suffix(path,".jpeg") {
        b"image/jpeg"
    } else if suffix(path,".wav") {
        b"audio/wav"
    } else {
        b"application/octet-stream"
    };
    let mut response = reply(
        if range.is_some() { 206 } else { 200 },
        mime,
        Body::Stream(Vec::new()),
    )?;
    if range.is_some() {
        content_range(&mut response, Some((start, end)), size)?;
    }
    Ok((response,Some((start,end))))
}
fn range_bytes(value: &[u8], size: u64) -> Option<(u64, u64)> {
    let value = core::str::from_utf8(value.strip_prefix(b"bytes=")?).ok()?;
    let (first, last) = value.split_once('-')?;
    if size == 0 {
        return None;
    }
    let number = |value: &str| {
        if !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit()) {
            value.parse::<u64>().ok()
        } else {
            None
        }
    };
    if first.is_empty() {
        let length = number(last)?;
        return (length != 0).then_some((size.saturating_sub(length), size));
    }
    let start = number(first)?;
    let end = if last.is_empty() {
        size
    } else {
        number(last)?.saturating_add(1).min(size)
    };
    (start < size && start < end).then_some((start, end))
}
fn content_range(response: &mut Reply, range: Option<(u64, u64)>, size: u64) -> Result<()> {
    let mut value = Output::new();
    value.bytes(b"bytes ")?;
    if let Some((start, end)) = range {
        value.number(start)?;
        value.bytes(b"-")?;
        value.number(end - 1)?;
    } else {
        value.bytes(b"*")?;
    }
    value.bytes(b"/")?;
    value.number(size)?;
    let mut name = Output::new();
    name.bytes(b"content-range")?;
    response
        .headers
        .try_reserve(1)
        .map_err(|_| Error::Capacity)?;
    response.headers.push(Header {
        name: name.0,
        value: value.0,
    });
    Ok(())
}

fn extension(name: &str) -> Result<String> {
    let suffix = if name
        .get(name.len().saturating_sub(8)..)
        .is_some_and(|suffix| suffix.eq_ignore_ascii_case(".fb2.zip"))
    {
        "fb2.zip"
    } else {
        let Some((base, suffix)) = name.rsplit_once('.') else {
            return Ok(String::new());
        };
        if base.is_empty() { "" } else { suffix }
    };
    let mut output = Output::new();
    for byte in suffix.bytes() {
        output.bytes(&[byte.to_ascii_lowercase()])?;
    }
    String::from_utf8(output.0).map_err(|_| Error::Invalid)
}
fn suffix(path:&str,ending:&str)->bool{
    path.get(path.len().saturating_sub(ending.len())..).is_some_and(|value|value.eq_ignore_ascii_case(ending))
}
