#![forbid(unsafe_code)]

use crate::objects::HandleTable;
use alloc::{collections::BTreeMap, string::String, sync::Arc, vec::Vec};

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
        let data = self.ram_data.as_ref()?;
        let start = usize::try_from(offset).ok()?;
        if start >= data.len() || dst.is_empty() {
            return Some(0);
        }
        let avail = (data.len() - start).min(dst.len());
        dst[..avail].copy_from_slice(&data[start..start + avail]);
        Some(avail)
    }

    pub fn ram_write(&mut self, offset: u64, src: &[u8]) -> Option<usize> {
        let data = self.ram_data.as_mut()?;
        let start = usize::try_from(offset).ok()?;
        let end = start.checked_add(src.len())?;
        if end > data.len() {
            data.resize(end, 0);
        }
        data[start..end].copy_from_slice(src);
        self.size = data.len() as u64;
        Some(src.len())
    }

    pub fn ram_truncate(&mut self, new_size: u64) -> bool {
        let Some(data) = self.ram_data.as_mut() else {
            return false;
        };
        let Ok(len) = usize::try_from(new_size) else {
            return false;
        };
        data.resize(len, 0);
        self.size = new_size;
        true
    }

    pub fn stage_write(&mut self, offset: u64, data: &[u8]) {
        if data.is_empty() {
            return;
        }
        let end = offset.saturating_add(data.len() as u64);
        // Fast path: pure append or in-place overwrite on the immediate predecessor
        // when no successor extent touches or overlaps `end`.
        let next_start = self
            .dirty_extents
            .range((offset.saturating_add(1))..)
            .next()
            .map(|(&k, _)| k);
        if next_start.is_none_or(|ns| ns > end) {
            if let Some((&prev_start, prev_buf)) = self.dirty_extents.range_mut(..=offset).next_back() {
                let prev_end = prev_start.saturating_add(prev_buf.len() as u64);
                if prev_end == offset {
                    prev_buf.extend_from_slice(data);
                    self.dirty_bytes = self.dirty_bytes.saturating_add(data.len());
                    return;
                }
                if end <= prev_end {
                    let rel = (offset - prev_start) as usize;
                    prev_buf[rel..rel + data.len()].copy_from_slice(data);
                    return;
                }
            }
        }
        // General merge path: coalesce all overlapping/adjacent dirty extents into one contiguous run.
        let mut keys = Vec::new();
        if let Some((&prev_start, prev_buf)) = self.dirty_extents.range(..=offset).next_back() {
            if prev_start.saturating_add(prev_buf.len() as u64) >= offset {
                keys.push(prev_start);
            }
        }
        for (&k, _) in self.dirty_extents.range((offset.saturating_add(1))..=end) {
            keys.push(k);
        }
        if keys.is_empty() {
            self.dirty_extents.insert(offset, data.to_vec());
            self.dirty_bytes = self.dirty_bytes.saturating_add(data.len());
            return;
        }
        let mut merged_start = offset;
        let mut merged_end = end;
        let mut removed = Vec::with_capacity(keys.len());
        let mut removed_bytes = 0usize;
        for k in keys {
            if let Some(buf) = self.dirty_extents.remove(&k) {
                merged_start = merged_start.min(k);
                merged_end = merged_end.max(k.saturating_add(buf.len() as u64));
                removed_bytes = removed_bytes.saturating_add(buf.len());
                removed.push((k, buf));
            }
        }
        let merged_len = (merged_end - merged_start) as usize;
        let mut merged = alloc::vec![0u8; merged_len];
        for (k, buf) in removed {
            let rel = (k - merged_start) as usize;
            merged[rel..rel + buf.len()].copy_from_slice(&buf);
        }
        let rel = (offset - merged_start) as usize;
        merged[rel..rel + data.len()].copy_from_slice(data);
        self.dirty_bytes = self
            .dirty_bytes
            .saturating_sub(removed_bytes)
            .saturating_add(merged_len);
        self.dirty_extents.insert(merged_start, merged);
    }

    pub fn read_cached(&self, offset: u64, dst: &mut [u8]) -> bool {
        if dst.is_empty() {
            return true;
        }
        let Some(end) = offset.checked_add(dst.len() as u64) else {
            return false;
        };
        let Some((&start, buf)) = self.dirty_extents.range(..=offset).next_back() else {
            return false;
        };
        if end > start.saturating_add(buf.len() as u64) {
            return false;
        }
        let rel = (offset - start) as usize;
        dst.copy_from_slice(&buf[rel..rel + dst.len()]);
        true
    }

    pub fn take_dirty_runs(&mut self) -> Vec<(u64, Vec<u8>)> {
        self.dirty_bytes = 0;
        core::mem::take(&mut self.dirty_extents).into_iter().collect()
    }
}
pub enum NtObject {
    Event {
        manual_reset: bool,
        signaled: bool,
    },
    Mutex {
        owner_tid: Option<u64>,
        recursion: u32,
        abandoned: bool,
    },
    Semaphore {
        count: i32,
        max_count: i32,
    },
    Thread {
        tid: u64,
        exited: bool,
        exit_code: u32,
    },
    File(FileState),
}

