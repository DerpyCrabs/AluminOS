//! Win64 registry. DerpL owns the namespace, leases, watches and persistence epoch.
//! The personality registry is the ALRG payload store. Its private cursors never
//! cross the adapter gate or serve as guest handles.
#![forbid(unsafe_code)]
#![allow(non_snake_case)]
#![allow(dead_code)]

use crate::arch::win64::win64_fn;
use crate::derpl_bridge::{self as core_reg, WregKeyInfo};
use crate::win64_extended::{ansi, copy, get, kernel, put, read_bytes, wide};
use crate::win64_runtime::cp2077 as rt;
use alloc::{collections::BTreeMap, string::String, vec, vec::Vec};
use aluminos_win64::registry::{
    DeserializeError, ERROR_ACCESS_DENIED, ERROR_INVALID_HANDLE, ERROR_INVALID_PARAMETER,
    ERROR_MORE_DATA, ERROR_SUCCESS, EncodedValue, REG_CREATED_NEW_KEY, REG_OPENED_EXISTING_KEY,
    RRF_ZEROONFAILURE, RegValue, Registry as Payloads, RootHive, check_buffer_size,
    encode_ansi_raw,
};
use spin::Mutex;

const MAX_REG_DATA_BYTES: usize = 16 * 1024 * 1024;
const MAX_CHILDREN: usize = 1024 - 8;
const QUERY: u32 = 1;
const SET: u32 = 2;
const CREATE: u32 = 4;
const ENUM: u32 = 8;
const NOTIFY: u32 = 16;
const DELETE: u32 = 0x10000;
const TREE_ACCESS: u32 = DELETE | ENUM | QUERY | SET;
const KEY_READ: u32 = 0x20019;
const KEY_WRITE: u32 = 0x20006;
const KEY_ALL: u32 = 0xf003f;
const MAXIMUM_ALLOWED: u32 = 0x0200_0000;
const WOW64_VIEWS: u32 = 0x300;
const LAST_SET: u32 = 4;
const ERROR_NOT_ENOUGH_MEMORY: u32 = 8;
const ERROR_KEY_DELETED: u32 = 1018;

fn status(code: u32) -> Result<(), u32> {
    if code == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(code)
    }
}

fn access_mask(raw: u32, parent: u32) -> Result<u32, u32> {
    // Both WOW64 views share the same ALRG image.
    if raw & WOW64_VIEWS == WOW64_VIEWS {
        return Err(ERROR_INVALID_PARAMETER);
    }
    let mut mask = raw & !(0xf000_0000 | MAXIMUM_ALLOWED | WOW64_VIEWS);
    if raw & 0xa000_0000 != 0 {
        mask |= KEY_READ;
    }
    if raw & 0x4000_0000 != 0 {
        mask |= KEY_WRITE;
    }
    if raw & 0x1000_0000 != 0 {
        mask |= KEY_ALL;
    }
    if raw & MAXIMUM_ALLOWED != 0 {
        mask |= parent;
    }
    Ok(mask)
}

pub(crate) fn is_registry_handle(h: u64) -> bool {
    (0x574b_0000_0001..=0x574b_ffff_ffff).contains(&h)
}

fn components(path: &str) -> impl Iterator<Item = &str> {
    path.split('\\').filter(|s| !s.is_empty())
}

#[derive(Clone)]
struct Location {
    root: u64,
    path: String,
    token: u64,
}

impl Location {
    fn child(&self, name: &str, token: u64) -> Self {
        let mut path = self.path.clone();
        if !path.is_empty() {
            path.push('\\');
        }
        path.push_str(name);
        Self {
            root: self.root,
            path,
            token,
        }
    }

    fn contains(&self, other: &Self) -> bool {
        self.root == other.root
            && (self.path.is_empty()
                || self.path == other.path
                || other
                    .path
                    .strip_prefix(&self.path)
                    .is_some_and(|s| s.starts_with('\\')))
    }

    fn cursor<T>(
        &self,
        image: &mut Payloads,
        use_key: impl FnOnce(&mut Payloads, u64) -> Result<T, u32>,
    ) -> Result<T, u32> {
        if self.path.is_empty() {
            return use_key(image, self.root);
        }
        let cursor = image.open_key(self.root, Some(&self.path))?;
        let result = use_key(image, cursor);
        image.close_key(cursor)?;
        result
    }
}

pub(super) struct Registry {
    image: Payloads,
    // Indexed by immutable identity, never by a dynamic HKEY. Pending nodes
    // have no payload. Only the core retains references to their tombstones.
    locations: BTreeMap<u64, Location>,
    pid: u32,
    ready: Result<(), u32>,
}

impl Registry {
    fn new(image: Payloads, pid: u32) -> Self {
        Self {
            image,
            locations: BTreeMap::new(),
            pid,
            ready: Ok(()),
        }
    }

    // Intern only live components. Each new name is published by a structural
    // change, so the next epoch is unique. Misses consume no storage or IDs.
    fn token(&self, name: &str) -> Result<u64, u32> {
        for loc in self.locations.values() {
            if loc.token != 0
                && loc
                    .path
                    .rsplit('\\')
                    .next()
                    .is_some_and(|s| s.eq_ignore_ascii_case(name))
            {
                return Ok(loc.token);
            }
        }
        core_reg::wreg_epoch()
            .checked_add(1)
            .ok_or(ERROR_NOT_ENOUGH_MEMORY)
    }

    // Validate the entire ALRG tree before replacing the running session.
    fn install(&mut self, persisted: bool) -> Result<(), DeserializeError> {
        use DeserializeError::InvalidRoot;
        if self.pid == 0 {
            return Err(InvalidRoot);
        }
        let mut paths = Vec::new();
        for hive in RootHive::ALL {
            let root = hive.to_hkey();
            let info = core_reg::wreg_resolve(self.pid, root, 0);
            if info.error != 0 {
                return Err(InvalidRoot);
            }
            let loc = Location {
                root,
                path: String::new(),
                token: 0,
            };
            self.locations.insert(info.node_id, loc.clone());
            paths.push(loc);
        }
        let mut index = 0;
        while index < paths.len() {
            let loc = paths[index].clone();
            index += 1;
            loc.cursor(&mut self.image, |image, h| {
                let count = image.query_info_key(h)?.subkey_count;
                if paths.len() + count as usize > MAX_CHILDREN + RootHive::ALL.len() {
                    return Err(ERROR_NOT_ENOUGH_MEMORY);
                }
                for n in 0..count {
                    let name = image.enum_key(h, n)?.name;
                    if name.is_empty() || name.contains('\\') {
                        return Err(ERROR_INVALID_PARAMETER);
                    }
                    paths.push(loc.child(&name, 0));
                }
                Ok(())
            })
            .map_err(|_| InvalidRoot)?;
        }
        if !core_reg::wreg_clear_session() {
            return Err(InvalidRoot);
        }
        for loc in paths.into_iter().skip(RootHive::ALL.len()) {
            let key = self
                .walk(
                    loc.root,
                    Some(&loc.path),
                    Some(KEY_ALL),
                    Some(Create::Import),
                )
                .map_err(|_| InvalidRoot)?;
            self.close_key(key.hkey).map_err(|_| InvalidRoot)?;
        }
        if persisted && !core_reg::wreg_mark_persisted(core_reg::wreg_epoch()) {
            return Err(InvalidRoot);
        }
        Ok(())
    }

    fn resolve(&self, h: u64, need: u32) -> Result<WregKeyInfo, u32> {
        self.ready?;
        if !is_registry_handle(h) && RootHive::from_hkey(h).is_none() {
            return Err(ERROR_INVALID_HANDLE);
        }
        let key = core_reg::wreg_resolve(self.pid, h, need);
        status(key.error)?;
        if key.pending {
            return Err(ERROR_KEY_DELETED);
        }
        Ok(key)
    }

