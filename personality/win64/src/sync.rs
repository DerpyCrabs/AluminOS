use crate::{
    derpl_ffi::process_sync::*,
    process::{EngineProcess, unique_id},
};
use alloc::{collections::BTreeMap, string::String, vec::Vec};

pub const WAIT_OBJECT_0: u32 = 0;
pub const WAIT_ABANDONED_0: u32 = 0x80;
pub const WAIT_TIMEOUT: u32 = 0x102;
pub const WAIT_FAILED: u32 = u32::MAX;
pub const INFINITE: u32 = u32::MAX;
pub const STILL_ACTIVE: u32 = 259;
const THREAD_QUERY: u32 = 0x40 | 0x800;
const SYNCHRONIZE: u32 = 0x0010_0000;

#[derive(Debug, PartialEq, Eq)]
pub enum NtError {
    InvalidHandle,
    InvalidParameter,
    NotOwner,
    LimitExceeded,
}
#[derive(Debug, PartialEq, Eq, Copy, Clone)]
pub enum WaitPoll {
    Ready(u32),
    Pending,
    Invalid,
}
pub struct FileState {
    // Borrowed from NtSyncEngine for the duration of file_mut.
    pid: u32,
    handle: u64,
    pub path: String,
    pub offset: u64,
    pub readable: bool,
    pub writable: bool,
    pub size: u64,
    pub delete_on_close: bool,
    pub ram_data: Option<Vec<u8>>,
    pub dirty_extents: BTreeMap<u64, Vec<u8>>,
    pub dirty_bytes: usize,
}

impl FileState {
    pub fn is_dirty(&self) -> bool {
        self.ram_data.is_none() && !self.dirty_extents.is_empty()
    }

    pub fn is_ram_backed(&self) -> bool {
        self.ram_data.is_some()
    }

    pub fn ram_read(&self, offset: u64, dst: &mut [u8]) -> Option<usize> {
        self.ram_data.as_ref()?;
        let r = wps_file_read(self.pid, self.handle, offset, dst);
        (r.error == 0).then_some(r.value as usize)
    }

    fn update_ram(&mut self, offset: u64, src: &[u8], truncate: bool) -> Option<usize> {
        let data = self.ram_data.as_mut()?;
        let r = wps_file_write(self.pid, self.handle, offset, src, truncate);
        if r.error != 0 {
            return None;
        }
        self.size = r.extra;
        data.resize(self.size as usize, 0);
        let start = offset as usize;
        data[start..start + src.len()].copy_from_slice(src);
        Some(r.value as usize)
    }
    pub fn ram_write(&mut self, offset: u64, src: &[u8]) -> Option<usize> {
        self.update_ram(offset, src, false)
    }

    pub fn ram_truncate(&mut self, new_size: u64) -> bool {
        self.update_ram(new_size, &[], true).is_some()
    }

    pub fn stage_write(&mut self, offset: u64, data: &[u8]) {
        if data.is_empty() || self.is_ram_backed() {
            return;
        }
        let r = wps_file_write(self.pid, self.handle, offset, data, false);
        if r.error != 0 {
            return;
        }
        // Refresh the public buffer for just the run touched by this write.
        let start = self
            .dirty_extents
            .range(..=offset)
            .next_back()
            .filter(|(k, buf)| k.saturating_add(buf.len() as u64) >= offset)
            .map_or(offset, |(&k, _)| k);
        let mut bytes = alloc::vec![0; (r.extra - start) as usize];
        if wps_file_read(self.pid, self.handle, start, &mut bytes).error != 0 {
            return;
        }
        for (_, old) in self.dirty_extents.extract_if(start..r.extra, |_, _| true) {
            self.dirty_bytes = self.dirty_bytes.saturating_sub(old.len());
        }
        self.dirty_bytes += bytes.len();
        self.dirty_extents.insert(start, bytes);
    }

    pub fn read_cached(&self, offset: u64, dst: &mut [u8]) -> bool {
        dst.is_empty()
            || (!self.is_ram_backed() && wps_file_read(self.pid, self.handle, offset, dst).error == 0)
    }

    pub fn take_dirty_runs(&mut self) -> Vec<(u64, Vec<u8>)> {
        let mut runs = Vec::new();
        while let Some(mut entry) = self.dirty_extents.first_entry() {
            let r = wps_dirty_run(self.pid, self.handle, entry.get_mut(), true);
            if r.error != 0 {
                break;
            }
            self.dirty_bytes = self.dirty_bytes.saturating_sub(entry.get().len());
            runs.push(entry.remove_entry());
        }
        runs
    }
}
pub enum NtObject {
    Event { manual_reset: bool, signaled: bool },
    Mutex { owner_tid: Option<u64>, recursion: u32, abandoned: bool },
    Semaphore { count: i32, max_count: i32 },
    Thread { tid: u64, exited: bool, exit_code: u32 },
    File(FileState),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SyncKind {
    Event,
    Mutex,
    Semaphore,
}

#[derive(Clone, Copy)]
pub enum SyncInitial {
    Event { manual: bool, signaled: bool },
    Mutex { owner: Option<u64> },
    Semaphore { count: i32, max: i32 },
}

impl SyncInitial {
    pub fn kind(self) -> SyncKind {
        match self {
            Self::Event { .. } => SyncKind::Event,
            Self::Mutex { .. } => SyncKind::Mutex,
            Self::Semaphore { .. } => SyncKind::Semaphore,
        }
    }
}

#[derive(Default)]
struct NamedHandle {
    pid: u32,
    signals: u64,
    resets: u64,
    acquisitions: u64,
}

/// A transient diagnostic identity shared by aliases, with per-handle activity.
/// No names or contents of application objects cross the diagnostic boundary.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NamedActivity {
    pub pid: u32,
    pub handle: u64,
    pub object: usize,
    pub kind: SyncKind,
    pub state: u64,
    pub signals: u64,
    pub resets: u64,
    pub acquisitions: u64,
    pub waiter: Option<u64>,
}

