#![forbid(unsafe_code)]
//! Guest loader callbacks run outside the catalog lock.
use super::*;
use crate::win64_extended::callback;

fn call(obj: u64, slot: u64, args: [u64; 4]) -> Result<i32, i32> {
    let method = get::<u64>(obj)
        .filter(|v| *v != 0)
        .and_then(|v| get::<u64>(v.checked_add(slot * 8)?))
        .filter(|v| *v != 0)
        .ok_or(E_INVALIDARG)?;
    let [a, b, c, d] = args;
    let rc = callback(method, [obj, a, b, c, d], rt::callback_teb()) as i32;
    if rc < 0 { Err(rc) } else { Ok(rc) }
}

pub(super) fn retain(obj: u64) -> Result<(), i32> {
    call(obj, 1, [0; 4]).map(|_| ())
}

struct Owned(u64);
impl Drop for Owned {
    fn drop(&mut self) {
        let _ = call(self.0, 2, [0; 4]);
    }
}

fn registration(factory: u64, collection: bool, loader: u64, action: i32) -> i32 {
    dw::registration(
        rt::pid(),
        dw::Registration { factory, loader, collection: collection.into() },
        action,
    )
}

fn register(factory: u64, collection: bool, obj: u64, add: bool) -> i32 {
    if add && retain(obj).is_err() {
        return E_INVALIDARG;
    }
    let hr = registration(factory, collection, obj, if add { 1 } else { -1 });
    if (add && hr != S_OK) || (!add && hr == S_OK) {
        drop(Owned(obj));
    }
    hr
}

fn match_stream(stream: u64) -> Result<usize, i32> {
    let mut size = 0u64;
    call(stream, 5, [&raw mut size as u64, 0, 0, 0])?;
    let pid = rt::pid();
    let request = dw::stream_size(pid, size as usize);
    if request.status != S_OK {
        return Err(request.status);
    }
    let (mut fragment, mut ctx) = (0u64, 0u64);
    call(stream, 3, [&raw mut fragment as u64, 0, request.count as u64, &raw mut ctx as u64])?;
    let mut bytes = vec![0; request.count];
    let valid = fragment.checked_add(request.count as u64).is_some() && read_bytes(fragment, &mut bytes);
    let _ = call(stream, 4, [ctx, 0, 0, 0]);
    if !valid {
        return Err(dw::FILE_FORMAT);
    }
    let result = dw::match_stream(pid, &bytes);
    if result.status != S_OK {
        let kind = match bytes.get(..4) {
            Some(b"\0\x01\0\0" | b"true") => "unmatched-ttf",
            Some(b"OTTO") => "unmatched-otf",
            Some(b"ttcf") => "unmatched-ttc",
            Some(b"wOFF") => "unmatched-woff",
            Some(b"wOF2") => "unmatched-woff2",
            _ => "unmatched-stream",
        };
        trace(kind, result.status, size.min(u64::from(u32::MAX)) as u32);
        return Err(result.status);
    }
    Ok(result.count)
}

fn create_file(loader: u64, key: u64, size: u32) -> Result<u64, i32> {
    let mut stream = 0u64;
    call(loader, 3, [key, size.into(), &raw mut stream as u64, 0])?;
    if stream == 0 {
        return Err(E_FAIL);
    }
    let stream = Owned(stream);
    let index = match_stream(stream.0)?;
    let vt = tables().vt_file;
    let file = alloc_com_obj(vt, index as u64);
    if file == 0 {
        return Err(E_FAIL);
    }
    let saved = rt::alloc(size as usize, false);
    if saved == 0 {
        rt::free(file);
        return Err(E_FAIL);
    }
    let mut bytes = vec![0; size as usize];
    if !read_bytes(key, &mut bytes) || !copy(saved, &bytes) || retain(loader).is_err() {
        rt::free(saved);
        rt::free(file);
        return Err(E_FAIL);
    }

    let hr = dw::custom_file(rt::pid(), file, dw::CustomFile { loader, key: saved, size, face: index });
    if hr != S_OK {
        drop(Owned(loader));
        rt::free(saved);
        rt::free(file);
        return Err(hr);
    }
    Ok(file)
}

