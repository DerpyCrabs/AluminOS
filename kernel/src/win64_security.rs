#![forbid(unsafe_code)]
#![allow(non_snake_case)]

use crate::{
    arch::win64::win64_fn,
    win64_extended::{copy, fail, get, kernel, put, read_bytes},
    win64_runtime::cp2077 as rt,
};
use alloc::{vec, vec::Vec};
use aluminos_win64::{
    security::{self, Token, Tokens},
    sid,
    window::SESSION_SID,
};
use spin::Mutex;

use core::sync::atomic::{AtomicU64, Ordering};
static LOGON_LUID: AtomicU64 = AtomicU64::new(0);
pub(crate) fn session() -> Token {
    let mut luid = LOGON_LUID.load(Ordering::Acquire);
    if luid == 0 {
        let next = crate::win64_runtime::allocate_luid();
        luid = LOGON_LUID
            .compare_exchange(0, next, Ordering::AcqRel, Ordering::Acquire)
            .err()
            .unwrap_or(next);
    }
    Token::session(luid)
}
static TOKENS: Mutex<Tokens> = Mutex::new(Tokens::new());

pub(crate) fn reset() {
    LOGON_LUID.store(0, Ordering::Release);
    *TOKENS.lock() = Tokens::new();
    OBJECTS.lock().clear();
}
pub(crate) fn retire(pid: u32) {
    TOKENS.lock().retire(pid);
}
pub(crate) fn is_token(handle: u64) -> bool {
    (security::FIRST..security::END).contains(&handle)
}
pub(crate) fn valid(handle: u64) -> bool {
    TOKENS.lock().get(rt::pid(), handle, 0).is_ok()
}
pub(crate) fn close(handle: u64) -> bool {
    TOKENS.lock().close(rt::pid(), handle)
}
pub(crate) fn duplicate(
    src: u32,
    h: u64,
    dst: Option<u32>,
    access: u32,
    options: u32,
) -> Result<u64, u32> {
    let mut tokens = TOKENS.lock();
    let result = dst
        .ok_or(6u32)
        .and_then(|dst| tokens.duplicate(src, h, dst, (options & 2 == 0).then_some(access)));
    if options & 1 != 0 {
        tokens.close(src, h);
    }
    result
}

// Ordinary CreateProcess already installs the current session identity.
// A different primary token must never silently receive that identity.
pub(crate) fn check_primary(h: u64, startup: u64, api: &str) -> Result<Option<Token>, u32> {
    if h == 0 {
        return Ok(None);
    }
    let pid = rt::pid();
    let token = TOKENS.lock().primary(pid, h).cloned();
    let result = token.and_then(|token| {
            let same = Tokens::same_identity(&token, session());
            if crate::browser_guest::wait_tracing::enabled() {
                let desktop = startup.checked_add(16).filter(|_| startup != 0)
                    .and_then(get::<u64>).is_some_and(|p| p != 0);
                crate::application_runtime::log_line(format_args!(
                    "AluminOS: win64-primary pid={pid} same={same} restricted={} integrity={:#x} denied={} restricting={} desktop={desktop}",
                    token.restricted, token.integrity, token.denied.len(), token.restricting.len()));
            }
            if same {Ok(None)} else if token.restricted {Ok(Some(token))} else {Err(50)}
        });
    if let Err(code) = result {
        crate::win64_extended::trace_api_error("advapi32.dll", api, 0, code);
    }
    result
}

fn trace(op: &str, class: u32, error: u32) {
    if crate::browser_guest::wait_tracing::enabled() && error != 122 {
        crate::application_runtime::log_line(format_args!(
            "AluminOS: win64-security pid={} op={op} class={class} error={error}",
            rt::pid()
        ));
    }
}
fn handle_result(
    out: u64,
    op: &str,
    make: impl FnOnce(&mut Tokens, u32) -> Result<u64, u32>,
) -> u32 {
    if out == 0 {
        return fail(87);
    }
    let result = kernel(|_| {
        let result = make(&mut TOKENS.lock(), rt::pid());
        if result.is_err() || op == "restrict" {
            trace(op, 0, result.as_ref().err().copied().unwrap_or(0));
        }
        result
    });
    match result {
        Ok(handle) => {
            put(out, handle);
            1
        }
        Err(code) => fail(code),
    }
}

