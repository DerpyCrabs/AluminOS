#![forbid(unsafe_code)]
#![allow(non_snake_case)]

use crate::{
    arch::win64::win64_fn,
    derpl_bridge::win64_security as sec,
    win64_extended::{copy, fail, get, kernel, put, read_bytes},
    win64_runtime::cp2077 as rt,
};
use alloc::{vec, vec::Vec};
use aluminos_win64::security::{ALL, LABEL, QUERY, Token};

fn status(error: u32) -> Result<(), u32> {
    if error == 0 { Ok(()) } else { Err(error) }
}

fn value(result: sec::WsecResult) -> Result<u64, u32> {
    status(result.error)?;
    Ok(result.value)
}

fn session_luid() -> Result<u64, u32> {
    value(sec::session(crate::win64_runtime::allocate_luid()))
}

fn prepare_query(h: u64) -> Result<(), u32> {
    if h == u64::MAX - 3 || h == u64::MAX - 5 {
        session_luid()?;
    }
    Ok(())
}

pub(crate) fn session() -> Token {
    Token::session(session_luid().expect("Win64 logon session"))
}

pub(crate) fn reset() {
    sec::reset();
}
pub(crate) fn retire(pid: u32) {
    sec::retire(pid);
}
pub(crate) fn is_token(handle: u64) -> bool {
    sec::is_token(handle)
}
pub(crate) fn valid(handle: u64) -> bool {
    sec::valid(rt::pid(), handle)
}
pub(crate) fn close(handle: u64) -> bool {
    sec::close(rt::pid(), handle)
}
pub(crate) fn duplicate(
    src: u32,
    h: u64,
    dst: Option<u32>,
    access: u32,
    options: u32,
) -> Result<u64, u32> {
    value(sec::duplicate(
        src,
        h,
        dst.unwrap_or_default(),
        dst.is_some(),
        access,
        options,
    ))
}

// Process creation takes a value snapshot before assigning the child PID.
fn primary_identity(pid: u32, h: u64) -> Result<Token, u32> {
    let query = |class| sec::collect_bytes(|out| sec::query_information(pid, h, class, 1, out));
    let mut token = session();
    token.restricted = query(21)?[0] != 0;
    token.integrity = value(sec::integrity_rid(&query(25)?[16..]))? as u32;
    token.dacl = query(6)?.split_off(8);
    let user = query(1)?;
    if user[8] & 16 != 0 {
        token.denied.push(user[16..].to_vec());
    }
    for class in [2, 11] {
        let data = query(class)?;
        let count = u32::from_le_bytes(data[..4].try_into().unwrap()) as usize;
        let mut ids = &data[8 + 16 * count..];
        for entry in data[8..8 + 16 * count].chunks_exact(16) {
            let (sid, rest) = ids.split_at(8 + 4 * usize::from(ids[1]));
            ids = rest;
            if class == 11 {
                token.restricting.push(sid.to_vec());
            } else if entry[8] & 16 != 0 {
                token.denied.push(sid.to_vec());
            }
        }
    }
    Ok(token)
}

pub(crate) fn check_primary(h: u64, startup: u64, api: &str) -> Result<Option<Token>, u32> {
    if h == 0 {
        return Ok(None);
    }
    let pid = rt::pid();
    let result = match value(sec::primary(pid, h)) {
        Ok(0) => Ok(None),
        Ok(_) => primary_identity(pid, h).map(Some),
        Err(code) => Err(code),
    };
    if crate::browser_guest::wait_tracing::enabled() {
        let same = matches!(result, Ok(None));
        let log = |token: &Token| {
            let desktop = startup
                .checked_add(16)
                .filter(|_| startup != 0)
                .and_then(get::<u64>)
                .is_some_and(|p| p != 0);
            crate::application_runtime::log_line(format_args!(
                "AluminOS: win64-primary pid={pid} same={same} restricted={} integrity={:#x} denied={} restricting={} desktop={desktop}",
                token.restricted,
                token.integrity,
                token.denied.len(),
                token.restricting.len()
            ));
        };
        match &result {
            Ok(Some(token)) => log(token),
            Ok(None) => log(&session()),
            Err(50) => {
                if let Ok(token) = primary_identity(pid, h) {
                    log(&token);
                }
            }
            Err(_) => (),
        }
    }
    if let Err(code) = result {
        crate::win64_extended::trace_api_error("advapi32.dll", api, 0, code);
    }
    result
}