    fn location(&self, id: u64) -> Result<&Location, u32> {
        self.locations.get(&id).ok_or(ERROR_INVALID_HANDLE)
    }

    fn walk(
        &mut self,
        h: u64,
        path: Option<&str>,
        desired: Option<u32>,
        create: Option<Create<'_>>,
    ) -> Result<WregKeyInfo, u32> {
        let mut parts = components(path.unwrap_or("")).peekable();
        let traversal = if create.is_some() { CREATE } else { ENUM };
        let mut parent = self.resolve(h, if parts.peek().is_some() { traversal } else { 0 })?;
        let access = match desired {
            Some(raw) => access_mask(raw, parent.access)?,
            None => parent.access,
        };
        // Name zero duplicates the lease, including a reopen of the same key.
        if parts.peek().is_none() {
            let key = core_reg::wreg_open_key(self.pid, h, 0, access, false);
            status(key.error)?;
            return Ok(key);
        }
        while let Some(name) = parts.next() {
            let last = parts.peek().is_none();
            let grant = if last { access } else { access | traversal };
            let next = self.edge(parent, name, grant, create, last);
            if parent.hkey != h && is_registry_handle(parent.hkey) {
                core_reg::wreg_close_key(self.pid, parent.hkey);
            }
            parent = next?;
        }
        Ok(parent)
    }

    fn edge(
        &mut self,
        parent: WregKeyInfo,
        name: &str,
        grant: u32,
        create: Option<Create<'_>>,
        last: bool,
    ) -> Result<WregKeyInfo, u32> {
        let token = self.token(name)?;
        let loc = self.location(parent.node_id)?.child(name, token);
        let key = core_reg::wreg_open_key(self.pid, parent.hkey, token, grant, create.is_some());
        status(key.error)?;
        if key.created {
            if let Some(Create::Guest(class, now)) = create {
                // Parent and component have been checked. The private payload
                // store has no capacity limit or outstanding guest aliases.
                let class = if last { class } else { None };
                let (cursor, _) = self
                    .image
                    .create_key(loc.root, Some(&loc.path), class, now)?;
                self.image.close_key(cursor)?;
            }
            self.locations.insert(key.node_id, loc);
        }
        Ok(key)
    }

    fn at_key<T>(
        &mut self,
        h: u64,
        sub: Option<&str>,
        need: u32,
        f: impl FnOnce(&mut Self, u64) -> Result<T, u32>,
    ) -> Result<T, u32> {
        if components(sub.unwrap_or("")).next().is_none() {
            self.resolve(h, need)?;
            return f(self, h);
        }
        let temp = self.walk(h, sub, Some(need), None)?;
        let result = f(self, temp.hkey);
        self.close_key(temp.hkey)?;
        result
    }

    pub(super) fn open_key(&mut self, h: u64, path: Option<&str>) -> Result<u64, u32> {
        self.walk(h, path, None, None).map(|key| key.hkey)
    }

    pub(super) fn open_key_access(
        &mut self,
        h: u64,
        path: Option<&str>,
        access: u32,
    ) -> Result<u64, u32> {
        self.walk(h, path, Some(access), None).map(|key| key.hkey)
    }

    pub(super) fn create_key(
        &mut self,
        h: u64,
        path: Option<&str>,
        class: Option<&str>,
        now: u64,
    ) -> Result<(u64, u32), u32> {
        self.create_key_access(h, path, class, now, MAXIMUM_ALLOWED)
    }

    pub(super) fn create_key_access(
        &mut self,
        h: u64,
        path: Option<&str>,
        class: Option<&str>,
        now: u64,
        access: u32,
    ) -> Result<(u64, u32), u32> {
        let key = self.walk(h, path, Some(access), Some(Create::Guest(class, now)))?;
        Ok((
            key.hkey,
            if key.created {
                REG_CREATED_NEW_KEY
            } else {
                REG_OPENED_EXISTING_KEY
            },
        ))
    }

    fn close_key(&self, h: u64) -> Result<(), u32> {
        if !is_registry_handle(h) && RootHive::from_hkey(h).is_none() {
            return Err(ERROR_INVALID_HANDLE);
        }
        status(core_reg::wreg_close_key(self.pid, h))
    }

    fn payload<T>(
        &mut self,
        h: u64,
        need: u32,
        f: impl FnOnce(&mut Payloads, u64) -> Result<T, u32>,
    ) -> Result<T, u32> {
        let key = self.resolve(h, need)?;
        let loc = self
            .locations
            .get(&key.node_id)
            .ok_or(ERROR_INVALID_HANDLE)?;
        loc.cursor(&mut self.image, f)
    }

    pub(super) fn query_value(&mut self, h: u64, name: Option<&str>) -> Result<RegValue, u32> {
        self.payload(h, QUERY, |p, k| p.query_value(k, name))
    }

    pub(super) fn set_value(
        &mut self,
        h: u64,
        name: Option<&str>,
        value: RegValue,
        now: u64,
    ) -> Result<(), u32> {
        let pid = self.pid;
        self.payload(h, SET, |p, k| {
            status(core_reg::wreg_mutate(pid, h, LAST_SET))?;
            p.set_value(k, name, value, now)
        })
    }

    fn delete_value(&mut self, h: u64, name: Option<&str>, now: u64) -> Result<(), u32> {
        let pid = self.pid;
        self.payload(h, SET, |p, k| {
            p.query_value(k, name)?;
            status(core_reg::wreg_mutate(pid, h, LAST_SET))?;
            p.delete_value(k, name, now)
        })
    }

    pub(super) fn delete_open_key(&mut self, h: u64, now: u64) -> Result<(), u32> {
        self.remove(h, false, now)
    }

    fn remove(&mut self, h: u64, recursive: bool, now: u64) -> Result<(), u32> {
        let key = self.resolve(h, if recursive { TREE_ACCESS } else { DELETE })?;
        let target = self.location(key.node_id)?.clone();
        status(core_reg::wreg_delete_key(self.pid, h, recursive))?;
        // Parents always precede their descendants in creation-epoch order.
        // DerpL has already checked the leaf constraint or detached the tree.
        for loc in self
            .locations
            .values()
            .rev()
            .filter(|loc| target.contains(loc))
        {
            self.image.delete_key(loc.root, &loc.path, now)?;
        }
        self.locations.retain(|_, loc| !target.contains(loc));
        Ok(())
    }

    fn delete_tree(&mut self, h: u64, path: Option<&str>, now: u64) -> Result<(), u32> {
        if let Some(subkey) = path {
            if components(subkey).next().is_none() {
                return Err(ERROR_INVALID_PARAMETER);
            }
            return self.at_key(h, path, TREE_ACCESS, |reg, k| reg.remove(k, true, now));
        }
        // A null subkey clears the contents but retains this key and its aliases.
        self.resolve(h, TREE_ACCESS)?;
        let info = self.payload(h, QUERY, |p, k| p.query_info_key(k))?;
        for _ in 0..info.subkey_count {
            let child = self.payload(h, ENUM, |p, k| p.enum_key(k, 0))?;
            self.at_key(h, Some(&child.name), TREE_ACCESS, |reg, k| {
                reg.remove(k, true, now)
            })?;
        }
        if info.value_count != 0 {
            let pid = self.pid;
            self.payload(h, SET, |p, k| {
                status(core_reg::wreg_mutate(pid, h, LAST_SET))?;
                for _ in 0..info.value_count {
                    let name = p.enum_value(k, 0)?.name;
                    p.delete_value(k, Some(&name), now)?;
                }
                Ok(())
            })?;
        }
        Ok(())
    }