pub(crate) fn read_sid(ptr: u64) -> Result<Vec<u8>, u32> {
    if ptr < 0x10000 || ptr.checked_add(68).is_none() || get::<u8>(ptr) != Some(1) {
        return Err(1337);
    }
    let count = get::<u8>(ptr + 1).filter(|n| *n <= 15).ok_or(1337u32)?;
    let mut bytes = vec![0; 8 + 4 * usize::from(count)];
    if !read_bytes(ptr, &mut bytes) || !sid::valid(&bytes) {
        return Err(1337);
    }
    Ok(bytes)
}
fn sid_list(ptr: u64, count: u32) -> Result<Vec<Vec<u8>>, u32> {
    if count > 4096
        || (count != 0 && (ptr == 0 || ptr.checked_add(16 * u64::from(count)).is_none()))
    {
        return Err(87);
    }
    (0..count)
        .map(|i| read_sid(get::<u64>(ptr + 16 * u64::from(i)).ok_or(87u32)?))
        .collect()
}

pub(crate) fn read_acl(ptr: u64) -> Result<Vec<u8>, u32> {
    if ptr < 0x10000 || ptr.checked_add(65535).is_none() {
        return Err(1336);
    }
    let len = get::<u16>(ptr + 2)
        .filter(|n| *n >= 8 && *n % 4 == 0)
        .ok_or(1336u32)?;
    let mut acl = vec![0; usize::from(len)];
    if !read_bytes(ptr, &mut acl) {
        return Err(1336);
    }
    Ok(acl)
}
fn add(prt: u64, revision: u32, index: u32, extra: &[u8]) -> Result<(), u32> {
    let mut acl = read_acl(prt)?;
    security::insert_aces(&mut acl, revision, index, extra)?;
    copy(prt, &acl);
    Ok(())
}
fn add_sid_ace(acl: u64, revision: u32, flags: u32, mask: u32, ptr: u64, kind: u8) -> u32 {
    kernel(|_| {
        let flags = u8::try_from(flags).map_err(|_| 87u32)?;
        let bytes = security::ace(kind, flags, mask, &read_sid(ptr)?)?;
        add(acl, revision, u32::MAX, &bytes)
    })
    .map(|_| 1)
    .unwrap_or_else(fail)
}

fn snapshot(h: u64) -> Result<Token, u32> {
    if h == (-4i64 as u64) || h == (-6i64 as u64) {
        return Ok(session());
    }
    TOKENS.lock().get(rt::pid(), h, security::QUERY).cloned()
}

fn token_information(
    token: &Token,
    class: u32,
    buf: u64,
    len: u32,
    returned: u64,
) -> Result<(), u32> {
    if returned == 0 {
        return Err(87);
    }
    let required = |bytes: usize| {
        put(returned, bytes as u32);
        if buf == 0 || (len as usize) < bytes {
            Err(122u32)
        } else if buf.checked_add(bytes as u64).is_none() {
            Err(87)
        } else {
            Ok(())
        }
    };
    let scalar = |value: u32| {
        required(4)?;
        put(buf, value);
        Ok(())
    };
    match class {
        1 | 4 | 5 | 25 => {
            let offset = if matches!(class, 1 | 25) { 16 } else { 8 };
            required(offset + 12)?;
            let addr = buf + offset as u64;
            put(buf, addr);
            if class == 25 {
                put(buf + 8, 0x60u64);
                copy(addr, &[1u8, 1, 0, 0, 0, 0, 0, 16]);
                put(addr + 8, token.integrity);
            } else {
                if class == 1 {
                    put(
                        buf + 8,
                        if token.denied.iter().any(|g| g == &SESSION_SID) {
                            16u64
                        } else {
                            0
                        },
                    );
                }
                copy(addr, &SESSION_SID);
            }
            Ok(())
        }
        2 | 11 | 28 => {
            let list = match class {
                2 => token.groups.as_slice(),
                28 => core::slice::from_ref(token.logon_sid()),
                _ => token.restricting.as_slice(),
            };
            let offset = 8 + 16 * list.len();
            required(offset + list.iter().map(Vec::len).sum::<usize>())?;
            put(buf, list.len() as u64);
            let mut addr = buf + offset as u64;
            for (i, id) in list.iter().enumerate() {
                let entry = buf + 8 + 16 * i as u64;
                put(entry, addr);
                let mut attrs: u32 = if class == 11 {
                    0
                } else if token.denied.contains(id) {
                    16
                } else {
                    7
                };
                if class != 11 && id == token.logon_sid() {
                    attrs |= 0xc0000000;
                }
                put(entry + 8, u64::from(attrs));
                copy(addr, id);
                addr += id.len() as u64;
            }
            Ok(())
        }
        3 => scalar(0),
        6 => {
            required(8 + token.dacl.len())?;
            put(buf, buf + 8);
            copy(buf + 8, &token.dacl);
            Ok(())
        }
        8 => scalar(token.kind),
        9 if token.kind == 2 => scalar(token.level),
        9 => Err(1349),
        12 => scalar(1),
        18 => scalar(1),
        20 | 23 | 24 | 26 | 29 => scalar(0),
        21 | 40 => scalar(u32::from(token.restricted)),
        31 => {
            required(8)?;
            put(buf, 0u64);
            Ok(())
        }
        _ => {
            put(returned, 0u32);
            Err(50)
        }
    }
}