fn slices(ids: &[Vec<u8>]) -> Vec<&[u8]> {
    ids.iter().map(Vec::as_slice).collect()
}

// The child record first supplies its PID when the broker resolves the process.
// PID zero keeps temporary handles outside the guest handle namespace.
fn process_id(pid: u32, process: u64) -> Result<u32, u32> {
    let (target, identity) = crate::win64_multiprocess::process_identity(pid, process)?;
    if !identity.restricted {
        return Ok(target);
    }
    let current = value(sec::open_process_token(0, target, QUERY))?;
    let mut restricted = [0; 4];
    let query = sec::query_information(0, current, 21, 1, &mut restricted);
    sec::close(0, current);
    status(query.error)?;
    if restricted[0] != 0 {
        return Ok(target);
    }
    let base = value(sec::open_process_token(0, 0, ALL))?;
    let token = sec::restrict(
        0,
        base,
        0,
        &slices(&identity.denied),
        0,
        0,
        &slices(&identity.restricting),
    );
    sec::close(0, base);
    let h = value(token)?;
    let result = (|| {
        let label = sec::collect_bytes(|out| sec::integrity_sid(identity.integrity, out))?;
        status(sec::set_information(0, h, 25, 16, &label))?;
        status(sec::set_information(0, h, 6, 8, &identity.dacl))?;
        match sec::install_primary(0, h, target) {
            0 | 87 => Ok(target), // Another lookup may have installed this PID.
            error => Err(error),
        }
    })();
    sec::close(0, h);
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
fn handle_result(out: u64, op: &str, make: impl FnOnce(u32) -> Result<u64, u32>) -> u32 {
    if out == 0 {
        return fail(87);
    }
    let result = kernel(|_| {
        let result = make(rt::pid());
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
    if !read_bytes(ptr, &mut bytes) || !sec::valid_sid(&bytes) {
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
    status(sec::entries(&acl).error)?;
    Ok(acl)
}
fn add(prt: u64, revision: u32, index: u32, extra: &[u8]) -> Result<(), u32> {
    let mut acl = read_acl(prt)?;
    status(sec::insert_aces(&mut acl, revision, index, extra).error)?;
    copy(prt, &acl);
    Ok(())
}
fn add_sid_ace(acl: u64, revision: u32, flags: u32, mask: u32, ptr: u64, kind: u32) -> u32 {
    kernel(|_| {
        if flags > 255 {
            return Err(87);
        }
        let sid = read_sid(ptr)?;
        let bytes = sec::collect_bytes(|out| sec::ace(kind, flags, mask, &sid, out))?;
        add(acl, revision, u32::MAX, &bytes)
    })
    .map(|_| 1)
    .unwrap_or_else(fail)
}

fn query_access(pid: u32, h: u64) -> Result<(), u32> {
    status(sec::query_information(pid, h, 8, 1, &mut [0; 4]).error)
}

fn token_information(h: u64, class: u32, buf: u64, len: u32, returned: u64) -> Result<(), u32> {
    let pid = rt::pid();
    prepare_query(h)?;
    if returned == 0 {
        query_access(pid, h)?;
        return Err(87);
    }
    let query = |out: &mut [u8]| sec::query_information(pid, h, class, buf, out);
    let mut small = [0; 160];
    let capacity = small.len().min(len as usize);
    let mut result = query(&mut small[..capacity]);
    let mut bytes = &small[..];
    let mut large = Vec::new();
    if result.error == 122 && buf != 0 && result.value <= u64::from(len) {
        let size = result.value as usize;
        large.try_reserve_exact(size).map_err(|_| 8u32)?;
        large.resize(size, 0);
        result = query(&mut large);
        bytes = &large;
    }
    if result.value != 0 || result.error == 50 {
        put(returned, result.value as u32);
    }
    let written = value(result)?;
    copy(buf, &bytes[..written as usize]);
    Ok(())
}

fn set_information(h: u64, class: u32, buf: u64, len: u32) -> Result<(), u32> {
    let pid = rt::pid();
    // Check handle rights and mutability before reading the guest wrapper.
    let code = sec::set_information(pid, h, class, 0, &[]);
    if code != 122 {
        return status(code);
    }
    let data = match class {
        6 if len >= 8 => read_acl(get::<u64>(buf).ok_or(87u32)?)?,
        25 if len >= 16 => read_sid(get::<u64>(buf).ok_or(1337u32)?)?,
        _ => return Err(122),
    };
    status(sec::set_information(pid, h, class, len, &data))
}

fn descriptor_acl(sd: u64, index: u64) -> Result<Option<Vec<u8>>, u32> {
    let mut acl = 0u64;
    let mut present = 0u32;
    let mut defaulted = 0u32;
    if crate::win64_sysapi::descriptor_part(
        sd,
        index,
        &raw mut present as u64,
        &raw mut acl as u64,
        &raw mut defaulted as u64,
    ) == 0
    {
        return Err(1338);
    }
    (present != 0 && acl != 0)
        .then(|| read_acl(acl))
        .transpose()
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
        let mut principals = Vec::new();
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
            principals.push(read_sid(get::<u64>(trustee + 24).ok_or(87u32)?)?);
            let flags = get::<u32>(p + 8).ok_or(87u32)?;
            if flags > 255 {
                return Err(87);
            }
            changes.push(sec::Change {
                mode: get::<u32>(p + 4).ok_or(87u32)?,
                mask: get::<u32>(p).ok_or(87u32)?,
                flags,
                ..Default::default()
            });
        }
        for (change, sid) in changes.iter_mut().zip(&principals) {
            change.principal = sid;
        }
        sec::collect_bytes(|out| sec::merge_acl(acl.as_deref(), &changes, out))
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
    handle_result(out,"open",|pid|{
        crate::browser_guest::wait_tracing::win64_event(format_args!(
            "process-token current={} access={access:#x}", process == u64::MAX));
        let target = process_id(pid, process)?;
        value(sec::open_process_token(pid, target, access))
    })
}

pub(crate) fn DuplicateTokenEx(existing:u64,access:u32,attrs:u64,level:u32,kind:u32,out:u64)->u32 {
    if attrs!=0{return fail(50);}
    if !matches!(kind,1|2) || level>3{return fail(87);}
    handle_result(out,"duplicate",|pid|{
        value(sec::duplicate_token(pid,existing,access,attrs,level,kind))
    })
}
pub(crate) fn DuplicateToken(existing:u64,level:u32,out:u64)->u32 {
    DuplicateTokenEx(existing,QUERY|4,0,level,2,out)
}

pub(crate) fn CreateRestrictedToken(existing:u64,flags:u32,disable_cnt:u32,disable:u64,
    delete_cnt:u32,delete:u64,restrict_cnt:u32,restrict:u64,out:u64)->u32 {
    if delete_cnt!=0 && delete==0{return fail(87);}
    handle_result(out,"restrict",|pid|{
        let disabled=sid_list(disable,disable_cnt)?;
        let restricting=sid_list(restrict,restrict_cnt)?;
        value(sec::restrict(pid,existing,flags,&slices(&disabled),delete_cnt,delete,&slices(&restricting)))
    })
}

pub(crate) fn GetTokenInformation(h:u64,class:u32,buf:u64,len:u32,returned:u64)->u32{
    kernel(|_|{
        let result=token_information(h,class,buf,len,returned);
        if let Err(e)=result {trace("query",class,e);}
        result
    }).map(|_|1).unwrap_or_else(fail)
}
pub(crate) fn SetTokenInformation(h:u64,class:u32,buf:u64,len:u32)->u32{
    if buf==0{return fail(87);}
    kernel(|_|{
        let result=set_information(h,class,buf,len);
        trace("set",class,result.as_ref().err().copied().unwrap_or(0));
        result
    }).map(|_|1).unwrap_or_else(fail)
}

pub(crate) fn CheckTokenMembership(h:u64,ptr:u64,out:u64)->u32{
    if out==0{return fail(87);}
    put(out,0u32);
    kernel(|_|{
        let principal=read_sid(ptr)?;
        if h==0 { session_luid()?; } else { prepare_query(h)?; }
        let member=value(sec::check_membership(rt::pid(),h,&principal))?;
        put(out,member as u32);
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
        let dacl=descriptor_acl(sd,3)?.ok_or(50u32)?;
        let sacl=descriptor_acl(sd,2)?;
        let pid=rt::pid();
        prepare_query(h)?;
        // A missing TOKEN_QUERY fails the call. A DACL denial sets AccessStatus.
        query_access(pid,h)?;
        let [read,write,execute,all]=get::<[u32;4]>(mapping).ok_or(87u32)?;
        let generic=sec::WsecMapping{read,write,execute,all};
        match value(sec::access_check(pid,h,Some(&dacl),sacl.as_deref(),desired,generic)) {
            Ok(mask)=>{put(status,1u32);put(granted,mask as u32);}
            Err(5)=>rt::error(5),
            Err(code)=>return Err(code),
        }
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

fn resolve<'a>(target: Target, ty: u32, name_buf: &'a mut Vec<u8>) -> Result<sec::Object<'a>, u32> {
    let (raw, dir) = match target {
        Target::Name(name) => {
            let raw = crate::win64_extended::wide(name)
                .filter(|n| !n.is_empty())
                .ok_or(87u32)?;
            if ty == 6 {
                *name_buf = raw.into_bytes();
                return Ok(sec::Object {
                    kind: sec::WSEC_NAMED,
                    name: name_buf,
                    ..Default::default()
                });
            }
            let (attrs, _) = rt::file_metadata(&raw).ok_or(2u32)?;
            (raw, attrs & 16 != 0)
        }
        Target::Handle(h, sync) if ty == 6 => {
            use crate::win64_multiprocess as mp;
            let (kind, id) = if h == u64::MAX {
                (sec::WSEC_PROCESS, u64::from(rt::pid()))
            } else if h == u64::MAX - 1 {
                (sec::WSEC_THREAD, u64::from(rt::tid()))
            } else if let Some(pid) = mp::process_handle_pid(h) {
                (sec::WSEC_PROCESS, u64::from(pid))
            } else if is_token(h) {
                (sec::WSEC_TOKEN, value(sec::object_id(rt::pid(), h))?)
            } else if let Some(tid) = rt::thread_id_for_handle(h) {
                (sec::WSEC_THREAD, u64::from(tid))
            } else if let Some(id) = sync {
                (sec::WSEC_SYNC, id)
            } else if rt::object_basic_info(h).is_some()
                || crate::win64_jobs::valid(h)
                || mp::is_named_pipe_handle(h)
                || crate::win64_sysinfo_fs::is_pipe_handle(h)
                || crate::win64_sync_once::is_iocp_handle(h)
            {
                (sec::WSEC_HANDLE, h)
            } else {
                return Err(6);
            };
            return Ok(sec::Object {
                kind,
                id,
                ..Default::default()
            });
        }
        Target::Handle(h, _) => {
            let (path, attrs, _) = rt::file_handle_info(h).ok_or(6u32)?;
            (path, attrs & 16 != 0)
        }
    };
    let cwd = rt::current_dir();
    *name_buf = sec::collect_bytes(|out| sec::file_key(raw.as_bytes(), cwd.as_bytes(), out))?;
    Ok(sec::Object {
        kind: sec::WSEC_FILE,
        directory: dir,
        name: name_buf,
        id: 0,
    })
}

win64_fn! {
pub(crate) fn ConvertStringSecurityDescriptorToSecurityDescriptorW(text:u64, rev:u32, out:u64, size:u64)->u32 {
    if !put(out,0u64) { return fail(87); }
    put(size,0u32);
    if rev!=1 { return fail(1305); }
    let parsed = kernel(|_| {
        let text=crate::win64_extended::wide(text).ok_or(87u32)?;
        sec::collect_bytes(|out| sec::parse_descriptor(text.as_bytes(),rev,out))
    });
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
        status(sec::validate_fields(ty, fields, false))?;
        let mut name = Vec::new();
        let key = resolve(target, ty, &mut name)?;
        session_luid()?;
        sec::collect_bytes(|out| sec::get_security(key, ty, fields, out))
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
        status(sec::validate_fields(ty, fields, true))?;
        let mut name = Vec::new();
        let key = resolve(target, ty, &mut name)?;
        let pid = process_id(rt::pid(), u64::MAX)?;
        let owner = (fields & 1 != 0).then(|| read_sid(owner)).transpose()?;
        let group = (fields & 2 != 0).then(|| read_sid(group)).transpose()?;
        let sacl = (fields & LABEL != 0).then(|| read_acl(sacl)).transpose()?;
        let dacl = (fields & 4 != 0).then(|| read_acl(dacl)).transpose()?;
        let parts = sec::Parts {
            owner: owner.as_deref(),
            group: group.as_deref(),
            sacl: sacl.as_deref(),
            dacl: dacl.as_deref(),
        };
        status(sec::set_security(pid, key, ty, fields, parts))?;
        if key.kind == sec::WSEC_FILE {
            let path = core::str::from_utf8(key.name).map_err(|_| 87u32)?;
            crate::win64_sysinfo_fs::notify_directory_change(&alloc::format!("/{path}"), 3, 0x100);
        }
        Ok(())
    })
    .err()
    .unwrap_or(0)
}