fn enumerate(factory: u64, loader: u64, key: u64, size: u32) -> Result<Vec<usize>, i32> {
    let mut enumerator = 0u64;
    call(loader, 3, [factory, key, size.into(), &raw mut enumerator as u64])?;
    if enumerator == 0 {
        return Err(E_FAIL);
    }
    let enumerator = Owned(enumerator);
    let mut families = Vec::new();
    for _ in 0..4096 {
        let mut more = 0u32;
        call(enumerator.0, 3, [&raw mut more as u64, 0, 0, 0])?;
        if more == 0 {
            return Ok(families);
        }
        let mut file = 0u64;
        call(enumerator.0, 4, [&raw mut file as u64, 0, 0, 0])?;
        if file == 0 {
            return Err(E_FAIL);
        }
        let file = Owned(file);

        if get::<u64>(file.0) != Some(tables().vt_file) {
            return Err(E_NOTIMPL);
        }
        let pid = rt::pid();
        let info = dw::font_info(pid, obj_tag(file.0) as usize, &mut dw::FontInfo::default());
        if info.status != S_OK {
            return Err(info.status);
        }
        let n = dw::alias_indices(pid, info.count, &mut []);
        if !matches!(n.status, S_OK | SHORT) {
            return Err(n.status);
        }
        let from = families.len();
        families.resize(from + n.count, 0);
        let aliases = dw::alias_indices(pid, info.count, &mut families[from..]);
        if aliases.status != S_OK {
            return Err(aliases.status);
        }
    }
    Err(E_FAIL)
}

fn trace(op: &str, status: i32, count: u32) {
    if !crate::browser_guest::wait_tracing::enabled() {
        return;
    }
    use core::sync::atomic::{AtomicU32, Ordering};
    static SAMPLES: AtomicU32 = AtomicU32::new(0);
    if SAMPLES.fetch_add(1, Ordering::Relaxed) < 32 {
        crate::application_runtime::log_line(format_args!(
            "AluminOS: win64-dwrite pid={} op={op} rc={status:#x} count={count}",
            rt::pid()
        ));
    }
}

kwin64_fn! {
    pub(super) fn register_collection(f: u64, loader: u64) -> i32 {
        register(f, true, loader, true)
    }
    pub(super) fn unregister_collection(f: u64, loader: u64) -> i32 {
        register(f, true, loader, false)
    }
    pub(super) fn register_file(f: u64, loader: u64) -> i32 {
        register(f, false, loader, true)
    }
    pub(super) fn unregister_file(f: u64, loader: u64) -> i32 {
        register(f, false, loader, false)
    }
    pub(super) fn custom_file(factory: u64, key: u64, size: u32, loader: u64, out: u64) -> i32 {
        if !put(out, 0u64)
            || key == 0
            || size == 0
            || size > 65536
            || registration(factory, false, loader, 0) != S_OK
        {
            return E_INVALIDARG;
        }
        match create_file(loader, key, size) {
            Ok(file) => {
                put(out, file);
                trace("file", S_OK, 1);
                S_OK
            }
            Err(hr) => {
                trace("file", hr, 0);
                hr
            }
        }
    }
    pub(super) fn custom_collection(factory: u64, loader: u64, key: u64, size: u32, out: u64) -> i32 {
        if !put(out, 0u64) || (key == 0 && size != 0) || registration(factory, true, loader, 0) != S_OK {
            return E_INVALIDARG;
        }
        match enumerate(factory, loader, key, size) {
            Ok(faces) => {
                let hr = publish(tables().vt_collection, 0, out, |p| {
                    let rc = dw::create_collection(rt::pid(), p, &faces);
                    if rc == S_OK {
                        put(p + 8, p);
                    }
                    rc
                });
                trace("collection", hr, faces.len() as u32);
                hr
            }
            Err(hr) => {
                trace("collection", hr, 0);
                hr
            }
        }
    }
    pub(super) fn file_addref(file: u64) -> u32 {
        match dw::addref(rt::pid(), file) {
            0 => 2,
            refs => refs,
        }
    }
    pub(super) fn file_release(file: u64) -> u32 {
        let pid = rt::pid();
        let item = dw::get_custom_file(pid, file);
        if item.loader == 0 {
            return 1;
        }
        let life = dw::release(pid, file, 0);
        if life.status == S_OK && life.refs == 0 {
            drop(Owned(item.loader));
            rt::free(item.key);
            rt::free(file);
        }
        life.refs
    }
}