pub(crate) fn merge_acl(count: u32, list: u64, old: u64, out: u64) -> u32 {
    if !put(out, 0u64)
        || count > 4096
        || (count != 0 && list == 0)
        || list.checked_add(48 * u64::from(count)).is_none()
    {
        return 87;
    }
    let result = kernel(|_| {
        let acl = if old != 0 { Some(read_acl(old)?) } else { None };
        let mut changes = Vec::new();
        for i in 0..u64::from(count) {
            let p = list + 48 * i;
            let trustee = p + 16;
            if get::<u64>(trustee) != Some(0)
                || get::<u32>(trustee + 8) != Some(0)
                || get::<u32>(trustee + 12) != Some(0)
            {
                return Err(50u32);
            }
            let principal = read_sid(get::<u64>(trustee + 24).ok_or(87u32)?)?;
            let flags = u8::try_from(get::<u32>(p + 8).ok_or(87u32)?).map_err(|_| 87u32)?;
            changes.push((
                get::<u32>(p + 4).ok_or(87u32)?,
                get::<u32>(p).ok_or(87u32)?,
                flags,
                principal,
            ));
        }
        security::merge_acl(acl.as_deref(), &changes)
    });
    let bytes = match result {
        Ok(bytes) => bytes,
        Err(code) => {
            kernel(|_| trace("merge-acl", count, code));
            return code;
        }
    };
    let address = rt::alloc(bytes.len(), false);
    if address == 0 {
        return 8;
    }
    copy(address, &bytes);
    put(out, address);
    0
}

