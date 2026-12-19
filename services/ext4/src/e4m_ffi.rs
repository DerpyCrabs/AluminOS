//! Owned handles and bounded data views for the ext4 C ABI.
extern crate alloc;
use crate::{Error, ProgressState};
use alloc::vec::Vec;
use aluminos_block::{BlockDevice, Completion, Error as Io, IoClass, ReadBuffer};

mod abi {
    include!(concat!(env!("OUT_DIR"), "/ext4_mux_ffi.rs"));
}

pub(crate) use abi::{
    CANCEL, CLEAR, CONSUME, CONTINUE, COOPERATIVE, Claim, Client, DEMAND, Device, FILE, FOREGROUND,
    ISSUE, Key, LANE, Lane, MAX_READY_STEPS, MOUNT, MuxState, OK, PENDING, READY, REOPEN, RESOLVE,
    Range, STATE, Stream, TERMINAL, WAIT, Window, WorkerState, YIELD, e4m_after_step,
    e4m_inline_budget, e4m_lane_hint, e4m_maximum, e4m_path_step, e4m_scale, e4m_sequential,
    e4m_tail, e4m_validate_claim, e4m_wait,
};

// SAFETY: only these adapters construct handles. Mutations need an exclusive
// borrow, except for the synchronized mailbox. Inputs live through the call,
// and retained write buffers stay pinned in the queue until submission.
macro_rules! call {
    ($name:ident($($arg:expr),* $(,)?)) => {{
        unsafe { abi::$name($($arg),*) }
    }};
}

// SAFETY: each view comes from an initialized ABI result. Borrow it only
// until the next mutation of its owner or release of the returned bytes.
macro_rules! view {
    ($ptr:expr, $len:expr) => {{ unsafe { core::slice::from_raw_parts($ptr, $len) } }};
}

fn bytes(data: &[u8]) -> abi::Bytes {
    abi::Bytes {
        ptr: data.as_ptr(),
        len: data.len(),
    }
}

pub(crate) fn path(data: &[u8], relative: bool) -> abi::Path {
    call!(e4m_path(bytes(data), relative))
}

pub(crate) fn progress(state: ProgressState) -> u32 {
    match state {
        ProgressState::Ready => READY,
        ProgressState::Pending => PENDING,
        ProgressState::Cooperative => COOPERATIVE,
    }
}

const DEVICE: u32 = 8;
const TIMEOUT: u32 = 9;
pub(crate) fn io_code(error: Io) -> u32 {
    match error {
        Io::Bounds => abi::BOUNDS,
        Io::Busy => abi::BUSY,
        Io::ReadOnly => abi::READ_ONLY,
        Io::Device => DEVICE,
        Io::Timeout => TIMEOUT,
        Io::Resources => abi::RESOURCES,
        Io::Unsupported => abi::UNAVAILABLE,
    }
}

fn io(code: u32) -> Result<(), Io> {
    Err(match code {
        OK => return Ok(()),
        abi::BOUNDS => Io::Bounds,
        abi::BUSY => Io::Busy,
        abi::READ_ONLY => Io::ReadOnly,
        TIMEOUT => Io::Timeout,
        abi::RESOURCES => Io::Resources,
        abi::UNAVAILABLE => Io::Unsupported,
        _ => Io::Device,
    })
}

pub(crate) fn check(code: u32) -> Result<(), Error> {
    match code {
        STATE => Err(Error::State),
        abi::CORRUPT => Err(Error::Corrupt),
        _ => io(code).map_err(Error::Io),
    }
}

macro_rules! owner {
    ($name:ident, $new:ident, $destroy:ident) => {
        pub(crate) struct $name(usize);
        impl Default for $name {
            fn default() -> Self {
                Self(call!($new()).expose_provenance())
            }
        }
        impl $name {
            fn ptr(&self) -> *mut u8 {
                core::ptr::with_exposed_provenance_mut(self.0)
            }
        }
        impl Drop for $name {
            fn drop(&mut self) {
                call!($destroy(self.ptr()));
            }
        }
    };
}

owner!(History, e4m_history_new, e4m_history_destroy);
impl History {
    pub fn stats(&self, inode: u32) -> abi::Stats {
        call!(e4m_stats(self.ptr(), inode))
    }
    pub fn update(&mut self, op: u32, inode: u32, off: u64, len: usize) {
        call!(e4m_history(self.ptr(), op, inode, off, len as u64));
    }
    pub fn remember(&mut self, inode: u32, window: Window) {
        call!(e4m_remember(self.ptr(), inode, window));
    }
    pub fn admit(&self, inode: u32, off: u64, len: usize, size: u64, cap: usize) -> Window {
        call!(e4m_history_admit(
            self.ptr(),
            inode,
            off,
            len as u64,
            size,
            cap as u64
        ))
    }
}

