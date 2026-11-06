#![forbid(unsafe_code)]
//! Fixed-home filesystem calls. The scheduler/device owner outlives all clients.
//! Callers enter without a store lock or outer IRQ mask; results own their data.
use crate::acpi_host::BootstrapHost;
use alloc::{string::String, vec::Vec};
use aluminos_acpi::host::{Host, InterruptState};
use aluminos_block::BlockDevice;
use aluminos_ext4::{Error, FileId, Metadata, SessionEvent, mailbox::{Mailbox, Worker}, owner::Request};
use aluminos_scheduler::{Thread, WaitToken};
use core::sync::atomic::{AtomicUsize, Ordering};

pub(super) struct Mask<'a>(&'a BootstrapHost, Option<InterruptState>);
impl<'a> Mask<'a> { pub(super) fn new(host: &'a BootstrapHost) -> Self { Self(host, Some(host.disable_interrupts())) } }
impl Drop for Mask<'_> { fn drop(&mut self) { self.0.restore_interrupts(self.1.take().unwrap()); } }

pub struct Channel<'a> {
    host: &'a BootstrapHost,
    mailbox: spin::Mutex<Mailbox>,
    requests: WaitToken,
    replies: WaitToken,
    waits: AtomicUsize,
    wakes: AtomicUsize,
}
impl<'a> Channel<'a> {
    pub fn new(host: &'a BootstrapHost) -> Result<Self, Error> {
        Ok(Self { host, mailbox: spin::Mutex::new(Mailbox::new()?),
            requests: WaitToken::new().map_err(|_| Error::State)?, replies: WaitToken::new().map_err(|_| Error::State)?,
            waits: AtomicUsize::new(0), wakes: AtomicUsize::new(0) })
    }
    /// Admission errors have no effect. Once admitted, wait for the terminal
    /// result: a timeout must not silently discard a possibly committed write.
    pub fn call(&self, thread: &dyn Thread, request: Request) -> Result<SessionEvent, Error> {
        let ticket = {
            let _mask = Mask::new(self.host);
            let admitted = { self.mailbox.lock().submit(request) };
            match admitted { Ok(ticket) => ticket, Err((error, request)) => { drop(request); return Err(error) } }
        };
        thread.wake(&self.requests, false);
        loop {
            let result = { let _mask = Mask::new(self.host); self.mailbox.lock().take(ticket)? };
            if let Some(result) = result { return result }
            self.waits.fetch_add(1, Ordering::Relaxed);
            // wait() masks compare+registration. Never consume a result in the
            // predicate; an early publication makes the condition false.
            thread.wait(&self.replies, None, &mut || !self.mailbox.lock().ready(ticket).expect("ext4 live ticket"));
        }
    }
    /// Sole device owner calls this outside all filesystem locks.
    pub fn step<D: BlockDevice>(&self, thread: &dyn Thread, worker: &mut Worker<D>) {
        let submission = { let _mask = Mask::new(self.host); self.mailbox.lock().dispatch() };
        if let Some(submission) = submission {
            let _mask = Mask::new(self.host);
            if worker.accept(submission).is_err() { crate::component_runtime::fatal("ext4 worker admission"); }
        }
        let reply = {
            let _mask = Mask::new(self.host);
            assert!(self.mailbox.try_lock().is_some());
            worker.poll()
        };
        if let Some(reply) = reply {
            { let _mask = Mask::new(self.host); if self.mailbox.lock().publish(reply).is_err() { crate::component_runtime::fatal("ext4 reply identity"); } }
            self.wakes.fetch_add(thread.wake(&self.replies, true), Ordering::Relaxed);
        }
    }
    pub fn idle(&self) -> bool { let _mask = Mask::new(self.host); self.mailbox.lock().outstanding() == 0 }
    pub fn wait_for_work(&self, thread: &dyn Thread, stopping: &mut dyn FnMut() -> bool) {
        thread.wait(&self.requests, None, &mut || !stopping() && self.mailbox.lock().outstanding() == 0);
    }
    pub fn notify_owner(&self, thread: &dyn Thread) { thread.wake(&self.requests, false); }
    pub fn wait_counts(&self) -> (usize, usize) { (self.waits.load(Ordering::Relaxed), self.wakes.load(Ordering::Relaxed)) }

    pub fn open(&self, thread: &dyn Thread, path: &str, directory: bool) -> Result<FileId, Error> {
        if path.len() > 4096 { return Err(Error::Unsupported) }
        let path = { let _mask = Mask::new(self.host); let mut owned = String::new();
            owned.try_reserve_exact(path.len()).map_err(|_| Error::Io(aluminos_block::Error::Resources))?;
            owned.push_str(path); owned };
        let result = self.call(thread, Request::Open { path, directory });
        let _mask = Mask::new(self.host);
        match result? { SessionEvent::Opened(file) => Ok(file), _ => Err(Error::Corrupt) }
    }
    pub fn read_at(&self, thread: &dyn Thread, file: FileId, offset: u64, output: &mut [u8]) -> Result<usize, Error> {
        // One bounded transfer; native callers may retry a short read. An empty
        // read still validates its handle through the owner.
        let result = self.call(thread, Request::Read { file, offset, length: output.len().min(65536) });
        let _mask = Mask::new(self.host);
        match result? {
            SessionEvent::Read(bytes) if bytes.len() <= output.len() => { output[..bytes.len()].copy_from_slice(&bytes); Ok(bytes.len()) },
            _ => Err(Error::Corrupt),
        }
    }
    pub fn overwrite(&self, thread: &dyn Thread, file: FileId, offset: u64, input: &[u8], seconds: u64, nanos: u32) -> Result<usize, Error> {
        if input.len() > 65536 { return Err(Error::Unsupported) }
        let bytes = { let _mask = Mask::new(self.host); let mut bytes = Vec::new();
            bytes.try_reserve_exact(input.len()).map_err(|_| Error::Io(aluminos_block::Error::Resources))?;
            bytes.extend_from_slice(input); bytes };
        let result = self.call(thread, Request::Write { file, offset: Some(offset), bytes, seconds, nanos });
        let _mask = Mask::new(self.host);
        match result? { SessionEvent::Written { file: actual, bytes } if actual == file && bytes == input.len() => Ok(bytes), _ => Err(Error::Corrupt) }
    }
    pub fn metadata(&self, thread: &dyn Thread, file: FileId) -> Result<Metadata, Error> {
        let result = self.call(thread, Request::Metadata(file));
        let _mask = Mask::new(self.host);
        match result? { SessionEvent::Metadata(metadata) => Ok(metadata), _ => Err(Error::Corrupt) }
    }
    pub fn sync(&self, thread: &dyn Thread, file: FileId, data_only: bool) -> Result<(), Error> {
        let result = self.call(thread, Request::Sync { file, data_only });
        let _mask = Mask::new(self.host);
        match result? { SessionEvent::Synced(actual) if actual == file => Ok(()), _ => Err(Error::Corrupt) }
    }
    pub fn close(&self, thread: &dyn Thread, file: FileId) -> Result<(), Error> {
        let result = self.call(thread, Request::Close(file));
        let _mask = Mask::new(self.host);
        match result? { SessionEvent::Closed(actual) if actual == file => Ok(()), _ => Err(Error::Corrupt) }
    }
}