win64_fn! {
pub(crate) fn OpenProcessToken(process:u64,access:u32,out:u64)->u32 {
    handle_result(out,"open",|tokens,pid|{
        crate::browser_guest::wait_tracing::win64_event(format_args!(
            "process-token current={} access={access:#x}", process == u64::MAX));
        let (target, identity) = crate::win64_multiprocess::process_identity(pid, process)?;
        tokens.query_process(pid, target, access, identity)
    })
}

pub(crate) fn DuplicateTokenEx(existing:u64,access:u32,attrs:u64,level:u32,kind:u32,out:u64)->u32 {
    if attrs!=0{return fail(50);}
    if !matches!(kind,1|2) || level>3{return fail(87);}
    handle_result(out,"duplicate",|tokens,pid|{
        tokens.derive(pid,existing,access,|old|{
            if old.kind==2 && (level>old.level || (kind==1&&old.level<2)) {return Err(1346);}
            let mut token=old.clone();
            token.kind=kind;
            token.level=level;
            Ok(token)
        })
    })
}
pub(crate) fn DuplicateToken(existing:u64,level:u32,out:u64)->u32 {
    DuplicateTokenEx(existing,security::QUERY|4,0,level,2,out)
}

pub(crate) fn CreateRestrictedToken(existing:u64,flags:u32,disable_cnt:u32,disable:u64,
    delete_cnt:u32,delete:u64,restrict_cnt:u32,restrict:u64,out:u64)->u32 {
    if delete_cnt!=0 && delete==0{return fail(87);}
    handle_result(out,"restrict",|tokens,pid|{
        let disabled=sid_list(disable,disable_cnt)?;
        let restricting=sid_list(restrict,restrict_cnt)?;
        tokens.derive(pid,existing,0,|t|t.restrict(flags,disabled,restricting))
    })
}

pub(crate) fn GetTokenInformation(h:u64,class:u32,buf:u64,len:u32,returned:u64)->u32{
    kernel(|_|{
        let result=snapshot(h).and_then(|t|token_information(&t,class,buf,len,returned));
        if let Err(e)=result {trace("query",class,e);}
        result
    }).map(|_|1).unwrap_or_else(fail)
}
pub(crate) fn SetTokenInformation(h:u64,class:u32,buf:u64,len:u32)->u32{
    if buf==0{return fail(87);}
    kernel(|_|{
        let result=(||{
            let mut tokens=TOKENS.lock();
            let token=tokens.adjust(rt::pid(),h)?;
            match class {
                6 if len>=8=>token.set_dacl(read_acl(get::<u64>(buf).ok_or(87u32)?)?),
                25 if len>=16=>{
                    let id=read_sid(get::<u64>(buf).ok_or(1337u32)?)?;
                    if id.len()!=12 || id[..8]!=[1,1,0,0,0,0,0,16]{return Err(1337);}
                    token.lower_integrity(u32::from_le_bytes(id[8..].try_into().unwrap()))
                }
                6|25=>Err(122),
                _=>Err(50),
            }
        })();
        trace("set",class,result.as_ref().err().copied().unwrap_or(0));
        result
    }).map(|_|1).unwrap_or_else(fail)
}

pub(crate) fn CheckTokenMembership(h:u64,ptr:u64,out:u64)->u32{
    if out==0{return fail(87);}
    put(out,0u32);
    kernel(|_|{
        let principal=read_sid(ptr)?;
        let token=if h==0{session()}else{snapshot(h)?};
        if h!=0 && token.kind!=2{return Err(1309);}
        put(out,u32::from(token.member(&principal)));
        Ok(1)
    }).unwrap_or_else(fail)
}

pub(crate) fn AccessCheck(sd:u64,h:u64,desired:u32,mapping:u64,privileges:u64,priv_len:u64,granted:u64,status:u64)->u32 {
    if sd==0||mapping==0||priv_len==0||granted==0||status==0{return fail(87);}
    put(granted,0u32);put(status,0u32);
    let len=get::<u32>(priv_len).unwrap_or(0);
    put(priv_len,8u32);
    if privileges==0||len<8{return fail(122);}
    put(privileges,0u64);
    kernel(|_|{
        let mut dacl=0u64;
        let mut present=0u32;
        let mut defaulted=0u32;
        if crate::win64_sysapi::descriptor_part(sd,3,&raw mut present as u64,&raw mut dacl as u64,&raw mut defaulted as u64)==0{return Err(1338);}
        // This subset handles explicit discretionary lists only.
        if present==0 || dacl==0 || get::<u16>(sd+2).is_some_and(|c|c&16!=0){return Err(50);}
        let token=snapshot(h)?;
        let generic=get::<[u32;4]>(mapping).ok_or(87u32)?;
        let allowed=token.check(&read_acl(dacl)?,desired,generic)?;
        put(status,u32::from(allowed));
        if allowed{put(granted,desired);}else{rt::error(5);}
        Ok(1)
    }).unwrap_or_else(fail)
}

pub(crate) fn AddAce(acl:u64,revision:u32,index:u32,list:u64,len:u32)->u32{
    if list==0||len==0||len>65535{return fail(87);}
    kernel(|_|{
        let mut extra=vec![0;len as usize];
        if !read_bytes(list,&mut extra){return Err(87);}
        add(acl,revision,index,&extra)
    }).map(|_|1).unwrap_or_else(fail)
}
pub(crate) fn AddAccessAllowedAce(acl:u64,rev:u32,mask:u32,principal:u64)->u32{
    add_sid_ace(acl,rev,0,mask,principal,0)
}
pub(crate) fn AddAccessAllowedAceEx(acl:u64,rev:u32,flags:u32,mask:u32,principal:u64)->u32{
    add_sid_ace(acl,rev,flags,mask,principal,0)
}
pub(crate) fn AddMandatoryAce(acl:u64,rev:u32,flags:u32,mask:u32,principal:u64)->u32{
    add_sid_ace(acl,rev,flags,mask,principal,17)
}
}

