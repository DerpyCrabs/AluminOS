//! Native capabilities for one immortal, sole-CPU foreign component. No POSIX ABI.
extern crate alloc;
use alloc::{collections::BTreeMap, sync::Arc, string::String, vec::Vec};
use aluminos_filesystem::{Filesystem, RamFilesystem, NodeKind};
use aluminos_native_services::*;
use aluminos_scheduler::WaitToken;

// Fatal-only diagnostics use the retained browser console directly; never Host.
macro_rules! backend_failure {
    ($fatal:expr) => {{
        crate::browser_guest::native_failure(format_args!("backend line={}", line!()));
        ($fatal)()
    }};
}


// Pure admission/population helpers shared by real backend and focused host tests.
fn file_view_plan(m:Metadata,offset:u64,length:usize,access:MappingAccess,view:FileView,max_pages:u64)->Result<(usize,usize)>{
    if m.kind!=FileKind::Regular{return Err(Error::Unsupported);}
    if !m.permissions.read{return Err(Error::Denied);}
    if view==FileView::Immutable && (m.permissions.write || access!=MappingAccess::ReadOnly){return Err(Error::Unsupported);}
    if length==0 || offset%4096!=0{return Err(Error::Invalid);}
    let bytes=length.checked_add(4095).ok_or(Error::Overflow)? & !4095;
    if (bytes/4096) as u64>max_pages{return Err(Error::Exhausted);}
    let remaining=m.length.checked_sub(offset).filter(|n|*n!=0).ok_or(Error::Unsupported)?;
    let available=remaining.checked_add(4095).ok_or(Error::Overflow)? & !4095;
    if bytes as u64>available{return Err(Error::Unsupported);}
    // Copy the entire file-backed portion of the last page, not just length.
    // mmap exposes whole pages; the final partial file page is zero padded.
    Ok((bytes/4096,remaining.min(bytes as u64) as usize))
}
// Disk permissions alone cannot establish lifetime immutability. Private views
// own a populated copy; shared views need a coherent pager before admission.
fn disk_view_plan(m:Metadata,offset:u64,length:usize,access:MappingAccess,view:FileView,max_pages:u64)->Result<(usize,usize)>{
    if view!=FileView::Private || m.kind!=FileKind::Regular{return Err(Error::Unsupported)}
    file_view_plan(m,offset,length,access,view,max_pages)
}
fn populate_view(bytes:&mut[u8],copy:usize,offset:u64,mut read:impl FnMut(u64,&mut[u8])->Result<usize>)->Result<()>{
    if copy>bytes.len(){return Err(Error::Invalid);}
    bytes.fill(0);let mut done=0;
    while done<copy{
        let n=read(offset.checked_add(done as u64).ok_or(Error::Overflow)?,&mut bytes[done..copy])?;
        if n==0 || n>copy-done{return Err(Error::Io);}done+=n;
    }Ok(())
}

fn fs_error(e: aluminos_filesystem::Error) -> Error {
    use aluminos_filesystem::Error as F;
    match e {
        F::InvalidPath => Error::Invalid, F::NotFound => Error::Missing,
        F::AlreadyExists => Error::AlreadyExists, F::NotDirectory => Error::NotDirectory,
        F::IsDirectory => Error::IsDirectory, F::DirectoryNotEmpty => Error::Busy,
        F::RootRemoval => Error::Denied, F::FileTooLarge => Error::Overflow,
        F::NoSpace => Error::Exhausted, F::ReadOnly => Error::ReadOnly, F::Io => Error::Io,
    }
}
fn valid_time(t: Timestamp) -> Result<Timestamp> {
    if t.nanos >= 1_000_000_000 { Err(Error::Invalid) } else { Ok(t) }
}
fn path(bytes: &[u8]) -> Result<&str> {
    let s = core::str::from_utf8(bytes).map_err(|_| Error::Invalid)?;
    if s != "/" && (!s.starts_with('/') || s[1..].split('/').any(|c| c.is_empty() || c == "." || c == "..")) {
        return Err(Error::Invalid);
    }
    if s.contains('\0') { return Err(Error::Invalid); }
    Ok(s)
}
fn copy_output(input: &[u8], out: &mut [u8]) -> Result<usize> {
    if out.len() < input.len() { return Err(Error::Overflow); }
    out[..input.len()].copy_from_slice(input);
    Ok(input.len())
}
fn staged_entropy(out: &mut [u8], fill: fn(&mut [u8]) -> Result<()>) -> Result<()> {
    let mut staging = Vec::new();
    staging.try_reserve_exact(out.len()).map_err(|_| Error::Exhausted)?;
    staging.resize(out.len(), 0);
    fill(&mut staging)?;
    out.copy_from_slice(&staging);
    Ok(())
}
fn exclusive<T>(owner: &mut Arc<T>) -> Result<&mut T> {
    Arc::get_mut(owner).ok_or(Error::Busy)
}
fn permits(policy: Permissions, requested: Permissions) -> bool {
    (!requested.read || policy.read) && (!requested.write || policy.write) && (!requested.execute || policy.execute)
}

