//! Guest collections enumerate files synchronously and may call back into
//! the factory. Never hold the DirectWrite registry across a COM callback.
use super::*;
use crate::win64_extended::callback;
use alloc::collections::BTreeSet;
const ALREADY_REGISTERED: i32 = 0x88985006u32 as i32;
const FILE_FORMAT: i32 = 0x88985000u32 as i32;
const CUSTOM: u64 = 1 << 63;

#[derive(Default)]
pub(super) struct Loaders {
    registered: BTreeSet<(u64, bool, u64)>,
    pub(super) files: BTreeMap<u64, File>,
    pub(super) family_sources: BTreeMap<u64, u64>,
}

pub(super) struct File {
    pub(super) loader: u64,
    pub(super) key: u64,
    pub(super) size: u32,
    refs: u32,
}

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

fn register(factory: u64, collection: bool, obj: u64, add: bool) -> i32 {
    if obj == 0 {
        return E_INVALIDARG;
    }
    let key = (factory, collection, obj);
    if add {
        if retain(obj).is_err() {
            return E_INVALIDARG;
        }
        if !state().loaders.registered.insert(key) {
            drop(Owned(obj));
            return ALREADY_REGISTERED;
        }
    } else {
        if !state().loaders.registered.remove(&key) {
            return E_INVALIDARG;
        }
        drop(Owned(obj));
    }
    S_OK
}

// Never feed arbitrary stream bytes into a kernel font parser. Resolve
// streams by content against the already parsed, packaged system faces.
fn match_stream(stream: u64) -> Result<usize, i32> {
    let mut size = 0u64;
    call(stream, 5, [&raw mut size as u64, 0, 0, 0])?;
    if size < 4 { return Err(FILE_FORMAT) }
    let candidate = state().families.iter().any(|f| f.ttf_len as u64 == size);
    let read_size = if candidate { size } else { 4 };
    let (mut fragment, mut ctx) = (0u64, 0u64);
    call(
        stream,
        3,
        [&raw mut fragment as u64, 0, read_size, &raw mut ctx as u64],
    )?;
    let matched = if !candidate || fragment == 0 || fragment.checked_add(size).is_none() {
        None
    } else {
        let st = state();
        st.families.iter().rposition(|f| {
            f.ttf_len as u64 == size
                && (0..size / 64).all(|i| {
                    get::<[u8; 64]>(fragment + 64 * i) == get::<[u8; 64]>(f.guest_ttf + 64 * i)
                })
                && (size / 64 * 64..size)
                    .all(|i| get::<u8>(fragment + i) == get::<u8>(f.guest_ttf + i))
        })
    };
    if matched.is_none() && fragment != 0 && fragment.checked_add(4).is_some() {
        let kind = match get::<[u8; 4]>(fragment).as_ref() {
            Some(b"\0\x01\0\0" | b"true") => "unmatched-ttf",
            Some(b"OTTO") => "unmatched-otf",
            Some(b"ttcf") => "unmatched-ttc",
            Some(b"wOFF") => "unmatched-woff",
            Some(b"wOF2") => "unmatched-woff2",
            _ => "unmatched-stream",
        };
        trace(kind, FILE_FORMAT, size.min(u64::from(u32::MAX)) as u32);
    }
    let _ = call(stream, 4, [ctx, 0, 0, 0]);
    matched.ok_or(FILE_FORMAT)
}

fn create_file(loader: u64, key: u64, size: u32) -> Result<u64, i32> {
    let mut stream = 0u64;
    call(loader, 3, [key, size.into(), &raw mut stream as u64, 0])?;
    if stream == 0 {
        return Err(E_FAIL);
    }
    let stream = Owned(stream);
    let index = match_stream(stream.0)?;
    let vt = state().vt_file;
    let file = alloc_com_obj(vt, index as u64);
    if file == 0 {
        return Err(E_FAIL);
    }
    let saved = rt::alloc(size as usize, false);
    if saved == 0 {
        rt::free(file);
        return Err(E_FAIL);
    }
    let mut bytes = alloc::vec![0;size as usize];
    if !read_bytes(key, &mut bytes) || !copy(saved, &bytes) || retain(loader).is_err() {
        rt::free(saved);
        rt::free(file);
        return Err(E_FAIL);
    }
    state().loaders.files.insert(
        file,
        File {
            loader,
            key: saved,
            size,
            refs: 1,
        },
    );
    Ok(file)
}

pub(super) fn mask(collection: u64, st: &DWriteState) -> u64 {
    let tag = obj_tag(collection);
    if tag & CUSTOM != 0 {
        tag & !CUSTOM
    } else {
        (1u64 << st.families.len()) - 1
    }
}

fn enumerate(factory: u64, loader: u64, key: u64, size: u32) -> Result<u64, i32> {
    let mut enumerator = 0u64;
    call(
        loader,
        3,
        [factory, key, size.into(), &raw mut enumerator as u64],
    )?;
    if enumerator == 0 {
        return Err(E_FAIL);
    }
    let enumerator = Owned(enumerator);
    let mut families = 0;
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
        let st = state();
        if get::<u64>(file.0) != Some(st.vt_file) {
            return Err(E_NOTIMPL);
        }
        let f = st
            .families
            .get(obj_tag(file.0) as usize)
            .ok_or(E_INVALIDARG)?;
        for (i, alias) in st.families.iter().enumerate() {
            if alias.win_path == f.win_path {
                families |= 1 << i
            }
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
pub(super) fn register_collection(f:u64,loader:u64)->i32 { register(f,true,loader,true) }
pub(super) fn unregister_collection(f:u64,loader:u64)->i32 { register(f,true,loader,false) }
pub(super) fn register_file(f:u64,loader:u64)->i32 { register(f,false,loader,true) }
pub(super) fn unregister_file(f:u64,loader:u64)->i32 { register(f,false,loader,false) }
pub(super) fn custom_file(factory:u64,key:u64,size:u32,loader:u64,out:u64)->i32 {
    if !put(out,0u64)||key==0||size==0||size>65536||!state().loaders.registered.contains(&(factory,false,loader)){return E_INVALIDARG}
    match create_file(loader,key,size){
        Ok(file)=>{put(out,file);trace("file",S_OK,1);S_OK}
        Err(hr)=>{trace("file",hr,0);hr}
    }
}
pub(super) fn custom_collection(factory:u64,loader:u64,key:u64,size:u32,out:u64)->i32 {
    if !put(out,0u64)||(key==0 && size!=0)||!state().loaders.registered.contains(&(factory,true,loader)){return E_INVALIDARG}
    match enumerate(factory,loader,key,size) {
        Ok(mask)=>{
            let vt=state().vt_collection;
            let col=alloc_com_obj(vt,CUSTOM|mask);
            if col==0{return E_FAIL}
            put(out,col);trace("collection",S_OK,mask.count_ones());S_OK
        }
        Err(hr)=>{trace("collection",hr,0);hr}
    }
}
pub(super) fn file_addref(file:u64)->u32 {
    let mut st=state();
    let Some(f)=st.loaders.files.get_mut(&file) else{return 2};
    f.refs=f.refs.saturating_add(1);
    f.refs
}
pub(super) fn file_release(file:u64)->u32 {
    let item={
        let mut st=state();
        let Some(f)=st.loaders.files.get_mut(&file) else{return 1};
        if f.refs>1 {f.refs-=1;return f.refs}
        st.loaders.files.remove(&file).unwrap()
    };
    drop(Owned(item.loader));
    rt::free(item.key);
    rt::free(file);
    0
}
}