owner!(Cache, e4m_cache_new, e4m_cache_destroy);
impl Cache {
    pub fn clear(&mut self) {
        call!(e4m_cache_clear(self.ptr()));
    }
    pub fn invalidate(&mut self, parent: u32, name: &[u8], inode: bool) {
        call!(e4m_invalidate(self.ptr(), parent, bytes(name), inode));
    }
    pub fn authority(&mut self, data: &[u8], committed: bool) -> Result<(), Error> {
        if self.0 == 0 {
            return Ok(());
        }
        check(call!(e4m_authority(self.ptr(), bytes(data), committed)))
    }
    pub fn lookup(&self, parent: u32, name: &[u8]) -> Option<Option<u32>> {
        let hit = call!(e4m_lookup(self.ptr(), parent, bytes(name)));
        hit.found.then_some(hit.positive.then_some(hit.target))
    }
    pub fn insert(&mut self, parent: u32, name: &[u8], target: Option<u32>) {
        call!(e4m_insert(
            self.ptr(),
            parent,
            bytes(name),
            target.unwrap_or_default(),
            target.is_some()
        ));
    }
    pub fn remember(&mut self, number: u32, data: &[u8]) {
        call!(e4m_remember_inode(self.ptr(), number, bytes(data)));
    }
    pub fn inode(&self, number: u32, initial: bool) -> Option<&[u8]> {
        let data = call!(e4m_inode(self.ptr(), number, initial)).inode;
        if data.ptr.is_null() {
            return None;
        }
        Some(view!(data.ptr, data.len))
    }
}

owner!(Ledger, e4m_ledger_new, e4m_ledger_destroy);
impl Ledger {
    pub fn reserve(&mut self, claim: Claim) -> Result<(), Error> {
        if self.0 == 0 {
            return Err(Error::Io(Io::Resources));
        }
        check(call!(e4m_reserve(self.ptr(), claim)))
    }
    pub fn reserved(&mut self, success: bool) {
        let result = if success { OK } else { STATE };
        assert_eq!(call!(e4m_reserved(self.ptr(), result)), result);
    }
    pub fn defer(&mut self) {
        if self.0 != 0 {
            assert_eq!(call!(e4m_defer(self.ptr())), OK);
        }
    }
    pub fn account(&self, claims: usize, groups: usize) -> abi::Account {
        call!(e4m_account(self.ptr(), claims, groups))
    }
    pub fn rollback(&mut self) -> Result<(), Error> {
        check(call!(e4m_rollback(self.ptr(), OK)))
    }
    pub fn replay(&self, index: usize) -> Claim {
        call!(e4m_replay(self.ptr(), index))
    }
    pub fn leaf(&mut self, data: &[u8]) -> Result<(), Error> {
        if self.0 == 0 {
            return Err(Error::Io(Io::Resources));
        }
        check(call!(e4m_leaf(self.ptr(), bytes(data), false)))
    }
    pub fn runs(&self) -> Option<&[abi::Run]> {
        let runs = call!(e4m_runs(self.ptr()));
        if runs.ptr.is_null() {
            return None;
        }
        Some(view!(runs.ptr, runs.count))
    }
}

const _: () = assert!(
    abi::MAX_REQUESTS == crate::owner::MAX_REQUESTS
        && abi::MAX_PAYLOAD_BYTES == crate::owner::MAX_PAYLOAD_BYTES
);
pub(crate) struct Mail {
    handle: usize,
    keys: [Key; abi::MAX_REQUESTS],
}