    fn rename(&mut self, h: u64, name: &str, now: u64) -> Result<(), u32> {
        if name.is_empty() || name.contains('\\') {
            return Err(ERROR_INVALID_PARAMETER);
        }
        let key = self.resolve(h, DELETE)?;
        let old = self.location(key.node_id)?.clone();
        if old.path.is_empty() {
            return Err(ERROR_ACCESS_DENIED);
        }
        let token = self.token(name)?;
        if token == old.token {
            return status(core_reg::wreg_rename_key(self.pid, h, token));
        }
        let prefix = old.path.rsplit_once('\\').map_or("", |(parent, _)| parent);
        let new = Location {
            root: old.root,
            path: String::from(prefix),
            token: 0,
        }
        .child(name, token);
        // The ALRG store has no rename primitive. Prepare the replacement
        // before publication, preserving child spelling and class.
        let mut staged = self.image.clone();
        let mut moved = Vec::new();
        for (&id, loc) in self.locations.iter().filter(|(_, loc)| old.contains(loc)) {
            let mut dst = new.clone();
            dst.path.push_str(&loc.path[old.path.len()..]);
            if id != key.node_id {
                dst.token = loc.token;
            }
            loc.cursor(&mut self.image, |p, src| {
                let info = p.query_info_key(src)?;
                let (out, disp) = staged.create_key(
                    dst.root,
                    Some(&dst.path),
                    Some(&info.class_name),
                    info.last_write,
                )?;
                if disp != REG_CREATED_NEW_KEY {
                    return Err(183);
                }
                for n in 0..info.value_count {
                    let entry = p.enum_value(src, n)?;
                    staged.set_value(out, Some(&entry.name), entry.value, info.last_write)?;
                }
                staged.close_key(out)
            })?;
            moved.push((id, dst));
        }
        for (id, _) in moved.iter().rev() {
            let src = self.location(*id)?;
            staged.delete_key(src.root, &src.path, now)?;
        }
        status(core_reg::wreg_rename_key(self.pid, h, token))?;
        self.locations.extend(moved);
        self.image = staged;
        Ok(())
    }
}

#[derive(Clone, Copy)]
enum Create<'a> {
    Import,
    Guest(Option<&'a str>, u64),
}

static REGISTRY: Mutex<Option<Registry>> = Mutex::new(None);
static WRITER: Mutex<()> = Mutex::new(());
const SNAPSHOT: &str = "/native/win64/registry.bin";
const TEMP: &str = "/native/win64/registry.bin.tmp";

fn seed_dns(reg: &mut Payloads) {
    let [a, b, c, d] = crate::browser_http::active_dns_server();
    reg.ensure_dns_defaults(&alloc::format!("{a}.{b}.{c}.{d}"));
}

fn session_pid() -> u32 {
    let pid = rt::pid();
    if pid != 0 {
        pid
    } else {
        crate::win64_multiprocess::primary_pid()
    }
}

fn drain_signals() -> Vec<u64> {
    let mut pins = Vec::new();
    loop {
        let pin = core_reg::wreg_pop_signal_event();
        if pin == 0 {
            return pins;
        }
        pins.push(pin);
    }
}

fn deliver(pins: Vec<u64>) {
    for pin in pins {
        if !rt::set_event(pin) {
            crate::application_runtime::log_line(format_args!(
                "AluminOS: registry event delivery failed"
            ));
        }
        rt::close_handle(pin);
    }
}

pub(super) fn with_registry<R>(f: impl FnOnce(&mut Registry) -> R) -> R {
    let mut guard = REGISTRY.lock();
    let reg = guard.get_or_insert_with(|| {
        let mut image = Payloads::with_default_windows10();
        seed_dns(&mut image);
        let mut reg = Registry::new(image, session_pid());
        reg.ready = reg.install(false).map_err(|_| ERROR_NOT_ENOUGH_MEMORY);
        reg
    });
    reg.pid = rt::pid();
    let result = f(reg);
    let pins = drain_signals();
    drop(guard);
    deliver(pins);
    result
}

pub(crate) fn retire_process(pid: u32) {
    let guard = REGISTRY.lock();
    core_reg::wreg_retire_process(pid);
    let pins = drain_signals();
    drop(guard);
    deliver(pins);
}

pub(crate) fn reset_process() {
    retire_process(session_pid());
    let mut guard = REGISTRY.lock();
    if core_reg::wreg_clear_session() {
        *guard = None;
    }
}

pub(crate) fn duplicate(
    src: u32,
    h: u64,
    dst: Option<u32>,
    access: u32,
    options: u32,
) -> Result<u64, u32> {
    with_registry(|reg| {
        if reg.pid != src || !is_registry_handle(h) {
            return Err(ERROR_INVALID_HANDLE);
        }
        let result = if dst != Some(src) {
            Err(ERROR_ACCESS_DENIED)
        } else {
            reg.walk(h, None, (options & 2 == 0).then_some(access), None)
                .map(|key| key.hkey)
        };
        if options & 1 != 0 {
            let _ = reg.close_key(h);
        }
        result
    })
}

/// Exporting bytes does not acknowledge persistence.
pub(crate) fn serialize_snapshot() -> Vec<u8> {
    with_registry(|reg| {
        if reg.ready.is_ok() {
            reg.image.serialize()
        } else {
            Vec::new()
        }
    })
}

pub(crate) fn restore_snapshot(bytes: &[u8]) -> Result<(), DeserializeError> {
    let mut image = Payloads::deserialize(bytes)?;
    seed_dns(&mut image);
    let persisted = image.serialize() == bytes;
    let mut reg = Registry::new(image, session_pid());
    let _writer = WRITER.try_lock().ok_or(DeserializeError::InvalidRoot)?;
    let mut guard = REGISTRY.lock();
    reg.install(persisted)?;
    *guard = Some(reg);
    Ok(())
}

pub(crate) fn flush_snapshot() -> Result<(), u32> {
    persist_snapshot(|bytes| {
        crate::win64_runtime::write_ext4_file_opt(TEMP, bytes)
            && rt::move_file(rt::callback_teb(), TEMP, SNAPSHOT, true) != 0
    })
}

fn persist_snapshot(publish: impl FnOnce(&[u8]) -> bool) -> Result<(), u32> {
    // Never spin on a sleeping filesystem writer. A concurrent caller can retry.
    let _writer = WRITER.try_lock().ok_or(170u32)?;
    let snapshot = with_registry(|reg| {
        reg.ready?;
        Ok::<_, u32>(
            core_reg::wreg_dirty().then(|| (reg.image.serialize(), core_reg::wreg_epoch())),
        )
    })?;
    if let Some((bytes, epoch)) = snapshot {
        if !publish(&bytes) {
            return Err(1016); // ERROR_REGISTRY_IO_FAILED
        }
        let _guard = REGISTRY.lock();
        // A concurrent mutation remains dirty for the next flush.
        core_reg::wreg_mark_persisted(epoch);
    }
    Ok(())
}

fn zero_guest_buffer(dst: u64, len: usize) {
    if dst == 0 || len == 0 {
        return;
    }
    let zeros = [0u8; 256];
    let mut remaining = len.min(MAX_REG_DATA_BYTES);
    let mut offset = 0usize;
    while remaining > 0 {
        let chunk = remaining.min(zeros.len());
        copy(dst.wrapping_add(offset as u64), &zeros[..chunk]);
        offset += chunk;
        remaining -= chunk;
    }
}

