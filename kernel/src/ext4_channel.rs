#![forbid(unsafe_code)]
//! Fixed-home filesystem calls. The scheduler/device owner outlives all clients.
//! Callers enter without a store lock or outer IRQ mask; results own their data.
use crate::acpi_host::BootstrapHost;
use alloc::{string::String, vec::Vec};
use aluminos_acpi::host::{Host, InterruptState};
use aluminos_block::BlockDevice;
use aluminos_ext4::{Error, FileId, Metadata, DirectoryCursor, DirectoryEntry, SessionEvent, mailbox::{Mailbox, Worker, Ticket}, owner::Request};
use aluminos_scheduler::{Thread, ThreadId, WaitToken};
use core::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

// Successful file data transfers at the client boundary, including cache hits.
static READ_BYTES: AtomicU64 = AtomicU64::new(0);
static WRITTEN_BYTES: AtomicU64 = AtomicU64::new(0);

pub(crate) fn record_written_bytes(bytes: usize) {
    WRITTEN_BYTES.fetch_add(bytes as u64, Ordering::Relaxed);
}

pub(crate) fn io_bytes() -> aluminos_native_services::IoBytes {
    aluminos_native_services::IoBytes {
        read: READ_BYTES.load(Ordering::Relaxed),
        written: WRITTEN_BYTES.load(Ordering::Relaxed),
    }
}

pub(crate) fn describe_io(out: &mut impl core::fmt::Write) -> core::fmt::Result {
    let bytes = io_bytes();
    writeln!(out, "ext4 client-read-bytes={} client-written-bytes={}",
        bytes.read, bytes.written)
}

// Bounded read envelopes: request ID, file offset and byte count, never file data.
// ux_trace's dropped counter must be checked before interpreting missing edges.
static READ_OBSERVATIONS: AtomicUsize = AtomicUsize::new(0);
fn read_observation() -> Option<u64> {
    READ_OBSERVATIONS.try_update(Ordering::Relaxed, Ordering::Relaxed,
        |n| (n < 1024).then_some(n + 1)).ok().map(|n| n as u64 + 1)
}

static METADATA_OBSERVATIONS:AtomicUsize=AtomicUsize::new(0);
struct MetadataObservation<'a>{host:&'a BootstrapHost,id:u64,kind:u64,completion:u64}
impl<'a> MetadataObservation<'a>{
    fn new(host:&'a BootstrapHost,request:&Request,same_home:bool)->Option<Self>{
        let kind=match request{
            Request::Open{..}|Request::OpenChecked{..}|Request::OpenRelative{..}|Request::OpenRelativeChecked{..}=>1,
            Request::PathMetadata{..}|Request::PathMetadataChecked{..}|Request::RelativeMetadata{..}|Request::RelativeMetadataChecked{..}=>2,
            Request::Metadata(_)=>3,
            _=>return None,
        };
        // The fixed observation ring bounds storage. Startup shader-cache
        // probes must not exhaust a quota before the measured workload starts.
        let id=METADATA_OBSERVATIONS.fetch_add(1,Ordering::Relaxed) as u64+1;
        crate::ux_trace::record(host.now_ns(),83,kind,id,u64::from(same_home));
        Some(Self{host,id,kind,completion:0})
    }
    fn edge(&self,kind:u64){crate::ux_trace::record(self.host.now_ns(),kind,self.kind,self.id,0);}
}
impl Drop for MetadataObservation<'_>{
    fn drop(&mut self){crate::ux_trace::record(self.host.now_ns(),86,self.kind,self.id,self.completion);}
}