impl NtObject {
    fn ready(&self, tid: u64) -> bool {
        match self {
            Self::Event { signaled, .. } => *signaled,
            Self::Mutex {
                owner_tid,
                recursion,
                ..
            } => owner_tid.is_none() || (*owner_tid == Some(tid) && *recursion < u32::MAX),
            Self::Semaphore { count, .. } => *count > 0,
            Self::Thread { exited, .. } => *exited,
            Self::File(_) => false,
        }
    }
    fn acquire(&mut self, tid: u64) -> bool {
        match self {
            Self::Event {
                manual_reset: false,
                signaled,
            } => *signaled = false,
            Self::Mutex {
                owner_tid,
                recursion,
                abandoned,
            } => {
                *owner_tid = Some(tid);
                *recursion += 1;
                return core::mem::take(abandoned);
            }
            Self::Semaphore { count, .. } => *count -= 1,
            _ => {}
        }
        false
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SyncKind { Event, Mutex, Semaphore }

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

struct Entry {
    name: Option<Arc<str>>,
    object: NtObject,
    waiters: Vec<u64>,
}
#[derive(Default)]
struct SrwState {
    writer: Option<u64>,
    readers: usize,
    queue: Vec<(u64, bool)>,
}
type Queues = BTreeMap<u64, Vec<u64>>;
fn enqueue(queue: &mut Vec<u64>, tid: u64) {
    if !queue.contains(&tid) {
        queue.push(tid);
    }
}
fn dequeue(queues: &mut Queues, va: u64, tid: u64) {
    if let Some(q) = queues.get_mut(&va) {
        q.retain(|t| *t != tid);
        if q.is_empty() {
            queues.remove(&va);
        }
    }
}
fn wake_one(queues: &mut Queues, va: u64) -> Vec<u64> {
    let Some(q) = queues.get_mut(&va) else {
        return Vec::new();
    };
    let wake = q.drain(..1).collect();
    if q.is_empty() {
        queues.remove(&va);
    }
    wake
}
struct Request {
    handles: Vec<u64>,
    all: bool,
}
#[derive(Default)]
pub struct NtSyncEngine {
    table: HandleTable<Entry>,
    names: BTreeMap<Arc<str>, (SyncKind, usize)>,
    named_owners: BTreeMap<u64, NamedHandle>,
    // Closing the creator's handle does not end a thread. The optional
    // object index exists only while at least one handle is open.
    live_threads: BTreeMap<u64, (u32, Option<usize>)>,
    thread_rights: BTreeMap<u64, u32>,
    requests: BTreeMap<u64, Request>,
    completed: BTreeMap<u64, (Request, u32)>,
    locks: BTreeMap<u64, SrwState>,
    conditions: Queues,
    addresses: Queues,
}
impl NtSyncEngine {
    pub fn new() -> Self {
        Self::default()
    }
    fn insert(&mut self, object: NtObject) -> Option<u64> {
        self.table.insert(Entry {
            name: None,
            object,
            waiters: Vec::new(),
        })
    }
    fn entry(&mut self, h: u64) -> Result<&mut Entry, NtError> {
        self.table.get_mut(h).ok_or(NtError::InvalidHandle)
    }
    /// Validate without acquiring a semaphore or consuming an auto-reset event.
    pub fn can_register_wait(&mut self, h: u64, event_only: bool) -> bool {
        if self.denied(h, SYNCHRONIZE) {
            return false;
        }
        self.entry(h).is_ok_and(|entry| match entry.object {
            NtObject::Event { .. } => true,
            NtObject::Semaphore { .. } | NtObject::Thread { .. } => !event_only,
            NtObject::Mutex { .. } | NtObject::File(_) => false,
        })
    }

    pub fn duplicate_handle(&mut self, h: u64) -> Option<u64> {
        let alias = self.table.duplicate(h)?;
        if let Some(owner) = self.named_owners.get(&h) {
            self.assign_named_owner(alias, owner.pid);
        }
        if let Some(&access) = self.thread_rights.get(&h) {
            self.thread_rights.insert(alias, access);
        }
        Some(alias)
    }
    pub fn close_handle(&mut self, h: u64) -> bool {
        if self.table.id(h).is_none() {
            return false;
        }
        self.named_owners.remove(&h);
        self.thread_rights.remove(&h);
        if let Some(entry) = self.table.remove(h) {
            if let Some(name) = entry.name { self.names.remove(&name); }
            if let NtObject::Thread { tid, exited: false, .. } = entry.object
                && let Some((_, object)) = self.live_threads.get_mut(&tid)
            {
                *object = None;
            }
        }
        true
    }

    pub fn assign_named_owner(&mut self, h: u64, pid: u32) {
        if self.table.get(h).is_some_and(|entry| entry.name.is_some()) {
            self.named_owners.insert(h, NamedHandle { pid, ..Default::default() });
        }
    }

    pub fn named_activity(&self) -> impl Iterator<Item = NamedActivity> + '_ {
        self.named_owners.iter().filter_map(|(&handle, owner)| {
            let entry = self.table.get(handle)?;
            let (kind, state) = match entry.object {
                NtObject::Event { signaled, .. } => (SyncKind::Event, u64::from(signaled)),
                NtObject::Mutex { owner_tid, .. } => (SyncKind::Mutex, owner_tid.unwrap_or(0)),
                NtObject::Semaphore { count, .. } => (SyncKind::Semaphore, count as u64),
                _ => return None,
            };
            Some(NamedActivity {
                pid: owner.pid,
                handle,
                object: self.table.id(handle)?,
                kind,
                state,
                signals: owner.signals,
                resets: owner.resets,
                acquisitions: owner.acquisitions,
                waiter: entry.waiters.first().copied(),
            })
        })
    }

    pub fn release_named_handles(&mut self, pid: u32) {
        let handles: Vec<_> = self.named_owners.iter()
            .filter_map(|(&h, owner)| (owner.pid == pid).then_some(h)).collect();
        for h in handles { self.close_handle(h); }
    }

    /// The name identifies the object, not the first handle ever returned.
    /// Opening it must neither reset its state nor consume the creator's handle.
    pub fn open_named(&mut self, name: &str, kind: SyncKind) -> Result<u64, u32> {
        let &(actual, id) = self.names.get(name).ok_or(2u32)?;
        if actual != kind { return Err(6); }
        self.table.duplicate_object(id).ok_or(8)
    }

    pub fn create_named(&mut self, name: &str, init: SyncInitial) -> Result<(u64, bool), u32> {
        if name.is_empty() { return Err(87); }
        match self.open_named(name, init.kind()) {
            Ok(h) => return Ok((h, true)),
            Err(2) => {}
            Err(code) => return Err(code),
        }
        let h = match init {
            SyncInitial::Event { manual, signaled } => self.create_event(manual, signaled),
            SyncInitial::Mutex { owner } => self.create_mutex(owner),
            SyncInitial::Semaphore { count, max } => {
                if max <= 0 || !(0..=max).contains(&count) { return Err(87); }
                self.create_semaphore(count, max).ok()
            }
        }.ok_or(8u32)?;
        let name = Arc::<str>::from(name);
        let id = self.table.id(h).unwrap();
        self.table.get_mut(h).unwrap().name = Some(name.clone());
        self.names.insert(name, (init.kind(), id));
        Ok((h, false))
    }

    pub fn create_event(&mut self, manual_reset: bool, initial_state: bool) -> Option<u64> {
        self.insert(NtObject::Event {
            manual_reset,
            signaled: initial_state,
        })
    }
    pub fn set_event(&mut self, h: u64) -> Result<Vec<u64>, NtError> {
        let e = self.entry(h)?;
        let NtObject::Event {
            manual_reset,
            signaled,
        } = &mut e.object
        else {
            return Err(NtError::InvalidHandle);
        };
        *signaled = true;
        let limit = if *manual_reset { usize::MAX } else { 1 };
        let candidates = e.waiters.clone();
        if let Some(owner) = self.named_owners.get_mut(&h) {
            owner.signals = owner.signals.saturating_add(1);
        }
        Ok(self.dispatch(candidates, limit))
    }
    pub fn reset_event(&mut self, h: u64) -> Result<(), NtError> {
        let NtObject::Event { signaled, .. } = &mut self.entry(h)?.object else {
            return Err(NtError::InvalidHandle);
        };
        *signaled = false;
        if let Some(owner) = self.named_owners.get_mut(&h) {
            owner.resets = owner.resets.saturating_add(1);
        }
        Ok(())
    }
    pub fn pulse_event(&mut self, h: u64) -> Result<Vec<u64>, NtError> {
        let wakes = self.set_event(h)?;
        self.reset_event(h)?;
        Ok(wakes)
    }
    pub fn create_mutex(&mut self, owner: Option<u64>) -> Option<u64> {
        self.insert(NtObject::Mutex {
            owner_tid: owner,
            recursion: u32::from(owner.is_some()),
            abandoned: false,
        })
    }
    pub fn release_mutex(&mut self, h: u64, tid: u64) -> Result<Vec<u64>, NtError> {
        let e = self.entry(h)?;
        let NtObject::Mutex {
            owner_tid,
            recursion,
            ..
        } = &mut e.object
        else {
            return Err(NtError::InvalidHandle);
        };
        if *owner_tid != Some(tid) {
            return Err(NtError::NotOwner);
        }
        *recursion -= 1;
        if *recursion != 0 {
            return Ok(Vec::new());
        }
        *owner_tid = None;
        if e.waiters.is_empty() {
            return Ok(Vec::new());
        }
        let candidates = e.waiters.clone();
        Ok(self.dispatch(candidates, 1))
    }
    pub fn create_semaphore(&mut self, initial_count: i32, max_count: i32) -> Result<u64, NtError> {
        if max_count <= 0 || !(0..=max_count).contains(&initial_count) {
            return Err(NtError::InvalidParameter);
        }
        self.insert(NtObject::Semaphore {
            count: initial_count,
            max_count,
        })
        .ok_or(NtError::LimitExceeded)
    }
    pub fn release_semaphore(&mut self, h: u64, n: i32) -> Result<(i32, Vec<u64>), NtError> {
        let e = self.entry(h)?;
        let NtObject::Semaphore { count, max_count } = &mut e.object else {
            return Err(NtError::InvalidHandle);
        };
        if n <= 0 {
            return Err(NtError::InvalidParameter);
        }
        let prev = *count;
        *count = count
            .checked_add(n)
            .filter(|c| c <= max_count)
            .ok_or(NtError::LimitExceeded)?;
        if e.waiters.is_empty() {
            return Ok((prev, Vec::new()));
        }
        let candidates = e.waiters.clone();
        Ok((prev, self.dispatch(candidates, n as usize)))
    }
    pub fn live_thread_count(&self, pid: u32) -> u32 {
        self.live_threads.values().filter(|(p, _)| *p == pid).count() as u32
    }

    pub fn register_thread(&mut self, pid: u32, tid: u64) {
        self.live_threads.insert(tid, (pid, None));
    }

    pub fn create_thread_object(&mut self, tid: u64) -> Option<u64> {
        if let Some(&(_, Some(id))) = self.live_threads.get(&tid) {
            return self.table.duplicate_object(id);
        }
        let h = self.insert(NtObject::Thread { tid, exited: false, exit_code: STILL_ACTIVE })?;
        if let Some((_, object)) = self.live_threads.get_mut(&tid) {
            *object = self.table.id(h);
        }
        Some(h)
    }

    pub fn open_thread(&mut self, pid: u32, tid: u64, access: u32) -> Result<u64, u32> {
        let &(owner, _) = self.live_threads.get(&tid).ok_or(87u32)?;
        if pid != owner || access & !(THREAD_QUERY | SYNCHRONIZE) != 0 {
            return Err(5);
        }
        let h = self.create_thread_object(tid).ok_or(8u32)?;
        self.thread_rights.insert(h, access);
        Ok(h)
    }

    fn denied(&self, h: u64, rights: u32) -> bool {
        self.thread_rights.get(&h).is_some_and(|access| access & rights == 0)
    }
    pub fn complete_thread(&mut self, tid: u64, code: u32) -> Vec<u64> {
        self.live_threads.remove(&tid);
        self.clear_request(tid);
        self.completed.remove(&tid);
        let mut candidates = Vec::new();
        for e in self.table.values_mut() {
            match &mut e.object {
                NtObject::Thread {
                    tid: id,
                    exited,
                    exit_code,
                } if *id == tid => {
                    *exited = true;
                    *exit_code = code;
                }
                NtObject::Mutex {
                    owner_tid,
                    recursion,
                    abandoned,
                } if *owner_tid == Some(tid) => {
                    *owner_tid = None;
                    *recursion = 0;
                    *abandoned = true;
                }
                _ => continue,
            }
            candidates.extend_from_slice(&e.waiters);
        }
        self.dispatch(candidates, usize::MAX)
    }
    pub fn get_thread_exit_code(&self, h: u64) -> Result<u32, NtError> {
        if self.denied(h, THREAD_QUERY) { return Err(NtError::InvalidHandle); }
        match self.table.get(h).map(|e| &e.object) {
            Some(NtObject::Thread { exit_code, .. }) => Ok(*exit_code),
            _ => Err(NtError::InvalidHandle),
        }
    }
    pub fn get_thread_id(&self, h: u64) -> Result<u64, NtError> {
        if self.denied(h, THREAD_QUERY) { return Err(NtError::InvalidHandle); }
        match self.table.get(h).map(|e| &e.object) {
            Some(NtObject::Thread { tid, .. }) => Ok(*tid),
            _ => Err(NtError::InvalidHandle),
        }
    }
    pub fn open_file(
        &mut self,
        path: String,
        readable: bool,
        writable: bool,
        size: u64,
    ) -> Option<u64> {
        self.insert(NtObject::File(FileState {
            path,
            offset: 0,
            readable,
            writable,
            size,
            delete_on_close: false,
            ram_data: None,
            dirty_extents: BTreeMap::new(),
            dirty_bytes: 0,
        }))
    }
    pub fn open_ram_file(&mut self, path: String, readable: bool, writable: bool) -> Option<u64> {
        self.insert(NtObject::File(FileState {
            path,
            offset: 0,
            readable,
            writable,
            size: 0,
            delete_on_close: true,
            ram_data: Some(Vec::new()),
            dirty_extents: BTreeMap::new(),
            dirty_bytes: 0,
        }))
    }
    pub fn file_mut(&mut self, h: u64) -> Option<&mut FileState> {
        match &mut self.table.get_mut(h)?.object {
            NtObject::File(file) => Some(file),
            _ => None,
        }
    }
    pub fn dirty_file_handles(&self) -> Vec<u64> {
        self.table
            .iter_handles()
            .filter_map(|(h, e)| match &e.object {
                NtObject::File(f) if f.is_dirty() => Some(h),
                _ => None,
            })
            .collect()
    }
    pub fn dirty_file_handles_for_path(&self, path: &str) -> Vec<u64> {
        self.table
            .iter_handles()
            .filter_map(|(h, e)| match &e.object {
                NtObject::File(f) if f.is_dirty() && f.path == path => Some(h),
                _ => None,
            })
            .collect()
    }

    fn poll(&mut self, handles: &[u64], all: bool, tid: u64) -> WaitPoll {
        if handles.is_empty() || handles.len() > 64 {
            return WaitPoll::Invalid;
        }
        let mut first = None;
        let mut every = true;
        for (i, &h) in handles.iter().enumerate() {
            if self.denied(h, SYNCHRONIZE) { return WaitPoll::Invalid; }
            let Some(e) = self.table.get(h) else {
                return WaitPoll::Invalid;
            };
            if matches!(e.object, NtObject::File(_))
                || (all
                    && handles[..i]
                        .iter()
                        .any(|&p| self.table.id(p) == self.table.id(h)))
            {
                return WaitPoll::Invalid;
            }
            if e.object.ready(tid) {
                first.get_or_insert(i);
            } else {
                every = false;
            }
        }
        let Some(i) = first else {
            return WaitPoll::Pending;
        };
        if all && !every {
            return WaitPoll::Pending;
        }
        let indices = if all { 0..handles.len() } else { i..i + 1 };
        let mut abandoned = None;
        for index in indices {
            if let Some(owner) = self.named_owners.get_mut(&handles[index]) {
                owner.acquisitions = owner.acquisitions.saturating_add(1);
            }
            if self
                .table
                .get_mut(handles[index])
                .unwrap()
                .object
                .acquire(tid)
            {
                abandoned.get_or_insert(index);
            }
        }
        WaitPoll::Ready(abandoned.map_or(if all { 0 } else { i as u32 }, |n| {
            WAIT_ABANDONED_0 + n as u32
        }))
    }
    fn take_completion(&mut self, handles: &[u64], all: bool, tid: u64) -> Option<u32> {
        if self.completed.is_empty() {
            return None;
        }
        let (request, status) = self.completed.remove(&tid)?;
        (request.handles == handles && request.all == all).then_some(status)
    }

    pub fn probe_wait_one(&mut self, handle: u64, tid: u64) -> WaitPoll {
        self.probe_wait_multiple(&[handle], false, tid)
    }

    /// Consumes a matching grant or immediately available objects. A pending
    /// probe leaves no new request and does not enqueue the thread for wakeup.
    pub fn probe_wait_multiple(&mut self, handles: &[u64], all: bool, tid: u64) -> WaitPoll {
        if let Some(status) = self.take_completion(handles, all, tid) {
            return WaitPoll::Ready(status);
        }
        self.poll(handles, all, tid)
    }

    pub fn try_wait_single(&mut self, h: u64, tid: u64) -> WaitPoll {
        self.try_wait_multiple(&[h], false, tid)
    }
    pub fn try_wait_multiple(&mut self, handles: &[u64], all: bool, tid: u64) -> WaitPoll {
        if let Some(status) = self.take_completion(handles, all, tid) {
            return WaitPoll::Ready(status);
        }
        self.clear_request(tid);
        let result = self.poll(handles, all, tid);
        if result == WaitPoll::Pending {
            self.requests.insert(
                tid,
                Request {
                    handles: handles.to_vec(),
                    all,
                },
            );
        }
        result
    }
    pub fn register_waiter(&mut self, handles: &[u64], tid: u64) {
        if !self
            .requests
            .get(&tid)
            .is_some_and(|r| r.handles == handles)
        {
            self.clear_request(tid);
            self.requests.insert(
                tid,
                Request {
                    handles: handles.to_vec(),
                    all: false,
                },
            );
        }
        for &h in handles {
            if let Some(e) = self.table.get_mut(h) {
                enqueue(&mut e.waiters, tid);
            }
        }
    }
    fn clear_request(&mut self, tid: u64) -> Option<Request> {
        if self.requests.is_empty() {
            return None;
        }
        let request = self.requests.remove(&tid)?;
        for &h in &request.handles {
            if let Some(e) = self.table.get_mut(h) {
                e.waiters.retain(|&t| t != tid);
            }
        }
        Some(request)
    }
    pub fn unregister_waiter(&mut self, _handles: &[u64], tid: u64) {
        self.clear_request(tid);
    }
    fn dispatch(&mut self, candidates: Vec<u64>, limit: usize) -> Vec<u64> {
        let mut wakes = Vec::new();
        for tid in candidates {
            let Some(request) = self.requests.remove(&tid) else {
                continue;
            };
            if let WaitPoll::Ready(status) = self.poll(&request.handles, request.all, tid) {
                for &h in &request.handles {
                    if let Some(e) = self.table.get_mut(h) {
                        e.waiters.retain(|&t| t != tid);
                    }
                }
                self.completed.insert(tid, (request, status));
                wakes.push(tid);
                if wakes.len() == limit {
                    break;
                }
            } else {
                self.requests.insert(tid, request);
            }
        }
        wakes
    }
    pub fn srw_try_acquire_exclusive(&mut self, va: u64, tid: u64) -> bool {
        let lock = self.locks.entry(va).or_default();
        if lock.writer.is_some() || lock.readers != 0 {
            return false;
        }
        lock.writer = Some(tid);
        true
    }
    pub fn srw_try_acquire_shared(&mut self, va: u64) -> bool {
        let lock = self.locks.entry(va).or_default();
        if lock.writer.is_some() {
            return false;
        }
        lock.readers += 1;
        true
    }
    fn srw_wakes(&mut self, va: u64) -> Vec<u64> {
        let lock = self.locks.get_mut(&va).unwrap();
        let count = match lock.queue.first() {
            Some((_, true)) => 1,
            _ => lock
                .queue
                .iter()
                .take_while(|(_, exclusive)| !*exclusive)
                .count(),
        };
        let wakes = lock.queue.drain(..count).map(|(tid, _)| tid).collect();
        if lock.queue.is_empty() {
            self.locks.remove(&va);
        }
        wakes
    }
    pub fn srw_release_exclusive(&mut self, va: u64) -> Vec<u64> {
        if self
            .locks
            .get_mut(&va)
            .and_then(|l| l.writer.take())
            .is_none()
        {
            return Vec::new();
        }
        self.srw_wakes(va)
    }
    pub fn srw_release_shared(&mut self, va: u64) -> Vec<u64> {
        let Some(lock) = self.locks.get_mut(&va) else {
            return Vec::new();
        };
        if lock.readers == 0 {
            return Vec::new();
        }
        lock.readers -= 1;
        if lock.readers > 0 {
            return Vec::new();
        }
        self.srw_wakes(va)
    }
    pub fn srw_register_waiter(&mut self, va: u64, tid: u64, exclusive: bool) {
        let q = &mut self.locks.entry(va).or_default().queue;
        if !q.iter().any(|v| v.0 == tid) {
            q.push((tid, exclusive));
        }
    }
    pub fn srw_unregister_waiter(&mut self, va: u64, tid: u64) {
        if let Some(lock) = self.locks.get_mut(&va) {
            lock.queue.retain(|v| v.0 != tid);
            if lock.queue.is_empty() && lock.writer.is_none() && lock.readers == 0 {
                self.locks.remove(&va);
            }
        }
    }
    pub fn srw_has_waiters(&self, va: u64) -> bool {
        self.locks.get(&va).is_some_and(|l| !l.queue.is_empty())
    }
    pub fn srw_wake_waiters(&mut self, va: u64) -> Vec<u64> {
        if !self.srw_has_waiters(va) {
            return Vec::new();
        }
        self.srw_wakes(va)
    }
    pub fn cv_register_waiter(&mut self, va: u64, tid: u64) {
        enqueue(self.conditions.entry(va).or_default(), tid);
    }
    pub fn cv_unregister_waiter(&mut self, va: u64, tid: u64) {
        dequeue(&mut self.conditions, va, tid);
    }
    pub fn cv_wake_one(&mut self, va: u64) -> Vec<u64> {
        wake_one(&mut self.conditions, va)
    }
    pub fn cv_wake_all(&mut self, va: u64) -> Vec<u64> {
        self.conditions.remove(&va).unwrap_or_default()
    }
    pub fn addr_register_waiter(&mut self, va: u64, tid: u64) {
        enqueue(self.addresses.entry(va).or_default(), tid);
    }
    pub fn addr_unregister_waiter(&mut self, va: u64, tid: u64) {
        dequeue(&mut self.addresses, va, tid);
    }
    pub fn addr_wake_single(&mut self, va: u64) -> Vec<u64> {
        wake_one(&mut self.addresses, va)
    }
    pub fn addr_wake_all(&mut self, va: u64) -> Vec<u64> {
        self.addresses.remove(&va).unwrap_or_default()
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
    fn dirty_file_handle_queries_track_buffered_writes_per_path() {
        let mut engine = NtSyncEngine::new();
        let h1 = engine
            .open_file(String::from("/cache/a.bin"), true, true, 0)
            .unwrap();
        let h2 = engine
            .open_file(String::from("/cache/b.bin"), true, true, 0)
            .unwrap();
        assert!(engine.dirty_file_handles().is_empty());

        let f1 = engine.file_mut(h1).unwrap();
        f1.stage_write(64, b"hello");
        assert_eq!(engine.dirty_file_handles(), alloc::vec![h1]);
        assert_eq!(
            engine.dirty_file_handles_for_path("/cache/a.bin"),
            alloc::vec![h1]
        );
        assert!(engine.dirty_file_handles_for_path("/cache/b.bin").is_empty());

        engine.file_mut(h2).unwrap().stage_write(0, b"world");
        assert_eq!(engine.dirty_file_handles().len(), 2);
        assert_eq!(
            engine.dirty_file_handles_for_path("/cache/b.bin"),
            alloc::vec![h2]
        );

        let _ = engine.file_mut(h1).unwrap().take_dirty_runs();
        assert_eq!(engine.dirty_file_handles(), alloc::vec![h2]);
    }

    #[test]
    fn write_extent_coalescer_merges_adjacent_and_overlapping_writes_and_serves_reads() {
        let mut engine = NtSyncEngine::new();
        let h = engine
            .open_file(String::from("/tmp/db.sqlite"), true, true, 0)
            .unwrap();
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
        assert_eq!(
            decode_file_access(FILE_GENERIC_READ | FILE_GENERIC_WRITE),
            (true, true)
        );
    }

    #[test]
    fn decode_set_file_pointer_distance_sign_extends_without_high_word() {
        use super::decode_set_file_pointer_distance;
        assert_eq!(decode_set_file_pointer_distance(-16, None), -16);
        assert_eq!(decode_set_file_pointer_distance(-1, None), -1);
        assert_eq!(decode_set_file_pointer_distance(128, None), 128);
        assert_eq!(
            decode_set_file_pointer_distance(-1, Some(0)),
            0x0000_0000_FFFF_FFFF
        );
        assert_eq!(decode_set_file_pointer_distance(-16, Some(-1)), -16);
        assert_eq!(
            decode_set_file_pointer_distance(0x1000, Some(1)),
            (1i64 << 32) | 0x1000
        );
    }

    #[test]
    fn ram_backed_temp_file_supports_random_read_write_and_truncate() {
        let mut engine = NtSyncEngine::new();
        let h = engine
            .open_ram_file(String::from("/tmp/etilqs_1.tmp"), true, true)
            .unwrap();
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
    let (a, exists) = nt.create_named("Ready", SyncInitial::Event { manual: false, signaled: false }).unwrap();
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