impl Mail {
    pub fn new() -> Result<Self, Error> {
        let handle = call!(e4m_mail_new());
        if handle.is_null() {
            return Err(Error::Io(Io::Resources));
        }
        Ok(Self {
            handle: handle.expose_provenance(),
            keys: Default::default(),
        })
    }
    fn ptr(&self) -> *mut u8 {
        core::ptr::with_exposed_provenance_mut(self.handle)
    }
    pub fn state(&self, charge: usize) -> abi::MailState {
        call!(e4m_mail_state(self.ptr(), charge))
    }
    fn transfer(
        &self,
        op: u32,
        ticket: Key,
        payload: usize,
        charge: usize,
    ) -> Result<Option<abi::Message>, Error> {
        let msg = abi::Message {
            ticket,
            payload,
            error: if op == abi::FAIL_NEXT { STATE } else { OK },
            ..Default::default()
        };
        let result = call!(e4m_mail(self.ptr(), op, msg, charge));
        check(result.status)?;
        Ok(result.present.then_some(result.msg))
    }
    pub fn submit(&mut self, charge: usize) -> Result<(Key, usize), Error> {
        let index = self
            .keys
            .iter()
            .position(|k| k.owner == 0)
            .ok_or(Error::Io(Io::Resources))?;
        let key = self
            .transfer(abi::SUBMIT, Key::default(), index + 1, charge)?
            .unwrap()
            .ticket;
        self.keys[index] = key;
        Ok((key, index))
    }
    pub fn dispatch(&mut self) -> Option<(Key, usize)> {
        let msg = self
            .transfer(abi::DISPATCH, Key::default(), 0, 0)
            .unwrap()?;
        Some((msg.ticket, msg.payload - 1))
    }
    pub fn publish(&mut self, key: Key) -> Option<usize> {
        self.transfer(abi::PUBLISH, key, 0, 0).ok()??;
        self.keys.iter().position(|k| *k == key)
    }
    pub fn fail_next(&mut self) -> Option<(Key, usize)> {
        let key = self
            .transfer(abi::FAIL_NEXT, Key::default(), 0, 0)
            .unwrap()?
            .ticket;
        Some((key, self.keys.iter().position(|k| *k == key).unwrap()))
    }
    pub fn ready(&self, key: Key) -> Result<bool, Error> {
        Ok(self.transfer(abi::PROBE, key, 0, 0)?.is_some())
    }
    pub fn take(&mut self, key: Key) -> Result<Option<usize>, Error> {
        if self.transfer(abi::TAKE, key, 0, 0)?.is_none() {
            return Ok(None);
        }
        let index = self.keys.iter().position(|k| *k == key).unwrap();
        self.keys[index] = Key::default();
        Ok(Some(index))
    }
}
impl Drop for Mail {
    fn drop(&mut self) {
        while self.fail_next().is_some() {}
        for i in 0..self.keys.len() {
            if self.keys[i].owner != 0 {
                self.take(self.keys[i]).unwrap();
            }
        }
        assert!(call!(e4m_mail_destroy(self.ptr())));
    }
}

// RequestId is opaque. Each live binding has a unique array index, with
// one extra index for the owner's internal operation.
pub(crate) struct Work(*mut u8);
impl Work {
    pub fn new(outstanding: usize) -> Option<Self> {
        let ptr = call!(e4m_worker_new(outstanding));
        (!ptr.is_null()).then_some(Self(ptr))
    }
    pub fn state(&self, failed: bool, outstanding: usize, background: bool) -> abi::WorkerState {
        call!(e4m_worker_state(
            self.0,
            failed,
            outstanding,
            background,
            PENDING
        ))
    }
    fn transfer(&mut self, op: u32, index: usize, ticket: Key, error: u32) -> abi::Transfer {
        let id = Key {
            owner: 1,
            sequence: index as u64 + 1,
        };
        let msg = abi::Message {
            ticket,
            error,
            ..Default::default()
        };
        call!(e4m_worker(self.0, op, id, msg))
    }
    pub fn accept(&mut self, index: usize, key: Key, failed: bool) {
        let op = if index == abi::MAX_REQUESTS {
            abi::INTERNAL
        } else {
            abi::ACCEPT
        };
        let result = self.transfer(op, index, key, if failed { STATE } else { OK });
        assert_eq!(result.status, OK);
    }
    pub fn complete(&mut self, index: usize) -> Option<Key> {
        let result = self.transfer(abi::COMPLETE, index, Key::default(), OK);
        assert_eq!(result.status, OK);
        result.present.then_some(result.msg.ticket)
    }
    pub fn poll(&mut self, internal: bool) -> Option<Key> {
        let op = if internal {
            abi::TAKE_INTERNAL
        } else {
            abi::POLL
        };
        let result = self.transfer(op, 0, Key::default(), OK);
        result.present.then_some(result.msg.ticket)
    }
}
impl Drop for Work {
    fn drop(&mut self) {
        let state = self.state(false, 0, false);
        if state.count != 0 || state.internal {
            while self.poll(false).is_some() {}
            for i in 0..=abi::MAX_REQUESTS {
                self.transfer(abi::COMPLETE, i, Key::default(), STATE);
            }
            self.poll(true);
        }
        assert!(call!(e4m_worker_destroy(self.0)));
    }
}