pub(super) struct Mask<'a>(&'a BootstrapHost, Option<InterruptState>);
impl<'a> Mask<'a> { pub(super) fn new(host: &'a BootstrapHost) -> Self { Self(host, Some(host.disable_interrupts())) } }
impl Drop for Mask<'_> { fn drop(&mut self) { self.0.restore_interrupts(self.1.take().unwrap()); } }


// Called only inside the channel allocator mask; validation precedes allocation.
fn entry_name(name: &str) -> Result<String, Error> {
    if name.is_empty() || name.len()>255 || matches!(name,"."|"..") || name.as_bytes().iter().any(|&b| b==0 || b==b'/') { return Err(Error::Unsupported) }
    let mut owned=String::new();owned.try_reserve_exact(name.len()).map_err(|_| Error::Io(aluminos_block::Error::Resources))?;owned.push_str(name);Ok(owned)
}

#[derive(Clone, Copy)]
enum Lease { Vacant, Reserved, Live(FileId), Closing(FileId), Submitted(FileId, Ticket) }
struct Retirement { slots: alloc::vec::Vec<Lease>, error: Option<Error> }
/// Owns one open description. Drop queues close without allocation or waiting.
/// The scheduler reference names the fixed home, not the task that opened it.
/// A channel and its running owner must outlive every file.
pub struct File<'c, 'h> { channel: &'c Channel<'h>, thread: &'c dyn Thread, slot: usize, id: FileId, opened_metadata: Metadata }
impl<'c, 'h> File<'c, 'h> {
    /// Snapshot from the authorized open, never a replacement for fresh stat.
    pub(crate) fn opened_metadata(&self)->Metadata { self.opened_metadata }
    pub fn scheduler_id(&self)->ThreadId { self.thread.scheduler_id() }
    pub(crate) fn host(&self) -> &'h BootstrapHost { self.channel.host }
    pub(crate) fn thread(&self) -> &'c dyn Thread { self.thread }
    pub(crate) fn mount_id(&self) -> u64 { self.channel.mount_id() }
    pub(crate) fn notify_owner(&self) { self.channel.notify_owner(self.thread); }
    pub(super) fn with_locks<T>(&self,operation:impl FnOnce(&mut aluminos_filesystem::locks::Table<128>)->aluminos_native_services::Result<T>)->aluminos_native_services::Result<T>{
        let _mask=Mask::new(self.channel.host);
        let mut locks=self.channel.locks.lock();
        if !self.channel.admits(self.thread) || self.channel.sealed.load(Ordering::Acquire){return Err(aluminos_native_services::Error::BadHandle)}
        operation(&mut locks)
    }

    pub(crate) fn belongs_to(&self,channel:&Channel<'h>)->bool{core::ptr::eq(self.channel,channel)}
    pub fn create_open(&self, name: &str, options: aluminos_ext4::CreateOptions) -> Result<Self, Error> {
        self.create_open_authorized(name,options,None)
    }
    pub(crate) fn create_open_checked(&self,name:&str,options:aluminos_ext4::CreateOptions,access:aluminos_ext4::OpenAccess)->Result<Self,Error>{
        self.create_open_authorized(name,options,Some(access))
    }
    pub(crate) fn open_or_create_checked(&self,name:&str,create:Result<aluminos_ext4::CreateOptions,Error>,access:aluminos_ext4::OpenAccess,follow:bool)->Result<Self,Error>{
        self.channel.own_open(self.thread,||{
            let request={let _mask=Mask::new(self.channel.host);Request::OpenOrCreateChecked{directory:self.id,name:entry_name(name)?,create,access,follow}};
            let result=self.channel.call(self.thread,request);let _mask=Mask::new(self.channel.host);
            match result?{SessionEvent::Opened(id,stat)=>Ok((id,stat)),_=>Err(Error::Corrupt)}
        })
    }
    fn create_open_authorized(&self,name:&str,options:aluminos_ext4::CreateOptions,access:Option<aluminos_ext4::OpenAccess>)->Result<Self,Error>{
        self.channel.own_open(self.thread, || {
            let request={let _mask=Mask::new(self.channel.host);let name=entry_name(name)?;
                match access{Some(access)=>Request::CreateOpenChecked{directory:self.id,name,options,access},None=>Request::CreateOpen{directory:self.id,name,options}}};
            let result=self.channel.call(self.thread,request);
            let _mask=Mask::new(self.channel.host);
            match result?{SessionEvent::Opened(id,stat)=>Ok((id,stat)),_=>Err(Error::Corrupt)}
        })
    }
    pub fn create_checked(&self,name:&str,options:aluminos_ext4::CreateOptions,access:aluminos_ext4::OpenAccess)->Result<u32,Error>{
        let request={let _mask=Mask::new(self.channel.host);Request::CreateChecked{directory:self.id,name:entry_name(name)?,options,access}};
        let result=self.channel.call(self.thread,request);let _mask=Mask::new(self.channel.host);
        match result?{SessionEvent::Created{directory,inode} if directory==self.id=>Ok(inode),_=>Err(Error::Corrupt)}
    }
    pub fn create(&self, name: &str, options: aluminos_ext4::CreateOptions) -> Result<u32, Error> {
        let request = { let _mask = Mask::new(self.channel.host); Request::Create { directory: self.id, name: entry_name(name)?, options } };
        let result = self.channel.call(self.thread, request);
        let _mask = Mask::new(self.channel.host);
        match result? { SessionEvent::Created { directory, inode } if directory == self.id => Ok(inode), _ => Err(Error::Corrupt) }
    }
    pub fn symlink(&self, name: &str, target: &[u8], options: aluminos_ext4::CreateOptions) -> Result<u32, Error> {
        if target.is_empty() || target.len() > 4095 || target.contains(&0) { return Err(Error::Unsupported) }
        let request = { let _mask = Mask::new(self.channel.host); let name = entry_name(name)?;
            let mut bytes = Vec::new(); bytes.try_reserve_exact(target.len()).map_err(|_| Error::Io(aluminos_block::Error::Resources))?; bytes.extend_from_slice(target);
            Request::Symlink { directory: self.id, name, target: bytes, options } };
        let result = self.channel.call(self.thread, request);
        let _mask = Mask::new(self.channel.host);
        match result? { SessionEvent::Created { directory, inode } if directory == self.id => Ok(inode), _ => Err(Error::Corrupt) }
    }
    pub fn readlink_checked(&self,name:&str,output:&mut[u8],access:aluminos_ext4::OpenAccess)->Result<usize,Error>{
        let request={let _mask=Mask::new(self.channel.host);Request::ReadLinkChecked{directory:self.id,name:entry_name(name)?,access}};
        let result=self.channel.call(self.thread,request);let _mask=Mask::new(self.channel.host);
        match result?{SessionEvent::ReadLink(bytes)=>{let count=bytes.len().min(output.len());output[..count].copy_from_slice(&bytes[..count]);Ok(count)},_=>Err(Error::Corrupt)}
    }
    pub fn readlink(&self, name: &str, output: &mut [u8]) -> Result<usize, Error> {
        let request = { let _mask = Mask::new(self.channel.host); Request::ReadLink { directory: self.id, name: entry_name(name)? } };
        let result = self.channel.call(self.thread, request);
        let _mask = Mask::new(self.channel.host);
        match result? { SessionEvent::ReadLink(bytes) => { let length=bytes.len().min(output.len()); output[..length].copy_from_slice(&bytes[..length]); Ok(length) }, _ => Err(Error::Corrupt) }
    }
    pub fn remove_checked(&self,name:&str,directory_entry:bool,seconds:u64,nanos:u32,access:aluminos_ext4::OpenAccess)->Result<(),Error>{
        let request={let _mask=Mask::new(self.channel.host);Request::RemoveChecked{directory:self.id,name:entry_name(name)?,directory_entry,seconds,nanos,access}};
        let result=self.channel.call(self.thread,request);let _mask=Mask::new(self.channel.host);
        match result?{SessionEvent::Unlinked{directory} if directory==self.id=>Ok(()),_=>Err(Error::Corrupt)}
    }
    pub fn remove(&self, name: &str, directory_entry: bool, seconds: u64, nanos: u32) -> Result<(), Error> {
        let request = { let _mask = Mask::new(self.channel.host); Request::Remove { directory: self.id, name: entry_name(name)?, directory_entry, seconds, nanos } };
        let result = self.channel.call(self.thread, request);
        let _mask = Mask::new(self.channel.host);
        match result? { SessionEvent::Unlinked { directory } if directory == self.id => Ok(()), _ => Err(Error::Corrupt) }
    }
    pub fn rename_checked(&self,old:&str,destination:&Self,new:&str,seconds:u64,nanos:u32,access:aluminos_ext4::OpenAccess)->Result<(),Error>{
        if !core::ptr::eq(self.channel,destination.channel){return Err(Error::Unsupported)}
        let request={let _mask=Mask::new(self.channel.host);Request::RenameChecked{source:self.id,old:entry_name(old)?,destination:destination.id,new:entry_name(new)?,seconds,nanos,access}};
        let result=self.channel.call(self.thread,request);let _mask=Mask::new(self.channel.host);
        match result?{SessionEvent::Renamed{directory} if directory==self.id=>Ok(()),_=>Err(Error::Corrupt)}
    }
    pub fn rename_noreplace(&self, old: &str, destination: &Self, new: &str, seconds: u64, nanos: u32) -> Result<(), Error> {
        self.transfer_name(old,destination,new,seconds,nanos,false)
    }
    pub fn link(&self, old: &str, destination: &Self, new: &str, seconds: u64, nanos: u32) -> Result<(), Error> {
        self.transfer_name(old,destination,new,seconds,nanos,true)
    }
    fn transfer_name(&self, old: &str, destination: &Self, new: &str, seconds: u64, nanos: u32, link: bool) -> Result<(), Error> {
        // A file ID is scoped to its owning volume. Never dispatch a foreign
        // destination through this owner's queue, even if numeric IDs coincide.
        if !core::ptr::eq(self.channel,destination.channel) { return Err(Error::Unsupported) }
        let request = { let _mask = Mask::new(self.channel.host); let old=entry_name(old)?; let new=entry_name(new)?;
            if link { Request::Link { source:self.id, old, destination:destination.id, new, seconds, nanos } }
            else { Request::RenameNoReplace { source:self.id, old, destination:destination.id, new, seconds, nanos } } };
        let result = self.channel.call(self.thread, request);
        let _mask = Mask::new(self.channel.host);
        match (link,result?) { (true,SessionEvent::Linked{directory}) if directory==destination.id => Ok(()),
            (false,SessionEvent::Renamed{directory}) if directory==self.id => Ok(()), _=>Err(Error::Corrupt) }
    }
    pub fn open_relative_checked(&self,path:&str,kind:aluminos_ext4::OpenKind,follow:bool,access:aluminos_ext4::OpenAccess)->Result<File<'c,'h>,Error>{
        self.channel.own_open(self.thread,||self.channel.open_relative_authorized(self.thread,self.id,path,kind,follow,Some(access)))
    }
    pub fn open_relative_kind(&self, path: &str, kind: aluminos_ext4::OpenKind, follow: bool) -> Result<File<'c, 'h>, Error> { self.channel.own_open(self.thread, || self.channel.open_relative_authorized(self.thread,self.id,path,kind,follow,None)) }
    pub fn open_relative_options(&self, path: &str, directory: bool, follow: bool) -> Result<File<'c, 'h>, Error> { self.channel.own_open(self.thread, || self.channel.open_relative_authorized(self.thread,self.id,path,if directory{aluminos_ext4::OpenKind::Directory}else{aluminos_ext4::OpenKind::Regular},follow,None)) }
    pub fn open_relative(&self, path: &str, directory: bool) -> Result<File<'c, 'h>, Error> { self.channel.open_owned_relative(self.thread, self.id, path, directory) }
    pub fn snapshot_directory(&self) -> Result<DirectorySnapshot<'h>, Error> {
        let mut snapshot = DirectorySnapshot { host: self.channel.host, pages: Vec::new(), length: 0 };
        let mut cursor = None;
        loop {
            // Bound both retained names and traversal of sparse/deleted leaves.
            if snapshot.pages.len() == 128 { return Err(Error::Io(aluminos_block::Error::Resources)) }
            let page = self.read_directory(cursor)?;
            cursor = page.next();
            snapshot.length += page.entries().len();
            {
                let _mask = Mask::new(self.channel.host);
                let pages = &mut snapshot.pages;
                pages.try_reserve(1).map_err(|_| Error::Io(aluminos_block::Error::Resources))?;
                pages.push(page);
            }
            if cursor.is_none() { return Ok(snapshot) }
        }
    }
    pub fn read_directory(&self, cursor: Option<DirectoryCursor>) -> Result<DirectoryPage<'h>, Error> { self.channel.read_directory(self.thread, self.id, cursor) }
    pub fn read_at(&self, offset: u64, output: &mut [u8]) -> Result<usize, Error> { self.channel.read_at(self.thread, self.id, offset, output) }
    pub fn relative_metadata_checked(&self,path:&str,follow:bool,access:aluminos_ext4::OpenAccess)->Result<Metadata,Error>{
        self.channel.path_metadata_checked(self.thread,Some(self.id),path,follow,access)
    }
    pub fn relative_metadata(&self, path: &str, follow: bool) -> Result<Metadata, Error> { self.channel.relative_metadata(self.thread, self.id, path, follow) }
    /// Return required byte length. A short output is left unchanged.
    pub fn directory_path(&self,output:&mut[u8])->Result<usize,Error>{
        let result=self.channel.call(self.thread,Request::DirectoryPath(self.id));
        let _mask=Mask::new(self.channel.host);
        match result?{SessionEvent::Path(bytes)=>{if bytes.len()<=output.len(){output[..bytes.len()].copy_from_slice(&bytes);}Ok(bytes.len())},_=>Err(Error::Corrupt)}
    }
    pub fn metadata(&self) -> Result<Metadata, Error> { self.channel.metadata(self.thread, self.id) }
    pub fn chmod(&self,uid:u32,mode:u16,seconds:u64,nanos:u32)->Result<(),Error>{
        let result=self.channel.call(self.thread,Request::Chmod{file:self.id,uid,mode,seconds,nanos});
        let _mask=Mask::new(self.channel.host);
        match result?{SessionEvent::ModeChanged(id) if id==self.id=>Ok(()),_=>Err(Error::Corrupt)}
    }
    pub fn sync(&self, data_only: bool) -> Result<(), Error> { self.channel.sync(self.thread, self.id, data_only) }
    pub fn write(&self, offset: Option<u64>, input: &[u8], seconds: u64, nanos: u32) -> Result<(usize, u64), Error> { self.channel.write(self.thread, self.id, offset, input, seconds, nanos) }
    pub fn write_batch(&self, runs: &[(u64, alloc::sync::Arc<Vec<u8>>)], min_size: Option<u64>, seconds: u64, nanos: u32) -> Result<usize, Error> {
        self.channel.write_batch(self.thread, self.id, runs, min_size, seconds, nanos)
    }
    pub fn truncate(&self, size: u64, seconds: u64, nanos: u32) -> Result<(), Error> { self.channel.truncate(self.thread, self.id, size, seconds, nanos) }
    pub fn overwrite(&self, offset: u64, input: &[u8], seconds: u64, nanos: u32) -> Result<usize, Error> { self.channel.overwrite(self.thread, self.id, offset, input, seconds, nanos) }
}
impl Drop for File<'_, '_> {
    fn drop(&mut self) {
        {
            let _mask = Mask::new(self.channel.host);
            let mut retirement = self.channel.retirement.lock();
            assert!(matches!(retirement.slots[self.slot], Lease::Live(id) if id == self.id));
            retirement.slots[self.slot] = Lease::Closing(self.id);
        }
        self.channel.notify_owner(self.thread);
    }
}

/// One bounded owned page. Both entry names and the vector allocation are
/// reclaimed with the same allocator IRQ discipline as channel request data.
pub struct DirectoryPage<'a> { host: &'a BootstrapHost, entries: Option<Vec<DirectoryEntry>>, next: Option<DirectoryCursor> }
impl DirectoryPage<'_> {
    pub fn entries(&self) -> &[DirectoryEntry] { self.entries.as_deref().unwrap_or(&[]) }
    pub fn next(&self) -> Option<DirectoryCursor> { self.next }
}
impl Drop for DirectoryPage<'_> {
    fn drop(&mut self) { let _mask = Mask::new(self.host); drop(self.entries.take()); }
}