fn write_value_data(
    encoded: &EncodedValue,
    type_ptr: u64,
    data_ptr: u64,
    len_ptr: u64,
    zero_on_fail: bool,
) -> u32 {
    if data_ptr != 0 && len_ptr == 0 {
        return ERROR_INVALID_PARAMETER;
    }
    if type_ptr != 0 {
        put(type_ptr, encoded.kind);
    }
    if data_ptr == 0 {
        if len_ptr != 0 {
            put(len_ptr, encoded.bytes.len() as u32);
        }
        return ERROR_SUCCESS;
    }
    let cap = get::<u32>(len_ptr).unwrap_or(0) as usize;
    put(len_ptr, encoded.bytes.len() as u32);
    match check_buffer_size(encoded.bytes.len(), Some(cap)) {
        Ok(_) => {
            if !encoded.bytes.is_empty() {
                copy(data_ptr, &encoded.bytes);
            }
            ERROR_SUCCESS
        }
        Err((code, _)) => {
            if zero_on_fail {
                zero_guest_buffer(data_ptr, cap);
            }
            code
        }
    }
}

fn write_wide_name(text: &str, dst: u64, len_ptr: u64) -> Result<(), u32> {
    let Some(cap) = get::<u32>(len_ptr) else {
        return Err(ERROR_INVALID_PARAMETER);
    };
    let units: Vec<u16> = text.encode_utf16().collect();
    if (cap as usize) < units.len() + 1 {
        return Err(ERROR_MORE_DATA);
    }
    if !units.is_empty() {
        copy(dst, &units);
    }
    put(dst.wrapping_add((units.len() * 2) as u64), 0u16);
    put(len_ptr, units.len() as u32);
    Ok(())
}

fn write_ansi_name(text: &str, dst: u64, len_ptr: u64) -> Result<(), u32> {
    let Some(cap) = get::<u32>(len_ptr) else {
        return Err(ERROR_INVALID_PARAMETER);
    };
    let raw = encode_ansi_raw(text);
    if (cap as usize) < raw.len() + 1 {
        return Err(ERROR_MORE_DATA);
    }
    if !raw.is_empty() {
        copy(dst, &raw);
    }
    put(dst.wrapping_add(raw.len() as u64), 0u8);
    put(len_ptr, raw.len() as u32);
    Ok(())
}

fn open_key_impl(access: u32, hkey: u64, subkey_ptr: u64, result_ptr: u64, is_wide: bool) -> u32 {
    if result_ptr == 0 {
        return ERROR_INVALID_PARAMETER;
    }
    kernel(|_| {
        let subkey = if subkey_ptr != 0 {
            if is_wide {
                wide(subkey_ptr)
            } else {
                ansi(subkey_ptr)
            }
        } else {
            None
        };
        match with_registry(|reg| reg.open_key_access(hkey, subkey.as_deref(), access)) {
            Ok(handle) => {
                put(result_ptr, handle);
                ERROR_SUCCESS
            }
            Err(code) => {
                put(result_ptr, 0u64);
                code
            }
        }
    })
}

fn create_key_impl(
    access: u32,
    hkey: u64,
    subkey_ptr: u64,
    class_ptr: u64,
    result_ptr: u64,
    disp_ptr: u64,
    is_wide: bool,
) -> u32 {
    if result_ptr == 0 {
        return ERROR_INVALID_PARAMETER;
    }
    kernel(|_| {
        let subkey = if subkey_ptr != 0 {
            if is_wide {
                wide(subkey_ptr)
            } else {
                ansi(subkey_ptr)
            }
        } else {
            None
        };
        let class_name = if class_ptr != 0 {
            if is_wide {
                wide(class_ptr)
            } else {
                ansi(class_ptr)
            }
        } else {
            None
        };
        let now = rt::clock();
        match with_registry(|reg| {
            reg.create_key_access(hkey, subkey.as_deref(), class_name.as_deref(), now, access)
        }) {
            Ok((handle, disp)) => {
                put(result_ptr, handle);
                if disp_ptr != 0 {
                    put(disp_ptr, disp);
                }
                ERROR_SUCCESS
            }
            Err(code) => {
                put(result_ptr, 0u64);
                code
            }
        }
    })
}

fn query_value_impl(
    hkey: u64,
    name_ptr: u64,
    type_ptr: u64,
    data_ptr: u64,
    len_ptr: u64,
    is_wide: bool,
) -> u32 {
    if data_ptr != 0 && len_ptr == 0 {
        return ERROR_INVALID_PARAMETER;
    }
    kernel(|_| {
        let name = if name_ptr != 0 {
            if is_wide {
                wide(name_ptr)
            } else {
                ansi(name_ptr)
            }
        } else {
            None
        };
        match with_registry(|reg| {
            reg.payload(hkey, QUERY, |p, k| {
                p.query_value_encoded(k, name.as_deref(), is_wide)
            })
        }) {
            Ok(encoded) => write_value_data(&encoded, type_ptr, data_ptr, len_ptr, false),
            Err(code) => code,
        }
    })
}

fn get_value_impl(
    hkey: u64,
    subkey_ptr: u64,
    value_ptr: u64,
    flags: u32,
    type_ptr: u64,
    data_ptr: u64,
    len_ptr: u64,
    is_wide: bool,
) -> u32 {
    if data_ptr != 0 && len_ptr == 0 {
        return ERROR_INVALID_PARAMETER;
    }
    let zero_on_fail = (flags & RRF_ZEROONFAILURE) != 0;
    let orig_cap = if data_ptr != 0 {
        get::<u32>(len_ptr).unwrap_or(0) as usize
    } else {
        0
    };
    kernel(|_| {
        let subkey = if subkey_ptr != 0 {
            if is_wide {
                wide(subkey_ptr)
            } else {
                ansi(subkey_ptr)
            }
        } else {
            None
        };
        let value = if value_ptr != 0 {
            if is_wide {
                wide(value_ptr)
            } else {
                ansi(value_ptr)
            }
        } else {
            None
        };
        match with_registry(|reg| {
            reg.at_key(hkey, subkey.as_deref(), QUERY, |reg, h| {
                reg.payload(h, QUERY, |p, k| {
                    p.get_value_encoded(k, None, value.as_deref(), flags, is_wide)
                })
            })
        }) {
            Ok(encoded) => write_value_data(&encoded, type_ptr, data_ptr, len_ptr, zero_on_fail),
            Err(code) => {
                if zero_on_fail && data_ptr != 0 {
                    zero_guest_buffer(data_ptr, orig_cap);
                }
                code
            }
        }
    })
}

fn set_value_impl(
    hkey: u64,
    name_ptr: u64,
    kind: u32,
    data_ptr: u64,
    cb_data: u32,
    is_wide: bool,
) -> u32 {
    let len = cb_data as usize;
    if len > MAX_REG_DATA_BYTES || (len > 0 && data_ptr == 0) {
        return ERROR_INVALID_PARAMETER;
    }
    kernel(|_| {
        let name = if name_ptr != 0 {
            if is_wide {
                wide(name_ptr)
            } else {
                ansi(name_ptr)
            }
        } else {
            None
        };
        let mut raw = vec![0u8; len];
        if len > 0 && !read_bytes(data_ptr, &mut raw) {
            return ERROR_INVALID_PARAMETER;
        }
        let value = if is_wide {
            RegValue::decode_utf16(kind, &raw)
        } else {
            RegValue::decode_ansi(kind, &raw)
        };
        let now = rt::clock();
        match with_registry(|reg| reg.set_value(hkey, name.as_deref(), value, now)) {
            Ok(()) => ERROR_SUCCESS,
            Err(code) => code,
        }
    })
}

fn delete_value_impl(hkey: u64, name_ptr: u64, is_wide: bool) -> u32 {
    kernel(|_| {
        let name = if name_ptr != 0 {
            if is_wide {
                wide(name_ptr)
            } else {
                ansi(name_ptr)
            }
        } else {
            None
        };
        let now = rt::clock();
        match with_registry(|reg| reg.delete_value(hkey, name.as_deref(), now)) {
            Ok(()) => ERROR_SUCCESS,
            Err(code) => code,
        }
    })
}

