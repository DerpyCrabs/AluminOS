//! Finite browser filesystem and platform personality. No socket/process service.
extern crate alloc;
use alloc::sync::Arc;
use crate::{
    abi,
    activation::{PATH_MAX, Runtime},
    boundary::{absolute, code, input, output, string, valid},
    native::*,
};
use core::ffi::{c_char, c_void};
#[derive(Clone, Copy)]
pub struct BrowserConfig {
    pub executable_path: &'static [u8],
    pub hostname: &'static [u8],
    /// Declared tick units used for this component's platform reporting.
    pub clock_ticks_per_second: u64,
    /// Actual boot-supplied physical page count, never guessed from heap size.
    pub physical_pages: u64,
}
fn directory_options() -> OpenOptions {
    OpenOptions {
        access: Access::Read,
        create: false,
        exclusive: false,
        truncate: false,
        directory: true,
        follow_links: true,
        permissions: Permissions {
            read: false,
            write: false,
            execute: false,
        }.into(),
    }
}
impl<B: NativeServices, const F: usize, const M: usize, const T: usize> Runtime<B, F, M, T> {
    pub(crate) fn file_io<R>(&self, fd: i32, operation: impl FnOnce(&crate::descriptors::PinnedIo<B::OwnedFile, B::Directory>) -> Result<R>) -> Result<R> {
        let pinned = self.state(|s| s.fds.prepare_io(fd))?;
        let result = operation(&pinned);
        { let _mask = self.backend.mask(); drop(pinned); }
        result
    }
    /// Once, before initialize. Caller attests this image's actual resource path,
    /// node name, tick units and boot physical memory count. No default executable.
    pub fn configure_browser(&self, config: BrowserConfig) -> Result<()> {
        self.check();
        if config.executable_path.first() != Some(&b'/')
            || config.executable_path.len() >= PATH_MAX
            || config.executable_path.contains(&0)
            || config.hostname.is_empty()
            || config.hostname.len() > 255
            || config.hostname.contains(&0)
            || config.clock_ticks_per_second == 0
            || config.clock_ticks_per_second > i64::MAX as u64
            || config.physical_pages == 0
            || config.physical_pages > i64::MAX as u64
        {
            return Err(Error::Invalid);
        }
        let mut path = [0; PATH_MAX];
        let (original, length) = self.state(|s| {
            if s.browser.is_some() || s.lifecycle.state() != crate::lifecycle::State::Cold { return Err(Error::Busy) }
            path[..s.cwd_len].copy_from_slice(&s.cwd_path[..s.cwd_len]);
            Ok((s.cwd.as_ref().map(Arc::clone), s.cwd_len))
        })?;
        let cwd = if let Some(cwd) = &original {
            Arc::clone(cwd)
        } else {
            let file = self.backend.open(&path[..length], directory_options())?;
            let _mask = self.backend.mask();
            Arc::new(file)
        };
        let result = (|| {
            let mut bytes = [0; PATH_MAX];
            let n = self.validate_directory(&cwd, &mut bytes)?;
            self.state(|s| {
                let unchanged = match (&original, &s.cwd) {
                    (Some(original), Some(current)) => Arc::ptr_eq(original, current),
                    (None, None) => s.cwd_path[..s.cwd_len] == path[..length],
                    _ => false,
                };
                if !unchanged || s.browser.is_some() || s.lifecycle.state() != crate::lifecycle::State::Cold { return Err(Error::Busy) }
                s.cwd = Some(Arc::clone(&cwd));
                s.cwd_path = bytes;
                s.cwd_len = n;
                s.browser = Some(config);
                Ok(())
            })
        })();
        { let _mask = self.backend.mask(); drop(cwd); drop(original); }
        result
    }
    fn validate_directory(&self, cwd: &B::OwnedFile, bytes: &mut [u8; PATH_MAX]) -> Result<usize> {
        let metadata = self.backend.metadata(cwd)?;
        if metadata.kind != FileKind::Directory { return Err(Error::NotDirectory) }
        if !metadata.permissions.execute { return Err(Error::Denied) }
        let n = self.backend.file_path(cwd, bytes)?;
        if n == 0 || n >= PATH_MAX || bytes[0] != b'/' || bytes[..n].contains(&0) { return Err(Error::Io) }
        Ok(n)
    }

