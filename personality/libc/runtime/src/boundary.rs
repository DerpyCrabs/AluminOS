//! C caller memory is trusted native image memory. Reject NULL/alignment/overflow
//! before forming references; valid nonnull pointers must actually be accessible.
use crate::{
    abi::{self, Stat, Timespec},
    activation::{PATH_MAX, Runtime},
    descriptors::SeekFrom,
    native::*,
    services::Services,
};
use core::{
    ffi::{c_char, c_void},
    mem::{align_of, size_of},
    ptr::{self, NonNull},
    sync::atomic::AtomicI32,
};
pub(crate) fn valid<T>(pointer: *const T, count: usize) -> Result<()> {
    let bytes = count.checked_mul(size_of::<T>()).ok_or(Error::Invalid)?;
    if bytes > isize::MAX as usize
        || pointer.is_null()
        || pointer as usize % align_of::<T>() != 0
        || (pointer as usize).checked_add(bytes).is_none()
    {
        return Err(Error::Invalid);
    }
    Ok(())
}
pub(crate) unsafe fn string<'a>(pointer: *const c_char, max: usize) -> Result<&'a [u8]> {
    valid(pointer, 1)?;
    for len in 0..max {
        (pointer as usize).checked_add(len).ok_or(Error::Invalid)?;
        if unsafe { pointer.add(len).read() } == 0 {
            return Ok(unsafe { core::slice::from_raw_parts(pointer.cast(), len) });
        }
    }
    Err(Error::NameTooLong)
}
pub(crate) unsafe fn input<'a>(pointer: *const c_void, len: usize) -> Result<&'a [u8]> {
    if len == 0 {
        return Ok(&[]);
    }
    valid(pointer.cast::<u8>(), len)?;
    Ok(unsafe { core::slice::from_raw_parts(pointer.cast(), len) })
}
pub(crate) unsafe fn output<'a>(pointer: *mut c_void, len: usize) -> Result<&'a mut [u8]> {
    if len == 0 {
        return Ok(&mut []);
    }
    valid(pointer.cast::<u8>(), len)?;
    Ok(unsafe { core::slice::from_raw_parts_mut(pointer.cast(), len) })
}
pub(crate) fn code(result: Result<()>) -> i32 {
    result.map(|_| 0).unwrap_or_else(abi::errno)
}
pub(crate) fn absolute<'a>(
    cwd: &[u8],
    path: &'a [u8],
    scratch: &'a mut [u8; PATH_MAX],
) -> Result<&'a [u8]> {
    if path.is_empty() {
        return Err(Error::Missing);
    }
    if path[0] == b'/' {
        return Ok(path);
    }
    let separator = usize::from(cwd.last() != Some(&b'/'));
    let len = cwd
        .len()
        .checked_add(separator)
        .and_then(|n| n.checked_add(path.len()))
        .ok_or(Error::NameTooLong)?;
    if len >= PATH_MAX {
        return Err(Error::NameTooLong);
    }
    scratch[..cwd.len()].copy_from_slice(cwd);
    if separator != 0 {
        scratch[cwd.len()] = b'/';
    }
    scratch[cwd.len() + separator..len].copy_from_slice(path);
    Ok(&scratch[..len])
}
impl<B: NativeServices, const F: usize, const M: usize, const T: usize> Runtime<B, F, M, T> {
    /// Every unsafe method below requires C arguments to refer to live accessible
    /// image memory of the declared extent; output ranges must not overlap inputs
    /// or each other. No other task accesses a mutable output during the call.
    pub unsafe fn anon_allocate(&self, size: usize, out: *mut *mut c_void) -> i32 {
        self.check();
        code((|| {
            valid(out, 1)?;
            let p = self.allocate_memory(size, crate::memory::PAGE_BYTES)?;
            unsafe { out.write(p.as_ptr().cast()) };
            Ok(())
        })())
    }
    pub unsafe fn anon_allocate_aligned(&self, size: usize, alignment: usize, out: *mut *mut c_void) -> i32 {
        self.check();
        code((|| {
            valid(out, 1)?;
            let p = self.allocate_memory(size, alignment)?;
            unsafe { out.write(p.as_ptr().cast()) };
            Ok(())
        })())
    }
    pub unsafe fn anon_free(&self, p: *mut c_void, size: usize) -> i32 {
        self.check();
        code((|| {
            let p = NonNull::new(p.cast()).ok_or(Error::Invalid)?;
            // Native unmap/frame retirement may schedule; detach under the
            // ledger lock and release evicted backing after leaving it.
            let retired = self.memory(|s| unsafe { s.memory.retire(p, size) })?;
            drop(retired);
            Ok(())
        })())
    }
    pub unsafe fn open(&self, path: *const c_char, flags: i32, mode: u32, out: *mut i32) -> i32 {
        unsafe { self.openat(-100, path, flags, mode, out) }
    }
    pub fn descriptor_is_unique(&self, fd: i32) -> bool {
        self.check();
        self.state(|state| state.fds.is_unique(fd)).unwrap_or(false)
    }
    pub fn close(&self, fd: i32) -> i32 {
        self.check();
        code(self.state(|s| s.fds.close(fd,|file|self.backend.descriptor_closed(file))))
    }
    pub fn dup2(&self, fd: i32, flags: i32, newfd: i32) -> i32 {
        self.check();
        code(
            abi::dup_flags(flags)
                .and_then(|cloexec| self.state(|s| s.fds.dup2(fd, newfd, cloexec,|file|self.backend.descriptor_closed(file)))),
        )
    }
    pub unsafe fn read(&self, fd: i32, buffer: *mut c_void, count: usize, out: *mut isize) -> i32 {
        self.check();
        code((|| {
            valid(out, 1)?;
            let buffer = unsafe { output(buffer, count) }?;
            let n = self.file_io(fd, |file| file.read(self.backend, buffer))?;
            unsafe { out.write(n as isize) };
            Ok(())
        })())
    }
    pub unsafe fn write(
        &self,
        fd: i32,
        buffer: *const c_void,
        count: usize,
        out: *mut isize,
    ) -> i32 {
        self.check();
        code((|| {
            valid(out, 1)?;
            let buffer = unsafe { input(buffer, count) }?;
            let n = self.file_io(fd, |file| file.write(self.backend, buffer))?;
            unsafe { out.write(n as isize) };
            Ok(())
        })())
    }
    pub unsafe fn seek(&self, fd: i32, offset: i64, whence: i32, out: *mut i64) -> i32 {
        self.check();
        code((|| {
            valid(out, 1)?;
            let origin = match whence {
                0 => SeekFrom::Start,
                1 => SeekFrom::Current,
                2 => SeekFrom::End,
                _ => return Err(Error::Invalid),
            };
            let n = self.file_io(fd, |file| file.seek(self.backend, offset, origin))?;
            unsafe { out.write(n as i64) };
            Ok(())
        })())
    }
    pub fn isatty(&self, fd: i32) -> i32 {
        self.check();
        code((|| {
            let file = self.state(|s| s.fds.pin(fd))?;
            let result = self.backend.is_terminal(&file);
            { let _mask = self.backend.mask(); drop(file); }
            result.and_then(|yes| if yes { Ok(()) } else { Err(Error::NotTerminal) })
        })())
    }
    pub unsafe fn stat(
        &self,
        target: i32,
        fd: i32,
        path: *const c_char,
        flags: i32,
        out: *mut Stat,
    ) -> i32 {
        self.check();
        code((|| {
            valid(out, 1)?;
            if flags & !(0x100 | 0x800 | 0x1000) != 0 {
                return Err(Error::Invalid);
            }
            let m = match target {
                2 => {
                    if flags != 0 {
                        return Err(Error::Invalid);
                    }
                    self.descriptor_metadata(fd)?
                }
                1 | 3 => {
                    let bytes = if target == 3 && flags & 0x1000 != 0 && path.is_null() {
                        &[][..]
                    } else {
                        unsafe { string(path, PATH_MAX) }?
                    };
                    if bytes.is_empty() && (target != 3 || flags & 0x1000 == 0) {
                        return Err(Error::Missing);
                    }
                    self.metadata_at(
                        if target == 1 { -100 } else { fd },
                        bytes,
                        flags & 0x100 == 0,
                    )?
                }
                _ => return Err(Error::Invalid),
            };
            let value = self.config.stat.convert(m)?;
            unsafe { out.write(value) };
            Ok(())
        })())
    }
    pub unsafe fn fd_to_path(&self, fd: i32, out: *mut *mut c_char) -> i32 {
        self.check();
        code((|| {
            valid(out, 1)?;
            let mut path = [0u8; PATH_MAX];
            let file = self.state(|s| s.fds.pin(fd))?;
            let result = self.backend.file_path(&file, &mut path);
            { let _mask = self.backend.mask(); drop(file); }
            let len = result?;
            if len >= PATH_MAX || path[..len].contains(&0) {
                return Err(Error::Io);
            }
            // No state borrow/mask survives this mlibc allocator call. It may allocate
            // pages, wait or yield through these same C wrappers on this task.
            let p = unsafe { (self.config.allocator.allocate)(len + 1) }.cast::<u8>();
            if p.is_null() {
                return Err(Error::Exhausted);
            }
            unsafe {
                ptr::copy_nonoverlapping(path.as_ptr(), p, len);
                p.add(len).write(0);
                out.write(p.cast());
            }
            Ok(())
        })())
    }
    pub unsafe fn clock_get(&self, id: i32, seconds: *mut i64, nanos: *mut i64) -> i32 {
        self.check();
        code((|| {
            valid(seconds, 1)?;
            valid(nanos, 1)?;
            if seconds == nanos {
                return Err(Error::Invalid);
            }
            let time = Services(self.backend).clock(id)?;
            unsafe {
                seconds.write(time.seconds);
                nanos.write(time.nanos)
            };
            Ok(())
        })())
    }
    pub unsafe fn entropy(&self, buffer: *mut c_void, len: usize) -> i32 {
        self.check();
        code((|| {
            let buffer = unsafe { output(buffer, len) }?;
            self.backend.entropy(buffer)
        })())
    }
    pub unsafe fn futex_wait(&self, p: *mut i32, expected: i32, time: *const Timespec) -> i32 {
        self.check();
        code((|| {
            valid(p, 1)?;
            let timeout = if time.is_null() {
                None
            } else {
                valid(time, 1)?;
                Some(abi::timeout(unsafe { time.read() })?)
            };
            self.with_pinned_memory(p as usize, 4, || {
                self.backend.compare_park(unsafe { &*p.cast::<AtomicI32>() }, expected, timeout)
            })
        })())
    }
    pub unsafe fn futex_wake(&self, p: *mut i32, all: bool) -> i32 {
        let count = unsafe { self.futex_wake_count(p, all) };
        if count < 0 { -count } else { 0 }
    }
    pub unsafe fn futex_wake_count(&self, p: *mut i32, all: bool) -> i32 {
        self.check();
        let result = (|| {
            valid(p, 1)?;
            self.with_pinned_memory(p as usize, 4, || {
                self.backend.wake(
                    unsafe { &*p.cast::<AtomicI32>() },
                    if all { Wake::All } else { Wake::One },
                )
            })
        })();
        match result {
            Ok(count) => i32::try_from(count).unwrap_or(i32::MAX),
            Err(error) => -abi::errno(error),
        }
    }
    pub unsafe fn set_thread_name(&self, tcb: *mut c_void, name: *const c_char) -> i32 {
        self.check();
        let result = self.task(tcb).and_then(|task| {
            self.backend.set_task_name(task, unsafe { string(name, 16) }?)
        });
        match result {
            Ok(()) => 0,
            Err(Error::Missing) => 3,
            Err(Error::NameTooLong) => 34,
            Err(error) => abi::errno(error),
        }
    }
    pub unsafe fn thread_name(&self, tcb: *mut c_void, out: *mut c_char, size: usize) -> i32 {
        self.check();
        let result = (|| {
            if size == 0 {
                return Err(Error::Invalid);
            }
            valid(out, size)?;
            let task = self.task(tcb)?;
            let mut name = [0u8; PATH_MAX];
            let len = self.backend.task_name(task, &mut name)?;
            if len >= PATH_MAX || name[..len].contains(&0) {
                return Err(Error::Io);
            }
            if len >= size {
                return Err(Error::NameTooLong);
            }
            unsafe {
                ptr::copy_nonoverlapping(name.as_ptr(), out.cast(), len);
                out.add(len).write(0);
            }
            Ok(())
        })();
        match result {
            Ok(()) => 0,
            Err(Error::Missing) => 3,
            Err(Error::NameTooLong) => 34,
            Err(error) => abi::errno(error),
        }
    }
    pub unsafe fn startup(
        &self,
        argc: *mut i32,
        argv: *mut *mut *mut c_char,
        envp: *mut *mut *mut c_char,
    ) {
        self.check();
        if valid(argc, 1).is_err()
            || valid(argv, 1).is_err()
            || valid(envp, 1).is_err()
            || argv == envp
        {
            self.backend.fatal();
        }
        // Vectors were validated once at activation; repeat queries are idempotent.
        let v = self.config.startup;
        unsafe {
            argc.write(v.argc as i32);
            argv.write(v.argv);
            envp.write(v.envp);
        }
    }
    pub unsafe fn log(&self, message: *const c_char) {
        self.check();
        match unsafe { string(message, 65536) } {
            Ok(bytes) => self.backend.diagnostic(bytes),
            Err(_) => self.backend.fatal(),
        }
    }
    pub fn panic(&self) -> ! {
        self.check();
        self.backend.fatal()
    }
    pub fn get_pid(&self) -> i32 {
        self.check();
        self.backend.component_id().get() as i32
    }
    pub fn get_ppid(&self)->i32{self.check();self.backend.parent_component_id().map_or(0,|id|id.get() as i32)}
    pub fn futex_tid(&self) -> i32 {
        self.check();
        self.backend.task_id().get() as i32
    }
    pub fn yield_now(&self) {
        self.check();
        self.backend.yield_now()
    }
    pub fn thread_exit(&self) -> ! {
        self.check();
        self.backend.exit_task()
    }
    pub fn finalize(&self) {
        self.check();
        self.fini()
    }
}