fn delete_key_impl(hkey: u64, subkey_ptr: u64, is_wide: bool) -> u32 {
    if subkey_ptr == 0 {
        return ERROR_INVALID_PARAMETER;
    }
    kernel(|_| {
        let Some(subkey) = (if is_wide {
            wide(subkey_ptr)
        } else {
            ansi(subkey_ptr)
        }) else {
            return ERROR_INVALID_PARAMETER;
        };
        let now = rt::clock();
        match with_registry(|reg| {
            if components(&subkey).next().is_none() {
                return Err(ERROR_INVALID_PARAMETER);
            }
            reg.at_key(hkey, Some(&subkey), DELETE, |reg, h| {
                reg.delete_open_key(h, now)
            })
        }) {
            Ok(()) => ERROR_SUCCESS,
            Err(code) => code,
        }
    })
}

fn enum_key_impl(
    hkey: u64,
    index: u32,
    name_ptr: u64,
    name_len_ptr: u64,
    class_ptr: u64,
    class_len_ptr: u64,
    last_write_ptr: u64,
    is_wide: bool,
) -> u32 {
    if name_ptr == 0 || name_len_ptr == 0 || (class_ptr != 0 && class_len_ptr == 0) {
        return ERROR_INVALID_PARAMETER;
    }
    kernel(|_| {
        let entry = match with_registry(|reg| reg.payload(hkey, ENUM, |p, h| p.enum_key(h, index)))
        {
            Ok(e) => e,
            Err(code) => return code,
        };
        let name_res = if is_wide {
            write_wide_name(&entry.name, name_ptr, name_len_ptr)
        } else {
            write_ansi_name(&entry.name, name_ptr, name_len_ptr)
        };
        if let Err(code) = name_res {
            return code;
        }
        if class_ptr != 0 {
            let cls_res = if is_wide {
                write_wide_name(&entry.class_name, class_ptr, class_len_ptr)
            } else {
                write_ansi_name(&entry.class_name, class_ptr, class_len_ptr)
            };
            if let Err(code) = cls_res {
                return code;
            }
        } else if class_len_ptr != 0 {
            let cls_len = if is_wide {
                entry.class_name.encode_utf16().count() as u32
            } else {
                encode_ansi_raw(&entry.class_name).len() as u32
            };
            put(class_len_ptr, cls_len);
        }
        if last_write_ptr != 0 {
            put(last_write_ptr, entry.last_write);
        }
        ERROR_SUCCESS
    })
}

fn enum_value_impl(
    hkey: u64,
    index: u32,
    name_ptr: u64,
    name_len_ptr: u64,
    type_ptr: u64,
    data_ptr: u64,
    data_len_ptr: u64,
    is_wide: bool,
) -> u32 {
    if name_ptr == 0 || name_len_ptr == 0 || (data_ptr != 0 && data_len_ptr == 0) {
        return ERROR_INVALID_PARAMETER;
    }
    kernel(|_| {
        let entry =
            match with_registry(|reg| reg.payload(hkey, QUERY, |p, h| p.enum_value(h, index))) {
                Ok(e) => e,
                Err(code) => return code,
            };
        let encoded = EncodedValue {
            kind: entry.value.kind(),
            bytes: if is_wide {
                entry.value.encode_utf16()
            } else {
                entry.value.encode_ansi()
            },
        };
        if type_ptr != 0 {
            put(type_ptr, encoded.kind);
        }
        let name_res = if is_wide {
            write_wide_name(&entry.name, name_ptr, name_len_ptr)
        } else {
            write_ansi_name(&entry.name, name_ptr, name_len_ptr)
        };
        if let Err(code) = name_res {
            if data_len_ptr != 0 {
                put(data_len_ptr, encoded.bytes.len() as u32);
            }
            return code;
        }
        write_value_data(&encoded, 0, data_ptr, data_len_ptr, false)
    })
}

fn query_info_key_impl(
    hkey: u64,
    class_ptr: u64,
    class_len_ptr: u64,
    subkeys_ptr: u64,
    max_subkey_ptr: u64,
    max_class_ptr: u64,
    values_ptr: u64,
    max_value_name_ptr: u64,
    max_value_len_ptr: u64,
    sec_desc_ptr: u64,
    last_write_ptr: u64,
    is_wide: bool,
) -> u32 {
    if class_ptr != 0 && class_len_ptr == 0 {
        return ERROR_INVALID_PARAMETER;
    }
    kernel(|_| {
        let info = match with_registry(|reg| reg.payload(hkey, QUERY, |p, h| p.query_info_key(h))) {
            Ok(i) => i,
            Err(code) => return code,
        };
        if class_ptr != 0 {
            let cls_res = if is_wide {
                write_wide_name(&info.class_name, class_ptr, class_len_ptr)
            } else {
                write_ansi_name(&info.class_name, class_ptr, class_len_ptr)
            };
            if let Err(code) = cls_res {
                return code;
            }
        } else if class_len_ptr != 0 {
            let cls_len = if is_wide {
                info.class_name.encode_utf16().count() as u32
            } else {
                encode_ansi_raw(&info.class_name).len() as u32
            };
            put(class_len_ptr, cls_len);
        }
        if subkeys_ptr != 0 {
            put(subkeys_ptr, info.subkey_count);
        }
        if max_subkey_ptr != 0 {
            put(
                max_subkey_ptr,
                if is_wide {
                    info.max_subkey_len_utf16
                } else {
                    info.max_subkey_len_ansi
                },
            );
        }
        if max_class_ptr != 0 {
            put(
                max_class_ptr,
                if is_wide {
                    info.max_class_len_utf16
                } else {
                    info.max_class_len_ansi
                },
            );
        }
        if values_ptr != 0 {
            put(values_ptr, info.value_count);
        }
        if max_value_name_ptr != 0 {
            put(
                max_value_name_ptr,
                if is_wide {
                    info.max_value_name_len_utf16
                } else {
                    info.max_value_name_len_ansi
                },
            );
        }
        if max_value_len_ptr != 0 {
            put(
                max_value_len_ptr,
                if is_wide {
                    info.max_value_len_utf16
                } else {
                    info.max_value_len_ansi
                },
            );
        }
        if sec_desc_ptr != 0 {
            put(sec_desc_ptr, 0u32);
        }
        if last_write_ptr != 0 {
            put(last_write_ptr, info.last_write);
        }
        ERROR_SUCCESS
    })
}

fn delete_tree_impl(h: u64, sub: u64, is_wide: bool) -> u32 {
    kernel(|_| {
        let path = if sub == 0 {
            None
        } else {
            let Some(name) = (if is_wide { wide(sub) } else { ansi(sub) }) else {
                return ERROR_INVALID_PARAMETER;
            };
            Some(name)
        };
        let now = rt::clock();
        with_registry(|r| r.delete_tree(h, path.as_deref(), now))
            .err()
            .unwrap_or(ERROR_SUCCESS)
    })
}

fn watch(h: u64, subtree: bool, filter: u32, event: u64) -> Result<(), u32> {
    if event == 0 || rt::security_sync_id(event).is_none() {
        return Err(ERROR_INVALID_HANDLE);
    }
    let mut pin = 0;
    if !rt::duplicate_handle(u64::MAX, event, u64::MAX, &mut pin, 0, 0, 2) {
        return Err(ERROR_INVALID_HANDLE);
    }
    let mut adopted = false;
    let result = with_registry(|reg| {
        reg.resolve(h, NOTIFY)?;
        status(core_reg::wreg_watch(reg.pid, h, subtree, filter, pin))?;
        // The core now owns this duplicate until pop, even if a non-event
        // synchronization object fails the runtime's type check below.
        adopted = true;
        if !rt::reset_event(pin) {
            return Err(ERROR_INVALID_HANDLE);
        }
        Ok(())
    });
    if !adopted {
        rt::close_handle(pin);
    }
    result
}