    pub fn truncate_file(&self, fd: i32, size: usize) -> i32 {
        self.check();
        code((|| {
            // The mlibc ABI carries off_t in usize; negative values wrap.
            if size > i64::MAX as usize { return Err(Error::Invalid) }
            let file = self.state(|s| s.fds.pin_writable(fd))?;
            let result = self.backend.truncate_file(&file, size as u64);
            { let _mask = self.backend.mask(); drop(file); }
            result
        })())
    }
    pub fn fchmod(&self,fd:i32,mode:u32)->i32{
        self.check();let result=(||{
            let permissions=abi::creation_permissions(mode)?;
            let file=self.state(|s|s.fds.pin(fd))?;
            let result=self.backend.change_file_permissions(&file,permissions);
            {let _mask=self.backend.mask();drop(file);}result
        })();
        code(result)
    }
    /// # Safety
    /// Native caller owns an accessible NUL-terminated path for this call.
    pub unsafe fn chmod(&self,path:*const c_char,mode:u32)->i32{
        self.check();let result=(||{
            let permissions=abi::creation_permissions(mode)?;
            let path=unsafe{string(path,PATH_MAX)}?;if path.is_empty(){return Err(Error::Missing)}
            let mut scratch=[0;PATH_MAX];
            let (parent,length)=self.state(|s|->Result<_>{
                if path[0]==b'/'{return Ok((None,0))}
                if let Some(cwd)=&s.cwd{return Ok((Some(Arc::clone(cwd)),0))}
                Ok((None,absolute(&s.cwd_path[..s.cwd_len],path,&mut scratch)?.len()))
            })?;
            let result=self.backend.change_path_permissions(parent.as_deref(),if length==0{path}else{&scratch[..length]},permissions);
            {let _mask=self.backend.mask();drop(parent);}result
        })();
        code(result)
    }
    pub fn sync_file(&self, fd: i32, data_only: bool) -> i32 {
        self.check();
        code((|| {
            let file = self.state(|s| s.fds.pin(fd))?;
            let result = self.backend.sync_file(&file, data_only);
            { let _mask = self.backend.mask(); drop(file); }
            result
        })())
    }
    pub(crate) fn descriptor_metadata(&self, fd: i32) -> Result<Metadata> {
        let file = self.state(|s| s.fds.pin(fd))?;
        let result = self.backend.metadata(&file);
        { let _mask = self.backend.mask(); drop(file); }
        result
    }
    pub(crate) fn metadata_at(&self, fd: i32, path: &[u8], follow: bool) -> Result<Metadata> {
        if path.first() == Some(&b'/') { return self.backend.path_metadata(path, follow) }
        let mut scratch = [0; PATH_MAX];
        let (file, length) = self.state(|s| -> Result<_> {
            if fd != -100 { return Ok((Some(s.fds.pin(fd)?), 0)) }
            if let Some(cwd) = &s.cwd { return Ok((Some(Arc::clone(cwd)), 0)) }
            if path.is_empty() {
                scratch[..s.cwd_len].copy_from_slice(&s.cwd_path[..s.cwd_len]);
                Ok((None, s.cwd_len))
            } else {
                let length = absolute(&s.cwd_path[..s.cwd_len], path, &mut scratch)?.len();
                Ok((None, length))
            }
        })?;
        let result = (|| {
            if let Some(file) = &file {
                if path.is_empty() { return self.backend.metadata(file) }
                if self.backend.file_kind(file)? != FileKind::Directory { return Err(Error::NotDirectory) }
                self.backend.relative_metadata(file, path, follow)
            } else { self.backend.path_metadata(&scratch[..length], follow) }
        })();
        { let _mask = self.backend.mask(); drop(file); }
        result
    }
    fn open_file(&self, fd: i32, path: &[u8], flags: i32, mode: u32) -> Result<i32> {
        if path.is_empty() { return Err(Error::Missing) }
        let mut scratch = [0; PATH_MAX];
        let (options, directory, length, reservation) = self.state(|s| -> Result<_> {
            let options = abi::open(flags, mode & !s.umask)?;
            let (directory, length) = if path[0] == b'/' {
                (None, 0)
            } else if fd != -100 {
                (Some(s.fds.pin(fd)?), 0)
            } else if let Some(cwd) = &s.cwd {
                (Some(Arc::clone(cwd)), 0)
            } else {
                (None, absolute(&s.cwd_path[..s.cwd_len], path, &mut scratch)?.len())
            };
            let reservation = s.fds.reserve_open()?;
            Ok((options, directory, length, reservation))
        })?;
        // The directory identity and output capacity survive scheduling, close,
        // dup2 and concurrent opens. No native call borrows the table.
        let result = if let Some(directory) = &directory {
            self.backend.relative_open(directory, path, options.native)
        } else {
            self.backend.open(if length == 0 { path } else { &scratch[..length] }, options.native)
        };
        { let _mask = self.backend.mask(); drop(directory); }
        // Publication or rollback is one bounded transaction. Even a failed
        // native open relinquishes its reservation before returning to libc.
        self.state(|s| s.fds.finish_open(reservation, result, options.native.access, options.append, options.close_on_exec))
    }
    pub unsafe fn openat(
        &self,
        fd: i32,
        path: *const c_char,
        flags: i32,
        mode: u32,
        out: *mut i32,
    ) -> i32 {
        self.check();
        code((|| {
            valid(out, 1)?;
            let path = unsafe { string(path, PATH_MAX) }?;
            let value = self.open_file(fd, path, flags, mode)?;
            unsafe { out.write(value) };
            Ok(())
        })())
    }
    pub unsafe fn open_dir(&self, path: *const c_char, out: *mut i32) -> i32 {
        self.check();
        code((|| {
            valid(out, 1)?;
            let path = unsafe { string(path, PATH_MAX) }?;
            let fd = self.open_file(-100, path, abi::O_DIRECTORY | abi::O_CLOEXEC, 0)?;
            if let Err(e) = self.file_io(fd, |file| file.prepare_directory(self.backend)) {
                self.state(|s| s.fds.close(fd,|file|self.backend.descriptor_closed(file))).ok();
                return Err(e);
            }
            unsafe { out.write(fd) };
            Ok(())
        })())
    }
    pub unsafe fn read_entries(
        &self,
        fd: i32,
        buffer: *mut c_void,
        capacity: usize,
        out: *mut usize,
    ) -> i32 {
        self.check();
        code((|| {
            valid(out, 1)?;
            let bytes = unsafe { output(buffer, capacity) }?;
            let n = self.file_io(fd, |file| file.read_entries(self.backend, bytes))?;
            unsafe { out.write(n) };
            Ok(())
        })())
    }
    pub unsafe fn pread(
        &self,
        fd: i32,
        buffer: *mut c_void,
        count: usize,
        offset: i64,
        out: *mut isize,
    ) -> i32 {
        self.check();
        code((|| {
            valid(out, 1)?;
            let bytes = unsafe { output(buffer, count) }?;
            let pinned = self.state(|s| s.fds.prepare_pread(fd, offset, bytes.len()))?;
            let result = pinned.read(self.backend, bytes);
            // Last close may have happened during I/O. Release the pinned
            // native owner with allocator/IRQ exclusion, outside the table.
            { let _mask = self.backend.mask(); drop(pinned); }
            let n = result?;
            unsafe { out.write(n as isize) };
            Ok(())
        })())
    }
    pub unsafe fn pwrite(&self, fd: i32, buffer: *const c_void, count: usize, offset: i64, out: *mut isize) -> i32 {
        self.check();
        code((|| {
            valid(out, 1)?;
            let bytes = unsafe { input(buffer, count) }?;
            let pinned = self.state(|s| s.fds.prepare_pwrite(fd, offset, bytes.len()))?;
            let result = pinned.write(self.backend, bytes);
            { let _mask = self.backend.mask(); drop(pinned); }
            let n = result?;
            unsafe { out.write(n as isize) };
            Ok(())
        })())
    }
    pub unsafe fn access(&self, path: *const c_char, mode: i32) -> i32 {
        unsafe { self.faccessat(-100, path, mode, 0) }
    }
    pub unsafe fn faccessat(&self, fd: i32, path: *const c_char, mode: i32, flags: i32) -> i32 {
        self.check();
        code((|| {
            if mode & !7 != 0 || flags & !(0x100 | 0x200 | 0x1000) != 0 {
                return Err(Error::Invalid);
            }
            let path = unsafe { string(path, PATH_MAX) }?;
            if path.is_empty() && flags & 0x1000 == 0 {
                return Err(Error::Missing);
            }
            let m = self.metadata_at(fd, path, flags & 0x100 == 0)?;
            // Single configured principal: real and effective access are identical.
            if (mode & 4 != 0 && !m.permissions.read)
                || (mode & 2 != 0 && !m.permissions.write)
                || (mode & 1 != 0 && !m.permissions.execute)
            {
                return Err(Error::Denied);
            }
            Ok(())
        })())
    }
    pub unsafe fn getcwd(&self, out: *mut c_char, size: usize) -> i32 {
        self.check();
        let result = (|| {
            valid(out, size)?;
            let mut bytes=[0;PATH_MAX];
            let (cwd,cached)=self.state(|s|{
                if let Some(cwd)=&s.cwd{(Some(Arc::clone(cwd)),0)}else{
                    bytes[..s.cwd_len].copy_from_slice(&s.cwd_path[..s.cwd_len]);(None,s.cwd_len)
                }
            });
            let result=if let Some(cwd)=&cwd{self.backend.file_path(cwd,&mut bytes)}else{Ok(cached)};
            {let _mask=self.backend.mask();drop(cwd);}
            let n=result?;
            if n==0||n>=PATH_MAX||bytes[0]!=b'/'||bytes[..n].contains(&0){return Err(Error::Io)}
            if size<=n{return Err(Error::NameTooLong)}
            unsafe{core::ptr::copy_nonoverlapping(bytes.as_ptr(),out.cast(),n);out.add(n).write(0);}
            Ok(())
        })();
        match result {
            Err(Error::NameTooLong) => 34,
            other => code(other),
        }
    }
    pub unsafe fn readlinkat(&self,fd:i32,path:*const c_char,buffer:*mut c_void,max:usize,length:*mut isize)->i32{
        self.check();code((||{
            valid(length,1)?;if max==0{return Err(Error::Invalid)}
            let path=unsafe{string(path,PATH_MAX)}?;if path.is_empty(){return Err(Error::Missing)}
            // C may reuse its pathname buffer as the destination. Finish the
            // source copy before forming the mutable output slice.
            let mut path_bytes=[0;PATH_MAX];path_bytes[..path.len()].copy_from_slice(path);let path=&path_bytes[..path.len()];
            let output=unsafe{output(buffer,max)}?;let mut scratch=[0;PATH_MAX];
            let (parent,count)=self.state(|s|->Result<_>{
                if path[0]==b'/'{return Ok((None,0))}
                if fd!=-100{return Ok((Some(s.fds.pin(fd)?),0))}
                if let Some(cwd)=&s.cwd{return Ok((Some(Arc::clone(cwd)),0))}
                Ok((None,absolute(&s.cwd_path[..s.cwd_len],path,&mut scratch)?.len()))
            })?;
            let result=(||{
                if let Some(parent)=&parent{
                    if self.backend.file_kind(parent)?!=FileKind::Directory{return Err(Error::NotDirectory)}
                    self.backend.relative_readlink(parent,path,output)
                }else{self.backend.readlink(if count==0{path}else{&scratch[..count]},output)}
            })();
            {let _mask=self.backend.mask();drop(parent);}
            let count=result?;if count>max{return Err(Error::Io)}
            unsafe{length.write(count as isize)};Ok(())
        })())
    }
    pub unsafe fn renameat(&self,old_fd:i32,old:*const c_char,new_fd:i32,new:*const c_char)->i32{
        self.check();code((||{
            // SAFETY: the ABI caller supplies readable NUL-terminated paths.
            let (old,new)=unsafe{(string(old,PATH_MAX)?,string(new,PATH_MAX)?)};
            if old.is_empty()||new.is_empty(){return Err(Error::Missing)}
            let mut old_scratch=[0;PATH_MAX];let mut new_scratch=[0;PATH_MAX];
            // Capture both anchors under one state lock. Failed second pin
            // drops the first while the backend mask is still held.
            let (source,old_len,destination,new_len)=self.state(|s|->Result<_>{
                let pin=|fd,path:&[u8],scratch:&mut[u8;PATH_MAX]|->Result<_>{
                    if path[0]==b'/'{return Ok((None,0))}
                    if fd!=-100{return Ok((Some(s.fds.pin(fd)?),0))}
                    if let Some(cwd)=&s.cwd{return Ok((Some(Arc::clone(cwd)),0))}
                    Ok((None,absolute(&s.cwd_path[..s.cwd_len],path,scratch)?.len()))
                };
                let (source,old_len)=pin(old_fd,old,&mut old_scratch)?;
                let (destination,new_len)=pin(new_fd,new,&mut new_scratch)?;
                Ok((source,old_len,destination,new_len))
            })?;
            let result=(||{
                for parent in [source.as_ref(),destination.as_ref()].into_iter().flatten(){
                    if self.backend.file_kind(parent)?!=FileKind::Directory{return Err(Error::NotDirectory)}
                }
                self.backend.rename(source.as_deref(),if old_len==0{old}else{&old_scratch[..old_len]},destination.as_deref(),if new_len==0{new}else{&new_scratch[..new_len]})
            })();
            {let _mask=self.backend.mask();drop(source);drop(destination);}
            result
        })())
    }
    pub unsafe fn unlinkat(&self, fd:i32, path:*const c_char, flags:i32)->i32 {
        self.check();
        code((|| {
            if flags & !0x200 != 0 { return Err(Error::Invalid) }
            let path=unsafe { string(path,PATH_MAX) }?;
            if path.is_empty(){return Err(Error::Missing)}
            let mut scratch=[0;PATH_MAX];
            let (parent,length)=self.state(|s|->Result<_>{
                if path[0]==b'/'{return Ok((None,0))}
                if fd != -100{return Ok((Some(s.fds.pin(fd)?),0))}
                if let Some(cwd)=&s.cwd{return Ok((Some(Arc::clone(cwd)),0))}
                Ok((None,absolute(&s.cwd_path[..s.cwd_len],path,&mut scratch)?.len()))
            })?;
            let result=(||{
                if let Some(parent)=&parent{
                    if self.backend.file_kind(parent)?!=FileKind::Directory{return Err(Error::NotDirectory)}
                    self.backend.relative_remove(parent,path,flags==0x200)
                }else{self.backend.remove(if length==0{path}else{&scratch[..length]},flags==0x200)}
            })();
            {let _mask=self.backend.mask();drop(parent);}
            result
        })())
    }
    pub unsafe fn mkdir(&self, path: *const c_char, mode: u32) -> i32 {
        unsafe { self.mkdirat(-100, path, mode) }
    }
    pub unsafe fn mkdirat(&self, fd: i32, path: *const c_char, mode: u32) -> i32 {
        self.check();
        code((|| {
            let path = unsafe { string(path, PATH_MAX) }?;
            if path.is_empty() { return Err(Error::Missing); }
            let mut scratch = [0; PATH_MAX];
            let (permissions, cwd, length) = self.state(|s| -> Result<_> {
                let permissions = abi::creation_permissions(mode & !s.umask)?;
                if path[0] == b'/' { return Ok((permissions, None, 0)) }
                if fd != -100 { return Ok((permissions, Some(s.fds.pin(fd)?), 0)) }
                if let Some(cwd) = &s.cwd { return Ok((permissions, Some(Arc::clone(cwd)), 0)) }
                Ok((permissions, None, absolute(&s.cwd_path[..s.cwd_len], path, &mut scratch)?.len()))
            })?;
            let result = if let Some(cwd) = &cwd {
                self.backend.file_kind(cwd).and_then(|kind| {
                    if kind != FileKind::Directory { return Err(Error::NotDirectory) }
                    self.backend.relative_create_directory(cwd, path, permissions)
                })
            } else {
                self.backend.create_directory(if length == 0 { path } else { &scratch[..length] }, permissions)
            };
            { let _mask = self.backend.mask(); drop(cwd); }
            result
        })())
    }
    pub fn fchdir(&self,fd:i32)->i32{
        self.check();code((||{
            let cwd=self.state(|s|s.fds.pin(fd))?;
            let mut bytes=[0;PATH_MAX];
            match self.validate_directory(&cwd,&mut bytes){
                Ok(n)=>self.state(|s|{s.cwd=Some(cwd);s.cwd_path=bytes;s.cwd_len=n;Ok(())}),
                Err(error)=>{let _mask=self.backend.mask();drop(cwd);Err(error)},
            }
        })())
    }
    pub unsafe fn chdir(&self, path: *const c_char) -> i32 {
        self.check();
        code((|| {
            let path = unsafe { string(path, PATH_MAX) }?;
            if path.is_empty() {
                return Err(Error::Missing);
            }
            let mut scratch = [0; PATH_MAX];
            let (parent, length) = self.state(|s| -> Result<_> {
                if path[0] == b'/' { return Ok((None, 0)) }
                if let Some(cwd) = &s.cwd { return Ok((Some(Arc::clone(cwd)), 0)) }
                Ok((None, absolute(&s.cwd_path[..s.cwd_len], path, &mut scratch)?.len()))
            })?;
            let opened = if let Some(parent) = &parent {
                self.backend.relative_open(parent, path, directory_options())
            } else {
                self.backend.open(if length == 0 { path } else { &scratch[..length] }, directory_options())
            };
            { let _mask = self.backend.mask(); drop(parent); }
            let cwd = opened?;
            let mut bytes = [0; PATH_MAX];
            let validated = self.validate_directory(&cwd, &mut bytes);
            match validated {
                Ok(n) => self.state(|s| {
                    s.cwd = Some(Arc::new(cwd));
                    s.cwd_path = bytes;
                    s.cwd_len = n;
                    Ok(())
                }),
                Err(error) => { let _mask = self.backend.mask(); drop(cwd); Err(error) }
            }
        })())
    }
    pub unsafe fn duplicate(&self, fd: i32, flags: i32, out: *mut i32) -> i32 {
        self.check();
        code((|| {
            valid(out, 1)?;
            let cloexec = abi::dup_flags(flags)?;
            let n = self.state(|s| s.fds.duplicate(fd, 0, cloexec))?;
            unsafe { out.write(n) };
            Ok(())
        })())
    }
    pub unsafe fn fcntl(&self, fd: i32, command: i32, arg: usize, out: *mut i32) -> i32 {
        self.check();
        code((|| {
            valid(out, 1)?;
            if matches!(command,5|6){
                unsafe{self.file_lock(fd,command,arg)?;out.write(0);}
                return Ok(())
            }
            let value = self.state(|s| match command {
                0 | 1030 => {
                    let minimum = i32::try_from(arg).map_err(|_| Error::Invalid)?;
                    s.fds.duplicate(fd, minimum, command == 1030)
                }
                1 => s.fds.close_on_exec(fd).map(i32::from),
                2 => {
                    if arg & !1 != 0 {
                        return Err(Error::Invalid);
                    }
                    s.fds.set_cloexec(fd, arg != 0)?;
                    Ok(0)
                }
                3 => s.fds.flags(fd),
                4 => {
                    let flags = i32::try_from(arg).map_err(|_| Error::Invalid)?;
                    s.fds.set_flags(fd, flags)?;
                    Ok(0)
                }
                // Blocking locks and ownership/signals remain unsupported.
                7..=9 => {
                    s.fds.file(fd)?;
                    Err(Error::Unsupported)
                }
                _ => Err(Error::Invalid),
            })?;
            unsafe { out.write(value) };
            Ok(())
        })())
    }
    pub fn uid(&self) -> u32 {
        self.check();
        self.config.stat.principal.uid
    }
    pub fn gid(&self) -> u32 {
        self.check();
        self.config.stat.principal.gid
    }
    pub unsafe fn executable_path(&self, out: *mut c_char, size: usize) -> i32 {
        self.check();
        code((|| {
            valid(out, size)?;
            let config = self.state(|s| s.browser.ok_or(Error::Unsupported))?;
            if size <= config.executable_path.len() {
                return Err(Error::NameTooLong);
            }
            unsafe {
                core::ptr::copy_nonoverlapping(
                    config.executable_path.as_ptr(),
                    out.cast(),
                    config.executable_path.len(),
                );
                out.add(config.executable_path.len()).write(0);
            }
            Ok(())
        })())
    }
    pub unsafe fn hostname(&self, out: *mut c_char, size: usize) -> i32 {
        self.check();
        code((|| {
            valid(out, size)?;
            let config = self.state(|s| s.browser.ok_or(Error::Unsupported))?;
            if size <= config.hostname.len() {
                return Err(Error::NameTooLong);
            }
            unsafe {
                core::ptr::copy_nonoverlapping(
                    config.hostname.as_ptr(),
                    out.cast(),
                    config.hostname.len(),
                );
                out.add(config.hostname.len()).write(0);
            }
            Ok(())
        })())
    }
    pub unsafe fn sysconf(&self, key: i32, out: *mut i64) -> i32 {
        self.check();
        code((|| {
            valid(out, 1)?;
            let n = match key {
                30 => 4096,
                4 => i64::try_from(F).map_err(|_| Error::Overflow)?,
                83 | 84 => {
                    let count = self.backend.available_parallelism()?;
                    if count == 0 { return Err(Error::Invalid); }
                    i64::try_from(count).map_err(|_| Error::Overflow)?
                },
                2 | 85 => {
                    let c = self.state(|s| s.browser.ok_or(Error::Unsupported))?;
                    if key == 2 {
                        c.clock_ticks_per_second as i64
                    } else {
                        c.physical_pages as i64
                    }
                }
                // Explicitly unavailable interfaces: do not fall through to mlibc's
                // generic static POSIX defaults and accidentally advertise them.
                7..=28
                | 67
                | 76..=82
                | 86
                | 91
                | 94
                | 132
                | 138
                | 139
                | 157
                | 159
                | 164
                | 235
                | 236 => return Err(Error::Unsupported),
                _ => return Err(Error::Invalid), // mlibc may supply its own libc constants.
            };
            unsafe { out.write(n) };
            Ok(())
        })())
    }
    pub unsafe fn umask(&self, mode: u32, out: *mut u32) -> i32 {
        self.check();
        code((|| {
            valid(out, 1)?;
            if mode & !0o777 != 0 {
                return Err(Error::Invalid);
            }
            let old = self.state(|s| {
                let old = s.umask;
                s.umask = mode;
                old
            });
            unsafe { out.write(old) };
            Ok(())
        })())
    }
    /// No libc socket service is attached; native networking is a separate API.
    pub unsafe fn inet_configured(&self, ipv4: *mut bool, ipv6: *mut bool) -> i32 {
        self.check();
        code((|| {
            valid(ipv4, 1)?;
            valid(ipv6, 1)?;
            if ipv4 == ipv6 {
                return Err(Error::Invalid);
            }
            unsafe {
                ipv4.write(false);
                ipv6.write(false);
            }
            Ok(())
        })())
    }
    pub fn unsupported(&self) -> i32 {
        self.check();
        95
    }
}
impl<B: NativeServices, const F: usize, const M: usize, const T: usize> Runtime<B, F, M, T> {
    pub unsafe fn sleep(&self, seconds: *mut i64, nanos: *mut i64) -> i32 {
        self.check();
        code((|| {
            valid(seconds, 1)?;
            valid(nanos, 1)?;
            if seconds == nanos {
                return Err(Error::Invalid);
            }
            let requested = abi::timeout(abi::Timespec {
                seconds: unsafe { seconds.read() },
                nanos: unsafe { nanos.read() },
            })?;
            let duration = (requested.seconds as u128) * 1_000_000_000 + requested.nanos as u128;
            let stamp = |t: Timestamp| -> Result<u128> {
                if t.seconds < 0 || t.nanos >= 1_000_000_000 {
                    return Err(Error::Io);
                }
                Ok(t.seconds as u128 * 1_000_000_000 + t.nanos as u128)
            };
            let deadline = stamp(self.backend.clock(Clock::Monotonic)?)?
                .checked_add(duration)
                .ok_or(Error::Overflow)?;
            let word = core::sync::atomic::AtomicI32::new(0);
            loop {
                let now = stamp(self.backend.clock(Clock::Monotonic)?)?;
                if now >= deadline {
                    unsafe {
                        seconds.write(0);
                        nanos.write(0);
                    }
                    return Ok(());
                }
                let remaining = deadline - now;
                let wait = Duration {
                    seconds: u64::try_from(remaining / 1_000_000_000)
                        .map_err(|_| Error::Overflow)?,
                    nanos: (remaining % 1_000_000_000) as u32,
                };
                match self.backend.compare_park(&word, 0, Some(wait)) {
                    Ok(()) => continue,
                    Err(Error::TimedOut) => {
                        unsafe {
                            seconds.write(0);
                            nanos.write(0);
                        }
                        return Ok(());
                    }
                    Err(Error::Interrupted) => {
                        let left =
                            deadline.saturating_sub(stamp(self.backend.clock(Clock::Monotonic)?)?);
                        unsafe {
                            seconds.write((left / 1_000_000_000) as i64);
                            nanos.write((left % 1_000_000_000) as i64);
                        }
                        return Err(Error::Interrupted);
                    }
                    Err(e) => return Err(e),
                }
            }
        })())
    }
}
