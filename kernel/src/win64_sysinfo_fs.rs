#![forbid(unsafe_code)]
#![allow(non_snake_case)]

use crate::arch::win64::win64_fn;
use crate::{derpl_bridge, local_lock::LocalLock};
use crate::win64_extended::{
    alloc_copy, ansi, copy, cpu_count, fail, get, kernel, put, read_bytes, wide,
};
use crate::win64_runtime::cp2077 as rt;
use crate::win64_overlapped::{CANCELLED, Completion, WakeList};
use alloc::{collections::BTreeMap, string::String, vec, vec::Vec};
use aluminos_win64::derpl_ffi::fs_sysinfo::{
    self as fs, safe as wfs, WfsMachine, WfsMeta, WfsOpen, WfsResult, WfsWatch,
};
use core::sync::atomic::{AtomicUsize, Ordering, fence};
use spin::Mutex;

const ERROR_INVALID_PARAMETER: u32 = 87;
const FILE_RENAME_INFO: u32 = 3;
const FILE_ALLOCATION_INFO: u32 = 5;
const FILE_END_OF_FILE_INFO: u32 = 6;
const FILE_RENAME_INFO_EX: u32 = 22;

// File handles and inherited anonymous pipes share a namespace across guest processes.
const SHARED: u32 = 0;
static FILES: Mutex<BTreeMap<u64, u64>> = Mutex::new(BTreeMap::new());

pub(crate) fn checked(r: WfsResult) -> Result<u64, u32> {
    if r.error == 0 { Ok(r.value) } else { Err(r.error) }
}

fn start(pid: u32) -> Result<u32, u32> {
    match wfs::wfs_start(pid, b"", b"", b"", false).error {
        0 | 183 => Ok(pid),
        error => Err(error),
    }
}

pub(crate) fn machine() -> WfsMachine {
    let (free_bytes, reserved) = rt::memory_usage();
    WfsMachine {
        total: crate::win64_extended::ram_bytes(), free_bytes, reserved,
        cpus: cpu_count() as u32, ..WfsMachine::default()
    }
}

pub(crate) fn fixed<const N: usize>(dst: u64, call: impl FnOnce(&mut [u8]) -> WfsResult) -> u32 {
    if dst == 0 { return fail(87); }
    kernel(|_| {
        let mut bytes = [0; N];
        match checked(call(&mut bytes)) {
            Ok(n) => u32::from(copy(dst, &bytes[..n as usize])),
            Err(e) => fail(e),
        }
    })
}

// A sizing call includes the terminator for text. Binary records use byte counts.
pub(crate) fn output(width: usize, call: impl Fn(&mut [u8]) -> WfsResult) -> Result<(Vec<u8>, WfsResult), u32> {
    let mut bytes = Vec::new();
    loop {
        let r = call(&mut bytes);
        if r.error == 0 { return Ok((bytes, r)); }
        let size = (r.value as usize).checked_mul(width).ok_or(8u32)?;
        if !matches!(r.error, 122 | 234) || size <= bytes.len() { return Err(r.error); }
        bytes.try_reserve_exact(size - bytes.len()).map_err(|_| 8u32)?;
        bytes.resize(size, 0);
    }
}

pub(crate) fn text_result(dst: u64, cap: u32, unicode: bool, call: impl Fn(&mut [u8]) -> WfsResult) -> u32 {
    kernel(|_| {
        let width = if unicode { 2 } else { 1 };
        let (bytes, r) = match output(width, call) {
            Ok(pair) => pair,
            Err(e) => return fail(e),
        };
        let needed = (bytes.len() / width) as u32;
        if dst == 0 || cap < needed { return needed; }
        copy(dst, &bytes);
        r.value as u32
    })
}

pub(crate) fn sized_record(dst: u64, cap: u32, length: u64, call: impl Fn(&mut [u8]) -> WfsResult) -> u32 {
    if length == 0 { return fail(87); }
    kernel(|_| {
        let probe = call(&mut []);
        if probe.error != 122 { return fail(probe.error); }
        put(length, probe.value as u32);
        if dst == 0 || u64::from(cap) < probe.value { return fail(122); }
        let mut data = vec![0; probe.value as usize];
        match checked(call(&mut data)) {
            Ok(n) => u32::from(copy(dst, &data[..n as usize])),
            Err(e) => fail(e),
        }
    })
}

pub(crate) fn name_result(dst: u64, length: u64, unicode: bool, includes_nul: bool, call: impl Fn(&mut [u8]) -> WfsResult) -> u32 {
    let Some(cap) = get::<u32>(length) else { return fail(87) };
    kernel(|_| {
        let mut data = [0; 520];
        let width = if unicode { 2 } else { 1 };
        let limit = if dst == 0 { 0 } else { data.len().min(cap as usize * width) };
        let r = call(&mut data[..limit]);
        put(length, r.value as u32);
        if r.error != 0 { return fail(r.error); }
        let n = (r.value as usize + usize::from(!includes_nul)) * width;
        u32::from(copy(dst, &data[..n]))
    })
}

pub(crate) fn disk_space(addresses: &[u64], extended: bool) -> u32 {
    kernel(|_| {
        let (total, free) = crate::ext4_mount::volume_space_bytes();
        let mut bytes = [0; 24];
        let r = wfs::wfs_disk_space(total, free, extended, &mut bytes);
        if r.error != 0 { return fail(r.error); }
        for (&dst, field) in addresses.iter().zip(bytes.chunks_exact(if extended { 8 } else { 4 })) {
            copy(dst, field);
        }
        1
    })
}

pub(crate) fn folder_path(id: u32, guid: bool, unicode: bool, dst: u64) -> u32 {
    kernel(|_| {
        let mut bytes = [0; 520];
        let r = wfs::wfs_known_folder(id, guid, unicode, &mut bytes);
        if r.error != 0 { return fail(r.error); }
        let count = (r.value as usize + 1) * if unicode { 2 } else { 1 };
        let path = if guid { alloc_copy(&bytes[..count]) } else { dst };
        if guid { put(dst, path); } else if !copy(dst, &bytes[..count]) { return 0; }
        if path == 0 { return 0; }
        if let Some(name) = if unicode { wide(path) } else { ansi(path) } {
            rt::ensure_directory(&name);
        }
        1
    })
}

pub(crate) fn environment_block(unicode: bool) -> u64 {
    kernel(|_| {
        let pid = rt::pid();
        output(1, |buf| wfs::wfs_environment(pid, unicode, buf))
            .map_or_else(|e| u64::from(fail(e)), |(bytes, r)| alloc_copy(&bytes[..r.value as usize]))
    })
}

pub(crate) fn expand_environment(src: u64, dst: u64, size: u32, unicode: bool) -> u32 {
    kernel(|_| {
        let Some(s) = (if unicode { wide(src) } else { ansi(src) }) else { return fail(87) };
        let pid = rt::pid();
        text_result(dst, size, unicode, |buf| wfs::wfs_expand(pid, s.as_bytes(), unicode, buf))
    })
}

pub(crate) fn child_environment(block: &[u8], unicode: bool) -> Option<BTreeMap<String, String>> {
    static CHILD_BLOCK: Mutex<()> = Mutex::new(());
    let _guard = CHILD_BLOCK.lock();
    let pid = start(SHARED).ok()?;
    checked(wfs::wfs_set_environment(pid, block, unicode)).ok()?;
    let (data, _) = output(1, |out| wfs::wfs_environment(pid, false, out)).ok()?;
    Some(core::str::from_utf8(&data).ok()?.split('\0').filter_map(|s| {
        let i = s.as_bytes().get(1..)?.iter().position(|&b| b == b'=')? + 1;
        Some((String::from(&s[..i]), String::from(&s[i+1..])))
    }).collect())
}

fn canonical_lock_key(path: &str) -> Result<Vec<u8>, u32> {
    output(1, |out| wfs::wfs_lock_key(path.as_bytes(), out)).map(|(key, _)| key)
}

fn open_file(pid: u32, path: &str, meta: WfsMeta) -> Result<u64, u32> {
    start(pid)?;
    let opts = WfsOpen { access: 0xc000_0000, share: 7, disposition: 3, ..WfsOpen::default() };
    checked(wfs::wfs_open(pid, path.as_bytes(), opts, true, meta))
}

fn file_id(handle: u64, path: &str, attrs: u32) -> Result<u64, u32> {
    let mut files = FILES.lock();
    if let Some(&id) = files.get(&handle) { return Ok(id); }
    let id = open_file(SHARED, path, WfsMeta { attrs, ..WfsMeta::default() })?;
    files.insert(handle, id);
    Ok(id)
}

fn close_file(handle: u64) -> bool {
    let Some(id) = FILES.lock().remove(&handle) else { return false };
    fs::wfs_close(SHARED, id, true).flags & 1 != 0
}