win64_fn! {
pub(crate) fn reg_notify_change_key_value(key: u64, subtree: u32, filter: u32, event: u64, asynchronous: u32) -> u32 {
    kernel(|_| {
        let sync = asynchronous == 0;
        let event = if sync { rt::event(0, 0, 0) } else { event };
        let status = watch(key, subtree != 0, filter, event);
        if sync && event != 0 {
            let failed = status.is_ok() && rt::wait_single(event, u32::MAX) != 0;
            rt::close_handle(event);
            if failed { return ERROR_INVALID_HANDLE; }
        }
        status.err().unwrap_or(ERROR_SUCCESS)
    })
}

pub(crate) fn RegOpenKeyA(hKey: u64, lpSubKey: u64, phkResult: u64) -> u32 {
    open_key_impl(MAXIMUM_ALLOWED, hKey, lpSubKey, phkResult, false)
}

pub(crate) fn RegOpenKeyW(hKey: u64, lpSubKey: u64, phkResult: u64) -> u32 {
    open_key_impl(MAXIMUM_ALLOWED, hKey, lpSubKey, phkResult, true)
}

pub(crate) fn RegOpenKeyExA(
    hKey: u64,
    lpSubKey: u64,
    _ulOptions: u32,
    samDesired: u32,
    phkResult: u64,
) -> u32 {
    open_key_impl(samDesired, hKey, lpSubKey, phkResult, false)
}

pub(crate) fn RegOpenKeyExW(
    hKey: u64,
    lpSubKey: u64,
    _ulOptions: u32,
    samDesired: u32,
    phkResult: u64,
) -> u32 {
    open_key_impl(samDesired, hKey, lpSubKey, phkResult, true)
}

pub(crate) fn RegCreateKeyA(hKey: u64, lpSubKey: u64, phkResult: u64) -> u32 {
    create_key_impl(MAXIMUM_ALLOWED, hKey, lpSubKey, 0, phkResult, 0, false)
}

pub(crate) fn RegCreateKeyW(hKey: u64, lpSubKey: u64, phkResult: u64) -> u32 {
    create_key_impl(MAXIMUM_ALLOWED, hKey, lpSubKey, 0, phkResult, 0, true)
}

pub(crate) fn RegCreateKeyExA(
    hKey: u64,
    lpSubKey: u64,
    _reserved: u32,
    lpClass: u64,
    _dwOptions: u32,
    samDesired: u32,
    _lpSecurityAttributes: u64,
    phkResult: u64,
    lpdwDisposition: u64,
) -> u32 {
    create_key_impl(samDesired, hKey, lpSubKey, lpClass, phkResult, lpdwDisposition, false)
}

pub(crate) fn RegCreateKeyExW(
    hKey: u64,
    lpSubKey: u64,
    _reserved: u32,
    lpClass: u64,
    _dwOptions: u32,
    samDesired: u32,
    _lpSecurityAttributes: u64,
    phkResult: u64,
    lpdwDisposition: u64,
) -> u32 {
    create_key_impl(samDesired, hKey, lpSubKey, lpClass, phkResult, lpdwDisposition, true)
}

// No transaction commit or rollback exists in the registry ABI. Never
// publish an uncommitted create or a NAME notification on this path.
pub(crate) fn RegCreateKeyTransactedW(
    _hKey: u64, _subKey: u64, _reserved: u32, _class: u64, _options: u32,
    _access: u32, _security: u64, _out: u64, _disp: u64, _txn: u64, _ext: u64,
) -> u32 {
    50 // ERROR_NOT_SUPPORTED
}

pub(crate) fn RegQueryValueExA(
    hKey: u64,
    lpValueName: u64,
    _lpReserved: u64,
    lpType: u64,
    lpData: u64,
    lpcbData: u64,
) -> u32 {
    query_value_impl(hKey, lpValueName, lpType, lpData, lpcbData, false)
}

pub(crate) fn RegQueryValueExW(
    hKey: u64,
    lpValueName: u64,
    _lpReserved: u64,
    lpType: u64,
    lpData: u64,
    lpcbData: u64,
) -> u32 {
    query_value_impl(hKey, lpValueName, lpType, lpData, lpcbData, true)
}

pub(crate) fn RegGetValueA(
    hKey: u64,
    lpSubKey: u64,
    lpValue: u64,
    dwFlags: u32,
    pdwType: u64,
    pvData: u64,
    pcbData: u64,
) -> u32 {
    get_value_impl(hKey, lpSubKey, lpValue, dwFlags, pdwType, pvData, pcbData, false)
}

pub(crate) fn RegGetValueW(
    hKey: u64,
    lpSubKey: u64,
    lpValue: u64,
    dwFlags: u32,
    pdwType: u64,
    pvData: u64,
    pcbData: u64,
) -> u32 {
    get_value_impl(hKey, lpSubKey, lpValue, dwFlags, pdwType, pvData, pcbData, true)
}

pub(crate) fn RegSetValueExA(
    hKey: u64,
    lpValueName: u64,
    _reserved: u32,
    dwType: u32,
    lpData: u64,
    cbData: u32,
) -> u32 {
    set_value_impl(hKey, lpValueName, dwType, lpData, cbData, false)
}

pub(crate) fn RegSetValueExW(
    hKey: u64,
    lpValueName: u64,
    _reserved: u32,
    dwType: u32,
    lpData: u64,
    cbData: u32,
) -> u32 {
    set_value_impl(hKey, lpValueName, dwType, lpData, cbData, true)
}

pub(crate) fn RegDeleteValueA(hKey: u64, lpValueName: u64) -> u32 {
    delete_value_impl(hKey, lpValueName, false)
}

pub(crate) fn RegDeleteValueW(hKey: u64, lpValueName: u64) -> u32 {
    delete_value_impl(hKey, lpValueName, true)
}

pub(crate) fn RegDeleteKeyA(hKey: u64, lpSubKey: u64) -> u32 {
    delete_key_impl(hKey, lpSubKey, false)
}

pub(crate) fn RegDeleteKeyW(hKey: u64, lpSubKey: u64) -> u32 {
    delete_key_impl(hKey, lpSubKey, true)
}

pub(crate) fn RegDeleteKeyExA(hKey: u64, lpSubKey: u64, samDesired: u32, reserved: u32) -> u32 {
    if reserved != 0 || !matches!(samDesired, 0 | 0x100 | 0x200) { return ERROR_INVALID_PARAMETER; }
    delete_key_impl(hKey, lpSubKey, false)
}

pub(crate) fn RegDeleteKeyExW(hKey: u64, lpSubKey: u64, samDesired: u32, reserved: u32) -> u32 {
    if reserved != 0 || !matches!(samDesired, 0 | 0x100 | 0x200) { return ERROR_INVALID_PARAMETER; }
    delete_key_impl(hKey, lpSubKey, true)
}

pub(crate) fn RegDeleteTreeA(hKey: u64, lpSubKey: u64) -> u32 {
    delete_tree_impl(hKey, lpSubKey, false)
}

pub(crate) fn SHDeleteKeyA(hKey: u64, lpSubKey: u64) -> u32 {
    delete_tree_impl(hKey, lpSubKey, false)
}

pub(crate) fn RegDeleteTreeW(hKey: u64, lpSubKey: u64) -> u32 {
    delete_tree_impl(hKey, lpSubKey, true)
}

pub(crate) fn RegRenameKey(hKey: u64, lpSubKey: u64, lpNewName: u64)->u32 {
    kernel(|_| {
        let Some(name) = wide(lpNewName) else { return ERROR_INVALID_PARAMETER; };
        let sub = if lpSubKey == 0 { None } else {
            let Some(path) = wide(lpSubKey) else { return ERROR_INVALID_PARAMETER; };
            Some(path)
        };
        let now = rt::clock();
        with_registry(|r| r.at_key(hKey, sub.as_deref(), DELETE, |r, k| r.rename(k, &name, now)))
            .err()
            .unwrap_or(ERROR_SUCCESS)
    })
}

pub(crate) fn RegEnumKeyExA(
    hKey: u64,
    dwIndex: u32,
    lpName: u64,
    lpcchName: u64,
    _lpReserved: u64,
    lpClass: u64,
    lpcchClass: u64,
    lpftLastWriteTime: u64,
) -> u32 {
    enum_key_impl(
        hKey,
        dwIndex,
        lpName,
        lpcchName,
        lpClass,
        lpcchClass,
        lpftLastWriteTime,
        false,
    )
}

pub(crate) fn RegEnumKeyExW(
    hKey: u64,
    dwIndex: u32,
    lpName: u64,
    lpcchName: u64,
    _lpReserved: u64,
    lpClass: u64,
    lpcchClass: u64,
    lpftLastWriteTime: u64,
) -> u32 {
    enum_key_impl(
        hKey,
        dwIndex,
        lpName,
        lpcchName,
        lpClass,
        lpcchClass,
        lpftLastWriteTime,
        true,
    )
}

pub(crate) fn RegEnumValueA(
    hKey: u64,
    dwIndex: u32,
    lpValueName: u64,
    lpcchValueName: u64,
    _lpReserved: u64,
    lpType: u64,
    lpData: u64,
    lpcbData: u64,
) -> u32 {
    enum_value_impl(
        hKey,
        dwIndex,
        lpValueName,
        lpcchValueName,
        lpType,
        lpData,
        lpcbData,
        false,
    )
}

pub(crate) fn RegEnumValueW(
    hKey: u64,
    dwIndex: u32,
    lpValueName: u64,
    lpcchValueName: u64,
    _lpReserved: u64,
    lpType: u64,
    lpData: u64,
    lpcbData: u64,
) -> u32 {
    enum_value_impl(
        hKey,
        dwIndex,
        lpValueName,
        lpcchValueName,
        lpType,
        lpData,
        lpcbData,
        true,
    )
}

pub(crate) fn RegQueryInfoKeyA(
    hKey: u64,
    lpClass: u64,
    lpcchClass: u64,
    _lpReserved: u64,
    lpcSubKeys: u64,
    lpcbMaxSubKeyLen: u64,
    lpcbMaxClassLen: u64,
    lpcValues: u64,
    lpcbMaxValueNameLen: u64,
    lpcbMaxValueLen: u64,
    lpcbSecurityDescriptor: u64,
    lpftLastWriteTime: u64,
) -> u32 {
    query_info_key_impl(
        hKey,
        lpClass,
        lpcchClass,
        lpcSubKeys,
        lpcbMaxSubKeyLen,
        lpcbMaxClassLen,
        lpcValues,
        lpcbMaxValueNameLen,
        lpcbMaxValueLen,
        lpcbSecurityDescriptor,
        lpftLastWriteTime,
        false,
    )
}

pub(crate) fn RegQueryInfoKeyW(
    hKey: u64,
    lpClass: u64,
    lpcchClass: u64,
    _lpReserved: u64,
    lpcSubKeys: u64,
    lpcbMaxSubKeyLen: u64,
    lpcbMaxClassLen: u64,
    lpcValues: u64,
    lpcbMaxValueNameLen: u64,
    lpcbMaxValueLen: u64,
    lpcbSecurityDescriptor: u64,
    lpftLastWriteTime: u64,
) -> u32 {
    query_info_key_impl(
        hKey,
        lpClass,
        lpcchClass,
        lpcSubKeys,
        lpcbMaxSubKeyLen,
        lpcbMaxClassLen,
        lpcValues,
        lpcbMaxValueNameLen,
        lpcbMaxValueLen,
        lpcbSecurityDescriptor,
        lpftLastWriteTime,
        true,
    )
}

pub(crate) fn RegCloseKey(hKey: u64) -> u32 {
    if !is_registry_handle(hKey) && RootHive::from_hkey(hKey).is_none() {
        return ERROR_INVALID_HANDLE;
    }
    kernel(|_| match with_registry(|reg| reg.close_key(hKey)) {
        Ok(()) => ERROR_SUCCESS,
        Err(code) => code,
    })
}

pub(crate) fn RegFlushKey(hKey: u64) -> u32 {
    kernel(|_| {
        with_registry(|reg| reg.resolve(hKey, QUERY))
            .and_then(|_| flush_snapshot())
            .err().unwrap_or(ERROR_SUCCESS)
    })
}
}