struct Request {
    handles: Vec<u64>,
    all: bool,
    ticket: u64,
    result: Option<WaitPoll>,
}

#[derive(Default)]
struct Thread {
    id: u64,
    owner: Option<u32>,
    created: bool,
}

struct WordWait {
    key: u64,
    tid: u64,
    id: u64,
    ticket: u64,
    exclusive: bool,
}

#[derive(Default)]
pub struct NtSyncEngine {
    process: EngineProcess,
    named: BTreeMap<u64, Option<NamedHandle>>,
    threads: BTreeMap<u64, Thread>,
    thread_handles: BTreeMap<u64, u64>,
    files: BTreeMap<u64, FileState>,
    file_handles: BTreeMap<u64, u64>,
    requests: BTreeMap<u64, Request>,
    words: BTreeMap<(u32, u64), Vec<WordWait>>,
    writers: BTreeMap<u64, u64>,
}

impl Drop for NtSyncEngine {
    fn drop(&mut self) {
        for t in self.threads.values().filter(|t| t.created) {
            wps_thread_exit(t.id, 0);
        }
    }
}

fn checked(r: WpsResult) -> Result<u64, NtError> {
    match r.error {
        0 => Ok(r.value),
        87 => Err(NtError::InvalidParameter),
        288 => Err(NtError::NotOwner),
        298 | 8 => Err(NtError::LimitExceeded),
        _ => Err(NtError::InvalidHandle),
    }
}
impl NtSyncEngine {
    pub fn new() -> Self {
        Self::default()
    }
    fn pid(&self) -> u32 {
        self.process.pid()
    }
    fn thread(&mut self, tid: u64) -> u64 {
        self.threads.entry(tid).or_insert_with(|| Thread { id: unique_id(), ..Default::default() }).id
    }
    pub fn can_register_wait(&mut self, h: u64, event_only: bool) -> bool {
        let r = wps_handle_info(self.pid(), h, 0);
        r.error == 0
            && h < u64::MAX - 1
            && r.extra as u32 & SYNCHRONIZE != 0
            && match r.extra >> 32 {
                1 => true,
                3 | 4 => !event_only,
                _ => false,
            }
    }
    pub fn duplicate_handle(&mut self, h: u64) -> Option<u64> {
        if h >= u64::MAX - 1 {
            return None;
        }
        let alias = checked(wps_duplicate(self.pid(), h, self.pid(), 0, 0, false, 2)).ok()?;
        if let Some(owner) = self.named.get(&h) {
            let owner = owner.as_ref().map(|n| NamedHandle { pid: n.pid, ..Default::default() });
            self.named.insert(alias, owner);
        }
        if let Some(&tid) = self.thread_handles.get(&h) {
            self.thread_handles.insert(alias, tid);
        }
        if let Some(&id) = self.file_handles.get(&h) {
            self.file_handles.insert(alias, id);
        }
        Some(alias)
    }
    pub fn close_handle(&mut self, h: u64) -> bool {
        if wps_close(self.pid(), h).error != 0 {
            return false;
        }
        self.named.remove(&h);
        self.thread_handles.remove(&h);
        if let Some(id) = self.file_handles.remove(&h)
            && !self.file_handles.values().any(|&v| v == id)
        {
            self.files.remove(&id);
        }
        true
    }
    pub fn assign_named_owner(&mut self, h: u64, pid: u32) {
        if let Some(owner) = self.named.get_mut(&h) {
            *owner = Some(NamedHandle { pid, ..Default::default() });
        }
    }
    pub fn named_activity(&self) -> impl Iterator<Item = NamedActivity> + '_ {
        self.named.iter().filter_map(|(&handle, owner)| {
            let owner = owner.as_ref()?;
            let info = wps_handle_info(self.pid(), handle, 0);
            let r = wps_sync_state(self.pid(), handle);
            let (kind, state) = match info.extra >> 32 {
                1 => (SyncKind::Event, r.value),
                2 => (
                    SyncKind::Mutex,
                    self.threads.iter().find(|(_, t)| t.id == r.extra).map_or(0, |(&tid, _)| tid),
                ),
                3 => (SyncKind::Semaphore, r.value),
                _ => return None,
            };
            let waiter = self
                .requests
                .iter()
                .filter(|(_, req)| {
                    req.ticket != 0
                        && req.result.is_none()
                        && req.handles.iter().any(|&h| wps_handle_info(self.pid(), h, 0).value == info.value)
                })
                .min_by_key(|(_, r)| r.ticket)
                .map(|(&tid, _)| tid);
            Some(NamedActivity {
                pid: owner.pid,
                handle,
                object: info.value as usize,
                kind,
                state,
                signals: owner.signals,
                resets: owner.resets,
                acquisitions: owner.acquisitions,
                waiter,
            })
        })
    }
    pub fn release_named_handles(&mut self, pid: u32) {
        let handles: Vec<_> =
            self.named.iter().filter_map(|(&h, o)| o.as_ref().filter(|o| o.pid == pid).map(|_| h)).collect();
        for h in handles {
            self.close_handle(h);
        }
    }
    fn create(&mut self, name: Option<&str>, init: SyncInitial, open: bool) -> Result<(u64, bool), u32> {
        let pid = self.process.start()?;
        let key = name.map(|s| alloc::format!("{pid}:{s}")).unwrap_or_default();
        let (kind, tid, initial, max, manual) = match init {
            SyncInitial::Event { manual, signaled } => (1, 0, signaled as u32, 0, manual),
            SyncInitial::Mutex { owner } => (2, owner.map_or(0, |t| self.thread(t)), 0, 0, false),
            SyncInitial::Semaphore { count, max } => (3, 0, count as u32, max as u32, false),
        };
        let r = wps_sync_create(pid, kind, tid, initial, max, manual, GENERIC_ALL, 0, key.as_bytes(), open);
        if !matches!(r.error, 0 | 183) {
            return Err(r.error);
        }
        if name.is_some() {
            self.named.insert(r.value, None);
        }
        Ok((r.value, r.error == 183))
    }
    pub fn open_named(&mut self, name: &str, kind: SyncKind) -> Result<u64, u32> {
        let init = match kind {
            SyncKind::Event => SyncInitial::Event { manual: false, signaled: false },
            SyncKind::Mutex => SyncInitial::Mutex { owner: None },
            SyncKind::Semaphore => SyncInitial::Semaphore { count: 0, max: 1 },
        };
        self.create(Some(name), init, true).map(|r| r.0)
    }
    pub fn create_named(&mut self, name: &str, init: SyncInitial) -> Result<(u64, bool), u32> {
        if name.is_empty() {
            return Err(87);
        }
        self.create(Some(name), init, false)
    }
    pub fn create_event(&mut self, manual_reset: bool, initial_state: bool) -> Option<u64> {
        self.create(None, SyncInitial::Event { manual: manual_reset, signaled: initial_state }, false)
            .ok()
            .map(|r| r.0)
    }
    fn event(&mut self, h: u64, action: u32) -> Result<Vec<u64>, NtError> {
        checked(wps_event(self.pid(), h, action))?;
        if let Some(Some(n)) = self.named.get_mut(&h) {
            if action != 0 {
                n.signals = n.signals.saturating_add(1)
            }
            if action != 1 {
                n.resets = n.resets.saturating_add(1)
            }
        }
        Ok(self.grants())
    }
    pub fn set_event(&mut self, h: u64) -> Result<Vec<u64>, NtError> {
        self.event(h, 1)
    }
    pub fn reset_event(&mut self, h: u64) -> Result<(), NtError> {
        self.event(h, 0).map(|_| ())
    }
    pub fn pulse_event(&mut self, h: u64) -> Result<Vec<u64>, NtError> {
        self.event(h, 2)
    }
    pub fn create_mutex(&mut self, owner: Option<u64>) -> Option<u64> {
        self.create(None, SyncInitial::Mutex { owner }, false).ok().map(|r| r.0)
    }
    pub fn release_mutex(&mut self, h: u64, tid: u64) -> Result<Vec<u64>, NtError> {
        let id = self.thread(tid);
        checked(wps_release_mutex(self.pid(), h, id))?;
        Ok(self.grants())
    }
    pub fn create_semaphore(&mut self, initial_count: i32, max_count: i32) -> Result<u64, NtError> {
        self.create(None, SyncInitial::Semaphore { count: initial_count, max: max_count }, false)
            .map(|r| r.0)
            .map_err(|e| if e == 87 { NtError::InvalidParameter } else { NtError::LimitExceeded })
    }
    pub fn release_semaphore(&mut self, h: u64, n: i32) -> Result<(i32, Vec<u64>), NtError> {
        let prev = checked(wps_release_semaphore(self.pid(), h, n as u32))?;
        Ok((prev as i32, self.grants()))
    }
    pub fn live_thread_count(&self, pid: u32) -> u32 {
        self.threads.values().filter(|t| t.owner == Some(pid)).count() as u32
    }
    pub fn register_thread(&mut self, pid: u32, tid: u64) {
        self.thread(tid);
        self.threads.get_mut(&tid).unwrap().owner = Some(pid);
    }
    fn ensure_thread(&mut self, tid: u64) -> Result<Option<u64>, u32> {
        let pid = self.process.start()?;
        let id = self.thread(tid);
        let t = self.threads.get_mut(&tid).unwrap();
        if t.created {
            return Ok(None);
        }
        let r = wps_thread_create(pid, pid, id, 0, false);
        if r.error != 0 {
            return Err(r.error);
        }
        t.created = true;
        Ok(Some(r.value))
    }
    pub fn create_thread_object(&mut self, tid: u64) -> Option<u64> {
        let h = match self.ensure_thread(tid).ok()? {
            Some(h) => h,
            None => checked(wps_duplicate(
                self.pid(),
                u64::MAX - 1,
                self.pid(),
                self.threads[&tid].id,
                0,
                false,
                2,
            ))
            .ok()?,
        };
        self.thread_handles.insert(h, tid);
        Some(h)
    }
    pub fn open_thread(&mut self, pid: u32, tid: u64, access: u32) -> Result<u64, u32> {
        let owner = self.threads.get(&tid).and_then(|t| t.owner).ok_or(87u32)?;
        if owner != pid || access & !(THREAD_QUERY | SYNCHRONIZE) != 0 {
            return Err(5);
        }
        if let Some(h) = self.ensure_thread(tid)? {
            wps_close(self.pid(), h);
        }
        let r = wps_open_thread(self.pid(), self.threads[&tid].id, access, false);
        if r.error != 0 {
            return Err(r.error);
        }
        self.thread_handles.insert(r.value, tid);
        Ok(r.value)
    }
    pub fn complete_thread(&mut self, tid: u64, code: u32) -> Vec<u64> {
        self.unregister_waiter(&[], tid);
        self.requests.remove(&tid);
        if let Ok(Some(h)) = self.ensure_thread(tid) {
            wps_close(self.pid(), h);
        }
        if let Some(t) = self.threads.remove(&tid) {
            wps_thread_exit(t.id, code);
        }
        self.grants()
    }
    pub fn get_thread_exit_code(&self, h: u64) -> Result<u32, NtError> {
        self.thread_handles.get(&h).ok_or(NtError::InvalidHandle)?;
        checked(wps_exit_code(self.pid(), h, 0)).map(|v| v as u32)
    }
    pub fn get_thread_id(&self, h: u64) -> Result<u64, NtError> {
        self.get_thread_exit_code(h)?;
        Ok(self.thread_handles[&h])
    }
    pub fn open_file(&mut self, path: String, readable: bool, writable: bool, size: u64) -> Option<u64> {
        self.file(path, readable, writable, size, false)
    }
    pub fn open_ram_file(&mut self, path: String, readable: bool, writable: bool) -> Option<u64> {
        self.file(path, readable, writable, 0, true)
    }
    fn file(&mut self, path: String, readable: bool, writable: bool, size: u64, ram: bool) -> Option<u64> {
        let pid = self.process.start().ok()?;
        let r = wps_file_open(pid, path.as_bytes(), size, FILE_READ_DATA | FILE_WRITE_DATA, 0, ram);
        if r.error != 0 {
            return None;
        }
        self.file_handles.insert(r.value, r.extra);
        self.files.insert(
            r.extra,
            FileState {
                pid,
                handle: r.value,
                path,
                offset: 0,
                readable,
                writable,
                size,
                delete_on_close: ram,
                ram_data: ram.then(Vec::new),
                dirty_extents: BTreeMap::new(),
                dirty_bytes: 0,
            },
        );
        Some(r.value)
    }
    pub fn file_mut(&mut self, h: u64) -> Option<&mut FileState> {
        let f = self.files.get_mut(self.file_handles.get(&h)?)?;
        f.handle = h;
        Some(f)
    }
    pub fn dirty_file_handles(&self) -> Vec<u64> {
        self.dirty(None)
    }
    pub fn dirty_file_handles_for_path(&self, path: &str) -> Vec<u64> {
        self.dirty(Some(path))
    }
    fn dirty(&self, path: Option<&str>) -> Vec<u64> {
        self.file_handles
            .iter()
            .filter_map(|(&h, id)| {
                let f = &self.files[id];
                (f.is_dirty() && path.is_none_or(|p| f.path == p)).then_some(h)
            })
            .collect()
    }

    fn result(&mut self, r: WpsResult, handles: &[u64], all: bool) -> WaitPoll {
        if r.error != 0 {
            return WaitPoll::Invalid;
        }
        if r.value == WAIT_TIMEOUT as u64 {
            return WaitPoll::Pending;
        }
        for (i, h) in handles.iter().enumerate() {
            if (all || i == r.value as usize & 63)
                && let Some(Some(n)) = self.named.get_mut(h)
            {
                n.acquisitions = n.acquisitions.saturating_add(1);
            }
        }
        WaitPoll::Ready(r.value as u32)
    }
    pub fn probe_wait_one(&mut self, handle: u64, tid: u64) -> WaitPoll {
        self.probe_wait_multiple(&[handle], false, tid)
    }
    pub fn probe_wait_multiple(&mut self, handles: &[u64], all: bool, tid: u64) -> WaitPoll {
        if let Some(req) = self.requests.get(&tid)
            && req.result.is_some()
        {
            let req = self.requests.remove(&tid).unwrap();
            if req.all == all && req.handles == handles {
                return req.result.unwrap();
            }
        }
        let id = self.thread(tid);
        let r = wps_wait(self.pid(), id, handles, all, 0, 0);
        if r.error == 170 {
            return WaitPoll::Pending;
        }
        self.result(r, handles, all)
    }
    pub fn try_wait_single(&mut self, h: u64, tid: u64) -> WaitPoll {
        self.try_wait_multiple(&[h], false, tid)
    }
    pub fn try_wait_multiple(&mut self, handles: &[u64], all: bool, tid: u64) -> WaitPoll {
        self.unregister_waiter(handles, tid);
        let result = self.probe_wait_multiple(handles, all, tid);
        if result == WaitPoll::Pending {
            self.requests.insert(tid, Request { handles: handles.to_vec(), all, ticket: 0, result: None });
        }
        result
    }
    pub fn register_waiter(&mut self, handles: &[u64], tid: u64) {
        let all = if let Some(req) = self.requests.get(&tid)
            && req.handles == handles
        {
            if req.ticket != 0 || req.result.is_some() {
                return;
            }
            req.all
        } else {
            false
        };
        self.unregister_waiter(handles, tid);
        let id = self.thread(tid);
        let r = wps_wait(self.pid(), id, handles, all, INFINITE, 0);
        let result = self.result(r, handles, all);
        self.requests.insert(
            tid,
            Request {
                handles: handles.to_vec(),
                all,
                ticket: r.extra,
                result: (result != WaitPoll::Pending).then_some(result),
            },
        );
    }
    pub fn unregister_waiter(&mut self, _handles: &[u64], tid: u64) {
        if self.requests.get(&tid).is_some_and(|r| r.result.is_none()) {
            let req = self.requests.remove(&tid).unwrap();
            if req.ticket != 0 {
                wps_finish_wait(self.pid(), self.threads[&tid].id, req.ticket, 0, true);
            }
        }
    }
    fn grants(&mut self) -> Vec<u64> {
        let mut ready = Vec::new();
        for (&tid, req) in &self.requests {
            if req.ticket == 0 || req.result.is_some() {
                continue;
            }
            let r = wps_finish_wait(self.pid(), self.threads[&tid].id, req.ticket, 0, false);
            if r.value != WAIT_TIMEOUT as u64 {
                ready.push((req.ticket, tid, r));
            }
        }
        ready.sort_unstable_by_key(|v| v.0);
        ready
            .into_iter()
            .map(|(_, tid, r)| {
                let mut req = self.requests.remove(&tid).unwrap();
                req.result = Some(self.result(r, &req.handles, req.all));
                self.requests.insert(tid, req);
                tid
            })
            .collect()
    }
    pub fn srw_try_acquire_exclusive(&mut self, va: u64, tid: u64) -> bool {
        let Ok(pid) = self.process.start() else { return false };
        let id = self.thread(tid);
        if wps_srw_acquire(pid, id, va, true, false, false).value != 1 {
            return false;
        }
        self.writers.insert(va, id);
        true
    }
    pub fn srw_try_acquire_shared(&mut self, va: u64) -> bool {
        self.process.start().is_ok_and(|pid| wps_srw_acquire(pid, 1, va, false, false, false).value == 1)
    }
    pub fn srw_release_exclusive(&mut self, va: u64) -> Vec<u64> {
        let Some(id) = self.writers.remove(&va) else { return Vec::new() };
        if wps_srw_release(self.pid(), id, va, true).error != 0 {
            return Vec::new();
        }
        self.srw_wake_waiters(va)
    }
    pub fn srw_release_shared(&mut self, va: u64) -> Vec<u64> {
        let pid = self.pid();
        if wps_srw_release(pid, 1, va, false).error != 0 || !self.srw_has_waiters(va) {
            return Vec::new();
        }
        if wps_srw_acquire(pid, 1, va, true, false, false).value != 1 {
            return Vec::new();
        }
        wps_srw_release(pid, 1, va, true);
        self.srw_wake_waiters(va)
    }

    // The guest can own the lock word itself. Registration must never acquire it.
    fn enqueue(&mut self, kind: u32, va: u64, tid: u64, exclusive: bool) {
        let Ok(pid) = self.process.start() else { return };
        let q = self.words.entry((kind, va)).or_default();
        if q.iter().any(|w| w.tid == tid) {
            return;
        }
        let id = unique_id();
        let key = q.first().map_or(id, |w| w.key);
        let r = wps_address_wait(pid, id, key, 1, 0, 0, INFINITE, 0);
        if r.extra != 0 {
            q.push(WordWait { tid, id, key, ticket: r.extra, exclusive });
        }
    }
    fn dequeue(&mut self, kind: u32, va: u64, tid: u64) {
        let pid = self.pid();
        let Some(q) = self.words.get_mut(&(kind, va)) else { return };
        if let Some(i) = q.iter().position(|w| w.tid == tid) {
            let w = q.remove(i);
            wps_finish_wait(pid, w.id, w.ticket, 0, true);
        }
        if q.is_empty() {
            self.words.remove(&(kind, va));
        }
    }
    fn wake(&mut self, kind: u32, va: u64, all: bool) -> Vec<u64> {
        let pid = self.pid();
        let Some(q) = self.words.get_mut(&(kind, va)) else { return Vec::new() };
        let Some(first) = q.first() else { return Vec::new() };
        let n = if kind == 1 {
            q.iter().take_while(|w| !w.exclusive).count().max(1)
        } else if all {
            q.len()
        } else {
            1
        };
        if n == q.len() {
            wps_wake(pid, 3, first.key, true);
        } else {
            for _ in 0..n {
                wps_wake(pid, 3, first.key, false);
            }
        }
        let ready = q
            .drain(..n)
            .filter_map(|w| (wps_finish_wait(pid, w.id, w.ticket, 0, false).value == 1).then_some(w.tid))
            .collect();
        if q.is_empty() {
            self.words.remove(&(kind, va));
        }
        ready
    }
    pub fn srw_register_waiter(&mut self, va: u64, tid: u64, exclusive: bool) {
        self.enqueue(1, va, tid, exclusive)
    }
    pub fn srw_unregister_waiter(&mut self, va: u64, tid: u64) {
        self.dequeue(1, va, tid)
    }
    pub fn srw_has_waiters(&self, va: u64) -> bool {
        self.words.get(&(1, va)).is_some_and(|q| !q.is_empty())
    }
    pub fn srw_wake_waiters(&mut self, va: u64) -> Vec<u64> {
        self.wake(1, va, false)
    }
    pub fn cv_register_waiter(&mut self, va: u64, tid: u64) {
        self.enqueue(2, va, tid, false)
    }
    pub fn cv_unregister_waiter(&mut self, va: u64, tid: u64) {
        self.dequeue(2, va, tid)
    }
    pub fn cv_wake_one(&mut self, va: u64) -> Vec<u64> {
        self.wake(2, va, false)
    }
    pub fn cv_wake_all(&mut self, va: u64) -> Vec<u64> {
        self.wake(2, va, true)
    }
    pub fn addr_register_waiter(&mut self, va: u64, tid: u64) {
        self.enqueue(3, va, tid, false)
    }
    pub fn addr_unregister_waiter(&mut self, va: u64, tid: u64) {
        self.dequeue(3, va, tid)
    }
    pub fn addr_wake_single(&mut self, va: u64) -> Vec<u64> {
        self.wake(3, va, false)
    }
    pub fn addr_wake_all(&mut self, va: u64) -> Vec<u64> {
        self.wake(3, va, true)
    }
}