#[allow(dead_code)]
pub(crate) fn release_file_locks(handle: u64) {
    close_file(handle);
}

pub(crate) fn on_file_handle_close(handle: u64, path: &str) {
    cancel_directory_io(handle, 0, false);
    if close_file(handle) && !path.is_empty() {
        kernel(|_| { let _ = rt::delete_file(0, path); });
    }
}

fn lock_range(handle: u64, start: u64, len: u64, flags: u32, unlock: bool) -> u32 {
    kernel(|_| {
        let (path, attrs, _) = rt::file_handle_info(handle).ok_or(6u32)?;
        let id = file_id(handle, &path, attrs)?;
        let begin = rt::now_ns();
        let mut attempt = 0;
        loop {
            let elapsed = rt::now_ns().saturating_sub(begin);
            let r = fs::wfs_lock_ex(SHARED, id, start, len, flags, 0, unlock, attempt, elapsed);
            if r.aux == 0 { return checked(r).map(|_| 1); }
            rt::sleep(r.aux as u32);
            attempt += 1;
        }
    }).unwrap_or_else(fail)
}

fn rename_file(teb: u64, handle: u64, src: &str, attrs: u32, mut data: Vec<u8>, ex: bool) -> Result<u32, u32> {
    if data.len() < 20 { return Err(87); }
    let root = u64::from_le_bytes(data[8..16].try_into().unwrap());
    if root != 0 {
        let path = rt::file_path(root).ok_or(6u32)?;
        data[8..16].copy_from_slice(&file_id(root, &path, 16)?.to_le_bytes());
    }
    let id = file_id(handle, src, attrs)?;
    let (bytes, plan) = {
        static RENAME: Mutex<()> = Mutex::new(());
        let cwd = rt::current_dir();
        let _guard = RENAME.lock();
        checked(wfs::wfs_set_current_dir(SHARED, cwd.as_bytes()))?;
        output(1, |out| wfs::wfs_rename_plan(SHARED, id, &data, ex, out))?
    };
    let dst = core::str::from_utf8(&bytes).map_err(|_| 87u32)?;
    if canonical_lock_key(src)? == canonical_lock_key(dst)? { return Ok(1); }
    let overwrite = plan.flags & 1 != 0;
    if rt::move_file(teb, src, dst, overwrite) == 0
        && !(overwrite && rt::copy_file(teb, src, dst, false) != 0 && rt::delete_file(teb, src) != 0)
    { return Ok(0); }
    rt::update_file_path(handle, dst);
    checked(wfs::wfs_renamed(SHARED, id, &bytes))?;
    Ok(1)
}
struct FileInfo {
    path: Option<String>,
    attrs: u32,
    bytes: u64,
}

impl FileInfo {
    fn times(&self) -> [u64; 4] {
        self.path.as_deref().map_or([0; 4], rt::file_times)
    }

    fn lookup(handle: u64) -> Option<Self> {
        if let Some((path, attrs, bytes)) = rt::file_handle_info(handle) {
            return Some(Self {
                path: Some(path),
                attrs,
                bytes,
            });
        }
        let path = rt::file_path(handle);
        let size = rt::file_size(handle);
        if path.is_none() && size.is_none() {
            return None;
        }
        let (attrs, fallback) = path
            .as_deref()
            .and_then(rt::file_metadata)
            .unwrap_or((128, 0));
        Some(Self {
            path,
            attrs,
            bytes: size.unwrap_or(fallback),
        })
    }
}

fn set_basic_info(id: u64, times: [u64; 3], attrs: u32) -> Result<u32, u32> {
    let [created, accessed, modified] = times;
    let basic = [created, accessed, modified, 0, u64::from(attrs)].map(u64::to_le_bytes);
    let basic = basic.as_flattened();
    checked(wfs::wfs_set_info(SHARED, id, 0, basic)).map(|_| 1)
}

fn system_time(src: u64, dst: u64) -> u32 {
    let Some(time) = get::<[u8; 16]>(src) else { return fail(87) };
    fixed::<16>(dst, |out| wfs::wfs_local_time(&time, out))
}

fn snapshot(handle: u64) -> Result<u64, u32> {
    let file = FileInfo::lookup(handle).ok_or(6u32)?;
    let [created, accessed, modified, changed] = file.times();
    let meta = WfsMeta {
        created, accessed, modified, changed, attrs: file.attrs, size: file.bytes, inode: 0,
    };
    open_file(SHARED, file.path.as_deref().unwrap_or_default(), meta)
}

fn file_info(handle: u64, class: u32, dst: u64, cap: u32) -> u32 {
    if dst == 0 { return fail(87); }
    kernel(|_| {
        let id = snapshot(handle)?;
        let result = output(1, |out| wfs::wfs_file_info(SHARED, id, class, out));
        fs::wfs_close(SHARED, id, true);
        let (bytes, _) = result?;
        if bytes.len() > cap as usize { return Err(if class == 2 { 234 } else { 122 }); }
        Ok(u32::from(copy(dst, &bytes)))
    }).unwrap_or_else(fail)
}

pub(crate) fn find_next(handle: u64, data: u64, unicode: bool) -> u32 {
    if data == 0 { return fail(87); }
    kernel(|_| {
        let (name, attrs, size, [created, accessed, modified]) = rt::find_next(handle).ok_or(18u32)?;
        let meta = WfsMeta { attrs, size, created, accessed, modified, ..WfsMeta::default() };
        // The VFS cursor owns the iteration. Only the current entry needs a wire record.
        let mut bytes = [0; 592];
        let scan = bytes.as_ptr() as u64;
        let pid = rt::pid();
        checked(wfs::wfs_scan_open(pid, scan, 0, &[], &[]))?;
        let result = checked(wfs::wfs_scan_add(pid, scan, name.as_bytes(), meta))
            .and_then(|_| checked(wfs::wfs_scan_next(pid, scan, 0, unicode, false, &mut bytes)));
        fs::wfs_scan_close(pid, scan);
        let n = result?;
        Ok(u32::from(copy(data, &bytes[..n as usize])))
    }).unwrap_or_else(fail)
}

pub(crate) fn final_path(handle: u64, flags: u32, dst: u64, cap: u32, unicode: bool) -> u32 {
    kernel(|_| {
        let Some(path) = rt::file_path(handle) else { return fail(6) };
        let id = match open_file(SHARED, &path, WfsMeta::default()) {
            Ok(id) => id, Err(e) => return fail(e),
        };
        let n = text_result(dst, cap, unicode, |out| wfs::wfs_final_path(SHARED, id, flags, unicode, out));
        fs::wfs_close(SHARED, id, true);
        n
    })
}

pub(crate) fn reset_process_state() {
    WATCHES.lock().clear();
    APC_MAILBOXES.with(retire_all_mailboxes);
    FILES.lock().clear();
    fs::wfs_retire(SHARED);
}

fn is_pipe_handle_range(handle: u64) -> bool {
    (0x4300_0000..0x4400_0000).contains(&handle)
}

pub(crate) fn is_pipe_handle(handle: u64) -> bool {
    is_pipe_handle_range(handle) && fs::wfs_file_type(SHARED, handle).value == 3
}

pub(crate) fn pipe_duplicate(handle: u64) -> Option<u64> {
    if !is_pipe_handle_range(handle) { return None; }
    checked(fs::wfs_duplicate(SHARED, handle, SHARED, 0, true, true)).ok()
}

pub(crate) fn pipe_write(handle: u64, data: &[u8]) -> Option<Result<usize, u32>> {
    if !is_pipe_handle_range(handle) { return None; }
    Some(checked(wfs::wfs_pipe_write(SHARED, handle, data)).map(|n| n as usize))
}

pub(crate) fn pipe_read(handle: u64, dst: &mut [u8]) -> Option<Result<usize, u32>> {
    if !is_pipe_handle_range(handle) { return None; }
    loop {
        let r = wfs::wfs_pipe_read(SHARED, handle, false, dst);
        if r.error != 997 { return Some(checked(r).map(|n| n as usize)); }
        if rt::is_process_exiting() { return Some(Err(109)); }
        rt::sleep(1);
    }
}

pub(crate) fn pipe_close(handle: u64) -> bool {
    is_pipe_handle_range(handle) && fs::wfs_close(SHARED, handle, true).error == 0
}

fn hosts_path() -> Result<String, u32> {
    let (path, _) = output(1, |out| wfs::wfs_hosts_file(false, out))?;
    String::from_utf8(path).map_err(|_| 87)
}