#[cfg(test)]
mod tests {
    use super::*;
    use aluminos_win64::registry::{ERROR_FILE_NOT_FOUND, HKEY_CURRENT_USER as HKCU};

    // The FFI core has a single process-wide session.
    static TEST: Mutex<()> = Mutex::new(());

    fn session(test: impl FnOnce()) {
        let _lock = TEST.lock();
        test();
        retire_process(rt::pid());
        assert!(core_reg::wreg_mark_persisted(core_reg::wreg_epoch()));
        reset_process();
        assert!(REGISTRY.lock().is_none());
    }

    #[test]
    fn win32_ex_grants_and_transaction_rejection() {
        session(|| {
            let path = b"Demo\0".as_ptr() as u64;
            let mut handle = 0u64;
            let out = core::ptr::addr_of_mut!(handle) as u64;
            let value = 17u32;
            let data = core::ptr::addr_of!(value) as u64;
            let before = serialize_snapshot();
            assert_eq!(
                RegCreateKeyTransactedW(HKCU, path, 0, 0, 0, KEY_ALL, 0, out, 0, 1, 0),
                50
            );
            assert_eq!(before, serialize_snapshot());
            assert_eq!(
                RegCreateKeyExA(HKCU, path, 0, 0, 0, KEY_WRITE, 0, out, 0),
                0
            );
            assert!(is_registry_handle(handle));
            assert_eq!(RegSetValueExA(handle, 0, 0, 4, data, 4), 0);
            assert_eq!(RegQueryValueExA(handle, 0, 0, 0, 0, 0), ERROR_ACCESS_DENIED);
            assert_eq!(RegCloseKey(handle), 0);
            assert_eq!(RegOpenKeyExA(HKCU, path, 0, KEY_READ, out), 0);
            assert_eq!(
                RegSetValueExA(handle, 0, 0, 4, data, 4),
                ERROR_ACCESS_DENIED
            );
            let mut read = 0u32;
            let mut size = 4u32;
            assert_eq!(
                RegQueryValueExA(
                    handle,
                    0,
                    0,
                    0,
                    core::ptr::addr_of_mut!(read) as u64,
                    core::ptr::addr_of_mut!(size) as u64
                ),
                0
            );
            assert_eq!((read, size), (17, 4));
            assert_eq!(RegDeleteTreeA(HKCU, path), 0);
            assert_eq!(RegQueryValueExA(handle, 0, 0, 0, 0, 0), ERROR_KEY_DELETED);
            assert_eq!(RegCloseKey(handle), 0);
        })
    }