/// Immutable owned pages; no copied names or borrowed inode/cache storage.
/// A mutation between pages invalidates the session cursor and fails the whole
/// snapshot instead of returning a mixture of directory generations.
pub struct DirectorySnapshot<'a> { host: &'a BootstrapHost, pages: Vec<DirectoryPage<'a>>, length: usize }
impl DirectorySnapshot<'_> {
    pub fn len(&self) -> usize { self.length }
    pub fn entry(&self, mut index: usize) -> Option<&DirectoryEntry> {
        for page in &self.pages {
            if index < page.entries().len() { return page.entries().get(index) }
            index -= page.entries().len();
        }
        None
    }
}
impl Drop for DirectorySnapshot<'_> {
    fn drop(&mut self) { let _mask = Mask::new(self.host); drop(core::mem::take(&mut self.pages)); }
}

pub(super) trait LocalProgress {
    fn ready_step(&self,thread:&dyn Thread)->bool;
    fn quiescent(&self,thread:&dyn Thread)->bool;
}

static NEXT_MOUNT_ID: AtomicU64 = AtomicU64::new(1);

pub struct Channel<'a> {
    mount_id: u64,
    local_progress:spin::Once<crate::ext4_local::HomeProgress<'a>>,
    local_steps:AtomicUsize,
    local_replies:AtomicUsize,
    home: ThreadId,
    clients: Option<&'static aluminos_scheduler::home::Homes<crate::thread_runtime::ClockIrq<'static>>>,
    sealed: AtomicBool,
    host: &'a BootstrapHost,
    mailbox: spin::Mutex<Mailbox>,
    retirement: spin::Mutex<Retirement>,
    locks: spin::Mutex<aluminos_filesystem::locks::Table<128>>,
    requests: WaitToken,
    completion:Option<alloc::sync::Arc<crate::completion_event::Event>>,
    replies: WaitToken,
    capacity: WaitToken,
    capacity_waiters: AtomicUsize,
    waits: AtomicUsize,
    wakes: AtomicUsize,
}
impl<'a> Channel<'a> {
    pub fn new(host: &'a BootstrapHost, home: ThreadId) -> Result<Self, Error> {
        let mount_id = NEXT_MOUNT_ID.fetch_add(1, Ordering::Relaxed);
        Ok(Self { mount_id, local_progress:spin::Once::new(),local_steps:AtomicUsize::new(0),local_replies:AtomicUsize::new(0),host, home, clients:None, sealed: AtomicBool::new(false), mailbox: spin::Mutex::new(Mailbox::new()?),
            retirement: spin::Mutex::new(Retirement { slots: alloc::vec::Vec::new(), error: None }),
            locks: spin::Mutex::new(Default::default()),
            completion:None,
            requests: WaitToken::new().map_err(|_| Error::State)?, replies: WaitToken::new().map_err(|_| Error::State)?,
            capacity: WaitToken::new().map_err(|_| Error::State)?, capacity_waiters: AtomicUsize::new(0),
            waits: AtomicUsize::new(0), wakes: AtomicUsize::new(0) })
    }
    pub(crate) fn mount_id(&self) -> u64 { self.mount_id }
    pub(crate) fn host(&self) -> &'a BootstrapHost { self.host }
    pub(crate) fn is_open_for(&self, thread: &dyn Thread) -> bool {
        !self.sealed.load(Ordering::Acquire) && self.admits(thread)
    }
    fn wake_capacity(&self, thread: &dyn Thread) {
        if self.capacity_waiters.load(Ordering::Acquire) != 0 {
            self.wakes.fetch_add(thread.wake(&self.capacity, true), Ordering::Relaxed);
        }
    }
    pub(super) fn set_local_progress(&self,owner:&'a dyn LocalProgress){self.local_progress.call_once(||crate::ext4_local::HomeProgress::new(owner));}
    pub(crate) fn local_counts(&self)->(usize,usize){(self.local_steps.load(Ordering::Relaxed),self.local_replies.load(Ordering::Relaxed))}
    /// Configure before publication. All clients must resolve their own CPU in
    /// the same scheduler registry as the fixed device owner.
    pub fn share(&mut self,clients:&'static crate::personality_backend::NativeSchedulerAccess)->Result<(),Error>{
        if clients.current().map(|s|s.scheduler_id()).ok()!=Some(self.home){return Err(Error::State)}
        self.clients=match clients {aluminos_scheduler::home::Access::Homes(homes)=>Some(*homes),aluminos_scheduler::home::Access::Local(_)=>None};Ok(())
    }
    fn admits(&self,thread:&dyn Thread)->bool{
        match self.clients {
            Some(access)=>crate::arch::runtime::with_local_interrupts_masked(|| {
                access.current().map(|s|s.scheduler_id()).ok()==Some(thread.scheduler_id())
            }),
            None=>thread.scheduler_id()==self.home,
        }
    }
    /// Admission errors have no effect. Once admitted, wait for the terminal
    /// result: a timeout must not silently discard a possibly committed write.
    pub fn call(&self, thread: &dyn Thread, mut request: Request) -> Result<SessionEvent, Error> {
        let _pin = aluminos_scheduler::MigrationGuard::new(thread);
        let mut observation=MetadataObservation::new(self.host,&request,thread.scheduler_id()==self.home);
        let ticket = loop {
            let outcome = {
                let _mask = Mask::new(self.host);
                if !self.admits(thread) { drop(request); return Err(Error::State) }
                let mut mailbox=self.mailbox.lock();
                if self.sealed.load(Ordering::Acquire){drop(mailbox);drop(request);return Err(Error::State)}
                match mailbox.submit(request) {
                    Ok(ticket) => Ok(ticket),
                    Err((Error::Io(aluminos_block::Error::Resources), req))
                        if mailbox.temporarily_full(&req) => Err(req),
                    Err((error, req)) => { drop(mailbox); drop(req); return Err(error) }
                }
            };
            match outcome {
                Ok(ticket) => break ticket,
                Err(req) => {
                    request = req;
                    struct CapacityWait<'c>(&'c AtomicUsize);
                    impl Drop for CapacityWait<'_> {
                        fn drop(&mut self) { self.0.fetch_sub(1, Ordering::AcqRel); }
                    }
                    self.capacity_waiters.fetch_add(1, Ordering::AcqRel);
                    let _guard = CapacityWait(&self.capacity_waiters);
                    self.notify_owner(thread);
                    self.waits.fetch_add(1, Ordering::Relaxed);
                    thread.wait(&self.capacity, None, &mut || {
                        !self.sealed.load(Ordering::Acquire) && self.mailbox.lock().temporarily_full(&request)
                    });
                }
            }
        };
        if let Some(observation)=&observation{observation.edge(84);}
        let mut completed=false;
        if let Some(owner)=self.local_progress.get(){
            let mut ticket_error = None;
            completed=aluminos_ext4::service_progress::inline_ready(thread.scheduler_id()==self.home,
                || {
                    let _mask = Mask::new(self.host);
                    match self.mailbox.lock().ready(ticket) {
                        Ok(ready) => ready,
                        Err(error) => { ticket_error = Some(error); true }
                    }
                },
                ||{let progressed=owner.ready_step(thread);if progressed{self.local_steps.fetch_add(1,Ordering::Relaxed);}progressed});
            if let Some(error) = ticket_error { return Err(error); }
            if completed{self.local_replies.fetch_add(1,Ordering::Relaxed);}
            if completed{if let Some(observation)=&mut observation{observation.completion=2;}}
        }
        if let Some(observation)=&observation{observation.edge(85);}
        // Waking first can preempt this caller and perform the entire request
        // on the service task before inline progress even gets a chance.
        if !completed{self.notify_owner(thread);}
        loop {
            let result = { let _mask = Mask::new(self.host); self.mailbox.lock().take(ticket)? };
            if let Some(result) = result {
                self.wake_capacity(thread);
                // Take the reply before testing quiescence: our own completed
                // ticket is no longer outstanding. Other clients notify on
                // admission; background reads/deferred closes still need the
                // owner task even when this caller needed no handoff.
                if completed&&!self.local_progress.get().is_some_and(|owner|owner.quiescent(thread)){
                    self.notify_owner(thread);
                }
                if let Some(observation)=&mut observation{if observation.completion==0{observation.completion=1;}}
                return result
            }
            self.waits.fetch_add(1, Ordering::Relaxed);
            // wait() masks compare+registration. Never consume a result in the
            // predicate; an early publication makes the condition false.
            // An invalid ticket must also leave the wait; take() reports its error.
            thread.wait(&self.replies, None, &mut || matches!(self.mailbox.lock().ready(ticket), Ok(false)));
        }
    }
    /// Sole device owner calls this outside all filesystem locks.
    pub fn step<D: BlockDevice>(&self, thread: &dyn Thread, worker: &mut Worker<D>) -> bool {
        self.admit_requests(thread,worker);
        self.poll_owner(thread,worker)
    }
    pub(super) fn ready_step<D:BlockDevice>(&self,thread:&dyn Thread,worker:&mut Worker<D>)->bool {
        self.admit_requests(thread,worker);
        if worker.prepare_progress()!=Ok(aluminos_ext4::ProgressState::Ready){return false}
        self.poll_owner(thread,worker);
        true
    }
    fn admit_requests<D:BlockDevice>(&self,thread:&dyn Thread,worker:&mut Worker<D>){
        assert_eq!(thread.scheduler_id(),self.home);
        // Lock order is retirement then mailbox, never the reverse. Queue
        // pressure leaves Closing reserved; no close operation can be lost.
        {
            let _mask = Mask::new(self.host);
            let mut retirement = self.retirement.lock();
            if let Some(slot) = retirement.slots.iter_mut().find(|s| matches!(s, Lease::Closing(_))) {
                let Lease::Closing(file) = *slot else { unreachable!() };
                if let Ok(ticket) = self.mailbox.lock().submit(Request::Close(file)) { *slot = Lease::Submitted(file, ticket); }
            }
        }
        // Admit a bounded prefix before polling so independent readers can
        // reach the device together instead of paying one scheduler turn each.
        // FIFO/barrier decisions stay in the owner, outside the mailbox lock.
        for _ in 0..aluminos_ext4::MAX_PARALLEL_READS {
            let submission = { let _mask = Mask::new(self.host); self.mailbox.lock().dispatch() };
            let Some(submission)=submission else{break};
            let _mask = Mask::new(self.host);
            if worker.accept(submission).is_err() { crate::component_runtime::fatal("ext4 worker admission"); }
        }
    }
    fn poll_owner<D:BlockDevice>(&self,thread:&dyn Thread,worker:&mut Worker<D>)->bool {
        let reply = {
            let _mask = Mask::new(self.host);
            // No mailbox guard is held by this owner. A remote client may
            // legitimately hold it concurrently while preparing another call.
            worker.poll()
        };
        if let Some(reply) = reply {
            let mut freed_capacity = false;
            {
                let _mask = Mask::new(self.host);
                let ticket = reply.ticket();
                let mut retirement = self.retirement.lock();
                let mut mailbox = self.mailbox.lock();
                if mailbox.publish(reply).is_err() { crate::component_runtime::fatal("ext4 reply identity"); }
                if let Some(index) = retirement.slots.iter().position(|s| matches!(s, Lease::Submitted(_, id) if *id == ticket)) {
                    let Lease::Submitted(file, _) = retirement.slots[index] else { unreachable!() };
                    let error = match mailbox.take(ticket) {
                        Ok(Some(Ok(SessionEvent::Closed(actual)))) if actual == file => None,
                        Err(error) | Ok(Some(Err(error))) => Some(error),
                        _ => Some(Error::Corrupt),
                    };
                    freed_capacity = true;
                    if retirement.error.is_none() { retirement.error = error; }
                    retirement.slots[index] = Lease::Vacant;
                }
            }
            self.wakes.fetch_add(thread.wake(&self.replies, true), Ordering::Relaxed);
            if freed_capacity { self.wake_capacity(thread); }
            return true
        }
        false
    }
    fn pending_closes(&self) -> bool { self.retirement.lock().slots.iter().any(|s| matches!(s, Lease::Closing(_) | Lease::Submitted(..))) }
    pub fn idle(&self) -> bool { let _mask = Mask::new(self.host); !self.pending_closes() && self.mailbox.lock().outstanding() == 0 }
    /// Permanently close admission before the caller joins the device owner.
    /// Idle alone is insufficient: a live file can submit more I/O or queue a
    /// deferred close. Failure leaves admission open and ownership unchanged.
    /// The fixed-home caller cannot switch during this bounded transaction.
    pub fn seal(&self,thread:&dyn Thread)->Result<(),Error>{
        if thread.scheduler_id()!=self.home{return Err(Error::State)}
        {
            let _mask=Mask::new(self.host);
            let retirement=self.retirement.lock();
            let mailbox=self.mailbox.lock();
            let locks=self.locks.lock();
            if retirement.slots.iter().any(|slot| !matches!(slot, Lease::Vacant))||mailbox.outstanding()!=0||locks.entries().next().is_some(){return Err(Error::State)}
            if let Some(error)=retirement.error{return Err(error)}
            self.sealed.store(true,Ordering::Release);
        }
        self.wake_capacity(thread);
        Ok(())
    }
    pub fn retirement_status(&self) -> (usize, Option<Error>) {
        let _mask = Mask::new(self.host); let retirement = self.retirement.lock();
        (retirement.slots.iter().filter(|slot| !matches!(slot, Lease::Vacant)).count(), retirement.error)
    }
    pub fn open_owned_kind<'c>(&'c self, thread: &'c dyn Thread, path: &str, kind: aluminos_ext4::OpenKind, follow: bool) -> Result<File<'c, 'a>, Error> {
        self.own_open(thread, || self.open_authorized(thread,path,kind,follow,None))
    }
    pub fn open_owned_options<'c>(&'c self, thread: &'c dyn Thread, path: &str, directory: bool, follow: bool) -> Result<File<'c, 'a>, Error> {
        self.own_open(thread, || self.open_authorized(thread,path,if directory{aluminos_ext4::OpenKind::Directory}else{aluminos_ext4::OpenKind::Regular},follow,None))
    }
    pub fn open_owned<'c>(&'c self, thread: &'c dyn Thread, path: &str, directory: bool) -> Result<File<'c, 'a>, Error> {
        self.own_open(thread, || self.open_authorized(thread,path,if directory{aluminos_ext4::OpenKind::Directory}else{aluminos_ext4::OpenKind::Regular},true,None))
    }
    pub fn open_owned_relative<'c>(&'c self, thread: &'c dyn Thread, parent: FileId, path: &str, directory: bool) -> Result<File<'c, 'a>, Error> {
        self.own_open(thread, || self.open_relative_authorized(thread,parent,path,if directory{aluminos_ext4::OpenKind::Directory}else{aluminos_ext4::OpenKind::Regular},true,None))
    }
    fn own_open<'c>(&'c self, thread: &'c dyn Thread, open: impl FnOnce() -> Result<(FileId,Metadata), Error>) -> Result<File<'c, 'a>, Error> {
        if !self.admits(thread) { return Err(Error::State) }
        let slot = {
            let _mask = Mask::new(self.host); let mut retirement = self.retirement.lock();
            if self.sealed.load(Ordering::Acquire){return Err(Error::State)}
            if let Some(error) = retirement.error { return Err(error) }
            if let Some(index) = retirement.slots.iter().position(|slot| matches!(slot, Lease::Vacant)) {
                retirement.slots[index] = Lease::Reserved;
                index
            } else {
                retirement.slots.try_reserve(1).map_err(|_| Error::Io(aluminos_block::Error::Resources))?;
                let index = retirement.slots.len();
                retirement.slots.push(Lease::Reserved);
                index
            }
        };
        let result = open();
        let _mask = Mask::new(self.host);
        let mut retirement = self.retirement.lock();
        match result {
            Ok((id,opened_metadata)) => { retirement.slots[slot] = Lease::Live(id); Ok(File { channel: self, thread, slot, id, opened_metadata }) },
            Err(error) => { retirement.slots[slot] = Lease::Vacant; Err(error) },
        }
    }
    pub fn wait_for_work_until(&self, thread: &dyn Thread, deadline: Option<u64>, stopping: &mut dyn FnMut() -> bool) {
        assert_eq!(thread.scheduler_id(),self.home);
        thread.wait(&self.requests, deadline, &mut || !stopping() && !self.pending_closes() && self.mailbox.lock().outstanding() == 0);
    }
    pub(crate) fn set_completion_event(&mut self,event:alloc::sync::Arc<crate::completion_event::Event>){self.completion=Some(event);}
    pub(crate) fn completion_event(&self)->Option<&alloc::sync::Arc<crate::completion_event::Event>>{self.completion.as_ref()}
    pub(crate) fn queued_work(&self)->bool{
        let _mask=Mask::new(self.host);
        self.retirement.lock().slots.iter().any(|s|matches!(s,Lease::Closing(_))) || self.mailbox.lock().queued()
    }
    pub fn notify_owner(&self, thread: &dyn Thread) {
        assert!(self.admits(thread));thread.wake(&self.requests,false);
        if let Some(event)=&self.completion{event.notify();}
    }
    pub fn wait_counts(&self) -> (usize, usize) { (self.waits.load(Ordering::Relaxed), self.wakes.load(Ordering::Relaxed)) }

    pub fn open(&self, thread: &dyn Thread, path: &str, directory: bool) -> Result<FileId, Error> { self.open_options(thread, path, directory, true) }
    pub fn open_options(&self, thread: &dyn Thread, path: &str, directory: bool, follow: bool) -> Result<FileId, Error> { self.open_kind(thread,path,if directory{aluminos_ext4::OpenKind::Directory}else{aluminos_ext4::OpenKind::Regular},follow) }
    pub fn open_owned_checked<'c>(&'c self,thread:&'c dyn Thread,path:&str,kind:aluminos_ext4::OpenKind,follow:bool,access:aluminos_ext4::OpenAccess)->Result<File<'c,'a>,Error>{
        self.own_open(thread,||self.open_authorized(thread,path,kind,follow,Some(access)))
    }
    pub fn open_kind(&self, thread: &dyn Thread, path: &str, kind: aluminos_ext4::OpenKind, follow: bool) -> Result<FileId, Error> {
        self.open_authorized(thread,path,kind,follow,None).map(|(id,_)|id)
    }
    fn open_authorized(&self, thread: &dyn Thread, path: &str, kind: aluminos_ext4::OpenKind, follow: bool, access:Option<aluminos_ext4::OpenAccess>) -> Result<(FileId,Metadata), Error> {
        if path.len() > 4096 { return Err(Error::Unsupported) }
        let path = { let _mask = Mask::new(self.host); let mut owned = String::new();
            owned.try_reserve_exact(path.len()).map_err(|_| Error::Io(aluminos_block::Error::Resources))?;
            owned.push_str(path); owned };
        let request=match access{Some(access)=>Request::OpenChecked{path,kind,follow,access},None=>Request::Open{path,kind,follow}};
        let result = self.call(thread, request);
        let _mask = Mask::new(self.host);
        match result? { SessionEvent::Opened(file,stat) => Ok((file,stat)), _ => Err(Error::Corrupt) }
    }
    fn open_relative_authorized(&self, thread: &dyn Thread, parent: FileId, path: &str, kind: aluminos_ext4::OpenKind, follow: bool,access:Option<aluminos_ext4::OpenAccess>) -> Result<(FileId,Metadata), Error> {
        if path.len() > 4096 { return Err(Error::Unsupported) }
        let path = { let _mask = Mask::new(self.host); let mut owned = String::new();
            owned.try_reserve_exact(path.len()).map_err(|_| Error::Io(aluminos_block::Error::Resources))?;
            owned.push_str(path); owned };
        let request=match access{Some(access)=>Request::OpenRelativeChecked{parent,path,kind,follow,access},None=>Request::OpenRelative{parent,path,kind,follow}};
        let result = self.call(thread, request);
        let _mask = Mask::new(self.host);
        match result? { SessionEvent::Opened(file,stat) => Ok((file,stat)), _ => Err(Error::Corrupt) }
    }
    pub fn read_at(&self, thread: &dyn Thread, file: FileId, offset: u64, output: &mut [u8]) -> Result<usize, Error> {
        // One bounded transfer; native callers may retry a short read. An empty
        // read still validates its handle through the owner.
        let observation = read_observation();
        if let Some(id) = observation { crate::ux_trace::record(self.host.now_ns(), 80, offset, id, output.len().min(aluminos_ext4::MAX_READ_BYTES) as u64); }
        let result = self.call(thread, Request::Read { file, offset, length: output.len().min(aluminos_ext4::MAX_READ_BYTES) });
        if let Some(id) = observation { crate::ux_trace::record(self.host.now_ns(), 81, offset, id, 0); }
        let result = match result {
            Ok(SessionEvent::Read(bytes)) if bytes.len() <= output.len() => {
                let len = bytes.len();
                output[..len].copy_from_slice(&bytes);
                let _mask = Mask::new(self.host);
                drop(bytes);
                READ_BYTES.fetch_add(len as u64, Ordering::Relaxed);
                Ok(len)
            }
            Err(error) => Err(error),
            _ => Err(Error::Corrupt),
        };
        if let Some(id) = observation { crate::ux_trace::record(self.host.now_ns(), 82, offset, id, u64::from(result.is_ok())); }
        result
    }

    pub fn overwrite(&self, thread: &dyn Thread, file: FileId, offset: u64, input: &[u8], seconds: u64, nanos: u32) -> Result<usize, Error> {
        self.write(thread, file, Some(offset), input, seconds, nanos).map(|(bytes, _)| bytes)
    }
    pub fn write(&self, thread: &dyn Thread, file: FileId, offset: Option<u64>, input: &[u8], seconds: u64, nanos: u32) -> Result<(usize, u64), Error> {
        if input.len() > aluminos_ext4::MAX_WRITE_BYTES { return Err(Error::Unsupported) }
        let bytes = { let _mask = Mask::new(self.host); let mut bytes = Vec::new();
            bytes.try_reserve_exact(input.len()).map_err(|_| Error::Io(aluminos_block::Error::Resources))?;
            bytes.extend_from_slice(input); bytes };
        let result = self.call(thread, Request::Write { file, offset, bytes, seconds, nanos });
        let _mask = Mask::new(self.host);
        match result? { SessionEvent::Written { file: actual, bytes, next } if actual == file && bytes == input.len() => { WRITTEN_BYTES.fetch_add(bytes as u64, Ordering::Relaxed); Ok((bytes, next)) }, _ => Err(Error::Corrupt) }
    }
    pub fn write_batch(
        &self,
        thread: &dyn Thread,
        file: FileId,
        runs: &[(u64, alloc::sync::Arc<Vec<u8>>)],
        min_size: Option<u64>,
        seconds: u64,
        nanos: u32,
    ) -> Result<usize, Error> {
        if runs.is_empty() {
            return Err(Error::Unsupported);
        }
        let mut total = 0usize;
        for (_, buf) in runs {
            if buf.is_empty() {
                return Err(Error::Unsupported);
            }
            total = total.checked_add(buf.len()).ok_or(Error::Unsupported)?;
            if total > aluminos_ext4::MAX_WRITE_BYTES {
                return Err(Error::Unsupported);
            }
        }
        let request = {
            let _mask = Mask::new(self.host);
            let mut owned_runs = Vec::new();
            owned_runs
                .try_reserve_exact(runs.len())
                .map_err(|_| Error::Io(aluminos_block::Error::Resources))?;
            for (offset, buf) in runs {
                let mut bytes = Vec::new();
                bytes
                    .try_reserve_exact(buf.len())
                    .map_err(|_| Error::Io(aluminos_block::Error::Resources))?;
                bytes.extend_from_slice(buf.as_slice());
                owned_runs.push(aluminos_ext4::owner::WriteRun {
                    offset: *offset,
                    bytes,
                });
            }
            let mut entries = Vec::new();
            entries
                .try_reserve_exact(1)
                .map_err(|_| Error::Io(aluminos_block::Error::Resources))?;
            entries.push(aluminos_ext4::owner::WriteBatchEntry {
                file,
                runs: owned_runs,
                min_size,
            });
            Request::WriteBatch {
                entries,
                seconds,
                nanos,
            }
        };
        let result = self.call(thread, request);
        let _mask = Mask::new(self.host);
        match result? {
            SessionEvent::WrittenBatch { bytes } if bytes == total => Ok(bytes),
            _ => Err(Error::Corrupt),
        }
    }
    pub fn metadata(&self, thread: &dyn Thread, file: FileId) -> Result<Metadata, Error> {
        let result = self.call(thread, Request::Metadata(file));
        let _mask = Mask::new(self.host);
        match result? { SessionEvent::Metadata(metadata) => Ok(metadata), _ => Err(Error::Corrupt) }
    }
    /// Metadata queries own no file/retirement slot, including when all slots are occupied.
    pub fn path_metadata_checked(&self,thread:&dyn Thread,parent:Option<FileId>,path:&str,follow:bool,access:aluminos_ext4::OpenAccess)->Result<Metadata,Error>{
        if path.len()>4096{return Err(Error::Unsupported)}
        let path={let _mask=Mask::new(self.host);let mut owned=String::new();
            owned.try_reserve_exact(path.len()).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
            owned.push_str(path);owned};
        let request=match parent{Some(parent)=>Request::RelativeMetadataChecked{parent,path,follow,access},None=>Request::PathMetadataChecked{path,follow,access}};
        let result=self.call(thread,request);let _mask=Mask::new(self.host);
        match result?{SessionEvent::Metadata(metadata)=>Ok(metadata),_=>Err(Error::Corrupt)}
    }
    pub fn relative_metadata(&self, thread: &dyn Thread, parent: FileId, path: &str, follow: bool) -> Result<Metadata, Error> {
        if path.len() > 4096 { return Err(Error::Unsupported) }
        let path = { let _mask = Mask::new(self.host); let mut owned = String::new();
            owned.try_reserve_exact(path.len()).map_err(|_| Error::Io(aluminos_block::Error::Resources))?;
            owned.push_str(path); owned };
        let result = self.call(thread, Request::RelativeMetadata { parent, path, follow });
        let _mask = Mask::new(self.host);
        match result? { SessionEvent::Metadata(metadata) => Ok(metadata), _ => Err(Error::Corrupt) }
    }
    pub fn read_directory(&self, thread: &dyn Thread, file: FileId, cursor: Option<DirectoryCursor>) -> Result<DirectoryPage<'a>, Error> {
        let result = self.call(thread, Request::ReadDirectory { file, cursor });
        let _mask = Mask::new(self.host);
        match result? {
            SessionEvent::Directory { file: actual, entries, next } if actual == file && entries.len() <= 32 =>
                Ok(DirectoryPage { host: self.host, entries: Some(entries), next }),
            _ => Err(Error::Corrupt),
        }
    }
    pub fn truncate(&self, thread: &dyn Thread, file: FileId, size: u64, seconds: u64, nanos: u32) -> Result<(), Error> {
        let result = self.call(thread, Request::Truncate { file, size, seconds, nanos });
        let _mask = Mask::new(self.host);
        match result? { SessionEvent::Truncated { file: actual, size: actual_size } if actual == file && actual_size == size => Ok(()), _ => Err(Error::Corrupt) }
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

impl Channel<'_> {
    pub(super) fn qualify_close_pressure(&self, thread: &dyn Thread) {
        // This fixture fills every mailbox slot itself. Drain earlier deferred
        // closes first; a pending close legitimately occupies a slot.
        while self.retirement_status().0 != 0 { thread.yield_now(); }
        assert_eq!(self.retirement_status(), (0, None));
        let file = self.open_owned(thread, "/native/soft", false).expect("pressure open");
        let slot = file.slot;
        let mut tickets = [None; aluminos_ext4::owner::MAX_REQUESTS];
        {
            let _mask = Mask::new(self.host);
            let mut mailbox = self.mailbox.lock();
            for ticket in &mut tickets { *ticket = Some(mailbox.submit(Request::Metadata(file.id)).ok().expect("pressure submit")); }
        }
        drop(file); // No allocation, waiting, or free mailbox slot is required.
        thread.yield_now();
        {
            let _mask = Mask::new(self.host);
            assert!(matches!(self.retirement.lock().slots[slot], Lease::Closing(_)));
            assert_eq!(self.mailbox.lock().outstanding(), aluminos_ext4::owner::MAX_REQUESTS);
        }
        for ticket in tickets.into_iter().flatten() {
            loop {
                let result = { let _mask = Mask::new(self.host); self.mailbox.lock().take(ticket).unwrap() };
                if let Some(result) = result { let _mask = Mask::new(self.host); assert!(matches!(result, Ok(SessionEvent::Metadata(_)))); break }
                thread.wait(&self.replies, None, &mut || !self.mailbox.lock().ready(ticket).unwrap());
            }
        }
        // The reserved close must eventually execute after capacity is released.
        while self.retirement_status().0 != 0 { thread.yield_now(); }
        assert_eq!(self.retirement_status(), (0, None));
    }
}