pub const FILE_READ_DATA: u32 = 0x0000_0001;
pub const FILE_WRITE_DATA: u32 = 0x0000_0002;
pub const FILE_APPEND_DATA: u32 = 0x0000_0004;
pub const FILE_GENERIC_READ: u32 = 0x0012_0089;
pub const FILE_GENERIC_WRITE: u32 = 0x0012_0116;
pub const MAXIMUM_ALLOWED: u32 = 0x0200_0000;
pub const GENERIC_ALL: u32 = 0x1000_0000;
pub const GENERIC_WRITE: u32 = 0x4000_0000;
pub const GENERIC_READ: u32 = 0x8000_0000;

/// Concrete rights on one file handle. Duplicates share the file offset but
/// can independently shed rights. Zero requests metadata access only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileGrant(u32);

impl FileGrant {
    pub fn open(requested: u32) -> Self {
        let mut rights = requested & !(0xf000_0000 | MAXIMUM_ALLOWED);
        if requested & GENERIC_ALL != 0 {
            rights |= 0x001f_01ff;
        }
        if requested & 0x2000_0000 != 0 {
            rights |= 0x0012_00a0;
        }
        if requested & GENERIC_WRITE != 0 {
            rights |= FILE_GENERIC_WRITE;
        }
        // The current backend offers read access for MAXIMUM_ALLOWED.
        if requested & (GENERIC_READ | MAXIMUM_ALLOWED) != 0 {
            rights |= FILE_GENERIC_READ;
        }
        Self(rights)
    }

