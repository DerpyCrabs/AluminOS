//! Native task qualification for the ext4 request transport. Clients park while
//! the device owner advances I/O; no mailbox guard survives a switch or disk poll.
use crate::{acpi_host::BootstrapHost, frame_owner::Frames, thread_runtime::{ClockIrq, PageStack, ProbeTls}};
use alloc::boxed::Box;
use aluminos_acpi::host::{Host, InterruptState};
use aluminos_block::BlockDevice;
use aluminos_ext4::{FileId, SessionEvent, mailbox::{Mailbox, Worker}, owner::{Owner, Request}};
use aluminos_scheduler::{Exit, RunResult, Scheduler, Task, WaitToken};
use core::cell::{Cell, RefCell};

struct Mask<'a>(&'a BootstrapHost, Option<InterruptState>);
impl<'a> Mask<'a> { fn new(host: &'a BootstrapHost) -> Self { Self(host, Some(host.disable_interrupts())) } }
impl Drop for Mask<'_> { fn drop(&mut self) { self.0.restore_interrupts(self.1.take().unwrap()); } }

/// Called from the sole foreground namespace gate, before any other scheduler
/// exists. Setup precedes dispatch; every started task is joined before return.
pub fn qualify<D: BlockDevice>(owner: Owner<D>, file: FileId, host: &BootstrapHost, frames: &Frames) -> Result<Owner<D>, &'static str> {
    if !crate::component_runtime::native_threads_allowed() { return Err("ext4 task panic boundary") }
    let setup = Mask::new(host);
    let mailbox = spin::Mutex::new(Mailbox::new().map_err(|_| "ext4 mailbox")?);
    let worker = RefCell::new(Some(Worker::new(owner).map_err(|_| "ext4 worker")?));
    let requests = WaitToken::new().map_err(|_| "ext4 request token")?;
    let replies = WaitToken::new().map_err(|_| "ext4 reply token")?;
    let done = Cell::new(false);
    let waits = Cell::new(0usize);
    let wakes = Cell::new(0usize);
    let operations = Cell::new(0usize);
    let owner_stack = Box::new(PageStack::allocate(frames, 64).map_err(|_| "ext4 owner stack")?);
    let client_stack = Box::new(PageStack::allocate(frames, 16).map_err(|_| "ext4 client stack")?);
    let owner_tls = Box::new(ProbeTls::allocate(frames, 1).map_err(|_| "ext4 owner tls")?);
    let client_tls = Box::new(ProbeTls::allocate(frames, 2).map_err(|_| "ext4 client tls")?);
    // SAFETY: sole foreground gate, authentic Host, no unwind scope/nested
    // scheduler. Allocation/destruction masked; switches have no outer mask.
    // Tasks borrow retained state; liveness failure halts without dropping it.
    let scheduler = unsafe { Scheduler::new(ClockIrq::new(host), 2) }.map_err(|_| "ext4 scheduler")?;
    let mut owner_task = scheduler.spawn(owner_stack, owner_tls, Task::new(|thread| {
        loop {
            let submission = { let _mask = Mask::new(host); mailbox.lock().dispatch() };
            if let Some(submission) = submission {
                let _mask = Mask::new(host);
                if worker.borrow_mut().as_mut().unwrap().accept(submission).is_err() { crate::component_runtime::fatal("ext4 worker admission"); }
            }
            let reply = {
                // Allocator exclusion only; the mailbox is not locked for I/O.
                let _mask = Mask::new(host);
                assert!(mailbox.try_lock().is_some());
                worker.borrow_mut().as_mut().unwrap().poll()
            };
            if let Some(reply) = reply {
                { let _mask = Mask::new(host); if mailbox.lock().publish(reply).is_err() { crate::component_runtime::fatal("ext4 reply identity"); } }
                wakes.set(wakes.get() + thread.wake(&replies, true));
            }
            let empty = { let _mask = Mask::new(host); mailbox.lock().outstanding() == 0 };
            if empty {
                if done.get() { break }
                thread.wait(&requests, None, &mut || !done.get() && mailbox.lock().outstanding() == 0);
            } else { thread.yield_now(); }
        }
        Exit(0)
    })).map_err(|_| "ext4 owner spawn")?;
    let mut client_task = scheduler.spawn(client_stack, client_tls, Task::new(|thread| {
        for length in 1..=16 {
            let ticket = { let _mask = Mask::new(host); mailbox.lock().submit(Request::Read { file, offset: 0, length }).ok().expect("ext4 client admission") };
            thread.wake(&requests, false);
            loop {
                let result = { let _mask = Mask::new(host); mailbox.lock().take(ticket).expect("ext4 client ticket") };
                if let Some(result) = result {
                    let _mask = Mask::new(host);
                    let SessionEvent::Read(bytes) = result.expect("ext4 client read") else { crate::component_runtime::fatal("ext4 client event"); };
                    assert_eq!(bytes.len(), length);
                    for (i, byte) in bytes.iter().enumerate() { assert_eq!(*byte, ((i * 17 + 3) % 251) as u8); }
                    operations.set(operations.get() + 1);
                    break
                }
                waits.set(waits.get() + 1);
                // Scheduler masks compare+registration. The closure holds only
                // a short mailbox guard; no completion is consumed by waiting.
                thread.wait(&replies, None, &mut || !mailbox.lock().ready(ticket).expect("ext4 wait ticket"));
            }
        }
        done.set(true);
        thread.wake(&requests, false);
        Exit(0)
    })).map_err(|_| "ext4 client spawn")?;
    drop(setup);
    if scheduler.run(100_000) != Ok(RunResult::Idle { next_deadline: None }) { crate::component_runtime::fatal("ext4 task dispatch"); }
    if scheduler.try_join(&mut client_task) != Ok(Some(Exit(0))) || scheduler.try_join(&mut owner_task) != Ok(Some(Exit(0))) { crate::component_runtime::fatal("ext4 task join"); }
    let _cleanup = Mask::new(host);
    drop(scheduler);
    if operations.get() != 16 || waits.get() == 0 || wakes.get() == 0 || mailbox.lock().outstanding() != 0 { return Err("ext4 task evidence") }
    worker.into_inner().unwrap().into_owner().map_err(|_| "ext4 task owner retained")
}
