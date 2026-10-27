//! Single-image, immortal activation. No global mutable reference survives a call.
use crate::{abi, descriptors::Descriptors, lifecycle::Lifecycle, memory::Ledger, native::*};
use core::{
    cell::UnsafeCell,
    ffi::{c_char, c_void},
    ptr,
    sync::atomic::{AtomicBool, AtomicPtr, Ordering},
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
/// Explicit logical filesystem reporting. `blocks` is ceil(length/512), not
/// physical storage allocation. `storage` selects native metadata's storage
/// value; `device` is a configured logical filesystem identity, not that value.
#[derive(Clone, Copy)]
pub struct StatPolicy {
    pub storage: u64,
    pub device: u64,
    pub principal: Principal,
    pub block_size: u64,
    pub read_mode: u32,
    pub write_mode: u32,
    pub execute_mode: u32,
    pub diagnostic_device: u64,
}
impl StatPolicy {
    fn validate(self) -> Result<()> {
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
        if m.storage != self.storage {
            return Err(Error::Unsupported);
        }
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
            FileKind::Diagnostic => 0o020000,
        };
        Ok(abi::Stat {
            device: self.device,
            inode: m.object,
            links: m.links.try_into().map_err(|_| Error::Overflow)?,
            mode: kind
                | if m.permissions.read {
                    self.read_mode
                } else {
                    0
                }
                | if m.permissions.write {
                    self.write_mode
                } else {
                    0
                }
                | if m.permissions.execute {
                    self.execute_mode
                } else {
                    0
                },
            uid: self.principal.uid,
            gid: self.principal.gid,
            special_device: if m.kind == FileKind::Diagnostic {
                self.diagnostic_device
            } else {
                0
            },
            size,
            block_size: self.block_size.try_into().map_err(|_| Error::Overflow)?,
            blocks: (m.length / 512 + u64::from(m.length % 512 != 0)) as i64,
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
#[derive(Clone, Copy)]
struct Registration {
    pointer: usize,
    task: TaskId,
}
pub(crate) struct State<B: NativeServices, const F: usize, const M: usize, const T: usize> {
    pub fds: Descriptors<B::OwnedFile, F, B::Directory>,
    pub memory: Ledger<B::Pages, M>,
    pub mappings: crate::vm::Mappings<B::Mapping, M>,
    pub lifecycle: Lifecycle,
    tcbs: [Option<Registration>; T],
    pub browser: Option<crate::browser::BrowserConfig>,
    pub cwd: Option<B::OwnedFile>,
    pub cwd_path: [u8; PATH_MAX],
    pub cwd_len: usize,
    pub umask: u32,
}
pub struct Runtime<B: NativeServices + 'static, const F: usize, const M: usize, const T: usize> {
    pub(crate) backend: &'static B,
    pub(crate) config: Config,
    busy: AtomicBool,
    state: UnsafeCell<State<B, F, M, T>>,
}
// Every state access verifies owning context and uses a checked IRQ-masked borrow.
// Shared backend operations obey NativeServices' unsafe sole-CPU contract.
unsafe impl<B: NativeServices, const F: usize, const M: usize, const T: usize> Sync
    for Runtime<B, F, M, T>
{
}
impl<B: NativeServices, const F: usize, const M: usize, const T: usize> Runtime<B, F, M, T> {
    /// # Safety
    /// All raw vectors/strings are accessible, writable, image-lifetime storage;
    /// argc/envc describe their bounds, including the trailing NULL slot. Callbacks
    /// and allocator bridge are authentic, image-lifetime, nonpanic/nonthrowing.
    /// Backend belongs to this image/CPU. The Runtime must become immortal before
    /// any export runs. Failed construction consumes/drops transferred streams.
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
            busy: AtomicBool::new(false),
            state: UnsafeCell::new(State {
                fds,
                memory: Ledger::default(),
                mappings: crate::vm::Mappings::new(),
                lifecycle: Lifecycle::default(),
                tcbs: [None; T],
                browser: None,
                cwd: None,
                cwd_path,
                cwd_len,
                umask: 0,
            }),
        })
    }
    pub(crate) fn check(&self) {
        if !self.backend.is_current_context() || self.busy.load(Ordering::Acquire) {
            self.backend.fatal();
        }
    }
    pub(crate) fn state<R>(&self, f: impl FnOnce(&mut State<B, F, M, T>) -> R) -> R {
        self.check();
        let _mask = self.backend.mask();
        if self.busy.swap(true, Ordering::AcqRel) {
            self.backend.fatal();
        }
        struct Release<'a>(&'a AtomicBool);
        impl Drop for Release<'_> {
            fn drop(&mut self) {
                self.0.store(false, Ordering::Release);
            }
        }
        let _release = Release(&self.busy);
        // Only after context and exclusive borrow checks; never passed to scheduler.
        f(unsafe { &mut *self.state.get() })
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
        self.state(|s| {
            if s.tcbs
                .iter()
                .flatten()
                .any(|r| r.pointer == pointer as usize || r.task == task)
            {
                return Err(Error::AlreadyExists);
            }
            let slot = s
                .tcbs
                .iter_mut()
                .find(|r| r.is_none())
                .ok_or(Error::HandleLimit)?;
            *slot = Some(Registration {
                pointer: pointer as usize,
                task,
            });
            Ok(())
        })
    }
    /// # Safety
    /// Task is stopped, all references and TLS accesses finished, and no name query
    /// can refer to this TCB. This does not reclaim any native/TCB memory.
    pub unsafe fn unregister_tcb(&self, pointer: *mut c_void) -> Result<()> {
        self.state(|s| {
            let slot = s
                .tcbs
                .iter_mut()
                .find(|r| r.is_some_and(|r| r.pointer == pointer as usize))
                .ok_or(Error::Missing)?;
            *slot = None;
            Ok(())
        })
    }
    pub(crate) fn task(&self, pointer: *mut c_void) -> Result<TaskId> {
        self.state(|s| {
            s.tcbs
                .iter()
                .flatten()
                .find(|r| r.pointer == pointer as usize)
                .map(|r| r.task)
                .ok_or(Error::Missing)
        })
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