    pub fn duplicate(self, requested: u32, same: bool) -> Option<Self> {
        if same {
            return Some(self);
        }
        let mut grant = Self::open(requested & !MAXIMUM_ALLOWED);
        if requested & MAXIMUM_ALLOWED != 0 {
            grant.0 |= self.0;
        }
        (grant.0 & !self.0 == 0).then_some(grant)
    }

    pub fn access(self) -> u32 {
        self.0
    }

    pub fn readable(self) -> bool {
        self.0 & FILE_READ_DATA != 0
    }

    pub fn writable(self) -> bool {
        self.0 & (FILE_WRITE_DATA | FILE_APPEND_DATA) != 0
    }

    pub fn append_only(self) -> bool {
        self.0 & (FILE_WRITE_DATA | FILE_APPEND_DATA) == FILE_APPEND_DATA
    }
}

pub fn decode_file_access(access_mask: u32) -> (bool, bool) {
    let grant = FileGrant::open(access_mask);
    (grant.readable(), grant.writable())
}

/// Decodes `SetFilePointer(lDistanceToMove, lpDistanceToMoveHigh)` into a signed 64-bit delta.
///
/// When `dist_hi` is `None` (`lpDistanceToMoveHigh == NULL`), Win32 treats `dist_lo`
/// as a signed 32-bit offset so negative backward seeks (`FILE_CURRENT`/`FILE_END`) work.
pub fn decode_set_file_pointer_distance(dist_lo: i32, dist_hi: Option<i32>) -> i64 {
    match dist_hi {
        None => i64::from(dist_lo),
        Some(hi) => (i64::from(hi) << 32) | i64::from(dist_lo as u32),
    }
}