pub(crate) fn ensure_hosts_file() -> bool {
    let Ok(path) = hosts_path() else { return false };
    if rt::file_metadata(&path).is_some() { return true; }
    let Some((dir, _)) = path.rsplit_once('\\') else { return false };
    let Ok((data, _)) = output(1, |out| wfs::wfs_hosts_file(true, out)) else { return false };
    rt::ensure_directory(dir) && crate::win64_runtime::write_ext4_file_opt(&path, &data)
}

struct DirectoryWatch {
    handle: u64,
    id: u64,
    request: Option<DirectoryRead>,
}

struct DirectoryRead {
    tid: u32,
    buf: u64,
    over: u64,
    completion: DirectoryCompletion,
}

enum DirectoryCompletion {
    Overlapped(Completion),
    Routine(u64),
}

const APC_SLOTS: usize = 512;

#[derive(Clone, Copy)]
struct ApcSlot {
    tid: u32,
    owner: u64,
    retiring: bool,
}

struct ApcMailboxTable {
    next_owner: u64,
    slots: [Option<ApcSlot>; APC_SLOTS],
}

impl ApcMailboxTable {
    const fn new() -> Self {
        Self {
            next_owner: 0,
            slots: [None; APC_SLOTS],
        }
    }
}

static APC_MAILBOXES: LocalLock<ApcMailboxTable> = LocalLock::new(ApcMailboxTable::new());
static APC_QUEUE_DROPPED: AtomicUsize = AtomicUsize::new(0);

fn sweep_retiring_mailboxes(table: &mut ApcMailboxTable) {
    for (idx, entry) in table.slots.iter_mut().enumerate() {
        if let Some(slot) = *entry
            && slot.retiring
            && derpl_bridge::apc_retire(idx, slot.owner)
        {
            *entry = None;
        }
    }
}

fn retire_all_mailboxes(table: &mut ApcMailboxTable) {
    for (idx, entry) in table.slots.iter_mut().enumerate() {
        if let Some(slot) = entry.as_mut() {
            if derpl_bridge::apc_retire(idx, slot.owner) {
                *entry = None;
            } else {
                slot.retiring = true;
                slot.tid = 0;
            }
        }
    }
}

fn ensure_apc_mailbox(tid: u32) -> Option<(usize, u64)> {
    APC_MAILBOXES.with(|table| {
        for (idx, entry) in table.slots.iter().enumerate() {
            if let Some(slot) = *entry
                && !slot.retiring
                && slot.tid == tid
            {
                return Some((idx, slot.owner));
            }
        }
        sweep_retiring_mailboxes(table);
        let free_idx = table.slots.iter().position(|e| e.is_none())?;
        table.next_owner = table.next_owner.saturating_add(1).max(1);
        let owner = table.next_owner;
        if derpl_bridge::apc_attach(free_idx, owner) {
            table.slots[free_idx] = Some(ApcSlot {
                tid,
                owner,
                retiring: false,
            });
            Some((free_idx, owner))
        } else {
            None
        }
    })
}

fn lookup_apc_mailbox(tid: u32) -> Option<(usize, u64)> {
    APC_MAILBOXES.with(|table| {
        for (idx, entry) in table.slots.iter().enumerate() {
            if let Some(slot) = *entry
                && !slot.retiring
                && slot.tid == tid
            {
                return Some((idx, slot.owner));
            }
        }
        None
    })
}

fn completion_status(write: bool, requested: u32, bytes: u32, error: u32, io: u64) -> WfsResult {
    kernel(|_| {
        let mut data = [0; 16];
        let r = wfs::wfs_io_status(write, requested, bytes, error, &mut data);
        if r.error == 0 { copy(io, &data); }
        r
    })
}

fn queue_io_apc(tid: u32, routine: u64, error: u32, bytes: u64, over: u64) {
    if routine == 0 {
        return;
    }
    let Some((slot, owner)) = ensure_apc_mailbox(tid) else {
        let count = APC_QUEUE_DROPPED.fetch_add(1, Ordering::Relaxed) + 1;
        if count <= 8 {
            crate::boot_journal::record_reason(format_args!(
                "win64: derpl apc mailbox full tid={tid} dropped={count}"
            ));
        }
        return;
    };
    let ok = derpl_bridge::apc_queue(
        slot,
        owner,
        derpl_bridge::Apc {
            routine,
            error,
            bytes,
            over,
        },
    );
    if !ok {
        let count = APC_QUEUE_DROPPED.fetch_add(1, Ordering::Relaxed) + 1;
        if count <= 8 {
            crate::boot_journal::record_reason(format_args!(
                "win64: derpl apc queue full tid={tid} slot={slot} dropped={count}"
            ));
        }
    }
}

pub(crate) fn run_pending_apcs() -> bool {
    let Some((slot, owner)) = kernel(|_| lookup_apc_mailbox(rt::tid())) else {
        return false;
    };
    let mut park = || 0u32;
    let mut invoke = |routine, error, bytes, over| {
        kernel(|teb| crate::win64_extended::callback(routine, [u64::from(error), bytes, over], teb));
        0u32
    };
    let rc = derpl_bridge::alertable_wait(slot, owner, &mut park, &mut invoke);
    kernel(|_| APC_MAILBOXES.with(sweep_retiring_mailboxes));
    rc == 0xc0
}

impl DirectoryRead {
    fn finish(self, result: Result<usize, u32>, wake: &mut WakeList) {
        match self.completion {
            DirectoryCompletion::Overlapped(io) => io.finish(result, false, wake),
            DirectoryCompletion::Routine(routine) => {
                let bytes = result.unwrap_or(0) as u64;
                let error = result.err().unwrap_or(0);
                put(self.over + 8, bytes);
                put(
                    self.over,
                    if error == CANCELLED { 0xc0000120u64 } else { 0 },
                );
                queue_io_apc(self.tid, routine, error, bytes, self.over);
            }
        }
    }
}

pub(crate) fn retire_directory_thread(tid: u32) {
    let mut watches = WATCHES.lock();
    fs::wfs_thread_exit(rt::pid(), tid);
    fs::wfs_thread_exit(SHARED, tid);
    watches.retain(|w| {
        !w.request.as_ref().is_some_and(|r| {
            r.tid == tid && matches!(r.completion, DirectoryCompletion::Routine(_))
        })
    });
    drop(watches);
    APC_MAILBOXES.with(|table| {
        for (idx, entry) in table.slots.iter_mut().enumerate() {
            if let Some(slot) = entry.as_mut()
                && !slot.retiring
                && slot.tid == tid
            {
                if derpl_bridge::apc_retire(idx, slot.owner) {
                    *entry = None;
                } else {
                    slot.retiring = true;
                    slot.tid = 0;
                }
            }
        }
        sweep_retiring_mailboxes(table);
    });
}

// A completion routine runs on the issuing thread, only in an alertable wait.
// Bound wait slices only while that thread actually has a pending directory APC.
pub(crate) fn alertable_wait(ms: u32, mut wait: impl FnMut(u32) -> u32) -> u32 {
    let (tid, start, mailbox) = kernel(|_| {
        let tid = rt::tid();
        (tid, rt::now_ns(), ensure_apc_mailbox(tid))
    });
    let Some((slot, owner)) = mailbox else {
        return wait(ms);
    };
    loop {
        let pending = kernel(|_| {
            let watches = WATCHES.lock();
            watches.iter().any(|w| {
                w.request.as_ref().is_some_and(|r| {
                    r.tid == tid && matches!(r.completion, DirectoryCompletion::Routine(_))
                })
            })
        });
        let remaining = if ms == u32::MAX {
            ms
        } else {
            let elapsed = kernel(|_| rt::now_ns()).saturating_sub(start) / 1_000_000;
            ms.saturating_sub(elapsed.min(u32::MAX as u64) as u32)
        };
        let slice = if pending {
            remaining.min(10)
        } else {
            remaining
        };
        let mut parked = false;
        let mut park = || {
            parked = true;
            wait(slice)
        };
        let mut invoke = |routine, error, bytes, over| {
            kernel(|teb| crate::win64_extended::callback(routine, [u64::from(error), bytes, over], teb));
            0u32
        };
        let result = derpl_bridge::alertable_wait(slot, owner, &mut park, &mut invoke);
        kernel(|_| APC_MAILBOXES.with(sweep_retiring_mailboxes));
        if result == 0xc0 {
            return 0xc0; // WAIT_IO_COMPLETION
        }
        // Nested alertable wait while draining returns 258 immediately without parking.
        if result == 258 && !parked {
            return 258;
        }
        if result != 258 || !pending || remaining == 0 {
            return result;
        }
    }
}

static WATCHES: Mutex<Vec<DirectoryWatch>> = Mutex::new(Vec::new());