/// Native maximum grants. No uid/gid, umask, group or POSIX mode interpretation.
#[derive(Clone, Copy)]
pub struct PermissionPolicy {
    pub root: Permissions,
    pub maximum_created: Permissions,
    pub allow_create: bool,
}
/// Borrowed bootstrap input. Bytes and canonical absolute UTF-8 path are copied
/// into private owned RAM; authentication and bundle decoding belong to caller.
pub struct ResourceFile<'a> {
    pub path: &'a [u8],
    pub data: &'a [u8],
}
struct SnapshotEntry { object:u64, kind:FileKind, name:String }
struct DirectoryData { entries:Vec<SnapshotEntry> }
impl DirectorySnapshot for DirectoryData {
    fn len(&self)->usize{self.entries.len()}
    fn entry(&self,index:usize)->Option<DirectoryEntry<'_>>{self.entries.get(index).map(|e|DirectoryEntry{object:e.object,kind:e.kind,name:e.name.as_bytes()})}
}
struct Object { path: String, metadata: Metadata }
/// Only this module can reach the filesystem. There is deliberately no unlink,
/// rename, replacement or external mutable-filesystem capability.
pub(crate) struct SharedFiles { pub(crate) store: spin::Mutex<FileStore> }
pub(crate) struct FileStore { fs: RamFilesystem, objects: Vec<Object>, policy: PermissionPolicy, max_file_len: usize, imported: bool }
impl FileStore {
    pub(crate) fn new(max_file_len: usize, policy: PermissionPolicy, now: Timestamp) -> Result<Self> {
        valid_time(now)?;
        let mut objects = Vec::new();
        objects.try_reserve_exact(1).map_err(|_| Error::Exhausted)?;
        objects.push(Object { path: String::from("/"), metadata: metadata(1, FileKind::Directory, policy.root, now) });
        Ok(Self { fs: RamFilesystem::new(max_file_len), objects, policy, max_file_len, imported: false })
    }
    /// Build a wholly private candidate; no mutation of self until every native
    /// creation/write succeeds. Caller masks allocations and candidate disposal.
    fn install_resources(&mut self, files: &[ResourceFile<'_>], now: Timestamp) -> Result<()> {
        if self.imported || self.objects.len() != 1 { return Err(Error::Busy); }
        valid_time(now)?;
        // Plan files first, so ancestor conflicts are independent of input order.
        let mut plan: Vec<(&str, Option<&[u8]>)> = Vec::new();
        plan.try_reserve_exact(files.len()).map_err(|_| Error::Exhausted)?;
        let mut total = 0usize;
        for file in files {
            let p = path(file.path)?;
            if p == "/" { return Err(Error::IsDirectory); }
            if file.data.len() > self.max_file_len || file.data.len() > isize::MAX as usize { return Err(Error::Overflow); }
            total = total.checked_add(file.data.len()).filter(|n| *n <= isize::MAX as usize).ok_or(Error::Overflow)?;
            if plan.iter().any(|(prior, _)| *prior == p) { return Err(Error::AlreadyExists); }
            plan.push((p, Some(file.data)));
        }
        for file in files {
            let p = path(file.path)?;
            for (end, _) in p.match_indices('/').skip(1) {
                let ancestor = &p[..end];
                match plan.iter().find(|(prior, _)| *prior == ancestor) {
                    Some((_, Some(_))) => return Err(Error::NotDirectory),
                    Some((_, None)) => {},
                    None => {
                        plan.try_reserve(1).map_err(|_|Error::Exhausted)?;
                        plan.push((ancestor, None));
                    }
                }
            }
        }
        // Canonical path prefixes sort before descendants, creating parents first.
        plan.sort_unstable_by_key(|(p, _)| *p);
        let mut candidate = Self::new(self.max_file_len, self.policy, now)?;
        candidate.objects[0].metadata = self.objects[0].metadata;
        for (p, data) in plan {
            let kind = if let Some(bytes) = data {
                candidate.fs.create_file(p).map_err(fs_error)?;
                if candidate.fs.write(p, 0, bytes).map_err(fs_error)? != bytes.len() { return Err(Error::Io); }
                FileKind::Regular
            } else {
                candidate.fs.create_dir(p).map_err(fs_error)?;
                FileKind::Directory
            };
            let permissions = Permissions { read: true, write: false, execute: kind == FileKind::Directory };
            candidate.objects.push(Object { path: String::from(p), metadata: metadata(candidate.objects.len() as u64 + 1, kind, permissions, now) });
        }
        candidate.imported = true;
        *self = candidate;
        Ok(())
    }
    fn traverse(&self, p: &str) -> Result<()> {
        if p != "/" && !self.policy.root.execute { return Err(Error::Denied); }
        for (end, _) in p.match_indices('/').skip(1) {
            if let Some(parent) = self.objects.iter().find(|o| o.path == p[..end]) {
                if parent.metadata.kind == FileKind::Directory && !parent.metadata.permissions.execute { return Err(Error::Denied); }
            }
        }
        Ok(())
    }
    fn index(&self, p: &str) -> Result<usize> {
        self.traverse(p)?;
        self.objects.iter().position(|o| o.path == p).ok_or(Error::Missing)
    }
    pub(crate) fn open(&mut self, p: &str, o: OpenOptions, now: Timestamp) -> Result<usize> {
        path(p.as_bytes())?;
        self.traverse(p)?;
        valid_time(now)?;
        if o.truncate && !o.access.writable() { return Err(Error::Denied); }
        let existing = self.fs.metadata(p);
        let index = match existing {
            Ok(m) => {
                if o.create && o.exclusive { return Err(Error::AlreadyExists); }
                if o.directory && m.kind != NodeKind::Directory { return Err(Error::NotDirectory); }
                let i = self.index(p)?;
                let permissions = self.objects[i].metadata.permissions;
                if (o.access.readable() && !permissions.read) || (o.access.writable() && !permissions.write) { return Err(Error::Denied); }
                if m.kind == NodeKind::Directory && (o.access.writable() || o.truncate) { return Err(Error::IsDirectory); }
                i
            }
            Err(aluminos_filesystem::Error::NotFound) if o.create => {
                if o.directory { return Err(Error::NotDirectory); }
                let permissions=o.permissions.owner_only()?;
                if !self.policy.allow_create || !permits(self.policy.maximum_created, permissions) { return Err(Error::Denied); }
                if (o.access.readable() && !permissions.read) || (o.access.writable() && !permissions.write) { return Err(Error::Denied); }
                self.objects.try_reserve(1).map_err(|_|Error::Exhausted)?;
                let parent = p.rsplit_once('/').ok_or(Error::Invalid)?.0;
                let parent = if parent.is_empty() { "/" } else { parent };
                let parent_index = self.index(parent)?;
                let grant = self.objects[parent_index].metadata.permissions;
                if !grant.write || !grant.execute { return Err(Error::Denied); }
                let owned = String::from(p);
                self.fs.create_file(p).map_err(fs_error)?;
                let i = self.objects.len();
                self.objects.push(Object { path: owned, metadata: metadata(i as u64 + 1, FileKind::Regular, permissions, now) });
                i
            }
            Err(e) => return Err(fs_error(e)),
        };
        if o.truncate {
            self.fs.truncate(p, 0).map_err(fs_error)?;
            self.objects[index].metadata.modified = now;
            self.objects[index].metadata.changed = now;
        }
        Ok(index)
    }
    fn create_directory(&mut self, p: &str, permissions: CreationPermissions, now: Timestamp) -> Result<()> {
        let permissions=permissions.owner_only()?;
        path(p.as_bytes())?; self.traverse(p)?; valid_time(now)?;
        if self.fs.metadata(p).is_ok() { return Err(Error::AlreadyExists); }
        if !self.policy.allow_create || !permits(self.policy.maximum_created, permissions) { return Err(Error::Denied); }
        let parent = p.rsplit_once('/').ok_or(Error::Invalid)?.0;
        let parent = if parent.is_empty() { "/" } else { parent };
        let parent_index = self.index(parent)?;
        if self.objects[parent_index].metadata.kind != FileKind::Directory { return Err(Error::NotDirectory); }
        let grant = self.objects[parent_index].metadata.permissions;
        if !grant.write || !grant.execute { return Err(Error::Denied); }
        self.objects.try_reserve(1).map_err(|_|Error::Exhausted)?;
        let owned = String::from(p);
        self.fs.create_dir(p).map_err(fs_error)?;
        self.objects.push(Object { path: owned, metadata: metadata(self.objects.len() as u64 + 1, FileKind::Directory, permissions, now) });
        Ok(())
    }
    pub(crate) fn metadata(&mut self, i: usize) -> Result<Metadata> {
        let object = self.objects.get(i).ok_or(Error::BadHandle)?;
        let mut m = object.metadata;
        m.length = self.fs.metadata(&object.path).map_err(fs_error)?.len;
        Ok(m)
    }
    pub(crate) fn read(&mut self, i: usize, offset: u64, output: &mut [u8], now: Timestamp) -> Result<usize> {
        valid_time(now)?;
        let object = self.objects.get_mut(i).ok_or(Error::BadHandle)?;
        let n = self.fs.read(&object.path, offset, output).map_err(fs_error)?;
        object.metadata.accessed = now;
        Ok(n)
    }
    pub(crate) fn write(&mut self, i: usize, position: WritePosition, input: &[u8], now: Timestamp) -> Result<WriteResult> {
        valid_time(now)?;
        let object = self.objects.get_mut(i).ok_or(Error::BadHandle)?;
        if !object.metadata.permissions.write { return Err(Error::Denied); }
        let offset = match position { WritePosition::At(n) => n, WritePosition::Append => self.fs.metadata(&object.path).map_err(fs_error)?.len };
        offset.checked_add(input.len() as u64).ok_or(Error::Overflow)?;
        let n = self.fs.write(&object.path, offset, input).map_err(fs_error)?;
        if n != 0 { object.metadata.modified = now; object.metadata.changed = now; }
        Ok(WriteResult { bytes: n, next: offset + n as u64 })
    }
    /// Resolve the finite no-symlink namespace component by component. Check each
    /// traversed directory before . or .., so file/.. cannot bypass NotDirectory.
    fn resolve(&self,base:&str,bytes:&[u8])->Result<String>{
        if bytes.is_empty(){return Err(Error::Missing);}
        let raw=core::str::from_utf8(bytes).map_err(|_|Error::Invalid)?;
        if raw.contains('\0'){return Err(Error::Invalid);}
        let mut current=String::from(if raw.starts_with('/') {"/"}else{base});
        for segment in raw.split('/') {
            let index=self.index(&current)?;let m=self.objects[index].metadata;
            if m.kind!=FileKind::Directory{return Err(Error::NotDirectory);}
            if !m.permissions.execute{return Err(Error::Denied);}
            match segment{
                ""|"."=>{},
                ".."=>{if current!="/"{let end=current.rfind('/').ok_or(Error::Invalid)?;current.truncate(if end==0{1}else{end});}},
                name=>{if current!="/"{current.push('/');}current.push_str(name);},
            }
        }
        Ok(current)
    }
    fn directory_path(&self, i:usize, relative:&[u8])->Result<String>{
        let object=self.objects.get(i).ok_or(Error::BadHandle)?;
        if object.metadata.kind!=FileKind::Directory{return Err(Error::NotDirectory);}
        if !object.metadata.permissions.execute{return Err(Error::Denied);}
        if relative.is_empty() || relative.starts_with(b"/"){return Err(Error::Invalid);}
        self.resolve(&object.path,relative)
    }
    fn relative_open(&mut self,i:usize,bytes:&[u8],options:OpenOptions,now:Timestamp)->Result<usize>{
        let p=self.directory_path(i,bytes)?;self.open(&p,options,now)
    }
    fn snapshot(&mut self,i:usize)->Result<DirectoryData>{
        let object=self.objects.get(i).ok_or(Error::BadHandle)?;
        if object.metadata.kind!=FileKind::Directory{return Err(Error::NotDirectory);}
        if !object.metadata.permissions.read || !object.metadata.permissions.execute{return Err(Error::Denied);}
        let directory=object.path.clone();
        let listing=self.fs.read_dir(&directory).map_err(fs_error)?;
        let mut entries=Vec::new();entries.try_reserve_exact(listing.len()+2).map_err(|_|Error::Exhausted)?;
        let parent=directory.rsplit_once('/').map(|(p,_)|if p.is_empty(){"/"}else{p}).unwrap_or("/");
        for (name,index) in [(".",i),("..",self.index(parent)?)]{
            entries.push(SnapshotEntry{object:self.objects[index].metadata.object,kind:FileKind::Directory,name:String::from(name)});
        }
        for child in listing{
            let mut full=directory.clone();if full!="/"{full.push('/');}full.push_str(&child.name);
            let index=self.index(&full)?;let m=self.objects[index].metadata;
            entries.push(SnapshotEntry{object:m.object,kind:m.kind,name:child.name});
        }
        Ok(DirectoryData{entries})
    }
    fn relative(&mut self, i:usize, relative:&[u8])->Result<Metadata>{
        let p=self.directory_path(i,relative)?;
        self.fs.metadata(&p).map_err(fs_error)?;
        let index=self.index(&p)?;self.metadata(index)

    }
}
fn metadata(object: u64, kind: FileKind, permissions: Permissions, now: Timestamp) -> Metadata {
    Metadata { object, storage: 0, stored: None, kind, length: 0, links: 1, permissions, accessed: now, modified: now, changed: now }
}

struct WaitEntry { token: Arc<WaitToken>, users: usize }
pub(crate) struct WaitRegistry { entries: BTreeMap<usize, WaitEntry> }
impl WaitRegistry {
    pub(crate) fn is_empty(&self) -> bool { self.entries.is_empty() }
    pub(crate) fn new() -> Self { Self { entries: BTreeMap::new() } }
    pub(crate) fn acquire(&mut self, address: usize) -> Result<Arc<WaitToken>> {
        if let Some(entry) = self.entries.get_mut(&address) {
            entry.users = entry.users.checked_add(1).ok_or(Error::Exhausted)?;
            return Ok(Arc::clone(&entry.token));
        }
        let token = Arc::new(WaitToken::new().map_err(|_| Error::Exhausted)?);
        self.entries.insert(address, WaitEntry { token: Arc::clone(&token), users: 1 });
        Ok(token)
    }
    pub(crate) fn find(&self, address: usize) -> Option<Arc<WaitToken>> {
        self.entries.get(&address).map(|entry| Arc::clone(&entry.token))
    }
    pub(crate) fn release(&mut self, address: usize) {
        if let Some(entry) = self.entries.get_mut(&address) {
            entry.users -= 1;
            if entry.users == 0 { self.entries.remove(&address); }
        }
    }
}

/// Native virtual owner, shared by production backend and the focused SMP probe.
#[cfg(not(test))]
pub struct NativeMapping { owner: core::mem::ManuallyDrop<crate::arch::memory::owned::OwnedMapping> }
#[cfg(not(test))]
impl NativeMapping {
    pub(crate) fn new(owner: crate::arch::memory::owned::OwnedMapping) -> Self {
        Self { owner: core::mem::ManuallyDrop::new(owner) }
    }
    pub(crate) fn owner_mut(&mut self) -> &mut crate::arch::memory::owned::OwnedMapping { &mut self.owner }
    pub(crate) fn into_owner(self) -> crate::arch::memory::owned::OwnedMapping {
        core::mem::ManuallyDrop::into_inner(self.owner)
    }
}
#[cfg(not(test))]
// SAFETY: retains the authentic exclusive mapping. Numeric projection creates no
// byte borrow; only exact native release may consume its retained backing.
unsafe impl MappingLease for NativeMapping {
    fn base(&self) -> core::ptr::NonNull<u8> {
        core::ptr::NonNull::new(self.owner.address() as *mut u8).expect("admitted mapping address")
    }
    fn bytes(&self) -> usize { self.owner.bytes() as usize }
    fn access(&self) -> MappingAccess {
        match self.owner.access() {
            crate::arch::memory::owned::Access::ReadOnly => MappingAccess::ReadOnly,
            crate::arch::memory::owned::Access::ReadWrite => MappingAccess::ReadWrite,
        }
    }
}

#[cfg(not(test))]
pub use production::*;
#[cfg(not(test))]
mod production {
    use super::*;
    use crate::arch;
    use crate::{acpi_host::BootstrapHost, frame_owner::{Frames, Pages}, thread_runtime::ClockIrq};
    use aluminos_acpi::host::{Host, InterruptState};
    use aluminos_scheduler::{Scheduler, Thread, ThreadId, WaitResult, Exit};
    use core::{mem::ManuallyDrop, ptr::NonNull, sync::atomic::{AtomicI32, Ordering, fence}};