#[cfg(test)]
mod write_buffer_tests {
    use super::NtSyncEngine;
    use alloc::string::String;

    #[test]
    fn independent_threads_and_waits_retire_with_their_owner() {
        use super::{SyncInitial, WaitPoll, wps_process_state};
        let init = SyncInitial::Event { manual: false, signaled: false };
        let mut live = NtSyncEngine::new();
        let (h, existing) = live.create_named("ready", init).unwrap();
        assert!(!existing);
        live.register_waiter(&[h], 7);
        for _ in 0..32 {
            let mut engine = NtSyncEngine::new();
            let (event, existing) = engine.create_named("ready", init).unwrap();
            assert!(!existing);
            engine.create_thread_object(7).unwrap();
            engine.register_waiter(&[event], 7);
            engine.addr_register_waiter(32, 8);
            let pid = engine.pid();
            drop(engine);
            assert_eq!(wps_process_state(pid).error, 6);
        }
        assert_eq!(live.set_event(h).unwrap(), [7]);
        assert_eq!(live.try_wait_single(h, 7), WaitPoll::Ready(0));
    }
    #[test]
    fn closing_a_file_alias_preserves_dirty_runs() {
        let mut engine = NtSyncEngine::new();
        let h = engine.open_file(String::from("cache"), false, true, 0).unwrap();
        let alias = engine.duplicate_handle(h).unwrap();
        engine.file_mut(h).unwrap().stage_write(4, b"abc");
        assert!(engine.close_handle(h));
        let f = engine.file_mut(alias).unwrap();
        f.stage_write(5, b"z");
        assert_eq!(f.take_dirty_runs(), [(4, b"azc".to_vec())]);
        assert!(!f.read_cached(4, &mut [0]));
    }
    #[test]
    fn dirty_file_handle_queries_track_buffered_writes_per_path() {
        let mut engine = NtSyncEngine::new();
        let h1 = engine.open_file(String::from("/cache/a.bin"), true, true, 0).unwrap();
        let h2 = engine.open_file(String::from("/cache/b.bin"), true, true, 0).unwrap();
        assert!(engine.dirty_file_handles().is_empty());

        let f1 = engine.file_mut(h1).unwrap();
        f1.stage_write(64, b"hello");
        assert_eq!(engine.dirty_file_handles(), alloc::vec![h1]);
        assert_eq!(engine.dirty_file_handles_for_path("/cache/a.bin"), alloc::vec![h1]);
        assert!(engine.dirty_file_handles_for_path("/cache/b.bin").is_empty());

        engine.file_mut(h2).unwrap().stage_write(0, b"world");
        assert_eq!(engine.dirty_file_handles().len(), 2);
        assert_eq!(engine.dirty_file_handles_for_path("/cache/b.bin"), alloc::vec![h2]);

        let _ = engine.file_mut(h1).unwrap().take_dirty_runs();
        assert_eq!(engine.dirty_file_handles(), alloc::vec![h2]);
    }

