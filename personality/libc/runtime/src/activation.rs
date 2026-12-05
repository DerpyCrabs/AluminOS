//! Single-image, immortal activation. No global mutable reference survives a call.
extern crate alloc;
use alloc::sync::Arc;
use crate::{abi, descriptors::Descriptors, lifecycle::Lifecycle, memory::Ledger, native::*};
use core::{
    ffi::{c_char, c_void},
    ptr,
    sync::atomic::{AtomicPtr, Ordering},
};

pub const PATH_MAX: usize = 4096;
pub const VECTOR_MAX: usize = 4096;
pub type Callback = unsafe extern "C" fn();
pub type EarlyFatal = extern "C" fn() -> !;
#[derive(Clone, Copy)]
pub struct Startup {
    pub argc: usize,
    pub argv: *mut *mut c_char,
    pub envc: usize,
    pub envp: *mut *mut c_char,
}
/// Personality-local mlibc allocator bridge, never a native service hook.
#[derive(Clone, Copy)]
pub struct Allocator {
    pub allocate: unsafe extern "C" fn(usize) -> *mut c_void,
    pub free: unsafe extern "C" fn(*mut c_void),
}
#[derive(Clone, Copy)]
pub struct Principal {
    pub uid: u32,
    pub gid: u32,
}
/// Explicit logical filesystem reporting. Persisted attributes, when supplied,
/// retain real ownership, mode and allocation; synthetic objects use this policy.
/// Each entry binds an admitted native storage identity to a distinct logical
/// device. These reporting bindings do not grant filesystem access: the native
/// backend must authenticate the file capability before producing metadata.
#[derive(Clone, Copy)]
pub struct StorageDevice { pub storage:u64, pub device:u64 }
/// Immutable mount identity table, shared by every stat path in this runtime.
#[derive(Clone, Copy)]
pub struct StatPolicy {
    pub volumes: &'static [StorageDevice],
    pub principal: Principal,
    pub block_size: u64,
    pub read_mode: u32,
    pub write_mode: u32,
    pub execute_mode: u32,
    pub diagnostic_device: u64,
}
impl StatPolicy {
    fn validate(self) -> Result<()> {
        if self.volumes.is_empty() || self.volumes.len()>16 || self.volumes.iter().enumerate().any(|(i,v)|
            v.device==0 || self.volumes[..i].iter().any(|old|old.storage==v.storage||old.device==v.device)) {
            return Err(Error::Invalid);
        }
        if self.block_size == 0
            || self.block_size > i64::MAX as u64
            || self.read_mode & !0o444 != 0
            || self.write_mode & !0o222 != 0
            || self.execute_mode & !0o111 != 0
        {
            return Err(Error::Invalid);
        }
        Ok(())
    }
    pub fn convert(self, m: Metadata) -> Result<abi::Stat> {
        let native_device = m.storage == 0 && matches!(m.kind, FileKind::Null | FileKind::Diagnostic);
        let device=if native_device{0}else{
            self.volumes.iter().find(|v|v.storage==m.storage).ok_or(Error::Unsupported)?.device
        };
        let size = i64::try_from(m.length).map_err(|_| Error::Overflow)?;
        let time = |t: Timestamp| -> Result<abi::Timespec> {
            if t.nanos >= 1_000_000_000 {
                return Err(Error::Io);
            }
            Ok(abi::Timespec {
                seconds: t.seconds,
                nanos: t.nanos as i64,
            })
        };
        let kind = match m.kind {
            FileKind::Regular => 0o100000,
            FileKind::Directory => 0o040000,
            FileKind::Diagnostic | FileKind::Null => 0o020000,
            FileKind::Symlink => 0o120000,
        };
        let (mode, uid, gid, blocks) = if let Some(stored) = m.stored {
            if stored.mode & !0o7777 != 0 { return Err(Error::Io) }
            (u32::from(stored.mode), stored.owner, stored.group,
                i64::try_from(stored.allocated_sectors).map_err(|_| Error::Overflow)?)
        } else {
            (if m.permissions.read { self.read_mode } else { 0 }
                | if m.permissions.write { self.write_mode } else { 0 }
                | if m.permissions.execute { self.execute_mode } else { 0 },
                self.principal.uid, self.principal.gid,
                (m.length / 512 + u64::from(m.length % 512 != 0)) as i64)
        };
        Ok(abi::Stat {
            device,
            inode: m.object,
            links: m.links.try_into().map_err(|_| Error::Overflow)?,
            mode: kind | mode,
            uid,
            gid,
            special_device: if m.kind == FileKind::Diagnostic {
                self.diagnostic_device
            } else {
                0
            },
            size,
            block_size: self.block_size.try_into().map_err(|_| Error::Overflow)?,
            blocks,
            accessed: time(m.accessed)?,
            modified: time(m.modified)?,
            changed: time(m.changed)?,
            ..abi::Stat::default()
        })
    }
}
pub struct Config {
    pub startup: Startup,
    /// Absolute, NUL-free directory path; all relative Open/path Stat use this.
    pub cwd: &'static [u8],
    pub fini: &'static [Callback],
    pub allocator: Allocator,
    pub stat: StatPolicy,
}
pub(crate) struct MemoryState<B: NativeServices, const M: usize> {
    pub memory: Ledger<B::Pages, M>,
    pub mappings: crate::vm::Mappings<B::Mapping, M>,
    pub reservations: crate::reservations::Reservations<B::Reservation, M>,
}
#[derive(Clone, Copy)]
pub(crate) enum MemoryKind { Anonymous, Mapping, Reservation }
/// Bound to the exact immortal Runtime. No slot/address is exposed before
/// publication; Drop returns capacity on every ordinary preparation failure.
pub(crate) struct MemoryReservation<'a, B: NativeServices + 'static,
    const F: usize, const M: usize, const T: usize> {
    runtime: &'a Runtime<B,F,M,T>, kind: MemoryKind, active: bool,
}
impl MemoryKind {
    fn cancel<B: NativeServices, const M: usize>(self, state: &mut MemoryState<B,M>) {
        match self {
            Self::Anonymous => state.memory.cancel_reservation(),
            Self::Mapping => state.mappings.cancel_reservation(),
            Self::Reservation => state.reservations.cancel_reservation(),
        }
    }
}
impl<B: NativeServices, const F: usize, const M: usize, const T: usize>
    MemoryReservation<'_,B,F,M,T> {
    pub(crate) fn publish<R>(mut self, publish: impl FnOnce(&mut MemoryState<B,M>) -> R) -> R {
        let runtime = self.runtime;
        runtime.memory(|state| {
            self.kind.cancel(state);
            self.active = false;
            publish(state)
        })
    }
}
impl<B: NativeServices, const F: usize, const M: usize, const T: usize>
    Drop for MemoryReservation<'_,B,F,M,T> {
    fn drop(&mut self) {
        if self.active { self.runtime.memory(|state| self.kind.cancel(state)); }
    }
}
pub(crate) struct State<B: NativeServices, const F: usize> {
    pub fds: Descriptors<B::OwnedFile, F, B::Directory>,
    pub lifecycle: Lifecycle,
    pub browser: Option<crate::browser::BrowserConfig>,
    pub cwd: Option<Arc<B::OwnedFile>>,
    pub cwd_path: [u8; PATH_MAX],
    pub cwd_len: usize,
    pub umask: u32,
}
pub struct Runtime<B: NativeServices + 'static, const F: usize, const M: usize, const T: usize> {
    pub(crate) backend: &'static B,
    pub(crate) config: Config,
    admission: crate::admission::Admission,
    state: spin::Mutex<State<B, F>>,
    memory: spin::Mutex<MemoryState<B, M>>,
    memory_admission: crate::admission::Admission,
    threads: crate::threads::Registry<T>,
}
// All shared metadata has mutex exclusion; local reentry has a separate guard.
// This does not widen backend resource lifetimes or CPU admission.
// Shared backend operations and resource transfer obey NativeServices' unsafe contract.
unsafe impl<B: NativeServices, const F: usize, const M: usize, const T: usize> Sync
    for Runtime<B, F, M, T>
{
}
impl<B: NativeServices, const F: usize, const M: usize, const T: usize> Runtime<B, F, M, T> {
    /// # Safety
    /// All raw vectors/strings are accessible, writable, image-lifetime storage;
    /// argc/envc describe their bounds, including the trailing NULL slot. Callbacks
    /// and allocator bridge are authentic, image-lifetime, nonpanic/nonthrowing.
    /// Backend belongs to this image and its explicitly admitted CPUs. The Runtime must become immortal before
    /// any export runs. Failed construction consumes/drops transferred streams.
    // Metadata uses the enclosing Rust allocator before libc ABI publication;
    // this must be independent of this runtime's own foreign allocation ledger.
    pub unsafe fn new(
        backend: &'static B,
        config: Config,
        streams: [Option<(B::OwnedFile, Access)>; 3],
    ) -> Result<Self> {
        if !backend.is_current_context() {
            return Err(Error::Denied);
        }
        let _mask = backend.mask();
        config.stat.validate()?;
        if config.cwd.first() != Some(&b'/')
            || config.cwd.len() >= PATH_MAX
            || config.cwd.contains(&0)
            || config.fini.len() > VECTOR_MAX
            || F < 3
        {
            return Err(Error::Invalid);
        }
        unsafe {
            validate_vectors(config.startup)?;
        }
        let mut fds = Descriptors::default();
        for (fd, stream) in streams.into_iter().enumerate() {
            if let Some((file, access)) = stream {
                fds.adopt(fd as i32, file, access)?;
            }
        }
        let mut cwd_path = [0; PATH_MAX];
        cwd_path[..config.cwd.len()].copy_from_slice(config.cwd);
        let cwd_len = config.cwd.len();
        Ok(Self {
            backend,
            config,
            admission: crate::admission::Admission::new(),
            memory_admission: crate::admission::Admission::new(),
            memory: spin::Mutex::new(MemoryState {
                memory: Ledger::try_new()?, mappings: crate::vm::Mappings::try_new()?,
                reservations: crate::reservations::Reservations::try_new()?,
            }),
            threads: crate::threads::Registry::new(),
            state: spin::Mutex::new(State {
                fds,
                lifecycle: Lifecycle::default(),
                browser: None,
                cwd: None,
                cwd_path,
                cwd_len,
                umask: 0,
            }),
        })
    }
    fn cpu(&self) -> usize {
        if !self.backend.is_current_context() { self.backend.fatal(); }
        self.backend.current_cpu().unwrap_or_else(|| self.backend.fatal())
    }
    /// Retire process filesystem capabilities and cached anonymous backing after finalizers.
    /// Native file drops enqueue retirement; the supervisor must still drain
    /// the filesystem owner before claiming a clean unmount.
    ///
    /// # Safety
    /// All application tasks and file operations must be quiescent. After a
    /// successful call no application may use this runtime again.
    pub unsafe fn retire_files(&self)->Result<()> {
        self.state(|s|{
            if s.lifecycle.state()!=crate::lifecycle::State::Finished{return Err(Error::Busy)}
            s.fds.retire(|file|self.backend.descriptor_closed(file))?;s.cwd=None;Ok(())
        })?;
        drop(self.memory(|state| state.memory.retire_cached()));
        Ok(())
    }
    /// Close filesystem capabilities and cached anonymous backing at libc Exit.
    /// Normal exit has already run callbacks; _Exit/quick_exit deliberately
    /// skip some or all callbacks. This never invokes application code.
    /// Deferred native closes still require the filesystem owner to drain.
    ///
    /// # Safety
    /// All other application tasks and file operations are quiescent. The
    /// calling task must immediately terminate and no application or finalizer
    /// may ever reenter this runtime after success (including skipped fini).
    pub unsafe fn retire_files_on_exit(&self)->Result<()> {
        self.state(|s|->Result<()>{s.fds.retire(|file|self.backend.descriptor_closed(file))?;s.cwd=None;Ok(())})?;
        drop(self.memory(|state| state.memory.retire_cached()));
        Ok(())
    }
    pub(crate) fn check(&self) {
        // Mask local interrupts so a migratable task cannot switch CPUs
        // between reading `self.cpu()` and testing `self.admission.is_idle(cpu)`.
        let _mask = self.backend.mask();
        if !self.admission.is_idle(self.cpu()) { self.backend.fatal(); }
    }
    pub(crate) fn state<R>(&self, f: impl FnOnce(&mut State<B, F>) -> R) -> R {
        let _mask = self.backend.mask();
        let _entry = self.admission.enter(self.cpu()).unwrap_or_else(|_| self.backend.fatal());
        let mut state = self.state.lock();
        f(&mut state)
    }
    /// One bounded transaction over both memory owner tables. No scheduler,
    /// foreign callback or retained guard may cross this scope (ADR0116).
    pub(crate) fn memory<R>(&self, f: impl FnOnce(&mut MemoryState<B, M>) -> R) -> R {
        let _mask = self.backend.mask();
        let cpu = self.cpu();
        if !self.admission.is_idle(cpu) { self.backend.fatal(); }
        let _entry = self.memory_admission.enter(cpu).unwrap_or_else(|_| self.backend.fatal());
        let mut memory = self.memory.lock();
        f(&mut memory)
    }
    pub(crate) fn reserve_memory(&self, kind: MemoryKind) -> Result<MemoryReservation<'_,B,F,M,T>> {
        self.memory(|state| match kind {
            MemoryKind::Anonymous => state.memory.reserve(),
            MemoryKind::Mapping => state.mappings.reserve(),
            MemoryKind::Reservation => state.reservations.reserve(),
        })?;
        Ok(MemoryReservation { runtime: self, kind, active: true })
    }
    pub(crate) fn allocate_memory(&self, size: usize, alignment: usize) -> Result<core::ptr::NonNull<u8>> {
        let plan = crate::memory::Plan::new(size, alignment)?;
        let reservation = self.reserve_memory(MemoryKind::Anonymous).map_err(|error| {
            self.backend.diagnostic(b"AluminOS: libc anonymous allocation ledger full\n");
            error
        })?;
        let owner = match self.memory(|state| state.memory.take_cached(plan)) {
            Some(owner) => {
                // Potentially large zeroing happens with no metadata lock/mask;
                // this affine owner has neither a live index entry nor pins.
                owner.into_zeroed()
            },
            None => plan.prepare(self.backend)?,
        };
        Ok(reservation.publish(|state| state.memory.publish(self.backend, owner, plan)))
    }
    /// Pins span the backend operation, but metadata locks and masks do not.
    pub(crate) fn with_pinned_memory<R>(&self, address: usize, bytes: usize,
        operation: impl FnOnce() -> Result<R>,
    ) -> Result<R> {
        let (pin, vm_pin, reserved_pin) = self.memory(|s| {
            let pin = s.memory.pin(address, bytes)?;
            match s.mappings.pin(address, bytes) {
                Ok(vm_pin) => match s.reservations.pin(address, bytes) {
                    Ok(reserved_pin) => Ok((pin, vm_pin, reserved_pin)),
                    Err(error) => {
                        if let Some(index) = pin { s.memory.unpin(index)?; }
                        if let Some(index) = vm_pin { s.mappings.unpin(index)?; }
                        Err(error)
                    }
                },
                Err(error) => { if let Some(index) = pin { s.memory.unpin(index)?; } Err(error) }
            }
        })?;
        let result = operation();
        let unpinned = self.memory(|s| {
            if let Some(index) = pin { s.memory.unpin(index)?; }
            if let Some(index) = vm_pin { s.mappings.unpin(index)?; }
            if let Some(index) = reserved_pin { s.reservations.unpin(index)?; }
            Ok::<(), Error>(())
        });
        if unpinned.is_err() { self.backend.fatal(); }
        result
    }
    /// Execute the parent's actual retained preinit + sorted init slices once.
    /// # Safety
    /// Real initial TLS/TCB/FS/canary are ready; callbacks cannot unwind/throw and
    /// remain mapped. No whole-image shutdown races this initialization.
    pub unsafe fn initialize(&self, preinit: &[Callback], init: &[Callback]) -> Result<()> {
        if preinit.len() > VECTOR_MAX || init.len() > VECTOR_MAX {
            return Err(Error::Invalid);
        }
        self.state(|s| s.lifecycle.begin_start())?;
        for callback in preinit.iter().chain(init) {
            unsafe {
                callback();
            }
        }
        self.state(|s| s.lifecycle.complete_start(true))
    }
    pub(crate) fn fini(&self) {
        let run = self
            .state(|s| s.lifecycle.begin_fini())
            .unwrap_or_else(|_| self.backend.fatal());
        if run {
            for callback in self.config.fini.iter().rev() {
                unsafe {
                    callback();
                }
            }
            if self.state(|s| s.lifecycle.complete_fini()).is_err() {
                self.backend.fatal();
            }
        }
    }
    /// # Safety
    /// The pointer is an authentic, live upstream TCB for this assigned native task.
    /// Do not recycle its address while registered or executing C code.
    pub unsafe fn register_tcb(&self, pointer: *mut c_void, task: TaskId) -> Result<()> {
        crate::boundary::valid(pointer, 1)?;
        if pointer as usize % 8 != 0 {
            return Err(Error::Invalid);
        }
        let _mask = self.backend.mask();
        if !self.admission.is_idle(self.cpu()) { self.backend.fatal(); }
        self.threads.insert(pointer as usize, task)
    }
    /// # Safety
    /// Task is stopped, all references and TLS accesses finished, and no name query
    /// can refer to this TCB. This does not reclaim any native/TCB memory.
    pub unsafe fn unregister_tcb(&self, pointer: *mut c_void) -> Result<()> {
        let _mask = self.backend.mask();
        if !self.admission.is_idle(self.cpu()) { self.backend.fatal(); }
        self.threads.remove(pointer as usize)
    }
    pub(crate) fn task(&self, pointer: *mut c_void) -> Result<TaskId> {
        let _mask = self.backend.mask();
        if !self.admission.is_idle(self.cpu()) { self.backend.fatal(); }
        self.threads.task(pointer as usize)
    }
}
pub struct Activation<B: NativeServices + 'static, const F: usize, const M: usize, const T: usize> {
    pointer: AtomicPtr<Runtime<B, F, M, T>>,
    fatal: EarlyFatal,
}
impl<B: NativeServices, const F: usize, const M: usize, const T: usize> Activation<B, F, M, T> {
    pub const fn new(fatal: EarlyFatal) -> Self {
        Self {
            pointer: AtomicPtr::new(ptr::null_mut()),
            fatal,
        }
    }
    /// Publish once; no reset/unload exists. The runtime is immortal.
    pub fn install(&self, runtime: &'static Runtime<B, F, M, T>) -> Result<()> {
        runtime.check();
        self.pointer
            .compare_exchange(
                ptr::null_mut(),
                ptr::from_ref(runtime).cast_mut(),
                Ordering::Release,
                Ordering::Relaxed,
            )
            .map(|_| ())
            .map_err(|_| Error::Busy)
    }
    pub fn get(&self) -> &'static Runtime<B, F, M, T> {
        let p = self.pointer.load(Ordering::Acquire);
        if p.is_null() {
            (self.fatal)();
        }
        let runtime = unsafe { &*p };
        runtime.check();
        runtime
    }
}
unsafe fn validate_vectors(v: Startup) -> Result<()> {
    if v.argc > i32::MAX as usize || v.argc > VECTOR_MAX || v.envc > VECTOR_MAX {
        return Err(Error::Invalid);
    }
    for (pointer, count) in [(v.argv, v.argc), (v.envp, v.envc)] {
        crate::boundary::valid(pointer, count + 1)?;
        if !unsafe { pointer.add(count).read() }.is_null() {
            return Err(Error::Invalid);
        }
        for i in 0..count {
            unsafe {
                crate::boundary::string(pointer.add(i).read(), PATH_MAX)?;
            }
        }
    }
    Ok(())
}
