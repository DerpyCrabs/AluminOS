//! Instantiate once in the actual parent backend module. `extern "C"` enforces
//! Rust's non-unwinding boundary even when the surrounding image uses unwind.
//! Backend/bridge/callback contracts forbid panics; explicit invariants use fatal.
#[macro_export]
macro_rules! export_runtime {
    ($slot:ident, $backend:ty, $fds:expr, $pages:expr, $tcbs:expr, $fatal:path) => {
        pub static $slot: $crate::activation::Activation<$backend, $fds, $pages, $tcbs> =
            $crate::activation::Activation::new($fatal);
        #[unsafe(no_mangle)]
        pub extern "C" fn aluminos_libc_descriptor_is_unique(fd: i32) -> bool {
            $slot.get().descriptor_is_unique(fd)
        }
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn aluminos_libc_v1_AnonReserve(size: usize, alignment: usize, out: *mut *mut core::ffi::c_void) -> i32 {
            unsafe { $slot.get().anon_reserve(size, alignment, out) }
        }
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn aluminos_libc_v1_AnonCommit(pointer: *mut core::ffi::c_void, size: usize) -> i32 {
            unsafe { $slot.get().anon_commit(pointer, size) }
        }
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn aluminos_libc_v1_AnonDecommit(pointer: *mut core::ffi::c_void, size: usize) -> i32 {
            unsafe { $slot.get().anon_decommit(pointer, size) }
        }
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn aluminos_libc_v1_AnonRelease(pointer: *mut core::ffi::c_void, size: usize) -> i32 {
            unsafe { $slot.get().anon_release(pointer, size) }
        }
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn aluminos_libc_v1_VmMap(hint: *mut core::ffi::c_void, size: usize, prot: i32, flags: i32, fd: i32, offset: i64, out: *mut *mut core::ffi::c_void) -> i32 {
            unsafe { $slot.get().vm_map(hint, size, prot, flags, fd, offset, out) }
        }
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn aluminos_libc_v1_VmProtect(pointer: *mut core::ffi::c_void, size: usize, prot: i32) -> i32 {
            unsafe { $slot.get().vm_protect(pointer, size, prot) }
        }
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn aluminos_libc_v1_VmUnmap(pointer: *mut core::ffi::c_void, size: usize) -> i32 {
            unsafe { $slot.get().vm_unmap(pointer, size) }
        }
        #[unsafe(no_mangle)]
        #[allow(unused_unsafe)]
        pub unsafe extern "C" fn aluminos_libc_v1_AnonAllocate(
            size: usize,
            out: *mut *mut core::ffi::c_void,
        ) -> i32 {
            unsafe { $slot.get().anon_allocate(size, out) }
        }
        #[unsafe(no_mangle)]
        #[allow(unused_unsafe)]
        pub unsafe extern "C" fn aluminos_libc_v1_AnonAllocateAligned(
            size: usize,
            alignment: usize,
            out: *mut *mut core::ffi::c_void,
        ) -> i32 {
            unsafe { $slot.get().anon_allocate_aligned(size, alignment, out) }
        }
        #[unsafe(no_mangle)]
        #[allow(unused_unsafe)]
        pub unsafe extern "C" fn aluminos_libc_v1_AnonFree(
            pointer: *mut core::ffi::c_void,
            size: usize,
        ) -> i32 {
            unsafe { $slot.get().anon_free(pointer, size) }
        }
        #[unsafe(no_mangle)]
        #[allow(unused_unsafe)]
        pub unsafe extern "C" fn aluminos_libc_v1_Open(
            path: *const core::ffi::c_char,
            flags: i32,
            mode: u32,
            out: *mut i32,
        ) -> i32 {
            unsafe { $slot.get().open(path, flags, mode, out) }
        }
        #[unsafe(no_mangle)]
        #[allow(unused_unsafe)]
        pub unsafe extern "C" fn aluminos_libc_v1_Close(fd: i32) -> i32 {
            unsafe { $slot.get().close(fd) }
        }
        #[unsafe(no_mangle)]
        #[allow(unused_unsafe)]
        pub unsafe extern "C" fn aluminos_libc_v1_Dup2(fd: i32, flags: i32, newfd: i32) -> i32 {
            unsafe { $slot.get().dup2(fd, flags, newfd) }
        }
        #[unsafe(no_mangle)]
        #[allow(unused_unsafe)]
        pub unsafe extern "C" fn aluminos_libc_v1_Read(
            fd: i32,
            buffer: *mut core::ffi::c_void,
            count: usize,
            out: *mut isize,
        ) -> i32 {
            unsafe { $slot.get().read(fd, buffer, count, out) }
        }
        #[unsafe(no_mangle)]
        #[allow(unused_unsafe)]
        pub unsafe extern "C" fn aluminos_libc_v1_Write(
            fd: i32,
            buffer: *const core::ffi::c_void,
            count: usize,
            out: *mut isize,
        ) -> i32 {
            unsafe { $slot.get().write(fd, buffer, count, out) }
        }
        #[unsafe(no_mangle)]
        #[allow(unused_unsafe)]
        pub unsafe extern "C" fn aluminos_libc_v1_Seek(
            fd: i32,
            offset: i64,
            whence: i32,
            out: *mut i64,
        ) -> i32 {
            unsafe { $slot.get().seek(fd, offset, whence, out) }
        }
        #[unsafe(no_mangle)]
        #[allow(unused_unsafe)]
        pub unsafe extern "C" fn aluminos_libc_v1_Isatty(fd: i32) -> i32 {
            unsafe { $slot.get().isatty(fd) }
        }
        #[unsafe(no_mangle)]
        #[allow(unused_unsafe)]
        pub unsafe extern "C" fn aluminos_libc_v1_Stat(
            target: i32,
            fd: i32,
            path: *const core::ffi::c_char,
            flags: i32,
            out: *mut $crate::abi::Stat,
        ) -> i32 {
            unsafe { $slot.get().stat(target, fd, path, flags, out) }
        }
        #[unsafe(no_mangle)]
        #[allow(unused_unsafe)]
        pub unsafe extern "C" fn aluminos_libc_v1_FdToPath(
            fd: i32,
            out: *mut *mut core::ffi::c_char,
        ) -> i32 {
            unsafe { $slot.get().fd_to_path(fd, out) }
        }
        #[unsafe(no_mangle)]
        #[allow(unused_unsafe)]
        pub unsafe extern "C" fn aluminos_libc_v1_ClockGet(
            id: i32,
            seconds: *mut i64,
            nanos: *mut i64,
        ) -> i32 {
            unsafe { $slot.get().clock_get(id, seconds, nanos) }
        }
        #[unsafe(no_mangle)]
        #[allow(unused_unsafe)]
        pub unsafe extern "C" fn aluminos_libc_v1_GetEntropy(
            buffer: *mut core::ffi::c_void,
            len: usize,
        ) -> i32 {
            unsafe { $slot.get().entropy(buffer, len) }
        }
        #[unsafe(no_mangle)]
        #[allow(unused_unsafe)]
        pub unsafe extern "C" fn aluminos_libc_v1_FutexWait(
            pointer: *mut i32,
            expected: i32,
            time: *const $crate::abi::Timespec,
        ) -> i32 {
            unsafe { $slot.get().futex_wait(pointer, expected, time) }
        }
        #[unsafe(no_mangle)]
        #[allow(unused_unsafe)]
        pub unsafe extern "C" fn aluminos_libc_v1_FutexWake(pointer: *mut i32, all: bool) -> i32 {
            unsafe { $slot.get().futex_wake(pointer, all) }
        }
        #[unsafe(no_mangle)]
        #[allow(unused_unsafe)]
        pub unsafe extern "C" fn aluminos_libc_v1_FutexWakeCount(pointer: *mut i32, all: bool) -> i32 {
            unsafe { $slot.get().futex_wake_count(pointer, all) }
        }
        #[unsafe(no_mangle)]
        #[allow(unused_unsafe)]
        pub unsafe extern "C" fn aluminos_libc_v1_ThreadGetname(
            tcb: *mut core::ffi::c_void,
            name: *mut core::ffi::c_char,
            size: usize,
        ) -> i32 {
            unsafe { $slot.get().thread_name(tcb, name, size) }
        }
        #[unsafe(no_mangle)]
        #[allow(unused_unsafe)]
        pub unsafe extern "C" fn aluminos_libc_v1_Startup(
            argc: *mut i32,
            argv: *mut *mut *mut core::ffi::c_char,
            envp: *mut *mut *mut core::ffi::c_char,
        ) -> () {
            unsafe { $slot.get().startup(argc, argv, envp) }
        }
        #[unsafe(no_mangle)]
        #[allow(unused_unsafe)]
        pub unsafe extern "C" fn aluminos_libc_v1_LibcLog(message: *const core::ffi::c_char) -> () {
            unsafe { $slot.get().log(message) }
        }
        #[unsafe(no_mangle)]
        #[allow(unused_unsafe)]
        pub unsafe extern "C" fn aluminos_libc_v1_LibcPanic() -> ! {
            unsafe { $slot.get().panic() }
        }
        #[unsafe(no_mangle)]
        #[allow(unused_unsafe)]
        pub unsafe extern "C" fn aluminos_libc_v1_GetPid() -> i32 {
            unsafe { $slot.get().get_pid() }
        }
        #[unsafe(no_mangle)]
        #[allow(unused_unsafe)]
        pub unsafe extern "C" fn aluminos_libc_v1_GetPpid()->i32{unsafe{$slot.get().get_ppid()}}
        #[unsafe(no_mangle)]
        #[allow(unused_unsafe)]
        pub unsafe extern "C" fn aluminos_libc_v1_Readv(fd:i32,vectors:*const $crate::vectored::IoVec,count:i32,out:*mut isize)->i32{unsafe{$slot.get().vectored(fd,vectors,count,out,false)}}
        #[unsafe(no_mangle)]
        #[allow(unused_unsafe)]
        pub unsafe extern "C" fn aluminos_libc_v1_Writev(fd:i32,vectors:*const $crate::vectored::IoVec,count:i32,out:*mut isize)->i32{unsafe{$slot.get().vectored(fd,vectors,count,out,true)}}
        #[unsafe(no_mangle)]
        #[allow(unused_unsafe)]
        pub unsafe extern "C" fn aluminos_libc_v1_FutexTid() -> i32 {
            unsafe { $slot.get().futex_tid() }
        }
        #[unsafe(no_mangle)]
        #[allow(unused_unsafe)]
        pub unsafe extern "C" fn aluminos_libc_v1_Yield() -> () {
            unsafe { $slot.get().yield_now() }
        }
        #[unsafe(no_mangle)]
        #[allow(unused_unsafe)]
        pub unsafe extern "C" fn aluminos_libc_v1_ThreadExit() -> ! {
            unsafe { $slot.get().thread_exit() }
        }
        #[unsafe(no_mangle)]
        #[allow(unused_unsafe)]
        pub unsafe extern "C" fn aluminos_libc_v1_Fini() -> () {
            unsafe { $slot.get().finalize() }
        }
        #[unsafe(no_mangle)]
        #[allow(unused_unsafe)]
        pub unsafe extern "C" fn aluminos_libc_v1_OpenDir(
            path: *const core::ffi::c_char,
            out: *mut i32,
        ) -> i32 {
            unsafe { $slot.get().open_dir(path, out) }
        }
        #[unsafe(no_mangle)]
        #[allow(unused_unsafe)]
        pub unsafe extern "C" fn aluminos_libc_v1_ReadEntries(
            fd: i32,
            buffer: *mut core::ffi::c_void,
            capacity: usize,
            out: *mut usize,
        ) -> i32 {
            unsafe { $slot.get().read_entries(fd, buffer, capacity, out) }
        }
        #[unsafe(no_mangle)]
        #[allow(unused_unsafe)]
        pub unsafe extern "C" fn aluminos_libc_v1_Openat(
            fd: i32,
            path: *const core::ffi::c_char,
            flags: i32,
            mode: u32,
            out: *mut i32,
        ) -> i32 {
            unsafe { $slot.get().openat(fd, path, flags, mode, out) }
        }
        #[unsafe(no_mangle)]
        #[allow(unused_unsafe)]
        pub unsafe extern "C" fn aluminos_libc_v1_Pread(
            fd: i32,
            buffer: *mut core::ffi::c_void,
            count: usize,
            offset: i64,
            out: *mut isize,
        ) -> i32 {
            unsafe { $slot.get().pread(fd, buffer, count, offset, out) }
        }
        #[unsafe(no_mangle)]
        #[allow(unused_unsafe)]
        pub unsafe extern "C" fn aluminos_libc_v1_Pwrite(fd: i32, buffer: *const core::ffi::c_void, count: usize, offset: i64, out: *mut isize) -> i32 {
            unsafe { $slot.get().pwrite(fd, buffer, count, offset, out) }
        }
        #[unsafe(no_mangle)]
        #[allow(unused_unsafe)]
        pub unsafe extern "C" fn aluminos_libc_v1_Access(
            path: *const core::ffi::c_char,
            mode: i32,
        ) -> i32 {
            unsafe { $slot.get().access(path, mode) }
        }
        #[unsafe(no_mangle)]
        #[allow(unused_unsafe)]
        pub unsafe extern "C" fn aluminos_libc_v1_Faccessat(
            fd: i32,
            path: *const core::ffi::c_char,
            mode: i32,
            flags: i32,
        ) -> i32 {
            unsafe { $slot.get().faccessat(fd, path, mode, flags) }
        }
        #[unsafe(no_mangle)]
        #[allow(unused_unsafe)]
        pub unsafe extern "C" fn aluminos_libc_v1_GetCwd(
            out: *mut core::ffi::c_char,
            size: usize,
        ) -> i32 {
            unsafe { $slot.get().getcwd(out, size) }
        }
        #[unsafe(no_mangle)]
        #[allow(unused_unsafe)]
        pub unsafe extern "C" fn aluminos_libc_v1_Chdir(path: *const core::ffi::c_char) -> i32 {
            unsafe { $slot.get().chdir(path) }
        }
        #[unsafe(no_mangle)]
        #[allow(unused_unsafe)]
        pub unsafe extern "C" fn aluminos_libc_v1_Fchdir(fd:i32)->i32{
            unsafe{$slot.get().fchdir(fd)}
        }
        #[unsafe(no_mangle)]
        #[allow(unused_unsafe)]
        pub unsafe extern "C" fn aluminos_libc_v1_Dup(fd: i32, flags: i32, out: *mut i32) -> i32 {
            unsafe { $slot.get().duplicate(fd, flags, out) }
        }
        #[unsafe(no_mangle)]
        #[allow(unused_unsafe)]
        pub unsafe extern "C" fn aluminos_libc_v1_Fcntl(
            fd: i32,
            command: i32,
            arg: usize,
            out: *mut i32,
        ) -> i32 {
            unsafe { $slot.get().fcntl(fd, command, arg, out) }
        }
        #[unsafe(no_mangle)]
        #[allow(unused_unsafe)]
        pub unsafe extern "C" fn aluminos_libc_v1_GetUid() -> u32 {
            unsafe { $slot.get().uid() }
        }
        #[unsafe(no_mangle)]
        #[allow(unused_unsafe)]
        pub unsafe extern "C" fn aluminos_libc_v1_GetEuid() -> u32 {
            unsafe { $slot.get().uid() }
        }
        #[unsafe(no_mangle)]
        #[allow(unused_unsafe)]
        pub unsafe extern "C" fn aluminos_libc_v1_GetGid() -> u32 {
            unsafe { $slot.get().gid() }
        }
        #[unsafe(no_mangle)]
        #[allow(unused_unsafe)]
        pub unsafe extern "C" fn aluminos_libc_v1_GetEgid() -> u32 {
            unsafe { $slot.get().gid() }
        }
        #[unsafe(no_mangle)]
        #[allow(unused_unsafe)]
        pub unsafe extern "C" fn aluminos_libc_v1_GetHostname(
            out: *mut core::ffi::c_char,
            size: usize,
        ) -> i32 {
            unsafe { $slot.get().hostname(out, size) }
        }
        #[unsafe(no_mangle)]
        #[allow(unused_unsafe)]
        pub unsafe extern "C" fn aluminos_libc_v1_Sysconf(key: i32, out: *mut i64) -> i32 {
            unsafe { $slot.get().sysconf(key, out) }
        }
        #[unsafe(no_mangle)]
        #[allow(unused_unsafe)]
        pub unsafe extern "C" fn aluminos_libc_v1_Umask(mode: u32, out: *mut u32) -> i32 {
            unsafe { $slot.get().umask(mode, out) }
        }
        #[unsafe(no_mangle)]
        #[allow(unused_unsafe)]
        pub unsafe extern "C" fn aluminos_libc_v1_InetConfigured(
            ipv4: *mut bool,
            ipv6: *mut bool,
        ) -> i32 {
            unsafe { $slot.get().inet_configured(ipv4, ipv6) }
        }
        #[unsafe(no_mangle)]
        #[allow(unused_unsafe)]
        pub unsafe extern "C" fn aluminos_libc_v1_Sleep(seconds: *mut i64, nanos: *mut i64) -> i32 {
            unsafe { $slot.get().sleep(seconds, nanos) }
        }
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn aluminos_libc_executable_path(
            out: *mut core::ffi::c_char,
            size: usize,
        ) -> i32 {
            unsafe { $slot.get().executable_path(out, size) }
        }
        #[unsafe(no_mangle)]
        #[allow(unused_variables)]
        pub unsafe extern "C" fn aluminos_libc_v1_Accept(
            fd: i32,
            out: *mut i32,
            addr: *mut $crate::abi::Sockaddr,
            len: *mut u32,
            flags: i32,
        ) -> i32 {
            $slot.get().unsupported()
        }
        #[unsafe(no_mangle)]
        #[allow(unused_variables)]
        pub unsafe extern "C" fn aluminos_libc_v1_Bind(
            fd: i32,
            addr: *const $crate::abi::Sockaddr,
            len: u32,
        ) -> i32 {
            $slot.get().unsupported()
        }
        #[unsafe(no_mangle)]
        #[allow(unused_variables)]
        pub unsafe extern "C" fn aluminos_libc_v1_Connect(
            fd: i32,
            addr: *const $crate::abi::Sockaddr,
            len: u32,
        ) -> i32 {
            $slot.get().unsupported()
        }
        #[unsafe(no_mangle)]
        #[allow(unused_variables)]
        pub unsafe extern "C" fn aluminos_libc_v1_Chmod(
            path: *const core::ffi::c_char,
            mode: u32,
        ) -> i32 {
            unsafe { $slot.get().chmod(path,mode) }
        }
        #[unsafe(no_mangle)]
        #[allow(unused_variables)]
        pub unsafe extern "C" fn aluminos_libc_v1_Fchmod(fd: i32, mode: u32) -> i32 {
            $slot.get().fchmod(fd,mode)
        }
        #[unsafe(no_mangle)]
        #[allow(unused_variables)]
        pub unsafe extern "C" fn aluminos_libc_v1_Fchownat(
            fd: i32,
            path: *const core::ffi::c_char,
            owner: u32,
            group: u32,
            flags: i32,
        ) -> i32 {
            $slot.get().unsupported()
        }
        #[unsafe(no_mangle)]
        #[allow(unused_variables)]
        pub unsafe extern "C" fn aluminos_libc_v1_Fdatasync(fd: i32) -> i32 {
            $slot.get().sync_file(fd, true)
        }
        #[unsafe(no_mangle)]
        #[allow(unused_variables)]
        pub unsafe extern "C" fn aluminos_libc_v1_Fsync(fd: i32) -> i32 {
            $slot.get().sync_file(fd, false)
        }
        #[unsafe(no_mangle)]
        #[allow(unused_variables)]
        pub unsafe extern "C" fn aluminos_libc_v1_Ftruncate(fd: i32, size: usize) -> i32 {
            $slot.get().truncate_file(fd, size)
        }
        #[unsafe(no_mangle)]
        #[allow(unused_variables)]
        pub unsafe extern "C" fn aluminos_libc_v1_GetRlimit(
            resource: i32,
            out: *mut $crate::abi::Rlimit,
        ) -> i32 {
            $slot.get().unsupported()
        }
        #[unsafe(no_mangle)]
        #[allow(unused_variables)]
        pub unsafe extern "C" fn aluminos_libc_v1_SetRlimit(
            resource: i32,
            value: *const $crate::abi::Rlimit,
        ) -> i32 {
            $slot.get().unsupported()
        }
        #[unsafe(no_mangle)]
        #[allow(unused_variables)]
        pub unsafe extern "C" fn aluminos_libc_v1_GetRusage(
            scope: i32,
            out: *mut $crate::abi::Rusage,
        ) -> i32 {
            $slot.get().unsupported()
        }
        #[unsafe(no_mangle)]
        #[allow(unused_variables)]
        pub unsafe extern "C" fn aluminos_libc_v1_GetSockopt(
            fd: i32,
            layer: i32,
            number: i32,
            buffer: *mut core::ffi::c_void,
            size: *mut u32,
        ) -> i32 {
            $slot.get().unsupported()
        }
        #[unsafe(no_mangle)]
        #[allow(unused_variables)]
        pub unsafe extern "C" fn aluminos_libc_v1_SetSockopt(
            fd: i32,
            layer: i32,
            number: i32,
            buffer: *const core::ffi::c_void,
            size: u32,
        ) -> i32 {
            $slot.get().unsupported()
        }
        #[unsafe(no_mangle)]
        #[allow(unused_variables)]
        pub unsafe extern "C" fn aluminos_libc_v1_Ioctl(
            fd: i32,
            request: usize,
            arg: *mut core::ffi::c_void,
            out: *mut i32,
        ) -> i32 {
            $slot.get().unsupported()
        }
        #[unsafe(no_mangle)]
        #[allow(unused_variables)]
        pub unsafe extern "C" fn aluminos_libc_v1_Link(
            old: *const core::ffi::c_char,
            new: *const core::ffi::c_char,
        ) -> i32 {
            $slot.get().unsupported()
        }
        #[unsafe(no_mangle)]
        #[allow(unused_variables)]
        pub unsafe extern "C" fn aluminos_libc_v1_Listen(fd: i32, backlog: i32) -> i32 {
            $slot.get().unsupported()
        }
        #[unsafe(no_mangle)]
        #[allow(unused_variables)]
        pub unsafe extern "C" fn aluminos_libc_v1_Mkdir(
            path: *const core::ffi::c_char,
            mode: u32,
        ) -> i32 {
            unsafe { $slot.get().mkdir(path, mode) }
        }
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn aluminos_libc_v1_Mkdirat(
            fd: i32,
            path: *const core::ffi::c_char,
            mode: u32,
        ) -> i32 {
            unsafe { $slot.get().mkdirat(fd, path, mode) }
        }
        #[unsafe(no_mangle)]
        #[allow(unused_variables)]
        pub unsafe extern "C" fn aluminos_libc_v1_MsgRecv(
            fd: i32,
            header: *mut $crate::abi::Msghdr,
            flags: i32,
            length: *mut isize,
        ) -> i32 {
            $slot.get().unsupported()
        }
        #[unsafe(no_mangle)]
        #[allow(unused_variables)]
        pub unsafe extern "C" fn aluminos_libc_v1_MsgSend(
            fd: i32,
            header: *const $crate::abi::Msghdr,
            flags: i32,
            length: *mut isize,
        ) -> i32 {
            $slot.get().unsupported()
        }
        #[unsafe(no_mangle)]
        #[allow(unused_variables)]
        pub unsafe extern "C" fn aluminos_libc_v1_Peername(
            fd: i32,
            addr: *mut $crate::abi::Sockaddr,
            max: u32,
            actual: *mut u32,
        ) -> i32 {
            $slot.get().unsupported()
        }
        #[unsafe(no_mangle)]
        #[allow(unused_variables)]
        pub unsafe extern "C" fn aluminos_libc_v1_Sockname(
            fd: i32,
            addr: *mut $crate::abi::Sockaddr,
            max: u32,
            actual: *mut u32,
        ) -> i32 {
            $slot.get().unsupported()
        }
        #[unsafe(no_mangle)]
        #[allow(unused_variables)]
        pub unsafe extern "C" fn aluminos_libc_v1_Pipe(fds: *mut i32, flags: i32) -> i32 {
            $slot.get().unsupported()
        }
        #[unsafe(no_mangle)]
        #[allow(unused_variables)]
        pub unsafe extern "C" fn aluminos_libc_v1_Poll(
            fds: *mut $crate::abi::Pollfd,
            count: usize,
            timeout: i32,
            events: *mut i32,
        ) -> i32 {
            $slot.get().unsupported()
        }
        #[unsafe(no_mangle)]
        #[allow(unused_variables)]
        pub unsafe extern "C" fn aluminos_libc_v1_Ppoll(
            fds: *mut $crate::abi::Pollfd,
            count: usize,
            time: *const $crate::abi::Timespec,
            mask: *const $crate::abi::Sigset,
            events: *mut i32,
        ) -> i32 {
            $slot.get().unsupported()
        }
        #[unsafe(no_mangle)]
        #[allow(unused_variables)]
        pub unsafe extern "C" fn aluminos_libc_v1_Readlink(
            path: *const core::ffi::c_char,
            buffer: *mut core::ffi::c_void,
            max: usize,
            length: *mut isize,
        ) -> i32 {
            unsafe { $slot.get().readlinkat(-100,path,buffer,max,length) }
        }
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn aluminos_libc_v1_Readlinkat(fd:i32,path:*const core::ffi::c_char,buffer:*mut core::ffi::c_void,max:usize,length:*mut isize)->i32{
            unsafe { $slot.get().readlinkat(fd,path,buffer,max,length) }
        }
        #[unsafe(no_mangle)]
        #[allow(unused_variables)]
        pub unsafe extern "C" fn aluminos_libc_v1_Recvfrom(
            fd: i32,
            buffer: *mut core::ffi::c_void,
            size: usize,
            flags: i32,
            addr: *mut $crate::abi::Sockaddr,
            length: *mut u32,
            received: *mut isize,
        ) -> i32 {
            $slot.get().unsupported()
        }
        #[unsafe(no_mangle)]
        #[allow(unused_variables)]
        pub unsafe extern "C" fn aluminos_libc_v1_Rename(
            old: *const core::ffi::c_char,
            new: *const core::ffi::c_char,
        ) -> i32 {
            unsafe { $slot.get().renameat(-100,old,-100,new) }
        }
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn aluminos_libc_v1_Renameat(
            old_dir: i32, old: *const core::ffi::c_char,
            new_dir: i32, new: *const core::ffi::c_char,
        ) -> i32 {
            unsafe { $slot.get().renameat(old_dir,old,new_dir,new) }
        }
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn aluminos_libc_v1_Flock(_fd: i32, _options: i32) -> i32 {
            $slot.get().unsupported()
        }
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn aluminos_libc_v1_Statvfs(
            _path: *const core::ffi::c_char, _out: *mut $crate::abi::Statvfs,
        ) -> i32 {
            $slot.get().unsupported()
        }
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn aluminos_libc_v1_Fstatvfs(
            _fd: i32, _out: *mut $crate::abi::Statvfs,
        ) -> i32 {
            $slot.get().unsupported()
        }
        #[unsafe(no_mangle)]
        #[allow(unused_variables)]
        pub unsafe extern "C" fn aluminos_libc_v1_Rmdir(path: *const core::ffi::c_char) -> i32 {
            unsafe { $slot.get().unlinkat(-100, path, 0x200) }
        }
        #[unsafe(no_mangle)]
        #[allow(unused_variables)]
        pub unsafe extern "C" fn aluminos_libc_v1_Sendto(
            fd: i32,
            buffer: *const core::ffi::c_void,
            size: usize,
            flags: i32,
            addr: *const $crate::abi::Sockaddr,
            length: u32,
            sent: *mut isize,
        ) -> i32 {
            $slot.get().unsupported()
        }
        #[unsafe(no_mangle)]
        #[allow(unused_variables)]
        pub unsafe extern "C" fn aluminos_libc_v1_Shutdown(fd: i32, how: i32) -> i32 {
            $slot.get().unsupported()
        }
        #[unsafe(no_mangle)]
        #[allow(unused_variables)]
        pub unsafe extern "C" fn aluminos_libc_v1_Socket(
            family: i32,
            kind: i32,
            protocol: i32,
            out: *mut i32,
        ) -> i32 {
            $slot.get().unsupported()
        }
        #[unsafe(no_mangle)]
        #[allow(unused_variables)]
        pub unsafe extern "C" fn aluminos_libc_v1_Socketpair(
            domain: i32,
            kind: i32,
            protocol: i32,
            fds: *mut i32,
        ) -> i32 {
            $slot.get().unsupported()
        }
        #[unsafe(no_mangle)]
        #[allow(unused_variables)]
        pub unsafe extern "C" fn aluminos_libc_v1_Symlink(
            target: *const core::ffi::c_char,
            path: *const core::ffi::c_char,
        ) -> i32 {
            $slot.get().unsupported()
        }
        #[unsafe(no_mangle)]
        #[allow(unused_variables)]
        pub unsafe extern "C" fn aluminos_libc_v1_Tcgetattr(
            fd: i32,
            out: *mut $crate::abi::Termios,
        ) -> i32 {
            $slot.get().unsupported()
        }
        #[unsafe(no_mangle)]
        #[allow(unused_variables)]
        pub unsafe extern "C" fn aluminos_libc_v1_ThreadSetname(
            tcb: *mut core::ffi::c_void,
            name: *const core::ffi::c_char,
        ) -> i32 {
            unsafe { $slot.get().set_thread_name(tcb, name) }
        }
        #[unsafe(no_mangle)]
        #[allow(unused_variables)]
        pub unsafe extern "C" fn aluminos_libc_v1_Unlinkat(
            fd: i32,
            path: *const core::ffi::c_char,
            flags: i32,
        ) -> i32 {
            unsafe { $slot.get().unlinkat(fd, path, flags) }
        }
        #[unsafe(no_mangle)]
        #[allow(unused_variables)]
        pub unsafe extern "C" fn aluminos_libc_v1_Utimensat(
            fd: i32,
            path: *const core::ffi::c_char,
            times: *const $crate::abi::Timespec,
            flags: i32,
        ) -> i32 {
            $slot.get().unsupported()
        }
    };
}