    #[test]
    fn write_extent_coalescer_merges_adjacent_and_overlapping_writes_and_serves_reads() {
        let mut engine = NtSyncEngine::new();
        let h = engine.open_file(String::from("/tmp/db.sqlite"), true, true, 0).unwrap();
        let f = engine.file_mut(h).unwrap();
        // Out-of-order writes that later bridge into a single contiguous run.
        f.stage_write(8, b"IJKL");
        f.stage_write(0, b"ABCD");
        assert_eq!(f.dirty_extents.len(), 2);
        assert_eq!(f.dirty_bytes, 8);
        // Bridge [4..8) and overwrite [2..4) and [8..9).
        f.stage_write(2, b"xxEFGHyy");
        assert_eq!(f.dirty_extents.len(), 1);
        assert_eq!(f.dirty_bytes, 12);
        let mut read_buf = [0u8; 6];
        assert!(f.read_cached(2, &mut read_buf));
        assert_eq!(&read_buf, b"xxEFGH");
        assert!(!f.read_cached(10, &mut read_buf));
        // Pure append fast path.
        f.stage_write(12, b"MNOP");
        assert_eq!(f.dirty_bytes, 16);
        let runs = f.take_dirty_runs();
        assert_eq!(runs, alloc::vec![(0, b"ABxxEFGHyyKLMNOP".to_vec())]);
        assert!(!f.is_dirty());
        assert_eq!(f.dirty_bytes, 0);
    }