// Win64 session metadata shared by the broker and child processes.
use alloc::{collections::BTreeMap, string::String};

#[derive(PartialOrd, Ord, PartialEq, Eq)]
enum Object {
    File(String),
    Named(String),
    Process(u32),
    Thread(u32),
    Token(u64),
    Handle(u64),
    Sync(u64),
}
static OBJECTS: Mutex<BTreeMap<Object, security::ObjectSecurity>> = Mutex::new(BTreeMap::new());

fn resolve(target: Target, ty: u32) -> Result<(Object, bool), u32> {
    let (raw, dir) = match target {
        Target::Name(name) => {
            let raw = crate::win64_extended::wide(name)
                .filter(|n| !n.is_empty())
                .ok_or(87u32)?;
            if ty == 6 {
                return Ok((Object::Named(raw), false));
            }
            let (attrs, _) = rt::file_metadata(&raw).ok_or(2u32)?;
            (raw, attrs & 16 != 0)
        }
        Target::Handle(h, sync) if ty == 6 => {
            use crate::win64_multiprocess as mp;
            let key = if h == u64::MAX {
                Object::Process(rt::pid())
            } else if h == u64::MAX - 1 {
                Object::Thread(rt::tid())
            } else if let Some(pid) = mp::process_handle_pid(h) {
                Object::Process(pid)
            } else if is_token(h) {
                Object::Token(TOKENS.lock().object_id(rt::pid(), h)?)
            } else if let Some(tid) = rt::thread_id_for_handle(h) {
                Object::Thread(tid)
            } else if let Some(id) = sync {
                Object::Sync(id)
            } else if rt::object_basic_info(h).is_some()
                || crate::win64_jobs::valid(h)
                || mp::is_named_pipe_handle(h)
                || crate::win64_sysinfo_fs::is_pipe_handle(h)
                || crate::win64_sync_once::is_iocp_handle(h)
            {
                Object::Handle(h)
            } else {
                return Err(6);
            };
            return Ok((key, false));
        }
        Target::Handle(h, _) => {
            let (path, attrs, _) = rt::file_handle_info(h).ok_or(6u32)?;
            (path, attrs & 16 != 0)
        }
    };
    let raw = raw
        .strip_prefix(r"\\?\")
        .or_else(|| raw.strip_prefix(r"\??\"))
        .unwrap_or(&raw);
    let path = raw
        .get(2..)
        .filter(|_| raw.as_bytes()[1] == b':')
        .unwrap_or(raw);
    let cwd = rt::current_dir();
    let prefix = if path.starts_with(['/', '\\']) {
        ""
    } else {
        cwd.strip_prefix("C:").unwrap_or(&cwd)
    };
    let mut parts = Vec::new();
    for piece in prefix.split(['/', '\\']).chain(path.split(['/', '\\'])) {
        match piece {
            "" | "." => (),
            ".." => {
                parts.pop();
            }
            _ => parts.push(piece),
        }
    }
    Ok((Object::File(parts.join("/").to_ascii_lowercase()), dir))
}

fn file_dacl(path: &str, directory: bool) -> Result<Vec<u8>, u32> {
    let table = OBJECTS.lock();
    let mut current = path;
    let mut levels = 0;
    loop {
        if let Some(parent) = table
            .get(&Object::File(String::from(current)))
            .and_then(|o| o.dacl.as_ref())
        {
            let mut acl = parent.clone();
            drop(table);
            for depth in (0..levels).rev() {
                let Some(next) = security::inherit_dacl(&acl, depth != 0 || directory)? else {
                    return Ok(session().dacl);
                };
                acl = next;
            }
            return Ok(acl);
        }
        if current.is_empty() {
            break;
        }
        current = current.rsplit_once('/').map_or("", |(parent, _)| parent);
        levels += 1;
    }
    Ok(session().dacl)
}

win64_fn! {
pub(crate) fn ConvertStringSecurityDescriptorToSecurityDescriptorW(text:u64, rev:u32, out:u64, size:u64)->u32 {
    if !put(out,0u64) { return fail(87); }
    put(size,0u32);
    if rev!=1 { return fail(1305); }
    let parsed = kernel(|_| security::parse_descriptor(&crate::win64_extended::wide(text).ok_or(87u32)?));
    let bytes = match parsed { Ok(bytes)=>bytes, Err(e)=>return fail(e) };
    let base = rt::alloc(bytes.len(),false);
    if base==0 { return fail(8); }
    copy(base,&bytes);
    put(out,base);
    put(size,bytes.len() as u32);
    1
}

pub(crate) fn GetNamedSecurityInfoW(name:u64, ty:u32, fields:u32, owner:u64, group:u64, dacl:u64, sacl:u64, sd:u64)->u32 {
    get_security(Target::Name(name),ty,fields,owner,group,dacl,sacl,sd)
}
pub(crate) fn SetNamedSecurityInfoW(name:u64, ty:u32, fields:u32, owner:u64, group:u64, dacl:u64, sacl:u64)->u32 {
    set_security(Target::Name(name),ty,fields,owner,group,dacl,sacl)
}
}

pub(crate) enum Target {
    Name(u64),
    Handle(u64, Option<u64>),
}

pub(crate) fn get_security(
    target: Target,
    ty: u32,
    fields: u32,
    owner: u64,
    group: u64,
    dacl: u64,
    sacl: u64,
    sd: u64,
) -> u32 {
    for output in [owner, group, dacl, sacl, sd] {
        put(output, 0u64);
    }
    if sd == 0 {
        return 87;
    }
    let result = kernel(|_| {
        security::validate_fields(ty, fields, false)?;
        let (key, dir) = resolve(target, ty)?;
        let object = OBJECTS.lock().get(&key).cloned().unwrap_or_default();
        let inherited = if fields & 4 == 0 || object.dacl.is_some() {
            Vec::new()
        } else if let Object::File(path) = key {
            file_dacl(&path, dir)?
        } else {
            session().dacl
        };
        object.descriptor(ty, fields, &inherited)
    });
    let bytes = match result {
        Ok(bytes) => bytes,
        Err(e) => return e,
    };
    let base = rt::alloc(bytes.len(), false);
    if base == 0 {
        return 8;
    }
    copy(base, &bytes);
    put(sd, base);
    for (out, i) in [(owner, 4), (group, 8), (sacl, 12), (dacl, 16)] {
        let offset = u32::from_le_bytes(bytes[i..i + 4].try_into().unwrap());
        if offset != 0 {
            put(out, base + u64::from(offset));
        }
    }
    0
}

pub(crate) fn set_security(
    target: Target,
    ty: u32,
    fields: u32,
    owner: u64,
    group: u64,
    dacl: u64,
    sacl: u64,
) -> u32 {
    kernel(|_| {
        security::validate_fields(ty, fields, true)?;
        let (key, _) = resolve(target, ty)?;
        let (_, identity) = crate::win64_multiprocess::process_identity(rt::pid(), u64::MAX)?;
        if identity.restricted || identity.integrity < 0x2000 || !identity.member(&SESSION_SID) {
            return Err(5u32);
        }
        let parts = [
            (fields & 1 != 0).then(|| read_sid(owner)).transpose()?,
            (fields & 2 != 0).then(|| read_sid(group)).transpose()?,
            (fields & security::LABEL != 0)
                .then(|| read_acl(sacl))
                .transpose()?,
            (fields & 4 != 0).then(|| read_acl(dacl)).transpose()?,
        ];
        let mut objects = OBJECTS.lock();
        let mut object = objects.get(&key).cloned().unwrap_or_default();
        object.update(ty, fields, parts)?;
        let changed = match &key {
            Object::File(path) => Some(alloc::format!("/{path}")),
            _ => None,
        };
        objects.insert(key, object);
        drop(objects);
        if let Some(path) = changed {
            crate::win64_sysinfo_fs::notify_directory_change(&path, 3, 0x100);
        }
        Ok(())
    })
    .err()
    .unwrap_or(0)
}