fn first_change(path: Option<String>, subtree: u32, filter: u32) -> Result<u64, u32> {
    let path = path.filter(|s| !s.is_empty()).ok_or(87u32)?;
    let cwd = rt::current_dir();
    let (normalized, _) = output(1, |out| wfs::wfs_normalize(path.as_bytes(), cwd.as_bytes(), out))?;
    let path = core::str::from_utf8(&normalized).map_err(|_| 87u32)?;
    let hosts = hosts_path()?;
    if let Some((dir, _)) = hosts.rsplit_once('\\')
        && canonical_lock_key(path)? == canonical_lock_key(dir)? { ensure_hosts_file(); }
    let (attrs, _) = rt::file_metadata(path).ok_or(3u32)?;
    if attrs & 16 == 0 { return Err(267); }
    start(SHARED)?;
    let event = rt::event(0, 0, 1);
    if event == 0 { return Err(8); }
    let req = WfsWatch { handle: event, filter, subtree: subtree != 0, ..WfsWatch::default() };
    let mut watches = WATCHES.lock();
    if let Err(e) = checked(wfs::wfs_watch(SHARED, req, &normalized)) {
        drop(watches);
        rt::close_handle(event);
        return Err(e);
    }
    watches.push(DirectoryWatch { handle: event, id: event, request: None });
    Ok(event)
}

fn drain_changes(watches: &mut Vec<DirectoryWatch>, wake: &mut WakeList) {
    watches.retain_mut(|watch| {
        let over = watch.request.as_ref().map_or(0, |req| req.over);
        let result = output(1, |out| wfs::wfs_poll(SHARED, watch.id, over, out));
        if matches!(result, Err(996)) { return true; }
        let Some(request) = watch.request.take() else {
            if result.is_ok() { rt::set_event(watch.handle); }
            return true;
        };
        let bytes = result.map(|(data, _)| {
            copy(request.buf, &data);
            data.len()
        });
        request.finish(bytes, wake);
        false
    });
}
pub(crate) fn notify_file_write(handle: u64) {
    if !WATCHES.lock().is_empty() && let Some(path) = rt::file_path(handle) {
        notify_directory_change(&path, 3, 0x18);
    }
}

/// Called after successful mutations, with FILE_ACTION_* and FILE_NOTIFY_CHANGE_*.
pub(crate) fn notify_directory_change(path: &str, action: u32, filter: u32) {

    let mut wake = WakeList::default();
    let mut watches = WATCHES.lock();
    if watches.is_empty() { return; }
    if wfs::wfs_notify(path.as_bytes(), action, filter).value != 0 {
        drain_changes(&mut watches, &mut wake);
    }
}

pub(crate) fn cancel_directory_io(handle: u64, over: u64, current_thread: bool) -> bool {
    let mut wake = WakeList::default();
    let mut watches = WATCHES.lock();
    let Some(watch) = watches.iter().find(|w| w.handle == handle && w.request.is_some()) else {
        return false;
    };
    let tid = if current_thread { rt::tid() } else { 0 };
    if fs::wfs_cancel(SHARED, watch.id, over, tid).value == 0 { return false; }
    drain_changes(&mut watches, &mut wake);
    true
}
fn read_changes(
    dir: u64,
    buf: u64,
    len: u32,
    subtree: u32,
    filter: u32,
    bytes: u64,
    over: u64,
    callback: u64,
) -> Result<u32, u32> {
    if fs::wfs_change_filter(filter, buf, len).error != 0
        || (over == 0 && (bytes == 0 || callback != 0))
    {
        return Err(87);
    }
    let sync = over == 0;
    let event = if sync { rt::event(0, 0, 1) } else { 0 };
    if sync && event == 0 {
        return Err(8);
    }
    // A private synchronous request must not post to the directory's IOCP.
    let mut local = [0u64, 0, 0, event | 1];
    let over = if sync {
        local.as_mut_ptr() as u64
    } else {
        over
    };
    let result = (|| {
        let mut watches = WATCHES.lock();
        let (path, attrs, _) = rt::file_handle_info(dir).ok_or(6u32)?;
        if attrs & 16 == 0 {
            return Err(267);
        }
        if watches.iter().any(|w| w.handle == dir && w.request.as_ref().is_some_and(|r| r.over == over)) {
            return Err(87);
        }
        let id = file_id(dir, &path, attrs)?;
        let pid = rt::pid();
        let tid = rt::tid();
        if callback != 0 && crate::win64_sync_once::association(pid, dir).is_some() {
            return Err(87);
        }
        let req = WfsWatch { handle: id, over, routine: callback, buffer: buf, len, tid, filter, subtree: subtree != 0 };
        checked(wfs::wfs_watch(SHARED, req, &[]))?;
        let completion = if callback == 0 {
            match Completion::begin(pid, dir, 0, over) {
                Ok(io) => DirectoryCompletion::Overlapped(io),
                Err(e) => {
                    fs::wfs_cancel(SHARED, id, over, tid);
                    wfs::wfs_poll(SHARED, id, over, &mut []);
                    return Err(e);
                }
            }
        } else {
            put(over + 8, 0u64);
            put(over, crate::win64_overlapped::PENDING);
            DirectoryCompletion::Routine(callback)
        };
        watches.push(DirectoryWatch {
            handle: dir, id,
            request: Some(DirectoryRead { tid, buf, over, completion }),
        });
        drop(watches);
        if sync {
            if rt::wait_single(event, u32::MAX) != 0 {
                cancel_directory_io(dir, over, false);
                return Err(6);
            }
            if local[0] != 0 {
                return Err(CANCELLED);
            }
            put(bytes, local[1] as u32);
        }
        Ok(1)
    })();
    if sync {
        rt::close_handle(event);
    }
    result
}

fn format_message(unicode: bool, flags: u32, src: u64, id: u32, dst: u64, size: u32, args: u64) -> u32 {
    if dst == 0 { return fail(87); }
    let allocate = flags & 0x100 != 0;
    if allocate { put(dst, 0u64); }
    let template = if flags & 0x400 != 0 {
        let Some(s) = (if unicode { wide(src) } else { ansi(src) }) else { return fail(87) };
        s
    } else { String::new() };
    let mut words = Vec::new();
    let mut strings = Vec::new();
    let mut data = Vec::new();
    loop {
        let r = wfs::wfs_format_message(unicode, flags, id, size, template.as_bytes(), &words, &strings, &mut data);
        match r.error {
            87 if args != 0 && (1..=99).contains(&r.aux) => {
                let at = (r.aux as usize - 1) * 8;
                if words.len() <= at {
                    let old = words.len();
                    words.resize(at + 8, 0);
                    if !read_bytes(args.wrapping_add(old as u64), &mut words[old..]) { return fail(87); }
                }
                if r.flags != 0 {
                    let Some(addr) = get::<u64>(args.wrapping_add(at as u64)) else { return fail(87) };
                    let Some(s) = (if r.flags == 2 { wide(addr) } else { ansi(addr) }) else { return fail(87) };
                    words[at..at + 8].copy_from_slice(&(strings.len() as u64).to_le_bytes());
                    strings.extend_from_slice(s.as_bytes());
                    strings.push(0);
                }
            }
            122 if data.is_empty() && (allocate || r.value <= u64::from(size)) => {
                data.resize(r.aux as usize, 0);
            }
            0 => {
                if allocate {
                    let p = alloc_copy(&data);
                    if p == 0 { return fail(8); }
                    put(dst, p);
                } else { copy(dst, &data); }
                return r.value as u32;
            }
            e => return fail(e),
        }
    }
}
fn io_result(write: bool, len: u32, result: Result<u32, u32>, io: u64, event: u64) -> i32 {
    let r = completion_status(write, len, result.unwrap_or(0), result.err().unwrap_or(0), io);
    if r.error != 0 { return fs::wfs_nt_status(r.error).value as i32; }
    if event != 0 { rt::set_event(event); }
    r.aux as i32
}