    pub type NativeScheduler = Scheduler<'static, ClockIrq<'static>>;
    pub type NativeSchedulerAccess = aluminos_scheduler::home::Access<ClockIrq<'static>>;
    pub struct IrqMask<'a> { host: &'a BootstrapHost, saved: Option<InterruptState> }
    impl<'a> IrqMask<'a> {
        fn new(host: &'a BootstrapHost) -> Self { Self { host, saved: Some(host.disable_interrupts()) } }
    }
    impl Drop for IrqMask<'_> {
        fn drop(&mut self) { if let Some(saved) = self.saved.take() { self.host.restore_interrupts(saved); } }
    }
    /// Scheduler registry guards borrow the local interrupt mask so a task
    /// cannot restore preemption while retaining a registry lock.
    struct RegistryLock<T>(spin::Mutex<T>);
    impl<T> RegistryLock<T> {
        fn new(value: T) -> Self { Self(spin::Mutex::new(value)) }
        fn get_mut(&mut self) -> &mut T { self.0.get_mut() }
        fn lock<'a>(&'a self, _mask: &'a IrqMask<'_>) -> spin::MutexGuard<'a, T> {
            self.0.lock()
        }
    }
    /// Non-cloneable assignment authority, consumed by the component backend.
    pub struct AssignedComponentId(ComponentId);
    impl AssignedComponentId {
        /// # Safety
        /// Caller assigned this unique ID to this component and retains no other
        /// assignment with this value while the component is live.
        pub unsafe fn new(value: u32) -> Result<Self> { ComponentId::assigned(value).map(Self) }
    }
    pub struct Hooks {
        pub is_current_context: fn() -> bool,
        pub entropy: fn(&mut [u8]) -> Result<()>,
        pub wall: fn() -> Result<Timestamp>,
        pub output: fn(&[u8]),
        pub diagnostic: fn(&[u8]),
        /// Terminal even after Host poisoning: no Host calls, scheduling, or
        /// unwinding. Native owner failure may leave IRQ masks intentionally held.
        pub fatal: fn() -> !,
    }
    /// Per-call proof supplied by the parent using authentic stack-owner bounds.
    #[derive(Clone,Copy)]
    pub struct VmAdmission { pub current_stack: fn()->bool, pub anonymous: bool }
    enum PageBacking {
        Frames(ManuallyDrop<Pages<'static>>),
        Owned(ManuallyDrop<arch::memory::owned::OwnedMapping>, VmAdmission, fn()->!),
        Segmented(Option<arch::memory::owned::OwnedReservation>, VmAdmission, fn()->!),
    }
    pub struct NativePages { host: &'static BootstrapHost, backing: PageBacking, bytes: usize }
    pub struct NativeReservation(arch::memory::owned::OwnedReservation);
    // SAFETY: authentic affine native VA capability. Vacant ranges are unmapped;
    // committed queries reflect retained initialized Pages and healthy mappings.
    unsafe impl ReservationLease for NativeReservation {
        fn base(&self) -> NonNull<u8> { NonNull::new(self.0.address() as *mut u8).expect("owned reservation address") }
        fn bytes(&self) -> usize { self.0.bytes() as usize }
        fn committed(&self, offset: usize, bytes: usize) -> bool { self.0.contains_committed(offset as u64, bytes as u64) }
        fn vacant(&self, offset: usize, bytes: usize) -> bool { self.0.can_commit(offset as u64, bytes as u64) }
    }
    // SAFETY: exclusive real Frames lease, initialized once; no slices retained
    // or reconstructed while foreign code owns bytes. Pointer survives moves.
    unsafe impl PageLease for NativePages {
        fn base(&self) -> NonNull<u8> {
            let address = match &self.backing {
                PageBacking::Frames(pages) => pages.address(),
                PageBacking::Owned(owner, _, _) => owner.address() as usize,
                PageBacking::Segmented(res, _, _) => res.as_ref().expect("live segmented pages").address() as usize,
            };
            NonNull::new(address as *mut u8).expect("admitted page address")
        }
        fn bytes(&self) -> usize { self.bytes }
    }
    impl Drop for NativePages {
        fn drop(&mut self) {
            let _mask = IrqMask::new(self.host);
            match &mut self.backing {
                PageBacking::Frames(pages)=>unsafe { ManuallyDrop::drop(pages); },
                PageBacking::Owned(owner,admission,fatal)=>{
                    if !(admission.current_stack)(){backend_failure!(fatal);}
                    // Exact owned view is consumed only after foreign quiescence.
                    let owner=unsafe{ManuallyDrop::take(owner)};
                    match self.host.unmap_owned(owner){Ok(pages)=>drop(pages),Err(_)=>backend_failure!(fatal)}
                }
                PageBacking::Segmented(res, admission, fatal) => {
                    if !(admission.current_stack)() { backend_failure!(fatal); }
                    if let Some(res) = res.take() {
                        match self.host.retire_reserved(res) {
                            Ok(retired) => retired.release(),
                            Err(_) => backend_failure!(fatal),
                        }
                    }
                }
            }
        }
    }
    struct DiskFile { file:crate::ext4_native::File<'static,'static>, scheduler:NativeSchedulerAccess, context:fn()->bool, fatal:fn()->! }
    impl Drop for DiskFile {fn drop(&mut self){
        let ok = crate::arch::runtime::with_local_interrupts_masked(|| {
            (self.context)() && self.scheduler.current().map(|s|s.scheduler_id()).ok() == Some(self.file.scheduler_id())
        });
        if !ok { (self.fatal)() }
        // The inner file queues retirement on its authenticated home; no wait.
    }}
    enum Resource { File(usize), EmptyInput(Metadata), Diagnostic(Metadata), Null(Metadata),
        Ext4(DiskFile),
    }
    enum Snapshot { Ram(DirectoryData), Ext4(crate::ext4_native::Directory<'static>) }
    impl DirectorySnapshot for Snapshot {
        fn len(&self)->usize{match self{Self::Ram(data)=>data.len(),Self::Ext4(data)=>data.len()}}
        fn entry(&self,index:usize)->Option<DirectoryEntry<'_>>{match self{Self::Ram(data)=>data.entry(index),Self::Ext4(data)=>data.entry(index)}}
    }
    /// An owned reference to the private store, not a descriptor or a public path.
    pub struct OwnedFile {
        host: &'static BootstrapHost,
        store_id: usize,
        store: Option<ManuallyDrop<Arc<SharedFiles>>>,
        resource: Resource,
        access: Access,
    }
    impl OwnedFile {
        pub(crate) fn opened_size(&self) -> Option<u64> {
            match &self.resource {
                Resource::Ext4(disk) => Some(disk.file.opened_size()),
                _ => None,
            }
        }
        pub(crate) fn opened_is_dir(&self) -> Option<bool> {
            match &self.resource {
                Resource::Ext4(disk) => {
                    Some(disk.file.opened_kind() == aluminos_native_services::FileKind::Directory)
                }
                _ => None,
            }
        }
        pub(crate) fn opened_inode(&self) -> Option<u32> {
            match &self.resource {
                Resource::Ext4(disk) => Some(disk.file.opened_inode()),
                _ => None,
            }
        }
    }
    impl Drop for OwnedFile {
        fn drop(&mut self) {
            if let Some(store) = self.store.as_mut() {
                let _mask = IrqMask::new(self.host);
                unsafe { ManuallyDrop::drop(store); }
            }
        }
    }
    pub struct OwnedDirectory { host:&'static BootstrapHost, data:ManuallyDrop<Snapshot> }
    impl DirectorySnapshot for OwnedDirectory {
        fn len(&self)->usize{self.data.len()}
        fn entry(&self,index:usize)->Option<DirectoryEntry<'_>>{self.data.entry(index)}
    }
    impl Drop for OwnedDirectory {fn drop(&mut self){let _mask=IrqMask::new(self.host);unsafe{ManuallyDrop::drop(&mut self.data);}}}
    struct TaskName { id: TaskId, native: ThreadId, name: Vec<u8>, length: usize, foreign: bool }
    pub struct Backend {
        host: &'static BootstrapHost,
        frames: &'static Frames,
        scheduler: NativeSchedulerAccess,
        component: AssignedComponentId,
        hooks: Hooks,
        vm: Option<VmAdmission>,
        files: ManuallyDrop<Arc<SharedFiles>>,
        disk:Option<crate::ext4_native::Mount<'static,'static>>,
        waits: RegistryLock<WaitRegistry>,
        tasks: RegistryLock<Vec<Option<TaskName>>>,
    }
    impl Backend {
        pub(crate) fn benchmark_guarded_mapping(&self,count:usize)->Result<NativeMapping> {
            self.vm_admitted()?; let _mask=IrqMask::new(self.host);
            if count==0 || count as u64>arch::memory::owned::MAX_PAGES {return Err(Error::Invalid);}
            let pages=self.frames.allocate(count as u64,1).map_err(|_|Error::Exhausted)?;
            self.publish_view_layout(pages,MappingAccess::ReadWrite,arch::memory::owned::Layout::Guarded)
        }
        /// # Safety
        /// This component is immortal once published. Local is sole-CPU; Homes
        /// authenticates fixed foreground CPUs and all shared state uses explicit
        /// locks. No IRQ entry, migration or same-CPU reentry. Callbacks are retained
        /// native services, never libc/C++, never scheduling/reentrant/panicking.
        /// Context callback checks actual CPU and IRQ context without touching
        /// component state. Wall time is caller-qualified; entropy is secure
        /// native hardware entropy (x86 RDRAND), never a deterministic substitute.
        /// Parent owns console behind output/diagnostic and retains it forever.
        /// Output consumes every supplied byte or terminates through native fatal;
        /// it must not silently discard output or report partial writes as success.
        /// Only registered scheduled tasks invoke park/yield/exit; dispatcher
        /// drives Scheduler::run and BootstrapHost::dispatch outside this backend.
        /// Allocation failure terminates; unwinding through this backend forbidden.
        /// Caller pins each futex mapping through every wait and wake invocation.
        /// Foreign exit callers completed upstream TLS/stack cleanup and have no
        /// owned Rust resources or borrows on the stack being abandoned.
        pub unsafe fn new(host: &'static BootstrapHost, frames: &'static Frames, scheduler: impl Into<NativeSchedulerAccess>,
            component: AssignedComponentId, policy: PermissionPolicy, max_file_len: usize, hooks: Hooks) -> Result<Self> {
            if !(hooks.is_current_context)() { return Err(Error::Denied); }
            let scheduler=scheduler.into();
            scheduler.current().map_err(|_|Error::Denied)?;
            let _mask = IrqMask::new(host);
            let now = valid_time((hooks.wall)()?)?;
            Ok(Self { host, frames, scheduler, component, hooks, vm: None,
                disk:None,
                files: ManuallyDrop::new(Arc::new(SharedFiles { store: spin::Mutex::new(FileStore::new(max_file_len, policy, now)?) })),
                waits: RegistryLock::new(WaitRegistry::new()), tasks: RegistryLock::new(Vec::new()) })
        }
        /// Install before publishing any capabilities. The retained service and
        /// scheduler must outlive this backend. No RAM fallback follows errors.
        pub fn install_ext4(&mut self,mount:crate::ext4_native::Mount<'static,'static>)->Result<()>{
            self.check();let _mask=IrqMask::new(self.host);
            if self.disk.is_some()||Arc::strong_count(&self.files)!=1||self.files.store.lock().imported{return Err(Error::Busy)}
            if self.scheduler.current().map_err(|_|Error::Denied)?.scheduler_id()!=mount.scheduler_id(){return Err(Error::Denied)}
            self.disk=Some(mount);Ok(())
        }
        fn disk(&self)->Result<Option<&crate::ext4_native::Mount<'static,'static>>>{
            self.check();
            if let Some(mount)=&self.disk{
                let _mask = IrqMask::new(self.host);
                if self.scheduler.current().map_err(|_|Error::Denied)?.scheduler_id()!=mount.scheduler_id(){return Err(Error::Denied)}
            }
            Ok(self.disk.as_ref())
        }
        fn disk_file<'f>(&self,file:&'f OwnedFile)->Result<Option<&'f crate::ext4_native::File<'static,'static>>>{
            self.check();self.validate(file)?;self.disk()?;
            Ok(match &file.resource{Resource::Ext4(file)=>Some(&file.file),_=>None})
        }
        fn own_disk(&self,file:crate::ext4_native::File<'static,'static>,access:Access)->OwnedFile{
            OwnedFile{host:self.host,store_id:Arc::as_ptr(&self.files) as usize,store:None,access,
                resource:Resource::Ext4(DiskFile{file,scheduler:self.scheduler,context:self.hooks.is_current_context,fatal:self.hooks.fatal})}
        }
        fn scheduler(&self)->&'static NativeScheduler {
            self.scheduler.current().unwrap_or_else(|_|backend_failure!(self.hooks.fatal))
        }
        /// Atomically copy trusted startup resources into the private filesystem.
        /// Call before publishing Backend or creating file/stdio capabilities.
        /// Existing live capabilities (including root/streams) return Busy. A
        /// successful import is one-shot, even for an empty batch. Root policy
        /// remains unchanged; imported directories are r-x and files r--.
        /// All temporary storage, failed candidates and replaced storage are
        /// destroyed under the same real IRQ mask. No scheduling or callbacks
        /// occur except the constructor-qualified timestamp/context services.
        pub fn install_resources(&mut self, files: &[ResourceFile<'_>]) -> Result<()> {
            if self.disk.is_some(){return Err(Error::Busy)}
            self.check();
            let _mask = IrqMask::new(self.host);
            let now = self.time()?;
            let shared = exclusive(&mut self.files)?;
            shared.store.get_mut().install_resources(files, now)
        }
        /// # Safety
        /// Before publication/foreign allocation. The nonpanicking callback
        /// authenticates current stack owner and at least 1 MiB usable stack on
        /// every invoking task/bootstrap context, with room for mapping inspectors.
        /// It must not schedule, allocate, or call foreign code. Bounded nested
        /// Host IRQ masking is permitted: every admission call occurs outside
        /// Host::with, even when an outer IRQ mask token is held. The callback
        /// must finish all Host/registry borrows before returning. Never invoke
        /// admission from inside Host::with or a mapping-owner callback.
        /// Before initial task/FS publication, parent separately authenticates
        /// the retained bootstrap stack; a missing task registry is not success.
        pub unsafe fn configure_vm(&mut self, admission:VmAdmission)->Result<()> {
            fn transferable<T: Send>() {}
            transferable::<NativeMapping>();
            transferable::<NativePages>();
            transferable::<NativeReservation>();
            self.check();
            if self.vm.is_some(){return Err(Error::Busy);}
            if !(admission.current_stack)(){return Err(Error::Denied);}
            {self.vm=Some(admission);Ok(())}
        }
        fn vm_admitted(&self)->Result<VmAdmission>{
            self.check();let admission=self.vm.ok_or(Error::Unsupported)?;
            if !(admission.current_stack)(){return Err(Error::Denied);}Ok(admission)
        }
        fn publish_view(&self,pages:Pages<'static>,access:MappingAccess)->Result<NativeMapping>{
            self.publish_view_layout(pages,access,arch::memory::owned::Layout::Plain)
        }
        fn publish_view_layout(&self,pages:Pages<'static>,access:MappingAccess,layout:arch::memory::owned::Layout)->Result<NativeMapping>{
            // All initialization ended before transfer; no HHDM access follows.
            let mut owner=self.host.map_owned(pages,layout).unwrap_or_else(|_|backend_failure!(self.hooks.fatal));
            if access==MappingAccess::ReadOnly{
                self.host.protect_owned(&mut owner,arch::memory::owned::Access::ReadOnly).unwrap_or_else(|_|backend_failure!(self.hooks.fatal));
            }
            Ok(NativeMapping::new(owner))
        }
        fn check(&self) { if !(self.hooks.is_current_context)() { backend_failure!(self.hooks.fatal); } }
        fn time(&self) -> Result<Timestamp> { valid_time((self.hooks.wall)()?) }
        fn with_files<T>(&self, f: impl FnOnce(&mut FileStore) -> Result<T>) -> Result<T> {
            self.check();
            let _mask = IrqMask::new(self.host);
            let mut store = self.files.store.lock();
            f(&mut store)
        }
        fn validate(&self, file: &OwnedFile) -> Result<()> {
            if Arc::as_ptr(&self.files) as usize == file.store_id { Ok(()) } else { Err(Error::BadHandle) }
        }
        /// Register an authentic reserved/published task in this component's
        /// scheduler set before runnable publication; foreign requires the
        /// qualified Task/SendTask foreign entry and exit contract.
        /// # Safety
        /// Caller retains the authentic PreparedThread or published task and
        /// proves component/home assignment. Registration completes before the
        /// task is runnable; foreign accurately describes the qualified entry.
        pub unsafe fn register_task(&self, native: ThreadId, name: &[u8], foreign: bool) -> Result<TaskId> {
            self.check(); let _mask = IrqMask::new(self.host);
            if name.contains(&0) { return Err(Error::NameTooLong); }
            let id = TaskId::assigned(u32::try_from(native.get()).map_err(|_| Error::Overflow)?)?;
            let mut tasks = self.tasks.lock(&_mask);
            if tasks.iter().flatten().any(|t| t.id == id) { return Err(Error::AlreadyExists); }
            let mut bytes=Vec::new();bytes.try_reserve_exact(name.len()).map_err(|_|Error::Exhausted)?;bytes.extend_from_slice(name);
            let entry=TaskName { id, native, name: bytes, length: name.len(), foreign };
            if let Some(slot)=tasks.iter_mut().find(|t|t.is_none()) {*slot=Some(entry);}
            else {tasks.try_reserve(1).map_err(|_|Error::Exhausted)?;tasks.push(Some(entry));}
            Ok(id)
        }
        /// # Safety
        /// Parent has joined this task off-stack and removed its TCB registry.
        pub unsafe fn unregister_joined_task(&self, native: ThreadId) -> Result<()> {
            self.check(); let _mask = IrqMask::new(self.host);
            let mut tasks = self.tasks.lock(&_mask);
            let slot = tasks.iter_mut().find(|t| t.as_ref().is_some_and(|t| t.native == native)).ok_or(Error::Missing)?;
            *slot = None; Ok(())
        }
        /// # Safety
        /// The prepared identity was registered but never admitted to a home
        /// scheduler/queue. Caller owns the rejected package and has removed its
        /// TCB registration; no execution or future publication remains possible.
        pub unsafe fn unregister_unstarted_task(&self,native:ThreadId)->Result<()> {
            self.check(); let _mask=IrqMask::new(self.host);
            let mut tasks=self.tasks.lock(&_mask);
            let slot=tasks.iter_mut().find(|t|t.as_ref().is_some_and(|t|t.native==native)).ok_or(Error::Missing)?;
            *slot=None; Ok(())
        }
        fn stream(&self, diagnostic: bool) -> Result<OwnedFile> {
            self.check(); let _mask = IrqMask::new(self.host);
            let now = self.time()?;
            // IDs outside the bounded filesystem object range, within this store.
            let m = metadata(if diagnostic { u64::MAX } else { u64::MAX - 1 }, FileKind::Diagnostic,
                Permissions { read: !diagnostic, write: diagnostic, execute: false }, now);
            Ok(OwnedFile { host: self.host, store_id: Arc::as_ptr(&self.files) as usize, store: Some(ManuallyDrop::new(Arc::clone(&self.files))),
                resource: if diagnostic { Resource::Diagnostic(m) } else { Resource::EmptyInput(m) },
                access: if diagnostic { Access::Write } else { Access::Read } })
        }
        fn null_metadata(&self)->Result<Metadata>{
            self.check();
            Ok(metadata(u64::MAX-2,FileKind::Null,Permissions{read:true,write:true,execute:false},self.time()?))
        }
        fn null_file(&self,options:OpenOptions)->Result<OwnedFile>{
            self.check();let _mask=IrqMask::new(self.host);
            if options.directory{return Err(Error::NotDirectory)}
            if options.create && options.exclusive{return Err(Error::AlreadyExists)}
            Ok(OwnedFile{host:self.host,store_id:Arc::as_ptr(&self.files) as usize,store:Some(ManuallyDrop::new(Arc::clone(&self.files))),
                resource:Resource::Null(self.null_metadata()?),access:options.access})
        }
        pub fn diagnostic_sink(&self) -> Result<OwnedFile> { self.stream(true) }
        /// A finite zero-byte native input stream: reads genuinely reach EOF.
        pub fn empty_input(&self) -> Result<OwnedFile> { self.stream(false) }
        /// Batched child-inode metadata query under an open ext4 directory.
        /// Returns `Ok(None)` when the directory is not ext4-backed so callers
        /// fall back to per-entry `relative_metadata`.
        pub fn batch_relative_metadata(
            &self,
            directory: &OwnedFile,
            inodes: &[u32],
        ) -> Result<Option<alloc::vec::Vec<Metadata>>> {
            if let Some(file) = self.disk_file(directory)? {
                let mount = self.disk()?.ok_or(Error::BadHandle)?;
                return mount.batch_relative_metadata(file, inodes).map(Some);
            }
            Ok(None)
        }
        /// Create a hardlink on the persistent ext4 mount.
        pub fn link_path(&self, old: &[u8], new: &[u8]) -> Result<()> {
            if let Some(mount) = self.disk()? {
                return mount.link(
                    core::str::from_utf8(old).map_err(|_| Error::Invalid)?,
                    core::str::from_utf8(new).map_err(|_| Error::Invalid)?,
                    self.time()?,
                );
            }
            Err(Error::Unsupported)
        }
        fn allocate_segmented_pages(
            &self,
            count: usize,
            alignment: usize,
            admission: VmAdmission,
        ) -> Result<NativePages> {
            let bytes = count.checked_mul(4096).ok_or(Error::Overflow)?;
            let mut res = self
                .host
                .reserve_owned(bytes as u64, alignment as u64)
                .map_err(|_| Error::Exhausted)?;
            let mut committed = 0usize;
            while committed < count {
                let mut chunk = (count - committed).min(512);
                let pages = loop {
                    match self.frames.allocate(chunk as u64, 1) {
                        Ok(p) => break p,
                        Err(_) if chunk > 1 => chunk /= 2,
                        Err(error) => {
                            if let Ok(retired) = self.host.retire_reserved(res) {
                                retired.release();
                            }
                            crate::browser_guest::native_failure(format_args!(
                                "segmented-frame-allocation pages={count} alignment={alignment} committed={committed} error={error:?} availability={:?}",
                                self.frames.availability()
                            ));
                            return Err(Error::Exhausted);
                        }
                    }
                };
                let offset = (committed as u64) * 4096;
                if self.host.commit_owned(&mut res, offset, pages).is_err() {
                    if let Ok(retired) = self.host.retire_reserved(res) {
                        retired.release();
                    }
                    return Err(Error::Exhausted);
                }
                committed += chunk;
            }
            Ok(NativePages {
                host: self.host,
                backing: PageBacking::Segmented(Some(res), admission, self.hooks.fatal),
                bytes,
            })
        }
    }
    impl Drop for Backend {
        fn drop(&mut self) {
            let _mask = IrqMask::new(self.host);
            // Pre-publication disposal only (constructor safety contract).
            unsafe { ManuallyDrop::drop(&mut self.files); }
            let waits=self.waits.get_mut();
            waits.entries.clear();
            debug_assert!(waits.is_empty());
        }
    }
    pub(crate) fn read_system_resources(host: &BootstrapHost, frames: &Frames) -> SystemResources {
        let (managed_ram_bytes, free_ram_bytes) = frames.memory_budget();
        SystemResources {
            managed_ram_bytes, free_ram_bytes,
            heap_used_bytes: crate::HEAP.used_bytes(),
            heap_capacity_bytes: crate::HEAP.capacity_bytes(),
            ext4: crate::ext4_channel::io_bytes(),
            nvme: crate::nvme_device::io_bytes(),
            firmware_power: crate::acpi_guest::power_reading(host),
            dedicated_vram: crate::VRAM_BUDGET.with(|budget| *budget),
            intel_gt_clock: crate::intel_memory::request_power_sample().map(|sample| GpuClock {
                observed_ns: sample.time_ns, actual_mhz: sample.actual_mhz,
                requested_mhz: sample.requested_mhz,
            }),
        }
    }

    // SAFETY: resources and mutation are masked; only scheduler calls switch,
    // with all table borrows/masks gone. Callback and lifetime obligations are
    // explicit in unsafe construction/registration, not fabricated authorities.
    unsafe impl NativeServices for Backend {
        fn system_resources(&self) -> Result<SystemResources> {
            Ok(read_system_resources(self.host, self.frames))
        }
        fn cpu_time(&self, cpu: usize) -> Result<CpuTime> {
            crate::smp_runtime::cpu_time(cpu, self.host).ok_or(Error::Missing)
        }
        type Pages = NativePages;
        type Reservation = NativeReservation;
        fn reserve_address_space(&self, bytes: usize, alignment: usize) -> Result<NativeReservation> {
            if !arch::memory::owned::RESERVATIONS_SUPPORTED { return Err(Error::Unsupported); }
            let admission = self.vm_admitted()?;
            if !admission.anonymous { return Err(Error::Unsupported); }
            let _mask = IrqMask::new(self.host);
            self.host.reserve_owned(bytes as u64, alignment as u64).map(NativeReservation).map_err(|_| Error::Exhausted)
        }
        fn prepare_commit_metadata(&self, owner: &mut NativeReservation, offset: usize, bytes: usize) -> Result<()> {
            self.vm_admitted()?; let _mask = IrqMask::new(self.host);
            if !owner.0.can_commit(offset as u64, bytes as u64) { return Err(Error::Invalid); }
            owner.0.prepare_commit(offset as u64, bytes as u64).map_err(|_| Error::Exhausted)
        }
        fn prepare_commit_pages(&self, count: usize) -> Result<NativePages> {
            self.vm_admitted()?;
            if count == 0 || count as u64 > arch::memory::owned::MAX_PAGES { return Err(Error::Invalid); }
            let bytes = count.checked_mul(4096).ok_or(Error::Overflow)?;
            let pages = self.frames.allocate_view(count as u64).map_err(|_| Error::Exhausted)?;
            Ok(NativePages { host: self.host, backing: PageBacking::Frames(ManuallyDrop::new(pages)), bytes })
        }
        fn commit_address_space(&self, owner: &mut NativeReservation, offset: usize, pages: NativePages) -> Result<()> {
            self.vm_admitted()?; let _mask = IrqMask::new(self.host);
            let mut pages = ManuallyDrop::new(pages);
            if !core::ptr::eq(pages.host, self.host) { backend_failure!(self.hooks.fatal); }
            let backing = match &mut pages.backing {
                // SAFETY: consumed prepared owner, destructor disabled before
                // extraction. The native reservation takes sole backing ownership.
                PageBacking::Frames(backing) => unsafe { ManuallyDrop::take(backing) },
                PageBacking::Owned(..) | PageBacking::Segmented(..) => backend_failure!(self.hooks.fatal),
            };
            self.host.commit_owned(&mut owner.0, offset as u64, backing).unwrap_or_else(|_| backend_failure!(self.hooks.fatal));
            Ok(())
        }
        fn decommit_address_space(&self, owner: &mut NativeReservation, offset: usize, bytes: usize) -> Result<()> {
            self.vm_admitted()?; let _mask=IrqMask::new(self.host);
            self.host.decommit_owned(&mut owner.0,offset as u64,bytes as u64).map_err(|_|Error::Io)?.release();
            Ok(())
        }
        fn release_address_space(&self, owner: NativeReservation) -> Result<()> {
            self.vm_admitted()?; let _mask = IrqMask::new(self.host);
            self.host.retire_reserved(owner.0).unwrap_or_else(|_| backend_failure!(self.hooks.fatal)).release();
            Ok(())
        }
        type Mapping = NativeMapping;
        fn map_zeroed(&self,count:usize,access:MappingAccess)->Result<Self::Mapping>{
            {
                self.vm_admitted()?;
                if count==0 || count as u64>arch::memory::owned::MAX_PAGES{return Err(Error::Invalid);}
                let pages=self.frames.allocate_view(count as u64).map_err(|error| {
                    crate::browser_guest::native_failure(format_args!("frame-allocation pages={count} error={error:?} availability={:?}",self.frames.availability()));
                    let _=error; Error::Exhausted
                })?;
                let _mask=IrqMask::new(self.host);
                // Frames::allocate already initializes every byte to zero.
                self.publish_view(pages,access)
            }
        }
        fn map_file(&self,file:&OwnedFile,offset:u64,length:usize,access:MappingAccess,view:FileView)->Result<Self::Mapping>{
            {
                self.vm_admitted()?;self.validate(file)?;
                if !file.access.readable(){return Err(Error::Denied);}
                if let Some(disk)=self.disk_file(file)? {
                    let (count,copy)=disk_view_plan(disk.metadata()?,offset,length,access,view,arch::memory::owned::MAX_PAGES)?;
                    let mut pages=self.frames.allocate_view(count as u64).map_err(|_|Error::Exhausted)?;
                    // The owner can park this task. Neither IRQ masking nor a
                    // filesystem/allocator lock may survive the disk read.
                    let result=populate_view(pages.as_bytes_mut(),copy,offset,|at,out|disk.read_at(at,out));
                    let _mask=IrqMask::new(self.host);
                    if let Err(error)=result{drop(pages);return Err(error)}
                    return self.publish_view(pages,access)
                }
                let _mask=IrqMask::new(self.host);
                let index=match file.resource{Resource::File(i)=>i,_=>return Err(Error::Unsupported)};
                let now=self.time()?;
                // Private store has no removal/replacement/chmod interface.
                // Imported read-only files cannot be written through ANY cap.
                let pages=self.with_files(|s|{
                    let m=s.metadata(index)?;
                    let (count,copy)=file_view_plan(m,offset,length,access,view,arch::memory::owned::MAX_PAGES)?;
                    let mut pages=self.frames.allocate_view(count as u64).map_err(|error| {
                    crate::browser_guest::native_failure(format_args!("frame-allocation pages={count} error={error:?} availability={:?}",self.frames.availability()));
                    let _=error; Error::Exhausted
                })?;
                    populate_view(pages.as_bytes_mut(),copy,offset,|at,out|s.read(index,at,out,now))?;
                    Ok(pages)
                })?;
                // No file reference or mutable slice survives ownership transfer.
                self.publish_view(pages,access)
            }
        }
        fn protect_mapping(&self,mapping:&mut Self::Mapping,access:MappingAccess)->Result<()>{
            {
                self.vm_admitted()?;let _mask=IrqMask::new(self.host);
                self.host.protect_owned(mapping.owner_mut(),match access{MappingAccess::ReadOnly=>arch::memory::owned::Access::ReadOnly,MappingAccess::ReadWrite=>arch::memory::owned::Access::ReadWrite}).unwrap_or_else(|_|backend_failure!(self.hooks.fatal));Ok(())
            }
        }
        fn release_mapping(&self,mapping:Self::Mapping)->Result<()>{
            {
                self.vm_admitted()?;let _mask=IrqMask::new(self.host);
                let owner=mapping.into_owner();
                let pages=self.host.unmap_owned(owner).unwrap_or_else(|_|backend_failure!(self.hooks.fatal));
                drop(pages);Ok(())
            }
        }
        type OwnedFile = OwnedFile;
        type Directory = OwnedDirectory;
        fn relative_open(&self,directory:&OwnedFile,bytes:&[u8],options:OpenOptions)->Result<OwnedFile>{
            if let Some(file)=self.disk_file(directory)?{let mount=self.disk()?.ok_or(Error::BadHandle)?;return mount.open_relative(file,core::str::from_utf8(bytes).map_err(|_|Error::Invalid)?,options,self.time()?).map(|f|self.own_disk(f,options.access))}
            self.check();let _mask=IrqMask::new(self.host);self.validate(directory)?;
            let now=self.time()?;
            let i=match directory.resource{Resource::File(i)=>self.with_files(|s|s.relative_open(i,bytes,options,now))?,_=>return Err(Error::NotDirectory)};
            Ok(OwnedFile{host:self.host,store_id:Arc::as_ptr(&self.files) as usize,store:Some(ManuallyDrop::new(Arc::clone(&self.files))),resource:Resource::File(i),access:options.access})
        }
        fn snapshot_directory(&self,directory:&OwnedFile)->Result<OwnedDirectory>{
            if let Some(file)=self.disk_file(directory)?{let data=file.snapshot_directory()?;return Ok(OwnedDirectory{host:self.host,data:ManuallyDrop::new(Snapshot::Ext4(data))})}
            self.check();let _mask=IrqMask::new(self.host);self.validate(directory)?;
            if !directory.access.readable(){return Err(Error::Denied);}
            let data=match directory.resource{Resource::File(i)=>self.with_files(|s|s.snapshot(i))?,_=>return Err(Error::NotDirectory)};
            Ok(OwnedDirectory{host:self.host,data:ManuallyDrop::new(Snapshot::Ram(data))})
        }
        type Mask<'a> = IrqMask<'a>;
        fn mask(&self) -> Self::Mask<'_> { self.check(); IrqMask::new(self.host) }
        fn is_current_context(&self) -> bool { (self.hooks.is_current_context)() }
        fn current_cpu(&self) -> Option<usize> {
            if !(self.hooks.is_current_context)() { return None; }
            arch::runtime::current_cpu_index()
        }
        fn available_parallelism(&self) -> Result<usize> {
            self.check();
            Ok(match self.scheduler {
                NativeSchedulerAccess::Local(_) => 1,
                NativeSchedulerAccess::Homes(homes) => homes.cpu_count(),
            })
        }
        fn allocate_pages(&self, count: usize) -> Result<NativePages> {
            self.check(); let _mask = IrqMask::new(self.host);
            let bytes = count.checked_mul(4096).filter(|n| *n != 0 && *n <= isize::MAX as usize).ok_or(Error::Invalid)?;
            if self.vm.is_some_and(|v|v.anonymous){
                let admission=self.vm_admitted()?;
                if let Ok(mapping)=self.map_zeroed(count,MappingAccess::ReadWrite) {
                    return Ok(NativePages{host:self.host,backing:PageBacking::Owned(mapping.owner,admission,self.hooks.fatal),bytes});
                }
                let _ = crate::win64_runtime::reclaim_memory_on_pressure();
                if let Ok(mapping)=self.map_zeroed(count,MappingAccess::ReadWrite) {
                    return Ok(NativePages{host:self.host,backing:PageBacking::Owned(mapping.owner,admission,self.hooks.fatal),bytes});
                }
                return self.allocate_segmented_pages(count, 4096, admission);
            }
            let pages = self.frames.allocate(count as u64, 1).map_err(|_| Error::Exhausted)?;
            Ok(NativePages { host: self.host, backing: PageBacking::Frames(ManuallyDrop::new(pages)), bytes })
        }
        fn allocate_aligned_pages(&self,count:usize,alignment_pages:usize)->Result<NativePages>{
            self.check();
            if !alignment_pages.is_power_of_two(){return Err(Error::Invalid);}
            if alignment_pages==1{return self.allocate_pages(count);}
            {
                if !self.vm.is_some_and(|v|v.anonymous){return Err(Error::Unsupported);}
                let admission=self.vm_admitted()?;
                if count==0 || count as u64>arch::memory::owned::MAX_PAGES{return Err(Error::Invalid);}
                let bytes=count.checked_mul(4096).ok_or(Error::Overflow)?;
                let alignment=alignment_pages.checked_mul(4096).ok_or(Error::Overflow)?;
                let layout=arch::memory::owned::Layout::aligned(alignment as u64).map_err(|_|Error::Unsupported)?;
                let _mask=IrqMask::new(self.host);
                let pages = match self.frames.allocate_view(count as u64) {
                    Ok(pages) => pages,
                    Err(_) => {
                        let _ = crate::win64_runtime::reclaim_memory_on_pressure();
                        match self.frames.allocate_view(count as u64) {
                            Ok(pages) => pages,
                            Err(_) => return self.allocate_segmented_pages(count, alignment, admission),
                        }
                    }
                };
                // Frames::allocate already initializes every byte to zero.
                let mapping=self.publish_view_layout(pages,MappingAccess::ReadWrite,layout)?;
                let base=mapping.base();
                {
                    use core::sync::atomic::{AtomicBool,Ordering};
                    static REPORTED:AtomicBool=AtomicBool::new(false);
                    if !REPORTED.swap(true,Ordering::Relaxed){
                        crate::browser_guest::native_failure(format_args!("aligned-anonymous bytes={bytes} alignment={alignment} base={:#x}",base.as_ptr() as usize));
                    }
                }
                Ok(NativePages{host:self.host,backing:PageBacking::Owned(mapping.owner,admission,self.hooks.fatal),bytes})
            }
        }
        fn create_directory(&self, bytes: &[u8], permissions: CreationPermissions) -> Result<()> {
            if let Some(mount)=self.disk()?{return mount.create_directory(core::str::from_utf8(bytes).map_err(|_|Error::Invalid)?,permissions,self.time()?)}
            self.check(); let _mask=IrqMask::new(self.host); let now=self.time()?;
            self.with_files(|s| {let p=s.resolve("/",bytes)?; s.create_directory(&p,permissions,now)})
        }
        fn relative_create_directory(&self, directory:&OwnedFile, bytes:&[u8], permissions:CreationPermissions)->Result<()> {
            if let Some(file)=self.disk_file(directory)?{return self.disk()?.ok_or(Error::BadHandle)?.relative_create_directory(file,core::str::from_utf8(bytes).map_err(|_|Error::Invalid)?,permissions,self.time()?)}
            self.check(); let _mask=IrqMask::new(self.host); self.validate(directory)?; let now=self.time()?;
            match directory.resource {
                Resource::File(i)=>self.with_files(|s| {let p=s.directory_path(i,bytes)?;s.create_directory(&p,permissions,now)}),
                _=>Err(Error::NotDirectory),
            }
        }
        fn open(&self, bytes: &[u8], options: OpenOptions) -> Result<OwnedFile> {
            // Native device endpoint is independent of the mounted disk namespace.
            if bytes==b"/dev/null"{return self.null_file(options)}
            if let Some(mount)=self.disk()?{
                let now = if options.create || options.truncate { self.time()? } else { Timestamp { seconds: 0, nanos: 0 } };
                return mount.open(core::str::from_utf8(bytes).map_err(|_|Error::Invalid)?,options,now).map(|f|self.own_disk(f,options.access));
            }
            self.check(); let _mask = IrqMask::new(self.host);
            let now = self.time()?;
            let i = self.with_files(|s| {let p=s.resolve("/",bytes)?;s.open(&p, options, now)})?;
            Ok(OwnedFile { host: self.host, store_id: Arc::as_ptr(&self.files) as usize, store: Some(ManuallyDrop::new(Arc::clone(&self.files))), resource: Resource::File(i), access: options.access })
        }
        fn read_at(&self, file: &OwnedFile, offset: u64, out: &mut [u8]) -> Result<usize> {
            if let Some(file)=self.disk_file(file)?{return file.read_at(offset,out)}
            self.check(); let _mask = IrqMask::new(self.host); self.validate(file)?;
            if !file.access.readable() { return Err(Error::Denied); }
            match file.resource {
                Resource::File(i) => { let now = self.time()?; self.with_files(|s| s.read(i, offset, out, now)) }
                Resource::EmptyInput(_) | Resource::Null(_) => Ok(0), Resource::Diagnostic(_) => Err(Error::Denied),
                Resource::Ext4(_)=>Err(Error::BadHandle),
            }
        }
        fn write(&self, file: &OwnedFile, position: WritePosition, input: &[u8]) -> Result<WriteResult> {
            if let Some(file)=self.disk_file(file)?{return file.write(position,input,self.time()?)}
            self.check(); let _mask = IrqMask::new(self.host); self.validate(file)?;
            if !file.access.writable() { return Err(Error::Denied); }
            match file.resource {
                Resource::File(i) => { let now = self.time()?; self.with_files(|s| s.write(i, position, input, now)) }
                Resource::Diagnostic(_) => {
                    let offset = match position { WritePosition::At(n) => n, WritePosition::Append => 0 };
                    let next = offset.checked_add(input.len() as u64).ok_or(Error::Overflow)?;
                    (self.hooks.output)(input); Ok(WriteResult { bytes: input.len(), next })
                }
                Resource::Null(_) => Ok(WriteResult{bytes:input.len(),next:0}),
                Resource::EmptyInput(_) => Err(Error::Denied),
                Resource::Ext4(_)=>Err(Error::BadHandle),
            }
        }
        fn prepare_file_lock(&self, file: &OwnedFile) -> Result<()> {
            self.disk_file(file)?.ok_or(Error::Unsupported)?.prepare_lock()
        }
        fn descriptor_closed(&self,file:&OwnedFile){
            match self.disk_file(file){
                Ok(Some(file))=>if file.release_locks(self.component.0).is_err(){backend_failure!(self.hooks.fatal)},
                Ok(None)=>{},Err(_)=>backend_failure!(self.hooks.fatal),
            }
        }
        fn query_file_lock(&self,file:&OwnedFile,start:u64,length:u64,kind:FileLockKind)->Result<Option<FileLock>>{
            if let Some(file)=self.disk_file(file)?{return file.query_lock(self.component.0,start,length,kind)}
            let _=(file,start,length,kind);Err(Error::Unsupported)
        }
        fn set_file_lock(&self,file:&OwnedFile,start:u64,length:u64,kind:Option<FileLockKind>)->Result<()>{
            if let Some(file)=self.disk_file(file)?{return file.set_lock(self.component.0,start,length,kind)}
            let _=(file,start,length,kind);Err(Error::Unsupported)
        }
        fn change_file_permissions(&self,file:&OwnedFile,p:CreationPermissions)->Result<()>{
            if let Some(inner)=self.disk_file(file)?{return self.disk()?.ok_or(Error::BadHandle)?.chmod_file(inner,p,self.time()?)}
            let _=(file,p);Err(Error::Unsupported)
        }
        fn change_path_permissions(&self,parent:Option<&OwnedFile>,path:&[u8],p:CreationPermissions)->Result<()>{
            if let Some(mount)=self.disk()?{
                let parent=parent.map(|f|self.disk_file(f)?.ok_or(Error::BadHandle)).transpose()?;
                return mount.chmod_path(parent,core::str::from_utf8(path).map_err(|_|Error::Invalid)?,p,self.time()?);
            }
            let _=(parent,path,p);Err(Error::Unsupported)
        }
        fn truncate_file(&self,file:&OwnedFile,size:u64)->Result<()>{
            if let Some(file)=self.disk_file(file)?{return file.truncate(size,self.time()?)}
            let _=(file,size);Err(Error::Unsupported)
        }
        fn sync_file(&self,file:&OwnedFile,data_only:bool)->Result<()>{
            if let Some(file)=self.disk_file(file)?{return file.sync(data_only)}
            let _=(file,data_only);Err(Error::Unsupported)
        }
        fn readlink(&self,bytes:&[u8],output:&mut[u8])->Result<usize>{
            if let Some(mount)=self.disk()?{return mount.readlink(core::str::from_utf8(bytes).map_err(|_|Error::Invalid)?,output)}
            let _=(bytes,output);Err(Error::Unsupported)
        }
        fn relative_readlink(&self,parent:&OwnedFile,bytes:&[u8],output:&mut[u8])->Result<usize>{
            if let Some(file)=self.disk_file(parent)?{return self.disk()?.ok_or(Error::BadHandle)?.relative_readlink(file,core::str::from_utf8(bytes).map_err(|_|Error::Invalid)?,output)}
            let _=(parent,bytes,output);Err(Error::Unsupported)
        }
        fn rename(&self,source:Option<&OwnedFile>,old:&[u8],destination:Option<&OwnedFile>,new:&[u8])->Result<()>{
            if let Some(mount)=self.disk()?{
                let source=source.map(|f|self.disk_file(f)?.ok_or(Error::BadHandle)).transpose()?;
                let destination=destination.map(|f|self.disk_file(f)?.ok_or(Error::BadHandle)).transpose()?;
                return mount.rename(source,core::str::from_utf8(old).map_err(|_|Error::Invalid)?,destination,core::str::from_utf8(new).map_err(|_|Error::Invalid)?,self.time()?);
            }
            let _=(source,old,destination,new);Err(Error::Unsupported)
        }
        fn remove(&self,bytes:&[u8],directory:bool)->Result<()>{
            if let Some(mount)=self.disk()?{return mount.remove(core::str::from_utf8(bytes).map_err(|_|Error::Invalid)?,directory,self.time()?)}
            let _=(bytes,directory);Err(Error::Unsupported)
        }
        fn relative_remove(&self,parent:&OwnedFile,bytes:&[u8],directory:bool)->Result<()>{
            if let Some(file)=self.disk_file(parent)?{return self.disk()?.ok_or(Error::BadHandle)?.relative_remove(file,core::str::from_utf8(bytes).map_err(|_|Error::Invalid)?,directory,self.time()?)}
            let _=(parent,bytes,directory);Err(Error::Unsupported)
        }
        fn file_kind(&self, file: &OwnedFile) -> Result<FileKind> {
            if let Some(file)=self.disk_file(file)?{return Ok(file.kind())}
            Ok(self.metadata(file)?.kind)
        }
        fn metadata(&self, file: &OwnedFile) -> Result<Metadata> {
            if let Some(file)=self.disk_file(file)?{return file.metadata()}
            self.check(); let _mask = IrqMask::new(self.host); self.validate(file)?;
            match file.resource { Resource::File(i) => self.with_files(|s| s.metadata(i)), Resource::EmptyInput(m) | Resource::Diagnostic(m) | Resource::Null(m) => Ok(m), Resource::Ext4(_)=>Err(Error::BadHandle) }
        }
        fn path_metadata(&self, bytes: &[u8], _follow: bool) -> Result<Metadata> {
            if bytes==b"/dev/null"{return self.null_metadata()}
            if let Some(mount)=self.disk()?{return mount.path_metadata(core::str::from_utf8(bytes).map_err(|_|Error::Invalid)?,_follow)}
            self.with_files(|s| { let p = s.resolve("/",bytes)?; s.fs.metadata(&p).map_err(fs_error)?; let i = s.index(&p)?; s.metadata(i) })
        }
        fn relative_metadata(&self, directory: &OwnedFile, bytes: &[u8], _follow: bool) -> Result<Metadata> {
            if let Some(file)=self.disk_file(directory)?{return self.disk()?.ok_or(Error::BadHandle)?.relative_metadata(file,core::str::from_utf8(bytes).map_err(|_|Error::Invalid)?,_follow)}
            self.check(); let _mask = IrqMask::new(self.host); self.validate(directory)?;
            match directory.resource { Resource::File(i) => self.with_files(|s| s.relative(i, bytes)), _ => Err(Error::NotDirectory) }
        }
        fn file_path(&self, file: &OwnedFile, out: &mut [u8]) -> Result<usize> {
            if let Some(file)=self.disk_file(file)?{return file.directory_path(out)}
            self.check(); let _mask = IrqMask::new(self.host); self.validate(file)?;
            match file.resource { Resource::File(i) => self.with_files(|s| copy_output(s.objects.get(i).ok_or(Error::BadHandle)?.path.as_bytes(), out)), _ => Err(Error::Missing) }
        }
        fn is_terminal(&self, file: &OwnedFile) -> Result<bool> {
            self.check(); let _mask = IrqMask::new(self.host); self.validate(file)?;
            // Output is a diagnostic byte sink, not a line-disciplined terminal.
            Ok(false)
        }
        fn clock(&self, clock: Clock) -> Result<Timestamp> {
            self.check();
            match clock { Clock::Wall => { let _mask = IrqMask::new(self.host); self.time() }, Clock::Monotonic => {
                // Host::now_ns performs architecture-appropriate admission. ARM
                // reads its immutable counter capability without borrowing device
                // state; IRQ handlers only update atomic counters. This call cannot
                // schedule or dispatch and needs no outer IRQ token.
                let ns = self.host.now_ns(); Ok(Timestamp { seconds: (ns / 1_000_000_000) as i64, nanos: (ns % 1_000_000_000) as u32 })
            } }
        }
        fn entropy(&self, out: &mut [u8]) -> Result<()> {
            self.check(); let _mask = IrqMask::new(self.host);
            staged_entropy(out, self.hooks.entropy)
        }
        fn component_id(&self) -> ComponentId { self.check(); self.component.0 }
        fn task_id(&self) -> TaskId {
            self.check(); let _mask = IrqMask::new(self.host);
            let native = self.scheduler().current_id();
            let tasks = self.tasks.lock(&_mask);
            tasks.iter().flatten().find(|t| t.native == native).map(|t| t.id).unwrap_or_else(|| backend_failure!(self.hooks.fatal))
        }
        fn set_task_name(&self, task: TaskId, name: &[u8]) -> Result<()> {
            self.check();
            let _mask = IrqMask::new(self.host);
            let mut tasks = self.tasks.lock(&_mask);
            let t = tasks.iter_mut().flatten().find(|t| t.id == task).ok_or(Error::Missing)?;
            t.name.try_reserve(name.len().saturating_sub(t.name.len())).map_err(|_| Error::Exhausted)?;
            t.name.clear();
            t.name.extend_from_slice(name);
            t.length = name.len();
            Ok(())
        }
        fn task_name(&self, task: TaskId, out: &mut [u8]) -> Result<usize> {
            self.check(); let _mask = IrqMask::new(self.host);
            let tasks = self.tasks.lock(&_mask);
            let t = tasks.iter().flatten().find(|t| t.id == task).ok_or(Error::Missing)?;
            copy_output(&t.name[..t.length], out)
        }
        fn diagnostic(&self, message: &[u8]) { self.check(); let _mask = IrqMask::new(self.host); (self.hooks.diagnostic)(message); }
        fn fatal(&self) -> ! { backend_failure!(self.hooks.fatal) }
        fn compare_park(&self, word: &AtomicI32, expected: i32, timeout: Option<Duration>) -> Result<()> {
            self.check();
            if word.load(Ordering::Acquire) != expected {
                return Err(Error::CompareMismatch);
            }
            let deadline = match timeout {
                None => None,
                Some(t) => { if t.nanos >= 1_000_000_000 { return Err(Error::Invalid); }
                    let delta = t.seconds.checked_mul(1_000_000_000).and_then(|n| n.checked_add(t.nanos as u64)).ok_or(Error::Overflow)?;
                    Some(self.host.now_ns().checked_add(delta).ok_or(Error::Overflow)?) }
            };
            let address = word as *const AtomicI32 as usize;
            let token = {
                let _mask = IrqMask::new(self.host);
                self.waits.lock(&_mask).acquire(address)?
            };
            // Arc pins token outside registry lock; C caller pins word mapping.
            // Single CPU cooperative execution: no task runs in the gap; IRQ
            // callbacks cannot enter the backend. Scheduler performs atomic
            // compare + registration + switch under its own transferred mask.
            let _trace = if deadline.is_none() && crate::browser_guest::wait_tracing::enabled() {
                let task = self.task_id();
                let mut name = [0u8;32];
                let len = self.task_name(task,&mut name).unwrap_or(0);
                crate::browser_guest::wait_tracing::enter(&name[..len],address,expected)
            } else { None };
            let result = self.scheduler().wait(&token, deadline, &mut || word.load(Ordering::Acquire) == expected);
            {
                let _mask = IrqMask::new(self.host);
                self.waits.lock(&_mask).release(address);
                drop(token);
            }
            fence(Ordering::Acquire);
            match result { WaitResult::Changed => Err(Error::CompareMismatch), WaitResult::Woken => Ok(()), WaitResult::TimedOut => Err(Error::TimedOut) }
        }
        fn wake(&self, word: &AtomicI32, wake: Wake) -> Result<usize> {
            self.check(); let _mask = IrqMask::new(self.host);
            let token = self.waits.lock(&_mask).find(word as *const AtomicI32 as usize);
            fence(Ordering::Release);
            Ok(token.map_or(0, |token| self.scheduler().wake(&token, wake == Wake::All)))
        }
        fn yield_now(&self) { self.check(); self.scheduler().yield_now(); }
        fn exit_task(&self) -> ! {
            self.check();
            let allowed = {
                let _mask = IrqMask::new(self.host);
                let native = self.scheduler().current_id();
                self.tasks.lock(&_mask).iter().flatten().any(|t| t.native == native && t.foreign)
            };
            if !allowed { backend_failure!(self.hooks.fatal); }
            // All backend locals here are Copy; no guard or reference to registry
            // survives. Caller guarantees upstream cleanup and foreign entry.
            unsafe { self.scheduler().exit(Exit(0)) }
        }
    }
}

#[cfg(test)]
#[path = "../../tests/personality-backend/helpers.rs"]
mod tests;
