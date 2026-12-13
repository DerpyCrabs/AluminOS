#![allow(unused_imports, dead_code)]
use aluminos_libc_native_runtime::{abi, descriptors::*, lifecycle::*, memory::*, native::*};
use std::{
    alloc::{Layout, alloc_zeroed, dealloc},
    cell::{Cell, RefCell},
    ptr::NonNull,
    rc::Rc,
    sync::atomic::AtomicI32,
};
pub struct Pages {
    ptr: NonNull<u8>,
    size: usize,
    alignment: usize,
    reported_offset: usize,
    reported_extra: usize,
    dropped: Rc<Cell<usize>>,
}
unsafe impl PageLease for Pages {
    fn base(&self) -> NonNull<u8> {
        NonNull::new(self.ptr.as_ptr().wrapping_add(self.reported_offset)).unwrap()
    }
    fn bytes(&self) -> usize {
        self.size + self.reported_extra
    }
}
impl Drop for Pages {
    fn drop(&mut self) {
        self.dropped.set(self.dropped.get() + 1);
        unsafe {
            dealloc(
                self.ptr.as_ptr(),
                Layout::from_size_align(self.size, self.alignment).unwrap(),
            );
        }
    }
}
pub struct DropCount(std::sync::atomic::AtomicUsize);
impl DropCount { pub fn get(&self) -> usize { self.0.load(std::sync::atomic::Ordering::SeqCst) } }
pub struct File {
    kind: FileKind,
    path: Vec<u8>,
    dropped: std::sync::Arc<DropCount>,
}
impl Drop for File {
    fn drop(&mut self) {
        self.dropped.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }
}
pub struct Backend {
    pub eligible_cpus: Cell<usize>,
    pub aligned_request: Cell<Option<(usize,usize)>>,
    pub allocation_hook: Cell<Option<fn(&Backend)>>,
    pub open_hook: Cell<Option<fn(&Backend)>>,
    pub relative_open_hook: Cell<Option<fn(&Backend)>>,
    pub rename_hook: Cell<Option<fn(&Backend)>>,
    pub renamed: RefCell<Vec<(Vec<u8>,Vec<u8>)>>,
    pub rename_result: Cell<Result<()>>,
    pub remove_hook: Cell<Option<fn(&Backend)>>,
    pub removed: RefCell<Vec<(Vec<u8>,bool)>>,
    pub remove_result: Cell<Result<()>>,
    pub mkdir_hook: Cell<Option<fn(&Backend)>>,
    pub created_directories: RefCell<Vec<(Vec<u8>, CreationPermissions)>>,
    pub metadata_error: Cell<Option<Error>>,
    pub metadata_calls: Cell<usize>,
    pub kind_calls: Cell<usize>,
    pub path_error: Cell<Option<Error>>,
    pub path_override: RefCell<Option<Vec<u8>>>,
    pub path_hook: Cell<Option<fn(&Backend)>>,
    pub deny_search: Cell<bool>,
    pub mapping_hook: Cell<Option<fn(&Backend)>>,
    pub mapped_file: RefCell<Option<Vec<u8>>>,
    pub terminal_hook: Cell<Option<fn(&Backend)>>,
    pub terminal_file: RefCell<Option<Vec<u8>>>,
    pub chmod_hook: Cell<Option<fn(&Backend)>>,
    pub chmod_result: Cell<Result<()>>,
    pub chmod_calls: RefCell<Vec<(Vec<u8>,CreationPermissions)>>,
    pub truncate_hook: Cell<Option<fn(&Backend)>>,
    pub truncate_result: Cell<Result<()>>,
    pub truncate_calls: RefCell<Vec<(Vec<u8>, u64)>>,
    pub sync_hook: Cell<Option<fn(&Backend)>>,
    pub sync_result: Cell<Result<()>>,
    pub sync_calls: RefCell<Vec<(Vec<u8>, bool)>>,
    pub bad_alignment: Cell<bool>,
    pub bad_size: Cell<bool>,
    pub depth: Cell<usize>,
    pub context: Cell<bool>,
    pub hook: Cell<Option<fn()>>,
    pub time: Cell<Option<Timestamp>>,
    pub entropy_ok: Cell<bool>,
    pub panic_log: Cell<bool>,
    pub reenter_read: Cell<bool>,
    pub reenter_metadata: Cell<bool>,
    task_name: RefCell<Vec<u8>>,
    pub messages: RefCell<Vec<Vec<u8>>>,
    pub pages: Rc<Cell<usize>>,
    pub files: std::sync::Arc<DropCount>,
    pub descriptor_closes: std::sync::atomic::AtomicUsize,
    pub prepare_lock_hook: RefCell<Option<Box<dyn FnOnce()>>>,
    pub lock_conflict: Cell<Option<FileLock>>,
    pub lock_query: Cell<Option<(u64,u64,FileLockKind)>>,
    pub io_hook: RefCell<Option<Box<dyn Fn()>>>,
    pub park_pair: Option<std::sync::Arc<(std::sync::Mutex<usize>, std::sync::Condvar)>>,
    pub park_entered: Option<std::sync::mpsc::SyncSender<()>>,
    pub opens: Cell<usize>,
    pub data: RefCell<Vec<u8>>,
    pub fail: Cell<bool>,
    pub waits: Cell<usize>,
    pub yields: Cell<usize>,
}
impl Backend {
    pub fn new() -> Self {
        Self {
            eligible_cpus: Cell::new(1),
            aligned_request: Cell::new(None),
            allocation_hook: Cell::new(None),
            open_hook: Cell::new(None),
            relative_open_hook: Cell::new(None),
            rename_hook:Cell::new(None),renamed:RefCell::new(Vec::new()),rename_result:Cell::new(Ok(())),
            remove_hook:Cell::new(None), removed:RefCell::new(Vec::new()), remove_result:Cell::new(Ok(())),
            mkdir_hook: Cell::new(None), created_directories: RefCell::new(Vec::new()),
            metadata_error: Cell::new(None), metadata_calls: Cell::new(0), kind_calls: Cell::new(0), path_error: Cell::new(None), path_override:RefCell::new(None),path_hook:Cell::new(None), deny_search: Cell::new(false),
            mapping_hook: Cell::new(None),
            mapped_file: RefCell::new(None),
            terminal_hook: Cell::new(None), terminal_file: RefCell::new(None),
            chmod_hook:Cell::new(None),chmod_result:Cell::new(Ok(())),chmod_calls:RefCell::new(Vec::new()),
            truncate_hook: Cell::new(None), truncate_result: Cell::new(Err(Error::Unsupported)), truncate_calls: RefCell::new(Vec::new()),
            sync_hook: Cell::new(None), sync_result: Cell::new(Err(Error::Unsupported)), sync_calls: RefCell::new(Vec::new()),
            bad_alignment: Cell::new(false),
            bad_size: Cell::new(false),
            depth: Cell::new(0),
            context: Cell::new(true),
            hook: Cell::new(None),
            time: Cell::new(None),
            entropy_ok: Cell::new(false),
            panic_log: Cell::new(false),
            reenter_read: Cell::new(false),
            reenter_metadata: Cell::new(false),
            task_name: RefCell::new(b"task".to_vec()),
            messages: RefCell::new(Vec::new()),
            pages: Rc::new(Cell::new(0)),
            files: std::sync::Arc::new(DropCount(std::sync::atomic::AtomicUsize::new(0))),
            descriptor_closes: std::sync::atomic::AtomicUsize::new(0),
            prepare_lock_hook: RefCell::new(None),
            lock_conflict: Cell::new(None),lock_query:Cell::new(None),
            io_hook: RefCell::new(None), park_pair: None, park_entered: None,
            opens: Cell::new(0),
            data: RefCell::new(b"abcdef".to_vec()),
            fail: Cell::new(false),
            waits: Cell::new(0),
            yields: Cell::new(0),
        }
    }
}
// Test-only in-memory service: never linked as a target provider. Scheduling is
// modeled separately; this backend is not evidence of native service readiness.
unsafe impl NativeServices for Backend {
    fn available_parallelism(&self) -> Result<usize> { Ok(self.eligible_cpus.get()) }
    type Mask<'a> = Mask<'a>;
    fn mask(&self) -> Mask<'_> {
        self.depth.set(self.depth.get() + 1);
        Mask(&self.depth)
    }
    fn is_current_context(&self) -> bool {
        self.context.get()
    }
    fn current_cpu(&self) -> Option<usize> {
        assert!(self.depth.get() > 0, "current_cpu called without backend.mask()");
        Some(0)
    }
    type Pages = Pages;
    type Reservation = NoReservation;
    type Mapping = UnavailableMapping;
    fn map_zeroed(&self,_:usize,_:MappingAccess)->Result<Self::Mapping>{
        if let Some(hook)=self.mapping_hook.take(){hook(self);}
        Err(Error::Unsupported)
    }
    fn map_file(&self,file:&Self::OwnedFile,_:u64,_:usize,_:MappingAccess,_:FileView)->Result<Self::Mapping>{
        assert_eq!(self.depth.get(),0);
        if let Some(hook)=self.mapping_hook.take(){hook(self);}
        *self.mapped_file.borrow_mut()=Some(file.path.clone());
        Err(Error::Unsupported)
    }
    fn protect_mapping(&self,_:&mut Self::Mapping,_:MappingAccess)->Result<()>{Err(Error::Unsupported)}
    fn release_mapping(&self,_:Self::Mapping)->Result<()>{Err(Error::Unsupported)}

    type OwnedFile = File;
    type Directory = ();
    fn relative_open(&self, dir: &File, path: &[u8], options: OpenOptions) -> Result<File> {
        assert_eq!(self.depth.get(),0);
        if let Some(hook) = self.relative_open_hook.take() { hook(self); }
        if dir.kind != FileKind::Directory {
            return Err(Error::NotDirectory);
        }
        let mut full = dir.path.clone();
        if full != b"/" {
            full.push(b'/');
        }
        full.extend_from_slice(path);
        self.open(&full, options)
    }
    fn rename(&self,source:Option<&File>,old:&[u8],destination:Option<&File>,new:&[u8])->Result<()>{
        assert_eq!(self.depth.get(),0);
        if let Some(hook)=self.rename_hook.take(){hook(self)}
        let resolve=|parent:Option<&File>,path:&[u8]|{
            let mut full=parent.map_or_else(Vec::new,|p|p.path.clone());
            if parent.is_some()&&full.last()!=Some(&b'/'){full.push(b'/')}
            full.extend_from_slice(path);full
        };
        self.renamed.borrow_mut().push((resolve(source,old),resolve(destination,new)));self.rename_result.get()
    }
    fn remove(&self,path:&[u8],directory:bool)->Result<()> {
        assert_eq!(self.depth.get(),0);
        if let Some(hook)=self.remove_hook.take(){hook(self)}
        self.removed.borrow_mut().push((path.to_vec(),directory));self.remove_result.get()
    }
    fn relative_remove(&self,parent:&File,path:&[u8],directory:bool)->Result<()> {
        assert_eq!(self.depth.get(),0);
        if let Some(hook)=self.remove_hook.take(){hook(self)}
        if parent.kind!=FileKind::Directory{return Err(Error::NotDirectory)}
        let mut full=parent.path.clone();if full.last()!=Some(&b'/'){full.push(b'/')};full.extend_from_slice(path);
        self.remove(&full,directory)
    }
    fn create_directory(&self, path: &[u8], permissions: CreationPermissions) -> Result<()> {
        assert_eq!(self.depth.get(),0);
        if let Some(hook) = self.mkdir_hook.take() { hook(self); }
        self.created_directories.borrow_mut().push((path.to_vec(), permissions));
        Ok(())
    }
    fn relative_create_directory(&self, directory: &File, path: &[u8], permissions: CreationPermissions) -> Result<()> {
        assert_eq!(self.depth.get(),0);
        if let Some(hook) = self.mkdir_hook.take() { hook(self); }
        if directory.kind != FileKind::Directory { return Err(Error::NotDirectory) }
        let mut full = directory.path.clone();
        if full.last() != Some(&b'/') { full.push(b'/'); }
        full.extend_from_slice(path);
        self.create_directory(&full, permissions)
    }
    fn snapshot_directory(&self, dir: &File) -> Result<()> {
        assert_eq!(self.depth.get(),0);
        if self.reenter_metadata.get() { if let Some(hook) = self.hook.get() { hook(); } }
        if dir.kind != FileKind::Directory {
            return Err(Error::NotDirectory);
        }
        Ok(())
    }
    fn allocate_pages(&self, count: usize) -> Result<Pages> {
        self.allocate_aligned_pages(count, 1)
    }
    fn allocate_aligned_pages(&self, count: usize, alignment_pages: usize) -> Result<Pages> {
        if let Some(hook)=self.allocation_hook.take(){hook(self);}
        if !alignment_pages.is_power_of_two() { return Err(Error::Invalid); }
        self.aligned_request.set(Some((count,alignment_pages)));
        let alignment = alignment_pages.checked_mul(4096).ok_or(Error::Overflow)?;
        if self.fail.get() {
            return Err(Error::Exhausted);
        }
        let size = count.checked_mul(4096).ok_or(Error::Overflow)?;
        let layout = Layout::from_size_align(size, alignment).map_err(|_| Error::Overflow)?;
        let ptr = NonNull::new(unsafe { alloc_zeroed(layout) }).ok_or(Error::Exhausted)?;
        Ok(Pages {
            ptr,
            size,
            alignment,
            reported_offset: if self.bad_alignment.get() {4096} else {0},
            reported_extra: if self.bad_size.get() {4096} else {0},
            dropped: self.pages.clone(),
        })
    }
    fn open(&self, path: &[u8], _: OpenOptions) -> Result<File> {
        assert_eq!(self.depth.get(),0);
        if let Some(hook) = self.open_hook.take() { hook(self); }
        if self.fail.get() {
            return Err(Error::Missing);
        }
        self.opens.set(self.opens.get() + 1);
        Ok(File {
            kind: if matches!(path, b"/" | b"/dir" | b"/other" | b"/dir/child") {
                FileKind::Directory
            } else if path == b"/console" {
                FileKind::Diagnostic
            } else {
                FileKind::Regular
            },
            path: path.to_vec(),
            dropped: self.files.clone(),
        })
    }
    fn read_at(&self, _: &File, offset: u64, out: &mut [u8]) -> Result<usize> {
        assert_eq!(self.depth.get(),0);
        if let Some(hook) = self.io_hook.borrow_mut().take() { hook(); }
        if self.reenter_read.get() {
            if let Some(hook) = self.hook.get() {
                hook();
            }
        }
        if self.fail.get() {
            return Err(Error::Io);
        }
        let data = self.data.borrow();
        let start = usize::try_from(offset)
            .unwrap_or(usize::MAX)
            .min(data.len());
        let count = (data.len() - start).min(out.len());
        out[..count].copy_from_slice(&data[start..start + count]);
        Ok(count)
    }
    fn write(&self, _: &File, position: WritePosition, input: &[u8]) -> Result<WriteResult> {
        assert_eq!(self.depth.get(),0);
        if self.reenter_read.get() { if let Some(hook) = self.hook.get() { hook(); } }
        if self.fail.get() {
            return Err(Error::ReadOnly);
        }
        let mut data = self.data.borrow_mut();
        let start = match position {
            WritePosition::At(n) => usize::try_from(n).map_err(|_| Error::Overflow)?,
            WritePosition::Append => data.len(),
        };
        let end = start.checked_add(input.len()).ok_or(Error::Overflow)?;
        let length = end.max(data.len());
        data.resize(length, 0);
        data[start..end].copy_from_slice(input);
        Ok(WriteResult {
            bytes: input.len(),
            next: end as u64,
        })
    }
    fn change_file_permissions(&self,file:&File,p:CreationPermissions)->Result<()>{
        assert_eq!(self.depth.get(),0);
        if let Some(hook)=self.chmod_hook.take(){hook(self)}
        self.chmod_calls.borrow_mut().push((file.path.clone(),p));self.chmod_result.get()
    }
    fn change_path_permissions(&self,parent:Option<&File>,path:&[u8],p:CreationPermissions)->Result<()>{
        assert_eq!(self.depth.get(),0);
        if let Some(hook)=self.chmod_hook.take(){hook(self)}
        let mut full=if let Some(parent)=parent{if parent.kind!=FileKind::Directory{return Err(Error::NotDirectory)}parent.path.clone()}else{Vec::new()};
        if !full.is_empty()&&full.last()!=Some(&b'/'){full.push(b'/')}
        full.extend_from_slice(path);self.chmod_calls.borrow_mut().push((full,p));self.chmod_result.get()
    }
    fn truncate_file(&self, file: &File, size: u64) -> Result<()> {
        assert_eq!(self.depth.get(), 0);
        if let Some(hook) = self.truncate_hook.take() { hook(self); }
        self.truncate_calls.borrow_mut().push((file.path.clone(), size));
        self.truncate_result.get()?;
        self.data.borrow_mut().resize(size as usize, 0);
        Ok(())
    }
    fn sync_file(&self, file: &File, data_only: bool) -> Result<()> {
        assert_eq!(self.depth.get(), 0);
        if let Some(hook) = self.sync_hook.take() { hook(self); }
        self.sync_calls.borrow_mut().push((file.path.clone(), data_only));
        self.sync_result.get()
    }
    fn descriptor_closed(&self,_file:&File){self.descriptor_closes.fetch_add(1,std::sync::atomic::Ordering::Relaxed);}
    fn prepare_file_lock(&self, _: &File) -> Result<()> {
        assert_eq!(self.depth.get(), 0);
        if let Some(hook) = self.prepare_lock_hook.take() { hook(); }
        Ok(())
    }
    fn query_file_lock(&self,_file:&File,start:u64,length:u64,kind:FileLockKind)->Result<Option<FileLock>>{
        assert!(self.depth.get() > 0);
        self.lock_query.set(Some((start,length,kind)));Ok(self.lock_conflict.get())
    }
    fn file_kind(&self, file: &File) -> Result<FileKind> {
        assert_eq!(self.depth.get(),0);
        self.kind_calls.set(self.kind_calls.get()+1);
        Ok(file.kind)
    }
    fn metadata(&self, file: &File) -> Result<Metadata> {
        assert_eq!(self.depth.get(),0);
        self.metadata_calls.set(self.metadata_calls.get()+1);
        let mut m = self.path_metadata(&file.path, true)?;
        m.kind = file.kind;
        if m.kind == FileKind::Directory { m.permissions.execute = !self.deny_search.get(); }
        Ok(m)
    }
    fn path_metadata(&self, _: &[u8], _: bool) -> Result<Metadata> {
        assert_eq!(self.depth.get(),0);
        if let Some(error) = self.metadata_error.get() { return Err(error) }
        if self.reenter_metadata.get() { if let Some(hook) = self.hook.get() { hook(); } }
        Ok(Metadata {
            object: 7,
            stored: None,
            storage: 2,
            kind: FileKind::Regular,
            length: self.data.borrow().len() as u64,
            links: 1,
            permissions: Permissions {
                read: true,
                write: true,
                execute: false,
            },
            accessed: Timestamp {
                seconds: 42,
                nanos: 0,
            },
            modified: Timestamp {
                seconds: 42,
                nanos: 0,
            },
            changed: Timestamp {
                seconds: 42,
                nanos: 0,
            },
        })
    }
    fn relative_metadata(&self, file: &File, path: &[u8], follow: bool) -> Result<Metadata> {
        assert_eq!(self.depth.get(),0);
        if file.kind != FileKind::Directory {
            return Err(Error::NotDirectory);
        }
        if self.deny_search.get() { return Err(Error::Denied) }
        self.path_metadata(path, follow)
    }
    fn file_path(&self, file: &File, out: &mut [u8]) -> Result<usize> {
        if let Some(hook)=self.path_hook.take(){hook(self);}
        assert_eq!(self.depth.get(),0);
        if self.reenter_metadata.get() { if let Some(hook) = self.hook.get() { hook(); } }
        if let Some(error) = self.path_error.get() { return Err(error) }
        let changed=self.path_override.borrow();let path=changed.as_deref().unwrap_or(&file.path);
        if out.len()<path.len(){return Err(Error::NameTooLong)}
        out[..path.len()].copy_from_slice(path);Ok(path.len())
    }
    fn is_terminal(&self, file: &File) -> Result<bool> {
        assert_eq!(self.depth.get(),0);
        if let Some(hook) = self.terminal_hook.take() { hook(self); }
        *self.terminal_file.borrow_mut() = Some(file.path.clone());
        Ok(file.kind == FileKind::Diagnostic)
    }
    fn clock(&self, _: Clock) -> Result<Timestamp> {
        self.time.get().ok_or(Error::Unsupported)
    }
    fn entropy(&self, out: &mut [u8]) -> Result<()> {
        if self.entropy_ok.get() {
            out.fill(0xa5);
            Ok(())
        } else {
            Err(Error::Unsupported)
        }
    }
    fn component_id(&self) -> ComponentId {
        ComponentId::assigned(19).unwrap()
    }
    fn task_id(&self) -> TaskId {
        TaskId::assigned(23).unwrap()
    }
    fn set_task_name(&self, task: TaskId, name: &[u8]) -> Result<()> {
        if task.get() != 23 { return Err(Error::Missing); }
        *self.task_name.borrow_mut() = name.to_vec();
        Ok(())
    }
    fn task_name(&self, task: TaskId, out: &mut [u8]) -> Result<usize> {
        if task.get() != 23 {
            return Err(Error::Missing);
        }
        let name = self.task_name.borrow();
        let out = out.get_mut(..name.len()).ok_or(Error::NameTooLong)?;
        out.copy_from_slice(&name);
        Ok(name.len())
    }
    fn diagnostic(&self, text: &[u8]) {
        assert!(!self.panic_log.get(), "injected backend panic");
        self.messages.borrow_mut().push(text.to_vec());
    }
    fn fatal(&self) -> ! {
        std::process::exit(86)
    }
    fn compare_park(&self, word: &AtomicI32, expected: i32, _: Option<Duration>) -> Result<()> {
        assert_eq!(self.depth.get(), 0);
        if let Some(pair) = &self.park_pair {
            let mut lock = pair.0.lock().unwrap();
            *lock += 1;
            if let Some(entered) = &self.park_entered { entered.send(()).unwrap(); }
            let (_guard, timeout) = pair.1.wait_timeout_while(lock, std::time::Duration::from_secs(5), |_| word.load(std::sync::atomic::Ordering::Acquire) == expected).unwrap();
            assert!(!timeout.timed_out(), "cursor waiter was not awakened");
            self.waits.set(self.waits.get()+1);
            return Ok(());
        }
        if let Some(hook) = self.hook.get() { hook(); }
        if word.load(std::sync::atomic::Ordering::Acquire) != expected {
            return Err(Error::CompareMismatch);
        }
        self.waits.set(self.waits.get() + 1);
        Err(Error::TimedOut)
    }
    fn wake(&self, _: &AtomicI32, wake: Wake) -> Result<usize> {
        if let Some(pair) = &self.park_pair {
            let mut waiters = pair.0.lock().unwrap();
            let count = match wake {
                Wake::One => { pair.1.notify_one(); (*waiters).min(1) }
                Wake::All => { pair.1.notify_all(); *waiters }
            };
            *waiters -= count;
            return Ok(count);
        }
        Err(Error::Missing)
    }
    fn yield_now(&self) {
        assert_eq!(self.depth.get(), 0);
        if let Some(hook) = self.hook.get() {
            hook();
        }
        self.yields.set(self.yields.get() + 1)
    }
    fn exit_task(&self) -> ! {
        std::process::exit(87)
    }
}

pub struct Mask<'a>(&'a Cell<usize>);
impl Drop for Mask<'_> {
    fn drop(&mut self) {
        self.0.set(self.0.get() - 1);
    }
}