    #[test]
    fn deleted_aliases_do_not_follow_recreation_or_restore() {
        session(|| {
            let old = with_registry(|r| {
                for hive in RootHive::ALL {
                    let h = r
                        .open_key(hive.to_hkey() | 0xffff_ffff_0000_0000, None)
                        .unwrap();
                    assert!(is_registry_handle(h));
                    r.close_key(h).unwrap();
                }
                assert_eq!(r.open_key(0x80000004, None), Err(ERROR_INVALID_HANDLE));
                let (h, _) = r.create_key(HKCU, Some(r"Test\A"), None, 1).unwrap();
                r.delete_open_key(h, 2).unwrap();
                let (fresh, disp) = r.create_key(HKCU, Some(r"test\a"), None, 3).unwrap();
                assert_eq!(disp, REG_CREATED_NEW_KEY);
                assert_ne!(fresh, h);
                assert_eq!(r.open_key(h, None), Err(ERROR_KEY_DELETED));
                assert_eq!(
                    r.set_value(h, None, RegValue::Dword(17), 4),
                    Err(ERROR_KEY_DELETED)
                );
                assert_eq!(r.query_value(fresh, None), Err(ERROR_FILE_NOT_FOUND));
                r.close_key(h).unwrap();
                assert_eq!(r.close_key(h), Err(ERROR_INVALID_HANDLE));
                r.close_key(fresh).unwrap();
                fresh
            });
            let bytes = serialize_snapshot();
            assert!(core_reg::wreg_dirty());
            persist_snapshot(|data| data == bytes).unwrap();
            reset_process();
            restore_snapshot(&bytes).unwrap();
            assert!(!core_reg::wreg_dirty());
            with_registry(|r| {
                let key = r.open_key(HKCU, Some(r"test\a")).unwrap();
                assert_ne!(old, key);
                assert_eq!(r.query_value(old, None), Err(ERROR_INVALID_HANDLE));
            });
        })
    }

    #[test]
    fn grants_ownership_and_pending_subtree_identity() {
        session(|| {
            let (h, child) = with_registry(|r| {
                let (h, _) = r.create_key(HKCU, Some("Tree"), Some("test"), 1).unwrap();
                let (child, _) = r.create_key(h, Some(r"nested\leaf"), None, 2).unwrap();
                r.set_value(child, None, RegValue::Dword(12), 3).unwrap();
                let read = r
                    .open_key_access(HKCU, Some(r"TREE\nested\leaf"), 0x8000_0100)
                    .unwrap();
                assert_eq!(r.resolve(read, 0).unwrap().access, KEY_READ);
                assert_eq!(
                    r.set_value(read, None, RegValue::Dword(0), 4),
                    Err(ERROR_ACCESS_DENIED)
                );
                assert_eq!(
                    r.open_key_access(read, None, KEY_WRITE),
                    Err(ERROR_ACCESS_DENIED)
                );
                r.pid += 1;
                assert_eq!(r.query_value(read, None), Err(ERROR_INVALID_HANDLE));
                assert_eq!(r.close_key(read), Err(ERROR_INVALID_HANDLE));
                (h, child)
            });
            let dup = duplicate(rt::pid(), child, Some(rt::pid()), KEY_WRITE, 0).unwrap();
            with_registry(|r| {
                assert_eq!(r.query_value(dup, None), Err(ERROR_ACCESS_DENIED));
                assert_eq!(r.delete_open_key(h, 4), Err(ERROR_ACCESS_DENIED));
                r.rename(h, "Moved", 5).unwrap();
                assert_eq!(r.open_key(HKCU, Some("Tree")), Err(ERROR_FILE_NOT_FOUND));
                assert_eq!(r.query_value(child, None), Ok(RegValue::Dword(12)));
                r.set_value(dup, None, RegValue::Dword(77), 6).unwrap();
                r.delete_tree(HKCU, Some("moved"), 7).unwrap();
                assert_eq!(r.query_value(child, None), Err(ERROR_KEY_DELETED));
                assert_eq!(r.open_key(dup, None), Err(ERROR_KEY_DELETED));
                assert_eq!(r.open_key(HKCU, Some("Moved")), Err(ERROR_FILE_NOT_FOUND));
                let (live, _) = r.create_key(HKCU, Some("Moved"), None, 8).unwrap();
                r.create_key(live, Some("Child"), None, 9).unwrap();
                r.set_value(live, None, RegValue::Dword(1), 10).unwrap();
                r.delete_tree(live, None, 11).unwrap();
                assert_eq!(r.open_key(live, Some("Child")), Err(ERROR_FILE_NOT_FOUND));
                assert_eq!(r.query_value(live, None), Err(ERROR_FILE_NOT_FOUND));
                assert_eq!(r.image.open_handle_count(), 0);
            });
        })
    }

    #[test]
    fn failed_and_stale_publication_leave_dirty_epoch() {
        session(|| {
            let mutate =
                || with_registry(|r| r.set_value(HKCU, None, RegValue::Dword(1), 1)).unwrap();
            mutate();
            assert_eq!(persist_snapshot(|_| false), Err(1016));
            assert!(core_reg::wreg_dirty());
            reset_process();
            assert!(core_reg::wreg_dirty());
            persist_snapshot(|_| {
                mutate();
                true
            })
            .unwrap();
            assert!(core_reg::wreg_dirty());
            persist_snapshot(|_| true).unwrap();
            assert!(!core_reg::wreg_dirty());
        })
    }

    #[test]
    fn close_and_mutation_deliver_one_shot_watches() {
        session(|| {
            let event = rt::event(0, 0, 3);
            assert_eq!(
                reg_notify_change_key_value(HKCU, 0, 0, event, 1),
                ERROR_INVALID_PARAMETER
            );
            assert_eq!(rt::wait_single(event, 0), 0);
            assert_eq!(reg_notify_change_key_value(HKCU, 0, LAST_SET, event, 1), 0);
            assert_ne!(rt::wait_single(event, 0), 0);
            assert_eq!(RegCloseKey(HKCU), 0);
            assert_eq!(rt::wait_single(event, 0), 0);
            rt::reset_event(event);
            let h = with_registry(|r| r.open_key(HKCU, None)).unwrap();
            assert_eq!(reg_notify_change_key_value(h, 0, LAST_SET, event, 1), 0);
            let mutate = || with_registry(|r| r.set_value(h, None, RegValue::Dword(1), 1)).unwrap();
            mutate();
            assert_eq!(rt::wait_single(event, 0), 0);
            rt::reset_event(event);
            mutate();
            assert_ne!(rt::wait_single(event, 0), 0);
            assert_eq!(reg_notify_change_key_value(h, 0, LAST_SET, event, 1), 0);
            assert_eq!(RegCloseKey(h), 0);
            assert_eq!(rt::wait_single(event, 0), 0);
            rt::close_handle(event);
        })
    }

    #[test]
    fn limits_fail_without_leaking_transient_handles() {
        session(|| {
            with_registry(|r| {
                let deep = "a\\".repeat(129);
                assert_eq!(
                    r.create_key(HKCU, Some(&deep), None, 1),
                    Err(ERROR_NOT_ENOUGH_MEMORY)
                );
                let mut handles = Vec::new();
                for _ in 0..512 {
                    handles.push(r.open_key(HKCU, None).unwrap());
                }
                assert_eq!(r.open_key(HKCU, None), Err(ERROR_NOT_ENOUGH_MEMORY));
                for handle in handles {
                    r.close_key(handle).unwrap();
                }
                while r.locations.len() < MAX_CHILDREN + RootHive::ALL.len() {
                    let path = alloc::format!("node{}", r.locations.len());
                    let (h, _) = r.create_key(HKCU, Some(&path), None, 1).unwrap();
                    r.close_key(h).unwrap();
                }
                assert_eq!(
                    r.create_key(HKCU, Some("Overflow"), None, 1),
                    Err(ERROR_NOT_ENOUGH_MEMORY)
                );
                assert_eq!(
                    r.open_key(HKCU, Some("Overflow")),
                    Err(ERROR_FILE_NOT_FOUND)
                );
                assert!(Payloads::deserialize(&r.image.serialize()).is_ok());
            });
        })
    }
}