impl Default for abi::Request {
    fn default() -> Self {
        Self {
            lane: 0,
            kind: 0,
            class: 0,
            sector: 0,
            sectors: 0,
            fua: false,
            data: bytes(&[]),
            buffer: 0,
            error: 0,
        }
    }
}

pub(crate) struct Queue {
    handle: *mut u8,
    // Nonzero keys index immutable Rust buffers. The ABI owns copied overlay
    // bytes, while these entries preserve DMA backing through a busy retry.
    buffers: Vec<Option<(u64, ReadBuffer)>>,
}
impl Drop for Queue {
    fn drop(&mut self) {
        call!(e4m_mux_destroy(self.handle));
    }
}
impl Queue {
    pub fn new(device: Device) -> Self {
        Self {
            handle: call!(e4m_mux_new(device)),
            buffers: Vec::new(),
        }
    }
    pub fn state(&self, client: Client) -> abi::MuxState {
        call!(e4m_mux_state(self.handle, client))
    }
    pub fn open(&mut self, client: Client, foreground: bool) -> Result<Lane, Error> {
        if self.handle.is_null() {
            return Err(Error::Io(Io::Resources));
        }
        let lane = call!(e4m_open(self.handle, client, foreground));
        check(lane.error)?;
        Ok(lane)
    }
    pub fn ahead(&mut self, demand: u64, tail: Range) -> abi::Ahead {
        call!(e4m_ahead(self.handle, demand, tail))
    }
    pub fn lane(&self, index: usize) -> Lane {
        call!(e4m_lane(self.handle, index))
    }
    pub fn advance(&self, cursor: usize, background: bool) -> abi::Advance {
        call!(e4m_advance(self.handle, cursor, background))
    }
    pub fn cancel(&mut self, inode: Option<u32>) {
        if self.handle.is_null() {
            return;
        }
        assert_eq!(
            call!(e4m_cancel(
                self.handle,
                inode.unwrap_or_default(),
                inode.is_none()
            )),
            OK
        );
    }
    pub fn discard(&mut self, lane: u64) {
        for entry in &mut self.buffers {
            if matches!(entry,Some((id,_)) if *id==lane) {
                *entry = None;
            }
        }
    }
    pub fn close(&mut self, lane: u64) -> Result<(), Error> {
        check(call!(e4m_close(self.handle, lane)))?;
        self.discard(lane);
        Ok(())
    }
    pub fn fail(&mut self, code: u32) {
        call!(e4m_fail(self.handle, code));
    }
    pub fn overlay(&mut self, block: u64, data: &[u8]) -> Result<(), Error> {
        check(call!(e4m_overlay(self.handle, block, bytes(data))))
    }
    pub fn channel(&mut self, lane: u64, class: IoClass, pending: bool) {
        call!(e4m_channel(self.handle, lane, class as u32, pending));
    }
    pub fn ready(&self, lane: u64) -> Result<bool, Io> {
        match call!(e4m_channel_ready(self.handle, lane)) {
            abi::BUSY => Ok(false),
            code => io(code).map(|_| true),
        }
    }
    pub fn progress(&self) -> abi::Progress {
        call!(e4m_progress(self.handle))
    }
    pub fn read(&mut self, lane: u64, sector: u64, sectors: u32) -> Result<(), Io> {
        let req = abi::Request {
            lane,
            sector,
            sectors,
            kind: abi::READ,
            ..Default::default()
        };
        io(call!(e4m_enqueue(self.handle, req)))
    }
    pub fn flush(&mut self, lane: u64) -> Result<(), Io> {
        let req = abi::Request {
            lane,
            kind: abi::FLUSH,
            ..Default::default()
        };
        io(call!(e4m_enqueue(self.handle, req)))
    }
    fn vacant(&mut self) -> Result<usize, Io> {
        if let Some(i) = self.buffers.iter().position(Option::is_none) {
            return Ok(i);
        }
        self.buffers.try_reserve(1).map_err(|_| Io::Resources)?;
        self.buffers.push(None);
        Ok(self.buffers.len() - 1)
    }
    pub fn write(&mut self, lane: u64, sector: u64, data: ReadBuffer, fua: bool) -> Result<(), Io> {
        let i = self.vacant()?;
        let req = abi::Request {
            lane,
            sector,
            kind: abi::WRITE,
            data: bytes(&data),
            fua,
            buffer: i + 1,
            ..Default::default()
        };
        io(call!(e4m_enqueue(self.handle, req)))?;
        self.buffers[i] = Some((lane, data));
        Ok(())
    }
    pub fn submit(&mut self, device: &mut impl BlockDevice) -> Result<(), Error> {
        if self.handle.is_null() {
            return Err(Error::Io(Io::Resources));
        }
        device.begin_submit_batch();
        let mut code = OK;
        let mut previous = None;
        loop {
            let req = call!(e4m_next(self.handle, code));
            if let Some(index) = previous.take() {
                self.buffers[index] = None;
            }
            if req.kind == 0 {
                break;
            }
            device.set_io_class(match req.class {
                0 => IoClass::Demand,
                1 => IoClass::Sync,
                2 => IoClass::Async,
                _ => IoClass::Speculative,
            });
            let result = match req.kind {
                abi::READ => device.try_read(req.sector, req.sectors),
                abi::WRITE => {
                    let data = &self.buffers[req.buffer - 1].as_ref().unwrap().1;
                    if req.fua {
                        device.try_write_fua(req.sector, data)
                    } else {
                        device.try_write_buffer(req.sector, data.clone())
                    }
                }
                abi::FLUSH => device.try_flush(),
                _ => unreachable!(),
            };
            code = result.err().map_or(OK, io_code);
            if req.buffer != 0 && code != abi::BUSY {
                previous = Some(req.buffer - 1);
            }
        }
        let commit = device.commit_submissions().err().map_or(OK, io_code);
        check(call!(e4m_commit(self.handle, commit)))
    }