win64_fn! {
pub(crate) fn FindFirstChangeNotificationW(path: u64, subtree: u32, filter: u32) -> u64 {
    kernel(|_| first_change(wide(path), subtree, filter)).unwrap_or_else(|e| { fail(e); u64::MAX })
}
pub(crate) fn FindFirstChangeNotificationA(path: u64, subtree: u32, filter: u32) -> u64 {
    kernel(|_| first_change(ansi(path), subtree, filter)).unwrap_or_else(|e| { fail(e); u64::MAX })
}
pub(crate) fn FindNextChangeNotification(handle: u64) -> u32 {
    kernel(|_| {
        let watches = WATCHES.lock();
        if watches.iter().any(|w| w.handle == handle && w.request.is_none())
            && rt::reset_event(handle) { 1 } else { fail(6) }
    })
}
pub(crate) fn FindCloseChangeNotification(handle: u64) -> u32 {
    kernel(|_| {
        let mut watches = WATCHES.lock();
        let Some(pos) = watches.iter().position(|w| w.handle == handle && w.request.is_none()) else { return fail(6) };
        watches.swap_remove(pos);
        fs::wfs_watch_close(SHARED, handle);
        drop(watches);
        if rt::close_handle(handle) { 1 } else { fail(6) }
    })
}
pub(crate) fn ReadDirectoryChangesW(dir: u64, buf: u64, len: u32, subtree: u32, filter: u32, bytes: u64, over: u64, callback: u64) -> u32 {
    kernel(|_| read_changes(dir, buf, len, subtree, filter, bytes, over, callback)).unwrap_or_else(fail)
}

pub(crate) fn FormatMessageW(flags: u32, src: u64, id: u32, _lang: u32, dst: u64, size: u32, args: u64) -> u32 {
    kernel(|_| format_message(true, flags, src, id, dst, size, args))
}
pub(crate) fn FormatMessageA(flags: u32, src: u64, id: u32, _lang: u32, dst: u64, size: u32, args: u64) -> u32 {
    kernel(|_| format_message(false, flags, src, id, dst, size, args))
}

pub(crate) fn GetLogicalProcessorInformation(buf: u64, len_ptr: u64) -> u32 {
    let Some(cap) = get::<u32>(len_ptr) else { return fail(87) };
    sized_record(buf, cap, len_ptr, |out| wfs::wfs_logical_processors(cpu_count() as u32, out))
}

pub(crate) fn GetCurrentProcessorNumber() -> u32 {
    let index = rt::cpu_index_fast().unwrap_or_else(|| kernel(|_| rt::cpu_index()));
    fs::wfs_processor_number(index).value as u32
}

pub(crate) fn GetFileInformationByHandle(handle: u64, info: u64) -> u32 {
    file_info(handle, 100, info, 52)
}

pub(crate) fn GetFileInformationByHandleEx(handle: u64, class: u32, info: u64, size: u32) -> u32 {
    if class >= 100 { return fail(50); }
    file_info(handle, class, info, size)
}

pub(crate) fn SetFileInformationByHandle(handle: u64, class: u32, info: u64, size: u32) -> u32 {
    if info == 0 || size == 0 { return fail(87); }
    kernel(|teb| {
        let (src, attrs, _) = rt::file_handle_info(handle).ok_or(6u32)?;
        let rename = matches!(class, FILE_RENAME_INFO | FILE_RENAME_INFO_EX);
        let n = match class {
            3 | 22 if size >= 20 => {
                let name = get::<u32>(info + 16).ok_or(87u32)?;
                if name > 65536 || name > size - 20 { return Err(87); }
                20 + name
            }
            0 => 40, 4 => 1, 5 | 6 => 8, 13 | 21 => 4, _ => 1,
        };
        let mut bytes = vec![0; n.min(size) as usize];
        if !read_bytes(info, &mut bytes) { return Err(87); }
        if rename { return rename_file(teb, handle, &src, attrs, bytes, class == FILE_RENAME_INFO_EX); }
        let id = file_id(handle, &src, attrs)?;
        let value = checked(wfs::wfs_set_info(SHARED, id, class, &bytes))?;
        if matches!(class, FILE_ALLOCATION_INFO | FILE_END_OF_FILE_INFO) {
            rt::resize_file(handle, value)?;
            notify_file_write(handle);
        }
        Ok(1)
    }).unwrap_or_else(fail)
}

pub(crate) fn GetFileTime(handle: u64, created: u64, accessed: u64, written: u64) -> u32 {
    kernel(|_| {
        let id = snapshot(handle)?;
        let mut times = [0; 24];
        let r = wfs::wfs_file_info(SHARED, id, 102, &mut times);
        fs::wfs_close(SHARED, id, true);
        checked(r)?;
        for (addr, field) in [created, accessed, written].into_iter().zip(times.chunks_exact(8)) {
            copy(addr, field);
        }
        Ok(1)
    }).unwrap_or_else(fail)
}

pub(crate) fn SetFileTime(handle: u64, _created: u64, _accessed: u64, _written: u64) -> u32 {
    kernel(|_| {
        let id = snapshot(handle)?;
        let times = [_created, _accessed, _written].map(|ptr| get::<u64>(ptr).unwrap_or(0));
        let result = set_basic_info(id, times, 0);
        fs::wfs_close(SHARED, id, true);
        result
    }).unwrap_or_else(fail)
}

pub(crate) fn SetFileAttributesW(path: u64, _attrs: u32) -> u32 {
    kernel(|_| {
        let path = wide(path).ok_or(87u32)?;
        let id = open_file(SHARED, &path, WfsMeta::default())?;
        let result = set_basic_info(id, [0; 3], _attrs);
        fs::wfs_close(SHARED, id, true);
        result
    }).unwrap_or_else(fail)
}

pub(crate) fn LockFile(handle: u64, off_lo: u32, off_hi: u32, len_lo: u32, len_hi: u32) -> u32 {
    let start = u64::from(off_lo) | (u64::from(off_hi) << 32);
    let len = u64::from(len_lo) | (u64::from(len_hi) << 32);
    lock_range(handle, start, len, 3, false)
}

pub(crate) fn UnlockFile(handle: u64, off_lo: u32, off_hi: u32, len_lo: u32, len_hi: u32) -> u32 {
    let start = u64::from(off_lo) | (u64::from(off_hi) << 32);
    let len = u64::from(len_lo) | (u64::from(len_hi) << 32);
    lock_range(handle, start, len, 0, true)
}

pub(crate) fn LockFileEx(
    handle: u64,
    flags: u32,
    reserved: u32,
    low: u32,
    high: u32,
    overlapped: u64,
) -> u32 {
    if reserved != 0 || overlapped == 0 {
        return fail(ERROR_INVALID_PARAMETER);
    }
    let (Some(off_lo), Some(off_hi)) = (get::<u32>(overlapped + 16), get::<u32>(overlapped + 20))
    else {
        return fail(ERROR_INVALID_PARAMETER);
    };
    let start = u64::from(off_lo) | (u64::from(off_hi) << 32);
    let len = u64::from(low) | (u64::from(high) << 32);
    lock_range(handle, start, len, flags, false)
}

pub(crate) fn UnlockFileEx(
    handle: u64,
    reserved: u32,
    low: u32,
    high: u32,
    overlapped: u64,
) -> u32 {
    if reserved != 0 || overlapped == 0 {
        return fail(ERROR_INVALID_PARAMETER);
    }
    let (Some(off_lo), Some(off_hi)) = (get::<u32>(overlapped + 16), get::<u32>(overlapped + 20))
    else {
        return fail(ERROR_INVALID_PARAMETER);
    };
    let start = u64::from(off_lo) | (u64::from(off_hi) << 32);
    let len = u64::from(low) | (u64::from(high) << 32);
    lock_range(handle, start, len, 0, true)
}

pub(crate) fn SetHandleInformation(handle: u64, mask: u32, flags: u32) -> u32 {
    if crate::win64_multiprocess::is_named_pipe_handle_range(handle) {
        return kernel(|_|crate::win64_multiprocess::pipe_flags(handle,mask,flags)).map_or_else(fail,|_|1);
    }
    if let Some(result) = kernel(|_| rt::set_mapping_flags(handle, mask, flags)) {
        return result.map(|_| 1).unwrap_or_else(fail);
    }
    if handle == 0 || handle == u64::MAX { return fail(6); }
    kernel(|_| {
        let Some((path, attrs, _)) = rt::file_handle_info(handle) else { return Ok(1) };
        let id = file_id(handle, &path, attrs)?;
        checked(fs::wfs_flags(SHARED, id, mask, flags))?;
        Ok(1)
    }).unwrap_or_else(fail)
}

pub(crate) fn SetCurrentDirectoryW(path: u64) -> u32 {
    kernel(|_| {
        let path = wide(path).filter(|s| !s.is_empty()).ok_or(87u32)?;
        let pid = rt::pid();
        let (mut bytes, r) = output(1, |out| wfs::wfs_full_path(pid, path.as_bytes(), false, out))?;
        bytes.truncate(r.value as usize);
        let path = String::from_utf8(bytes).map_err(|_| 87u32)?;
        Ok(u32::from(rt::set_current_dir(path)))
    }).unwrap_or_else(fail)
}

pub(crate) fn GetWindowsDirectoryA(buf: u64, size: u32) -> u32 {
    text_result(buf, size, false, |out| wfs::wfs_windows_directory(false, out))
}

pub(crate) fn GetWindowsDirectoryW(buf: u64, size: u32) -> u32 {
    text_result(buf, size, true, |out| wfs::wfs_windows_directory(true, out))
}

pub(crate) fn ExpandEnvironmentStringsA(src: u64, dst: u64, size: u32) -> u32 {
    expand_environment(src, dst, size, false)
}

pub(crate) fn GetEnvironmentStrings() -> u64 {
    environment_block(false)
}

pub(crate) fn FreeEnvironmentStringsA(ptr: u64) -> u32 { rt::free(ptr) as u32 }

pub(crate) fn QueryFullProcessImageNameA(process: u64, flags: u32, dst: u64, size: u64) -> u32 {
    crate::win64_multiprocess::info::query_image(process,flags,dst,size,false)
}

pub(crate) fn K32GetProcessMemoryInfo(_proc: u64, counters: u64, cb: u32) -> u32 {
    if counters == 0 || cb < 72 { return fail(122); }
    fixed::<72>(counters, |out| wfs::wfs_process_memory(machine(), out))
}

pub(crate) fn HeapSetInformation(_heap: u64, _class: u32, _info: u64, _len: usize) -> u32 { 1 }
pub(crate) fn HeapValidate(heap: u64, _flags: u32, mem: u64) -> u32 {
    u32::from(crate::win64_heap::validate(heap, mem))
}
pub(crate) fn HeapCompact(_heap: u64, _flags: u32) -> usize { 4096 }
pub(crate) fn FlushInstructionCache(_proc: u64, _base: u64, _size: usize) -> u32 {
    fence(Ordering::SeqCst);
    1
}

pub(crate) fn ReadProcessMemory(_proc: u64, base: u64, buf: u64, size: usize, read_out: u64) -> u32 {
    if size == 0 { put(read_out, 0usize); return 1; }
    if base == 0 || buf == 0 || base.checked_add(size as u64).is_none() || buf.checked_add(size as u64).is_none() {
        return fail(299);
    }
    let mut scratch = [0u8; 256];
    let backward = buf > base && buf - base < size as u64;
    let mut transferred = 0;
    while transferred < size {
        let count = scratch.len().min(size - transferred);
        let offset = if backward { size - transferred - count } else { transferred };
        let chunk = &mut scratch[..count];
        if !read_bytes(base + offset as u64, chunk) || !copy(buf + offset as u64, chunk) {
            put(read_out, transferred);
            return fail(299);
        }
        transferred += count;
    }
    put(read_out, size);
    1
}

pub(crate) fn SystemTimeToTzSpecificLocalTime(_tz: u64, utc: u64, local: u64) -> u32 { system_time(utc, local) }
pub(crate) fn TzSpecificLocalTimeToSystemTime(_tz: u64, local: u64, utc: u64) -> u32 { system_time(local, utc) }

pub(crate) fn CreatePipe(read_out: u64, write_out: u64, _sec: u64, _size: u32) -> u32 {
    if read_out == 0 || write_out == 0 { return fail(87); }
    kernel(|_| {
        let r = fs::wfs_pipe_create(start(SHARED)?);
        checked(r)?;
        put(read_out, r.value);
        put(write_out, r.aux);
        Ok(1)
    }).unwrap_or_else(fail)
}

pub(crate) fn PeekNamedPipe(pipe: u64, buf: u64, buf_size: u32, read_out: u64, avail_out: u64, left_out: u64) -> u32 {
    kernel(|_| {
        if crate::win64_multiprocess::is_named_pipe_handle(pipe) {
            let cap = if buf == 0 { 0 } else { (buf_size as usize).min(64 * 1024) };
            let mut tmp = alloc::vec![0u8; cap];
            let Some(res) = crate::win64_multiprocess::named_pipe_peek_message(pipe, &mut tmp) else {
                return Err(6);
            };
            let (copied, avail, left) = res?;
            if copied > 0 && buf != 0 {
                copy(buf, &tmp[..copied]);
            }
            put(read_out, copied as u32);
            put(avail_out, avail.min(u32::MAX as usize) as u32);
            put(left_out, left.min(u32::MAX as usize) as u32);
            return Ok(1);
        }
        let available = wfs::wfs_pipe_read(SHARED, pipe, true, &mut []);
        checked(available)?;
        let cap = if buf == 0 { 0 } else { available.aux.min(u64::from(buf_size)) as usize };
        let mut data = vec![0; cap];
        let r = wfs::wfs_pipe_read(SHARED, pipe, true, &mut data);
        let n = checked(r)?;
        copy(buf, &data[..n as usize]);
        put(read_out, n as u32);
        put(avail_out, r.aux.min(u64::from(u32::MAX)) as u32);
        put(left_out, 0u32);
        Ok(1)
    }).unwrap_or_else(fail)
}

pub(crate) fn ProcessPrng(buf: u64, len: usize) -> u32 {
    if len == 0 {
        return 1;
    }
    if buf == 0 {
        return fail(ERROR_INVALID_PARAMETER);
    }
    let mut off = 0usize;
    while off < len {
        let chunk = (len - off).min(u32::MAX as usize) as u32;
        if !rt::fill_random(buf.wrapping_add(off as u64), chunk) {
            return 0;
        }
        off += chunk as usize;
    }
    1
}

pub(crate) fn GetTempFileNameW(
    path_name: u64,
    prefix: u64,
    unique: u32,
    out_buf: u64,
) -> u32 {
    if out_buf == 0 { return fail(87); }
    kernel(|teb| {
        let dir = wide(path_name).ok_or(87u32)?;
        let prefix = wide(prefix).unwrap_or_default();
        let pid = rt::pid();
        let mut bytes = [0; 520];
        let r = wfs::wfs_temp_file(pid, dir.as_bytes(), prefix.as_bytes(), unique, true, &mut bytes);
        let n = checked(r)? as usize;
        if r.flags & 1 != 0 {
            let (path, _) = output(1, |out| wfs::wfs_decode(&bytes[..2*n], false, out))?;
            let path = core::str::from_utf8(&path).map_err(|_| 87u32)?;
            if let Some((base, _)) = path.rsplit_once('\\') { rt::ensure_directory(base); }
            if !rt::create_empty_file(teb, path) { return Ok(0); }
        }
        copy(out_buf, &bytes[..2*(n+1)]);
        rt::error(0);
        Ok(r.aux as u32)
    }).unwrap_or_else(fail)
}

pub(crate) fn GetComputerNameExW(_name_type: u32, buf: u64, size_ptr: u64) -> u32 {
    name_result(buf, size_ptr, true, false, |out| wfs::wfs_computer_name(true, true, out))
}

pub(crate) fn lstrlenW(s: u64) -> i32 {
    if s == 0 {
        return 0;
    }
    let mut len = 0i32;
    while len < 1 << 20 {
        match get::<u16>(s.wrapping_add((len as u64) * 2)) {
            Some(0) | None => break,
            Some(_) => len += 1,
        }
    }
    len
}

pub(crate) fn ReadFileEx(
    handle: u64,
    buf: u64,
    len: u32,
    overlapped: u64,
    completion_routine: u64,
) -> u32 {
    if overlapped == 0 {
        return fail(ERROR_INVALID_PARAMETER);
    }
    let offset = match (get::<u32>(overlapped + 16), get::<u32>(overlapped + 20)) {
        (Some(lo), Some(hi)) => Some(u64::from(lo) | (u64::from(hi) << 32)),
        _ => return fail(ERROR_INVALID_PARAMETER),
    };
    match rt::read_file_raw(handle, buf, len, offset) {
        Ok(read) => {
            let status = completion_status(false, len, read, 0, overlapped);
            if status.error != 0 { return fail(status.error); }
            if completion_routine != 0 {
                kernel(|_| queue_io_apc(rt::tid(), completion_routine, status.flags, u64::from(read), overlapped));
            }
            rt::error(0);
            1
        }
        Err(err) => fail(err),
    }
}

pub(crate) fn WriteFileEx(
    handle: u64,
    buf: u64,
    len: u32,
    overlapped: u64,
    completion_routine: u64,
) -> u32 {
    if overlapped == 0 {
        return fail(ERROR_INVALID_PARAMETER);
    }
    let offset = match (get::<u32>(overlapped + 16), get::<u32>(overlapped + 20)) {
        (Some(lo), Some(hi)) => Some(u64::from(lo) | (u64::from(hi) << 32)),
        _ => return fail(ERROR_INVALID_PARAMETER),
    };
    match rt::write_file_raw(handle, buf, len, offset) {
        Ok(written) => {
            let status = completion_status(true, len, written, 0, overlapped);
            if status.error != 0 { return fail(status.error); }
            if completion_routine != 0 {
                kernel(|_| queue_io_apc(rt::tid(), completion_routine, status.flags, u64::from(written), overlapped));
            }
            rt::error(0);
            1
        }
        Err(err) => fail(err),
    }
}

pub(crate) fn NtReadFile(
    handle: u64,
    event: u64,
    _apc_routine: u64,
    _apc_context: u64,
    io_status_block: u64,
    buf: u64,
    len: u32,
    byte_offset_ptr: u64,
    _key: u64,
) -> i32 {
    if io_status_block == 0 {
        return -1073741811i32; // STATUS_INVALID_PARAMETER
    }
    let offset = get::<i64>(byte_offset_ptr).and_then(|v| (v >= 0).then_some(v as u64));
    io_result(false, len, rt::read_file_raw(handle, buf, len, offset), io_status_block, event)
}

pub(crate) fn NtWriteFile(
    handle: u64,
    event: u64,
    _apc_routine: u64,
    _apc_context: u64,
    io_status_block: u64,
    buf: u64,
    len: u32,
    byte_offset_ptr: u64,
    _key: u64,
) -> i32 {
    if io_status_block == 0 {
        return -1073741811i32; // STATUS_INVALID_PARAMETER
    }
    let offset = get::<i64>(byte_offset_ptr).and_then(|v| (v >= 0).then_some(v as u64));
    io_result(true, len, rt::write_file_raw(handle, buf, len, offset), io_status_block, event)
}
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::win64_extended::cpu_mask;

    #[test]
    fn chromium_hosts_watch_accepts_signal_only_buffer_and_reports_overflow() {
        let mut word = 0x12345678u32;
        let ptr = &raw mut word as u64;
        for filter in [0x11f, 0x140] {
            assert_eq!(fs::wfs_change_filter(filter, ptr, 4).error, 0);
        }
        for (f, addr, n) in [(1, ptr, 0), (1, ptr + 1, 4), (0x80, ptr, 4)] {
            assert_eq!(fs::wfs_change_filter(f, addr, n).error, 87);
        }
        let path = hosts_path().unwrap();
        let dir = path.rsplit_once('\\').unwrap().0;
        let id = open_file(71, dir, WfsMeta { attrs: 16, ..WfsMeta::default() }).unwrap();
        let req = WfsWatch { handle: id, filter: 1, subtree: true, over: ptr, buffer: ptr, len: 4, ..WfsWatch::default() };
        assert_eq!(wfs::wfs_watch(71, req, &[]).error, 0);
        assert!(wfs::wfs_notify(path.as_bytes(), 3, 1).value > 0);
        let mut bytes = word.to_le_bytes();
        assert_eq!(checked(wfs::wfs_poll(71, id, ptr, &mut bytes)), Ok(0));
        word = u32::from_le_bytes(bytes);
        fs::wfs_retire(71);
        assert_eq!(word, 0x12345678);
    }

    #[test]
    fn directory_changes_match_components_and_preserve_utf16_names() {
        start(72).unwrap();
        for subtree in [false, true] {
            let req = WfsWatch { handle: 10, filter: 1, subtree, ..WfsWatch::default() };
            assert_eq!(wfs::wfs_watch(72, req, b"/etc").error, 0);
            wfs::wfs_notify(b"/etc2/hosts", 3, 1);
            assert_eq!(wfs::wfs_poll(72, 10, 0, &mut []).error, 996);
            wfs::wfs_notify(b"/etc/sub/hosts", 3, 1);
            assert_eq!(wfs::wfs_poll(72, 10, 0, &mut []).error == 0, subtree);
            fs::wfs_watch_close(72, 10);
        }
        fs::wfs_retire(72);
        let mut data = [0u32; 10];
        let ptr = data.as_mut_ptr() as u64;
        let mut bytes = [0; 40];
        assert_eq!(wfs::wfs_change_record(3, "Dir/名".as_bytes(), &mut bytes[..12]).value, 0);
        assert_eq!(wfs::wfs_change_record(3, "Dir/名".as_bytes(), &mut bytes).value, 24);
        copy(ptr, &bytes);
        assert_eq!(data[..3], [0, 3, 10]);
        assert_eq!(get::<[u16; 5]>(ptr + 12).unwrap(), [68, 105, 114, 92, 0x540d]);
    }

    #[test]
    fn format_message_lengths_inserts_and_system_codes() {
        let mut buf = [0u16; 32];
        let ptr = buf.as_mut_ptr() as u64;
        let msg = "Access is denied.\r\n";
        assert_eq!(format_message(true, 0x1200, 0, 5, ptr, 32, 0), msg.len() as u32);
        assert_eq!(String::from_utf16(&buf[..msg.len()]).unwrap(), msg);
        assert_eq!(buf[msg.len()], 0);
        let args = [42u64];
        assert_eq!(format_message(true, 0x1200, 0, 0x80070005, ptr, 32, 0), msg.len() as u32);
        assert_eq!(format_message(true, 0x1200, 0, 0xffff, ptr, 32, 0), 0);
        let mut text = [0; 16];
        assert_eq!(FormatMessageA(0x400, c"%1!u!%%%n%0end".as_ptr() as u64, 0, 0, text.as_mut_ptr() as u64, 16, args.as_ptr() as u64), 5);
        assert_eq!(&text[..6], b"42%\r\n\0");
    }

    #[test]
    fn windows_directory_counts_terminator_only_for_sizing() {
        let mut ansi = [0xffu8; 12];
        let mut wide = [0xffffu16; 12];
        assert_eq!(GetWindowsDirectoryA(0, 20), 11);
        assert_eq!(GetWindowsDirectoryW(0, 20), 11);
        for size in [0, 10] {
            assert_eq!(GetWindowsDirectoryA(ansi.as_mut_ptr() as u64, size), 11);
            assert_eq!(GetWindowsDirectoryW(wide.as_mut_ptr() as u64, size), 11);
        }
        assert_eq!(ansi, [0xff; 12]);
        assert_eq!(wide, [0xffff; 12]);
        assert_eq!(GetWindowsDirectoryA(ansi.as_mut_ptr() as u64, 11), 10);
        assert_eq!(GetWindowsDirectoryW(wide.as_mut_ptr() as u64, 11), 10);
        assert_eq!(&ansi[..11], b"C:\\Windows\0");
        assert!(
            wide[..11]
                .iter()
                .copied()
                .eq("C:\\Windows\0".encode_utf16())
        );
        assert_eq!((ansi[11], wide[11]), (0xff, 0xffff));
    }

    #[test]
    fn processor_information_encodes_masks_and_cache_descriptors() {
        let mut length = 0u32;
        let ptr = &raw mut length as u64;
        assert_eq!(GetLogicalProcessorInformation(0, ptr), 0);
        let n = cpu_count().min(64);
        assert_eq!(length as usize, 32 * (4 * n + 3));
        let mut records = vec![[0xffu8; 32]; length as usize / 32];
        assert_eq!(
            GetLogicalProcessorInformation(records.as_mut_ptr() as u64, ptr),
            1
        );
        for (i, record) in records[..n].iter().enumerate() {
            assert_eq!(record[..8], (1u64 << i).to_le_bytes());
            assert_eq!(record[8..], [0; 24]);
        }
        assert_eq!(records[n][..8], cpu_mask(n).to_le_bytes());
        assert_eq!(records[n][8], 1);
        assert_eq!(records[n][9..], [0; 23]);
        for i in 0..n {
            for (record, (level, ways, bytes, kind)) in records[n + 1 + 3 * i..].iter().zip([
                (1, 8, 32768u32, 2u32),
                (1, 8, 32768, 1),
                (2, 16, 2097152, 0),
            ]) {
                assert_eq!(record[..8], (1u64 << i).to_le_bytes());
                assert_eq!(record[8..16], 2u64.to_le_bytes());
                assert_eq!(record[16..20], [level, ways, 64, 0]);
                assert_eq!(record[20..24], bytes.to_le_bytes());
                assert_eq!(record[24..28], kind.to_le_bytes());
                assert_eq!(record[28..], [0; 4]);
            }
        }
        let shared = records[records.len() - 2];
        assert_eq!(shared[..8], cpu_mask(n).to_le_bytes());
        assert_eq!(shared[16..20], [3, 12, 64, 0]);
        assert_eq!(shared[20..24], (24u32 << 20).to_le_bytes());
        let package = records.last().unwrap();
        assert_eq!(package[..8], cpu_mask(n).to_le_bytes());
        assert_eq!(package[8..12], 3u32.to_le_bytes());
        assert_eq!(package[12..], [0; 20]);
    }

    #[test]
    fn process_memory_copies_multiple_chunks_and_reports_size() {
        let src: [u8; 579] = core::array::from_fn(|i| (i % 251) as u8);
        let mut dst = [0; 579];
        let mut count = usize::MAX;
        let out = &raw mut count as u64;
        assert_eq!(ReadProcessMemory(0, 0, 0, 0, out), 1);
        assert_eq!(count, 0);
        assert_eq!(ReadProcessMemory(0, 0, dst.as_mut_ptr() as u64, 1, out), 0);
        assert_eq!(
            ReadProcessMemory(
                0,
                src.as_ptr() as u64,
                dst.as_mut_ptr() as u64,
                src.len(),
                out
            ),
            1
        );
        assert_eq!(dst, src);
        assert_eq!(count, src.len());
    }

    #[test]
    fn utc_identity_preserves_all_system_time_fields() {
        let utc = [2026u16, 12, 4, 3, 7, 45, 54, 321];
        let mut local = [0u16; 8];
        let mut roundtrip = [0u16; 8];
        let local_ptr = local.as_mut_ptr() as u64;
        assert_eq!(SystemTimeToTzSpecificLocalTime(0, 0, local_ptr), 0);
        assert_eq!(
            SystemTimeToTzSpecificLocalTime(0, utc.as_ptr() as u64, local_ptr),
            1
        );
        assert_eq!(local, utc);
        assert_eq!(
            TzSpecificLocalTimeToSystemTime(0, local_ptr, roundtrip.as_mut_ptr() as u64),
            1
        );
        assert_eq!(roundtrip, utc);
    }

    #[test]
    fn anonymous_pipe_peeks_preserve_bytes_and_validate_endpoint() {
        let mut read = 0u64;
        let mut write = 0u64;
        assert_eq!(
            CreatePipe(&raw mut read as u64, &raw mut write as u64, 0, 0),
            1
        );
        assert_eq!(write, read + 1);
        assert_eq!(PeekNamedPipe(write, 0, 0, 0, 0, 0), 0);
        assert_eq!(pipe_duplicate(write), Some(write));
        assert!(pipe_close(write));
        assert_eq!(pipe_write(write, b"hello"), Some(Ok(5)));
        for _ in 0..2 {
            let mut out = [0u8; 2];
            let mut counts = [u32::MAX; 3];
            let ptr = counts.as_mut_ptr() as u64;
            assert_eq!(
                PeekNamedPipe(read, out.as_mut_ptr() as u64, 2, ptr, ptr + 4, ptr + 8),
                1
            );
            assert_eq!(out, *b"he");
            assert_eq!(counts, [2, 5, 0]);
        }
        assert!(pipe_close(read));
        assert_eq!(pipe_write(write, b"x"), Some(Err(109)));
        assert!(pipe_close(write));
    }

    #[test]
    fn anonymous_pipe_supports_write_read_eof_and_close_cleanup() {
        let mut read = 0u64;
        let mut write = 0u64;
        assert_eq!(
            CreatePipe(&raw mut read as u64, &raw mut write as u64, 0, 0),
            1
        );
        assert!(is_pipe_handle(read));
        assert!(is_pipe_handle(write));
        assert_eq!(pipe_write(read, b"no"), Some(Err(5)));
        assert_eq!(pipe_write(write, b"hello world"), Some(Ok(11)));
        let mut buf = [0u8; 5];
        assert_eq!(pipe_read(write, &mut buf), Some(Err(5)));
        assert_eq!(pipe_read(read, &mut buf), Some(Ok(5)));
        assert_eq!(&buf, b"hello");
        assert!(pipe_close(write));
        assert!(!is_pipe_handle(write));
        assert!(!pipe_close(write));
        let mut rest = [0u8; 16];
        assert_eq!(pipe_read(read, &mut rest), Some(Ok(6)));
        assert_eq!(&rest[..6], b" world");
        assert_eq!(pipe_read(read, &mut rest), Some(Err(109)));
        assert!(pipe_close(read));
        assert!(!is_pipe_handle(read));
    }

    #[test]
    fn byte_range_locks_enforce_windows_shared_exclusive_and_overlap_rules() {
        let a = r"C:\Data\test.db";
        assert_eq!(canonical_lock_key(a).unwrap(), b"/data/test.db");
        let handles = [a, "/DATA/TEST.DB/", a, a, a, a, "/data/other.db"]
            .map(|path| open_file(73, path, WfsMeta::default()).unwrap());
        let lock = |i: usize, start, len, exclusive| {
            fs::wfs_lock(73, handles[i], start, len, exclusive).error
        };
        let unlock = |i: usize, len| fs::wfs_unlock(73, handles[i], 150, len).error;
        assert_eq!(lock(0, 0, 100, false), 0);
        assert_eq!(lock(1, 50, 100, false), 0);
        assert_eq!(lock(0, 25, 25, false), 0);
        assert_eq!(lock(0, 0, 10, true), 33);
        assert_eq!(lock(2, 149, 10, true), 33);
        assert_eq!(lock(2, 150, 50, true), 0);
        assert_eq!(lock(3, 199, 1, false), 33);
        assert_eq!(lock(2, 150, 1, true), 33);
        assert_eq!(lock(6, 0, 200, true), 0);
        assert_eq!(lock(4, u64::MAX - 10, 100, true), 0);
        assert_eq!(lock(5, u64::MAX - 5, 20, false), 33);
        assert_eq!(lock(5, 160, 0, true), 0);
        assert_eq!(unlock(2, 49), 158);
        assert_eq!(unlock(3, 50), 158);
        assert_eq!(unlock(2, 50), 0);
        assert_eq!(unlock(2, 50), 158);
        assert_eq!(lock(3, 150, 50, true), 0);
        fs::wfs_retire(73);
    }

    #[test]
    fn release_file_locks_and_delete_on_close_cleanup_handle_state() {
        let path = "/tmp/close_test_f";
        let a = file_id(81, path, 128).unwrap();
        let b = file_id(82, path, 128).unwrap();
        assert_eq!(fs::wfs_lock(SHARED, a, 0, 64, true).error, 0);
        assert_eq!(fs::wfs_lock(SHARED, b, 0, 64, true).error, 33);
        assert_eq!(wfs::wfs_set_info(SHARED, a, 4, &[1]).error, 0);
        assert!(close_file(81));
        assert!(!close_file(81));
        assert_eq!(fs::wfs_lock(SHARED, b, 0, 64, true).error, 0);
        release_file_locks(82);
        assert_eq!(fs::wfs_unlock(SHARED, b, 0, 64).error, 6);
        assert_ne!(file_id(81, path, 128).unwrap(), a);
        assert!(!close_file(81));
    }

    #[test]
    fn rename_info_parsing_and_destination_resolution_match_win32_layout() {
        let h = open_file(74, "/home/dir/old.dat", WfsMeta::default()).unwrap();
        let root = open_file(74, "/mnt/sub", WfsMeta::default()).unwrap();
        checked(wfs::wfs_set_current_dir(74, br"C:\App")).unwrap();
        let plan = |name: &str, dir: u64, flags: u32, ex| {
            let mut data = vec![0; 20];
            data[..4].copy_from_slice(&flags.to_le_bytes());
            data[8..16].copy_from_slice(&dir.to_le_bytes());
            data.extend(name.encode_utf16().flat_map(u16::to_le_bytes));
            let n = (data.len() - 20) as u32;
            data[16..20].copy_from_slice(&n.to_le_bytes());
            let (bytes, result) = output(1, |out| wfs::wfs_rename_plan(74, h, &data, ex, out)).unwrap();
            (String::from_utf8(bytes).unwrap(), result.flags)
        };
        assert_eq!(plan(r"\??\C:\Work\next.dat", 0, 1, false), ("/Work/next.dat".into(), 1));
        assert_eq!(plan("new.dat", 0, 2, true), ("/home/dir/new.dat".into(), 0));
        assert_eq!(plan("a/b.dat", root, 3, true), ("/mnt/sub/a/b.dat".into(), 1));
        assert_eq!(plan(r"sub\c.dat", 0, 0, false).0, "/App/sub/c.dat");
        assert_eq!(wfs::wfs_rename_plan(74, h, &[0; 19], false, &mut []).error, 87);
        fs::wfs_retire(74);
    }

    #[test]
    fn lock_file_ex_validates_reserved_and_overlapped_arguments() {
        assert_eq!(LockFileEx(1, 0, 1, 10, 0, 0x1000), 0);
        assert_eq!(LockFileEx(1, 0, 0, 10, 0, 0), 0);
        assert_eq!(UnlockFileEx(1, 1, 10, 0, 0x1000), 0);
        assert_eq!(UnlockFileEx(1, 0, 10, 0, 0), 0);
    }

    #[test]
    fn read_file_ex_eof_status_mapping() {
        let read_file_ex_completion_status = |len, bytes| {
            let r = completion_status(false, len, bytes, 0, 0);
            (r.flags, r.aux)
        };
        assert_eq!(read_file_ex_completion_status(4096, 4096), (0, 0));
        assert_eq!(read_file_ex_completion_status(0, 0), (0, 0));
        assert_eq!(read_file_ex_completion_status(4096, 0), (38, 0xc000_0011));
    }
}
