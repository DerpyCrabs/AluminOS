//! Detached kernel tasks with CPU affinity and a local join handle.
use crate::{
    acpi_host::BootstrapHost,
    arch::{
        self,
        memory::owned::{Layout, OwnedMapping},
    },
    smp_runtime,
};
use alloc::{boxed::Box, vec::Vec};
use aluminos_scheduler::{Exit, JoinHandle, SendTask, Stack, TaskTransfer, Tls, TransferLease};
use core::sync::atomic::{AtomicUsize, Ordering};
use spin::Mutex;

const INVALID: i32 = 22;
const NO_MEMORY: i32 = 12;
const TRY_AGAIN: i32 = 11;

struct WorkerStack {
    host: &'static BootstrapHost,
    mapping: Option<OwnedMapping>,
    // Keep the lifecycle home admitted through unmap, including on spawn failure.
    _lease: TransferLease,
}

// SAFETY: the unique guarded mapping stays in the scheduler slot until join.
// Bounds exclude the guard pages and no other owner can access the stack.
unsafe impl Stack for WorkerStack {
    fn bounds(&self) -> (usize, usize) {
        let mapping = self.mapping.as_ref().unwrap();
        let base = mapping.address() as usize;
        (base, base + mapping.bytes() as usize)
    }
}

impl Drop for WorkerStack {
    fn drop(&mut self) {
        let mapping = self.mapping.take().unwrap();
        drop(
            self.host
                .unmap_owned(mapping)
                .expect("native worker stack unmap"),
        );
    }
}

struct NoTls;

// SAFETY: kernel entries use no thread-local storage. A zero TP gives them
// no access to the caller's TLS and requires no backing allocation.
unsafe impl Tls for NoTls {
    fn thread_pointer(&self) -> usize {
        0
    }
}

static HANDLES: [Mutex<Vec<JoinHandle>>; arch::CPU_CAPACITY] =
    [const { Mutex::new(Vec::new()) }; arch::CPU_CAPACITY];
static RETURNING: [AtomicUsize; arch::CPU_CAPACITY] =
    [const { AtomicUsize::new(0) }; arch::CPU_CAPACITY];

/// Reap on the creating CPU. An entry can return before its CPU switches
/// stacks, so the counter is only a hint. Only try_join may release a stack.
pub(crate) fn reap_retired() {
    let Some(cpu) = arch::runtime::current_cpu_index() else {
        return;
    };
    if RETURNING[cpu].load(Ordering::Acquire) == 0 {
        return;
    }
    arch::runtime::with_local_interrupts_masked(|| {
        let scheduler = smp_runtime::homes().current().expect("native worker home");
        // A caller may have migrated between the fast check and masking.
        if scheduler.target().cpu() != Some(cpu) {
            return;
        }
        HANDLES[cpu].lock().retain_mut(|handle| {
            let exit = scheduler.try_join(handle).expect("native worker join");
            if exit.is_none() {
                return true;
            }
            RETURNING[cpu].fetch_sub(1, Ordering::Release);
            false
        });
    });
}

/// Run a kernel entry without TLS on exactly one CPU. The creating scheduler
/// owns the handle even when another CPU runs the entry and returns its zombie.
pub(crate) fn spawn_pinned(
    home: usize,
    stack_bytes: usize,
    entry: fn(usize),
    arg: usize,
) -> Result<(), i32> {
    let mask = if home < arch::CPU_CAPACITY {
        1 << home
    } else {
        0
    };
    spawn_internal(mask, stack_bytes, entry, arg)
}

pub(crate) fn spawn_migratable(
    allowed_mask: u64,
    stack_bytes: usize,
    entry: fn(usize),
    arg: usize,
) -> Result<(), i32> {
    spawn_internal(allowed_mask, stack_bytes, entry, arg)
}

fn spawn_internal(
    allowed_mask: u64,
    stack_bytes: usize,
    entry: fn(usize),
    arg: usize,
) -> Result<(), i32> {
    reap_retired();
    let mask = allowed_mask & smp_runtime::ready_mask();
    if mask == 0 {
        return Err(INVALID);
    }
    let pages = stack_bytes.div_ceil(aluminos_memory::PAGE_SIZE as usize) as u64;
    if pages == 0 || pages > arch::memory::owned::MAX_PAGES {
        return Err(INVALID);
    }
    let services = crate::application_runtime::services().ok_or(TRY_AGAIN)?;
    let frames = services.frames.allocate(pages, 1).map_err(|_| NO_MEMORY)?;
    arch::runtime::with_local_interrupts_masked(|| {
        let scheduler = smp_runtime::homes().current().map_err(|_| TRY_AGAIN)?;
        let owner = scheduler.target().cpu().ok_or(TRY_AGAIN)?;
        // Only this CPU writes its list. Reserve before the task can run and
        // keep interrupts masked through publication, without locking across spawn.
        HANDLES[owner]
            .lock()
            .try_reserve(1)
            .map_err(|_| NO_MEMORY)?;
        let prepared = scheduler.prepare_thread().map_err(|_| TRY_AGAIN)?;
        let (generation, ticket) = smp_runtime::begin_transfer(owner).map_err(|_| TRY_AGAIN)?;
        let lease = TransferLease::new(owner, generation, ticket, smp_runtime::finish_transfer);
        let mapping = services
            .host
            .map_owned(frames, Layout::Guarded)
            .map_err(|_| NO_MEMORY)?;
        let stack = WorkerStack {
            host: services.host,
            mapping: Some(mapping),
            _lease: lease,
        };
        let task = SendTask::new(move |_| {
            entry(arg);
            RETURNING[owner].fetch_add(1, Ordering::Release);
            Exit(0)
        });
        let package = TaskTransfer::new(prepared, Box::new(stack), Box::new(NoTls), task);
        let handle = scheduler
            .spawn_migratable(package, mask, 0)
            .map_err(|_| TRY_AGAIN)?;
        HANDLES[owner].lock().push(handle);
        Ok(())
    })
}