    #[test]
    fn uncontended_sync_fast_paths_signal_and_acquire_without_waiters() {
        let mut engine = NtSyncEngine::new();
        let ev = engine.create_event(false, false).unwrap();
        assert_eq!(engine.probe_wait_one(ev, 1000), super::WaitPoll::Pending);
        assert!(engine.set_event(ev).unwrap().is_empty());
        assert_eq!(engine.probe_wait_one(ev, 1000), super::WaitPoll::Ready(0));
        assert_eq!(engine.probe_wait_one(ev, 1000), super::WaitPoll::Pending);

        let sem = engine.create_semaphore(0, 2).unwrap();
        assert_eq!(engine.release_semaphore(sem, 2).unwrap(), (0, alloc::vec![]));
        assert_eq!(engine.probe_wait_one(sem, 1000), super::WaitPoll::Ready(0));
        assert_eq!(engine.probe_wait_one(sem, 1000), super::WaitPoll::Ready(0));
        assert_eq!(engine.probe_wait_one(sem, 1000), super::WaitPoll::Pending);

        let mtx = engine.create_mutex(Some(1000)).unwrap();
        assert!(engine.release_mutex(mtx, 1000).unwrap().is_empty());
        assert_eq!(engine.probe_wait_one(mtx, 1001), super::WaitPoll::Ready(0));
    }

    #[test]
    fn decode_file_access_handles_specific_and_generic_masks() {
        use super::*;
        assert_eq!(decode_file_access(0), (false, false));
        let rw = FileGrant::open(GENERIC_READ | GENERIC_WRITE);
        let ro = rw.duplicate(GENERIC_READ, false).unwrap();
        assert_eq!(ro.access(), FILE_GENERIC_READ);
        assert_eq!(ro.duplicate(GENERIC_ALL, true), Some(ro));
        assert_eq!(ro.duplicate(FILE_APPEND_DATA, false), None);
        assert_eq!(ro.duplicate(MAXIMUM_ALLOWED, false), Some(ro));
        assert_eq!(ro.duplicate(0, false).unwrap().access(), 0);
        assert!(rw.duplicate(FILE_APPEND_DATA, false).unwrap().append_only());
        assert_eq!(decode_file_access(GENERIC_READ), (true, false));
        assert_eq!(decode_file_access(GENERIC_WRITE), (false, true));
        assert_eq!(decode_file_access(GENERIC_ALL), (true, true));
        assert_eq!(decode_file_access(FILE_READ_DATA), (true, false));
        assert_eq!(decode_file_access(FILE_GENERIC_READ), (true, false));
        assert_eq!(decode_file_access(MAXIMUM_ALLOWED), (true, false));
        assert_eq!(decode_file_access(FILE_WRITE_DATA), (false, true));
        assert_eq!(decode_file_access(FILE_APPEND_DATA), (false, true));
        assert_eq!(decode_file_access(FILE_GENERIC_WRITE), (false, true));
        assert_eq!(decode_file_access(FILE_GENERIC_READ | FILE_GENERIC_WRITE), (true, true));
    }

    #[test]
    fn decode_set_file_pointer_distance_sign_extends_without_high_word() {
        use super::decode_set_file_pointer_distance;
        assert_eq!(decode_set_file_pointer_distance(-16, None), -16);
        assert_eq!(decode_set_file_pointer_distance(-1, None), -1);
        assert_eq!(decode_set_file_pointer_distance(128, None), 128);
        assert_eq!(decode_set_file_pointer_distance(-1, Some(0)), 0x0000_0000_FFFF_FFFF);
        assert_eq!(decode_set_file_pointer_distance(-16, Some(-1)), -16);
        assert_eq!(decode_set_file_pointer_distance(0x1000, Some(1)), (1i64 << 32) | 0x1000);
    }