    pub fn complete(&mut self, done: Completion) -> Result<abi::Route, Error> {
        let mut req = abi::Request::default();
        match &done {
            Completion::Read { sector, data } => {
                req.kind = abi::READ;
                req.sector = *sector;
                req.data = bytes(data);
                req.buffer = self.vacant().map_err(Error::Io)? + 1;
            }
            Completion::Write { sector, sectors } => {
                req.kind = abi::WRITE;
                req.sector = *sector;
                req.sectors = *sectors;
            }
            Completion::Flush => req.kind = abi::FLUSH,
        }
        let route = call!(e4m_complete(self.handle, req));
        check(route.error)?;
        if route.retained {
            let Completion::Read { data, .. } = done else {
                unreachable!()
            };
            self.buffers[req.buffer - 1] = Some((route.lane, data));
        }
        if route.retired {
            self.discard(route.lane);
        }
        Ok(route)
    }
    pub fn poll(&mut self, lane: u64) -> Result<Option<Completion>, Io> {
        let req = call!(e4m_poll(self.handle, lane));
        io(req.error)?;
        let sector = req.sector;
        Ok(Some(match req.kind {
            0 => return Ok(None),
            abi::FLUSH => Completion::Flush,
            abi::WRITE => Completion::Write {
                sector,
                sectors: req.sectors,
            },
            abi::READ => {
                let data = if req.buffer != 0 {
                    self.buffers[req.buffer - 1].take().unwrap().1
                } else {
                    let mut data = Vec::new();
                    let capacity = data.try_reserve_exact(req.data.len);
                    if capacity.is_ok() {
                        data.extend_from_slice(view!(req.data.ptr, req.data.len));
                    }
                    call!(e4m_release(req.data));
                    capacity.map_err(|_| Io::Resources)?;
                    data.into()
                };
                Completion::Read { sector, data }
            }
            _ => unreachable!(),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shutdown_drains_queued_dispatched_and_published_keys() {
        let mut mail = Mail::new().unwrap();
        let (first, _) = mail.submit(1).unwrap();
        let (second, _) = mail.submit(2).unwrap();
        mail.submit(3).unwrap();
        assert_eq!(mail.dispatch().unwrap().0, first);
        assert_eq!(mail.dispatch().unwrap().0, second);
        mail.publish(second).unwrap();
        let mut worker = Work::new(0).unwrap();
        worker.accept(0, first, false);
        worker.accept(1, second, true);
        worker.accept(abi::MAX_REQUESTS, Key::default(), false);
        assert!(worker.state(false, 2, false).internal);
        drop(worker);
        drop(mail);
    }

    #[test]
    fn internal_result_stays_private_and_ready_until_taken() {
        let mut worker = Work::new(0).unwrap();
        worker.accept(abi::MAX_REQUESTS, Key::default(), false);
        assert!(worker.complete(abi::MAX_REQUESTS).is_none());
        assert!(worker.poll(false).is_none());
        assert!(worker.state(false, 0, false).ready);
        assert!(worker.poll(true).is_some());
        assert!(worker.state(false, 0, false).quiescent);
    }
}