    #[test]
    fn ram_backed_temp_file_supports_random_read_write_and_truncate() {
        let mut engine = NtSyncEngine::new();
        let h = engine.open_ram_file(String::from("/tmp/etilqs_1.tmp"), true, true).unwrap();
        let f = engine.file_mut(h).unwrap();
        assert!(f.is_ram_backed());
        assert!(!f.is_dirty());
        assert!(f.delete_on_close);
        assert_eq!(f.ram_write(4, b"WORLD"), Some(5));
        assert_eq!(f.size, 9);
        assert_eq!(f.ram_write(0, b"HELO"), Some(4));
        let mut buf = [0u8; 16];
        assert_eq!(f.ram_read(0, &mut buf), Some(9));
        assert_eq!(&buf[..9], b"HELOWORLD");
        assert!(f.ram_truncate(4));
        assert_eq!(f.size, 4);
        assert_eq!(f.ram_read(0, &mut buf), Some(4));
        assert_eq!(&buf[..4], b"HELO");
        assert!(f.ram_truncate(8));
        assert_eq!(f.ram_read(4, &mut buf[..4]), Some(4));
        assert_eq!(&buf[..4], &[0, 0, 0, 0]);
        assert!(engine.dirty_file_handles().is_empty());
    }
}

#[test]
fn named_objects_survive_creator_close_and_handle_reuse_until_last_alias_closes() {
    let mut nt = NtSyncEngine::new();
    let (a, exists) =
        nt.create_named("Ready", SyncInitial::Event { manual: false, signaled: false }).unwrap();
    assert!(!exists);
    let b = nt.open_named("Ready", SyncKind::Event).unwrap();
    assert_ne!(a, b);
    assert!(nt.close_handle(a));
    let reused = nt.create_mutex(None).unwrap();
    assert_eq!(a, reused);
    let (c, exists) = nt.create_named("Ready", SyncInitial::Event { manual: true, signaled: true }).unwrap();
    assert!(exists);
    assert_eq!(nt.try_wait_single(c, 1), WaitPoll::Pending);
    nt.set_event(b).unwrap();
    assert_eq!(nt.try_wait_single(c, 1), WaitPoll::Ready(WAIT_OBJECT_0));
    assert_eq!(nt.try_wait_single(b, 2), WaitPoll::Pending);
    assert_eq!(nt.open_named("ready", SyncKind::Event), Err(2));
    assert_eq!(nt.open_named("Ready", SyncKind::Mutex), Err(6));
    let duplicate = nt.duplicate_handle(c).unwrap();
    assert!(nt.close_handle(b) && nt.close_handle(c));
    assert_eq!(nt.create_named("Ready", SyncInitial::Mutex { owner: None }), Err(6));
    assert!(nt.close_handle(duplicate));
    assert_eq!(nt.open_named("Ready", SyncKind::Event), Err(2));
    let (mutex, exists) = nt.create_named("Ready", SyncInitial::Mutex { owner: Some(1) }).unwrap();
    assert!(!exists);
    let other = nt.open_named("Ready", SyncKind::Mutex).unwrap();
    assert_eq!(nt.try_wait_single(other, 2), WaitPoll::Pending);
    nt.release_mutex(mutex, 1).unwrap();
    assert_eq!(nt.try_wait_single(other, 2), WaitPoll::Ready(WAIT_OBJECT_0));
    let (semaphore, _) = nt.create_named("Work", SyncInitial::Semaphore { count: 0, max: 1 }).unwrap();
    let peer = nt.open_named("Work", SyncKind::Semaphore).unwrap();
    nt.release_semaphore(semaphore, 1).unwrap();
    assert_eq!(nt.try_wait_single(peer, 3), WaitPoll::Ready(WAIT_OBJECT_0));
}

#[test]
fn process_exit_releases_its_own_named_handles_including_duplicates() {
    let mut nt = NtSyncEngine::new();
    let (a, _) = nt.create_named("Ready", SyncInitial::Event { manual: true, signaled: false }).unwrap();
    nt.assign_named_owner(a, 100);
    let b = nt.open_named("Ready", SyncKind::Event).unwrap();
    nt.assign_named_owner(b, 101);
    let c = nt.duplicate_handle(b).unwrap();
    nt.release_named_handles(101);
    assert!(nt.set_event(a).is_ok());
    assert_eq!(nt.set_event(c), Err(NtError::InvalidHandle));
    nt.release_named_handles(100);
    assert_eq!(nt.open_named("Ready", SyncKind::Event), Err(2));
}

#[test]
fn named_wait_activity_distinguishes_aliases_and_handle_reuse() {
    let mut s = NtSyncEngine::new();
    let (a, _) = s.create_named("event", SyncInitial::Event { manual: false, signaled: false }).unwrap();
    s.assign_named_owner(a, 100);
    let b = s.open_named("event", SyncKind::Event).unwrap();
    s.assign_named_owner(b, 101);
    assert_eq!(s.try_wait_single(b, 42), WaitPoll::Pending);
    s.register_waiter(&[b], 42);
    assert_eq!(s.named_activity().next().unwrap().waiter, Some(42));
    assert_eq!(s.set_event(a).unwrap(), [42]);
    assert_eq!(s.probe_wait_one(b, 42), WaitPoll::Ready(0));
    let snapshot: Vec<_> = s.named_activity().collect();
    assert_eq!(snapshot[0].object, snapshot[1].object);
    assert_eq!((snapshot[0].signals, snapshot[1].acquisitions), (1, 1));
    assert_eq!((snapshot[0].acquisitions, snapshot[1].signals), (0, 0));
    s.release_named_handles(100);
    assert_eq!(s.create_event(true, false), Some(a));
    assert_eq!(s.named_activity().count(), 1);
    assert_eq!(s.named_activity().next().unwrap().pid, 101);
}
