//! Direct native calls: no descriptors, errno, POSIX flags or C stat structures.
#![no_std]
#![deny(unsafe_op_in_unsafe_fn)]

use core::{num::NonZeroU32, ptr::NonNull, sync::atomic::AtomicI32};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Missing,
    Denied,
    NotOwner,
    Exhausted,
    HandleLimit,
    Busy,
    Interrupted,
    TimedOut,
    CompareMismatch,
    NotDirectory,
    IsDirectory,
    ReadOnly,
    AlreadyExists,
    NotSeekable,
    NotTerminal,
    NameTooLong,
    Overflow,
    Io,
    Unsupported,
    BadHandle,
    NoSpace,
    DirectoryNotEmpty,
    TooManyLinks,
    SymlinkLoop,
}
pub type Result<T> = core::result::Result<T, Error>;

/// Cumulative successful transfers across the named subsystem since boot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IoBytes { pub read: u64, pub written: u64 }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VramBudget { pub managed_bytes: u64, pub free_bytes: u64 }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GpuClock {
    pub observed_ns: u64,
    pub actual_mhz: u32,
    pub requested_mhz: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PowerReading {
    pub observed_ns: u64,
    pub ac_online: Option<bool>,
    pub battery_flags: Option<u32>,
    pub battery_percent: Option<u8>,
    pub battery_millivolts: Option<u32>,
    pub hottest_zone_decikelvin: Option<u32>,
    pub fixed_button_latched: Option<bool>,
    pub battery_power_unit: Option<u8>,
    pub battery_present_rate: Option<u32>,
    pub battery_remaining_capacity: Option<u32>,
    pub battery_full_capacity: Option<u32>,
    pub battery_design_capacity: Option<u32>,
    pub battery_design_millivolts: Option<u32>,
    pub battery_cycle_count: Option<u32>,
    pub battery_rate_mw: Option<u32>,
    pub battery_remaining_mwh: Option<u32>,
    pub battery_full_mwh: Option<u32>,
    pub battery_design_mwh: Option<u32>,
    pub ec_attached: u8,
    pub ec_reads: u32,
    pub ec_errors: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SystemResources {
    pub managed_ram_bytes: u64,
    pub free_ram_bytes: u64,
    pub heap_used_bytes: usize,
    pub heap_capacity_bytes: usize,
    /// File data delivered to clients, including cache hits.
    pub ext4: IoBytes,
    /// Completed NVMe command payloads across the system.
    pub nvme: IoBytes,
    /// Firmware-delegated device-local memory, while the render owner is live.
    pub dedicated_vram: Option<VramBudget>,
    /// Latest graphics-owner observation. The next sample is requested asynchronously.
    pub intel_gt_clock: Option<GpuClock>,
    pub firmware_power: Option<PowerReading>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CpuTime {
    pub cpu: usize,
    pub observed_ns: u64,
    pub idle_ns: u64,
}

impl CpuTime {
    /// Percentage of elapsed time outside the dispatcher's idle wait.
    pub fn busy_percent_since(self, previous: Self) -> Option<u8> {
        if self.cpu != previous.cpu { return None; }
        let elapsed = self.observed_ns.checked_sub(previous.observed_ns)?;
        let idle = self.idle_ns.checked_sub(previous.idle_ns)?;
        let busy = elapsed.checked_sub(idle)?;
        Some((u128::from(busy) * 100).checked_div(u128::from(elapsed))? as u8)
    }
}

macro_rules! identity {
    ($name:ident) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub struct $name(NonZeroU32);
        impl $name {
            pub fn assigned(value: u32) -> Result<Self> {
                if value > i32::MAX as u32 {
                    return Err(Error::Overflow);
                }
                NonZeroU32::new(value).map(Self).ok_or(Error::Invalid)
            }
            pub fn get(self) -> u32 {
                self.0.get()
            }
        }
    };
}
identity!(ComponentId);
identity!(TaskId);

/// Advisory lock ownership is the calling component, never an input PID.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileLockKind { Read, Write }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileLock { pub owner:ComponentId, pub start:u64, pub length:u64, pub kind:FileLockKind }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    Read,
    Write,
    ReadWrite,
}
impl Access {
    pub fn readable(self) -> bool {
        self != Self::Write
    }
    pub fn writable(self) -> bool {
        self != Self::Read
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OpenOptions {
    pub access: Access,
    pub create: bool,
    pub exclusive: bool,
    pub truncate: bool,
    pub directory: bool,
    pub follow_links: bool,
    /// Persistent creation grants, distinct from effective handle access.
    pub permissions: CreationPermissions,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Permissions {
    pub read: bool,
    pub write: bool,
    pub execute: bool,
}
/// Grants persisted for each filesystem identity class.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CreationPermissions { pub owner: Permissions, pub group: Permissions, pub other: Permissions }
impl From<Permissions> for CreationPermissions {
    fn from(owner:Permissions)->Self{let none=Permissions{read:false,write:false,execute:false};Self{owner,group:none,other:none}}
}
impl CreationPermissions {
    /// Providers without identity classes must reject grants they cannot retain.
    pub fn owner_only(self)->Result<Permissions>{
        let none=Permissions{read:false,write:false,execute:false};
        if self.group!=none||self.other!=none{return Err(Error::Unsupported)}Ok(self.owner)
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileKind {
    Regular,
    Directory,
    Diagnostic,
    /// Read-to-EOF, write-discard native character stream.
    Null,
    Symlink,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timestamp {
    pub seconds: i64,
    pub nanos: u32,
}
/// Persisted filesystem attributes for reporting, separate from the caller's
/// effective capability permissions. Mode contains only the low twelve bits;
/// the object kind remains authoritative. Allocation is in 512-byte sectors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StoredMetadata {
    /// Birth time when recorded by the filesystem, distinct from inode change time.
    pub created: Option<Timestamp>,
    pub owner: u32,
    pub group: u32,
    pub mode: u16,
    pub allocated_sectors: u64,
}
/// Native synthetic devices report storage zero, separately from mounted files.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Metadata {
    pub object: u64,
    pub storage: u64,
    pub kind: FileKind,
    pub length: u64,
    pub links: u64,
    pub stored: Option<StoredMetadata>,
    pub permissions: Permissions,
    pub accessed: Timestamp,
    pub modified: Timestamp,
    pub changed: Timestamp,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Clock {
    Monotonic,
    Wall,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Duration {
    pub seconds: u64,
    pub nanos: u32,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wake {
    One,
    All,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WritePosition {
    At(u64),
    Append,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WriteResult {
    pub bytes: usize,
    pub next: u64,
}

/// Borrowed view of one entry in an owned immutable native directory snapshot.
#[derive(Clone, Copy)]
pub struct DirectoryEntry<'a> {
    pub object: u64,
    pub kind: FileKind,
    pub name: &'a [u8],
}
/// Snapshot owns names and identity metadata; no allocation or mutation in entry().
/// Drop is IRQ-safe/non-scheduling. Entries remain identical until Drop.
pub trait DirectorySnapshot {
    fn len(&self) -> usize;
    fn entry(&self, index: usize) -> Option<DirectoryEntry<'_>>;
}
impl DirectorySnapshot for () {
    fn len(&self) -> usize {
        0
    }
    fn entry(&self, _: usize) -> Option<DirectoryEntry<'_>> {
        None
    }
}

/// An owned, exclusive, mapped page lease. Drop returns the exact native lease.
///
/// # Safety
/// The pointer stays valid and page aligned until Drop, the length is a positive
/// multiple of 4096, all bytes are zero initially and accessible for reads/writes.
/// Drop and allocation mask IRQs around Frames/heap mutation, never schedule,
/// never reenter this adapter, and never allocate through libc. Moving the lease
/// does not move memory. No other owner may reclaim or unmap it.
pub unsafe trait PageLease {
    fn base(&self) -> NonNull<u8>;
    fn bytes(&self) -> usize;
}

/// Affine address-space owner, distinct from accessible PageLease backing.
/// # Safety
/// Base/length are stable, exclusive and page aligned. Uncommitted addresses
/// cannot be accessed. committed() is true only for fully accessible RW backing;
/// vacant() admits only disjoint page ranges within this owner. Queries never
/// allocate, schedule or reenter. Drop retains any still-published resources.
pub unsafe trait ReservationLease {
    fn base(&self) -> NonNull<u8>;
    fn bytes(&self) -> usize;
    fn committed(&self, offset: usize, bytes: usize) -> bool;
    fn vacant(&self, offset: usize, bytes: usize) -> bool;
}
/// Uninhabited capability for backends which do not implement reservations.
pub enum NoReservation {}
// SAFETY: this type has no constructors or values and grants no authority.
unsafe impl ReservationLease for NoReservation {
    fn base(&self) -> NonNull<u8> { match *self {} }
    fn bytes(&self) -> usize { match *self {} }
    fn committed(&self, _: usize, _: usize) -> bool { match *self {} }
    fn vacant(&self, _: usize, _: usize) -> bool { match *self {} }
}

/// Parent implementation contract. Defaults are limited to explicitly documented
/// single-CPU identity and alignment compatibility paths.
///
/// # Safety
/// Filesystem calls (open/relative_open, read_at/write, metadata/path_metadata/
/// relative_metadata, file_path, snapshot_directory, create_directory/
/// relative_create_directory, change_file_permissions/change_path_permissions,
/// truncate_file/sync_file, is_terminal), map_file,
/// and compare_park/yield_now/exit_task may schedule. Callers must pin borrowed
/// resources and enter without an IRQ mask or global adapter/table lock.
/// Other methods and resource destructors are bounded non-scheduling,
/// non-reentrant and IRQ-safe. No method panics. Error
/// returns leave borrowed output buffers unchanged. Successful counts fit their
/// buffers; timestamps have nanos < 1e9. OwnedFile Drop closes the native resource
/// exactly once, infallibly. No libc allocator, fd, errno or POSIX dispatch below
/// this boundary. All identities refer to assigned live native objects.
///
/// Scheduling methods may reenter via another task, and must retain no exclusive
/// reference/RefCell borrow/IRQ mask/global adapter lock across a switch. Futex
/// registration and value comparison are atomic with wake; mismatch returns
/// CompareMismatch, interruption/expiry are real errors. Backend implementation
/// must establish acquire/release ordering and pin the futex mapping until return.
pub unsafe trait NativeServices {
    fn system_resources(&self) -> Result<SystemResources> { Err(Error::Unsupported) }
    fn cpu_time(&self, _cpu: usize) -> Result<CpuTime> { Err(Error::Unsupported) }
    /// IRQ mask guard restores exactly the previous state on Drop.
    type Mask<'a>
    where
        Self: 'a;
    fn mask(&self) -> Self::Mask<'_>;
    /// True only on admitted CPUs outside interrupt context. Never panics.
    /// Multi-CPU admission additionally guarantees synchronized backend state and
    /// transferable ownership for every associated resource across those CPUs.
    /// A sole-CPU implementation must keep rejecting all other CPUs.
    fn is_current_context(&self) -> bool;
    /// Authenticated stable CPU slot in0..64 while context is admitted. No
    /// migration/scheduling/reentry; None rejects entry. The default is only for
    /// a backend whose context predicate admits one CPU. Slot identity alone
    /// never authorizes a call or broadens the resource-transfer contract.
    fn current_cpu(&self) -> Option<usize> {
        self.is_current_context().then_some(0)
    }
    /// Logical CPUs available to this component's worker placement domain.
    /// This is not the current thread's temporary placement or host topology.
    fn available_parallelism(&self) -> Result<usize> { Err(Error::Unsupported) }
    type Pages: PageLease;
    type Reservation: ReservationLease;
    fn reserve_address_space(&self, _bytes: usize, _alignment: usize) -> Result<Self::Reservation> { Err(Error::Unsupported) }
    /// Reserve bounded owner metadata only, before preparing physical backing.
    /// Failure preserves all mappings and leaves the reservation retryable.
    fn prepare_commit_metadata(&self, _owner: &mut Self::Reservation, _offset: usize, _bytes: usize) -> Result<()> { Err(Error::Unsupported) }
    /// Prepare fresh-zero backing without retaining a runtime ledger lock.
    fn prepare_commit_pages(&self, _pages: usize) -> Result<Self::Pages> { Err(Error::Unsupported) }
    /// Consume prepared backing into a vacant extent of the authentic owner.
    /// Existing committed bytes remain stable, including across scoped pins.
    /// Publication failure quarantines; no possibly mapped backing is released.
    fn commit_address_space(&self, _owner: &mut Self::Reservation, _offset: usize, _pages: Self::Pages) -> Result<()> { Err(Error::Unsupported) }
    /// Revoke a fully committed page range while retaining its reserved VA.
    /// Caller excludes accesses and pins. Return backing only after every CPU
    /// invalidates it. Failure quarantines the reservation at the caller.
    fn decommit_address_space(&self, _owner: &mut Self::Reservation, _offset: usize, _bytes: usize) -> Result<()> { Err(Error::Unsupported) }
    /// Caller quiesces all accesses/pins. Return backing only after full revoke.
    fn release_address_space(&self, _owner: Self::Reservation) -> Result<()> { Err(Error::Unsupported) }
    type Mapping: MappingLease;
    /// Check current actual stack admission before allocating or entering native
    /// mapping code. Non-scheduling, non-reentrant, IRQ-safe, never libc-backed.
    fn map_zeroed(&self, pages: usize, access: MappingAccess) -> Result<Self::Mapping>;
    /// Populate before ownership transfer. Immutable requires a lifetime-stable
    /// object with no mutation/replacement capability, not merely a read-only fd.
    /// Zero the tail; reject ranges requiring unsupported EOF fault semantics.
    fn map_file(&self, file: &Self::OwnedFile, offset: u64, length: usize,
        access: MappingAccess, view: FileView) -> Result<Self::Mapping>;
    /// Caller quiesces every foreign access. Failure can quarantine the mapping;
    /// caller must never reuse it after an error. No unwind through C.
    fn protect_mapping(&self, mapping: &mut Self::Mapping, access: MappingAccess) -> Result<()>;
    /// Consumes authentic owner; errors quarantine, never release mapped frames.
    fn release_mapping(&self, mapping: Self::Mapping) -> Result<()>;

    type OwnedFile;
    type Directory: DirectorySnapshot;
    fn relative_open(
        &self,
        directory: &Self::OwnedFile,
        path: &[u8],
        options: OpenOptions,
    ) -> Result<Self::OwnedFile>;
    fn snapshot_directory(&self, directory: &Self::OwnedFile) -> Result<Self::Directory>;
    fn allocate_pages(&self, count: usize) -> Result<Self::Pages>;
    /// Allocate pages with an explicit power-of-two base alignment in pages.
    /// The returned lease has exactly count pages; alignment grants no extra range.
    fn allocate_aligned_pages(&self, count: usize, alignment_pages: usize) -> Result<Self::Pages> {
        if !alignment_pages.is_power_of_two() { return Err(Error::Invalid); }
        if alignment_pages == 1 { self.allocate_pages(count) } else { Err(Error::Unsupported) }
    }
    /// Create exactly one directory, checking parent traversal/write authority.
    /// Failure leaves the namespace unchanged; never creates missing ancestors.
    fn create_directory(&self, _path: &[u8], _permissions: CreationPermissions) -> Result<()> { Err(Error::Unsupported) }
    /// Resolve against an authentic owned directory capability.
    fn relative_create_directory(&self, _directory: &Self::OwnedFile, _path: &[u8], _permissions: CreationPermissions) -> Result<()> { Err(Error::Unsupported) }
    /// Remove one name without following its final symlink. directory=true
    /// requires an empty directory. Existing owned files remain usable after
    /// unlink. Check parent search/write rights and sticky-directory ownership.
    /// May schedule; callers hold no table lock or IRQ mask.
    fn remove(&self, _path:&[u8], _directory:bool)->Result<()> { Err(Error::Unsupported) }
    fn relative_remove(&self, _parent:&Self::OwnedFile, _path:&[u8], _directory:bool)->Result<()> { Err(Error::Unsupported) }
    /// Atomically move/replace a name. None means an absolute path; Some is
    /// an authentic directory anchor for a relative path. Do not follow final
    /// symlinks; enforce both parent permissions and sticky ownership. May wait.
    fn rename(&self,_source:Option<&Self::OwnedFile>,_old:&[u8],_destination:Option<&Self::OwnedFile>,_new:&[u8])->Result<()>{Err(Error::Unsupported)}
    /// Copy the final symlink's bytes, truncating to output capacity; no NUL is
    /// appended. Check parent search authority, not access to the link target.
    fn readlink(&self,_path:&[u8],_output:&mut[u8])->Result<usize>{Err(Error::Unsupported)}
    fn relative_readlink(&self,_parent:&Self::OwnedFile,_path:&[u8],_output:&mut[u8])->Result<usize>{Err(Error::Unsupported)}
    fn open(&self, path: &[u8], options: OpenOptions) -> Result<Self::OwnedFile>;
    fn read_at(&self, file: &Self::OwnedFile, offset: u64, output: &mut [u8]) -> Result<usize>;
    /// Append selection and writing must be atomic against all opens of the file.
    fn write(
        &self,
        file: &Self::OwnedFile,
        position: WritePosition,
        input: &[u8],
    ) -> Result<WriteResult>;
    /// Change the length of a writable regular file without changing its open
    /// description cursor. Growth must read as zero; unsupported growth must
    /// fail explicitly. May schedule under the same ownership rules as sync.
    /// Change stored grants on an owned inode, independently of descriptor access.
    fn change_file_permissions(&self,_file:&Self::OwnedFile,_permissions:CreationPermissions)->Result<()>{Err(Error::Unsupported)}
    /// Follow the final link; None anchors an absolute path, Some a relative one.
    fn change_path_permissions(&self,_parent:Option<&Self::OwnedFile>,_path:&[u8],_permissions:CreationPermissions)->Result<()>{Err(Error::Unsupported)}
    fn truncate_file(&self, _file: &Self::OwnedFile, _size: u64) -> Result<()> { Err(Error::Unsupported) }
    /// Wait for durability of prior writes to this owned file. data_only may
    /// omit metadata unrelated to recovering its data; it must retain size and
    /// allocation metadata needed for recovery. Full sync includes file metadata
    /// (or directory entries for a directory). Neither implies parent-directory
    /// durability for a newly created name. Errors never fabricate completion.
    /// May schedule: callers pin the file and hold no table lock or IRQ mask.
    /// Providers without a durable sync operation must retain Unsupported.
    fn sync_file(&self, _file: &Self::OwnedFile, _data_only: bool) -> Result<()> { Err(Error::Unsupported) }
    /// One POSIX descriptor is closing, even if aliases or in-flight pins keep
    /// the owned file alive. Release this component's inode-scoped advisory
    /// locks here. Called under the adapter table lock/IRQ mask: no I/O,
    /// scheduling, allocation, failure or callback into the adapter is allowed.
    /// Providers without lock support have nothing to release.
    fn descriptor_closed(&self, _file:&Self::OwnedFile) {}
    /// Resolve a deferred file identity before taking the descriptor lock.
    /// This step may schedule. The adapter pins the file and rechecks the fd
    /// afterwards, before querying or mutating any lock.
    fn prepare_file_lock(&self, _file: &Self::OwnedFile) -> Result<()> { Ok(()) }
    /// Atomic nonblocking lock operations. Zero length extends through future
    /// EOF. These run under descriptor serialization: no allocation, scheduling
    /// or I/O. Conflict on setting returns CompareMismatch; None unlocks.
    fn query_file_lock(&self,_file:&Self::OwnedFile,_start:u64,_length:u64,_kind:FileLockKind)->Result<Option<FileLock>>{Err(Error::Unsupported)}
    fn set_file_lock(&self,_file:&Self::OwnedFile,_start:u64,_length:u64,_kind:Option<FileLockKind>)->Result<()>{Err(Error::Unsupported)}

    /// The kind of one admitted OwnedFile is immutable for its lifetime, including
    /// after rename or unlink. Other fields, especially length and grants, are
    /// live snapshots; callers must query again when those values matter.
    fn metadata(&self, file: &Self::OwnedFile) -> Result<Metadata>;
    /// Immutable admitted file type, without requiring a live metadata snapshot.
    /// Providers retaining the type should override this to avoid I/O or RPC.
    /// The default preserves providers that expose only metadata. This does not
    /// authorize traversal; relative operations still check directory authority.
    fn file_kind(&self, file: &Self::OwnedFile) -> Result<FileKind> { Ok(self.metadata(file)?.kind) }

    fn path_metadata(&self, path: &[u8], follow_links: bool) -> Result<Metadata>;
    /// Resolve relative to this owned directory, without synthesizing a path.
    fn relative_metadata(
        &self,
        directory: &Self::OwnedFile,
        path: &[u8],
        follow_links: bool,
    ) -> Result<Metadata>;
    fn file_path(&self, file: &Self::OwnedFile, output: &mut [u8]) -> Result<usize>;
    fn is_terminal(&self, file: &Self::OwnedFile) -> Result<bool>;
    fn clock(&self, clock: Clock) -> Result<Timestamp>;
    /// Entire output is securely filled, or left untouched on failure.
    fn entropy(&self, output: &mut [u8]) -> Result<()>;
    fn component_id(&self) -> ComponentId;
    /// Visible process parent, if this component was created by one. Boot
    /// components have no parent in the application's process namespace.
    fn parent_component_id(&self)->Option<ComponentId>{None}
    fn task_id(&self) -> TaskId;
    fn set_task_name(&self, _task: TaskId, _name: &[u8]) -> Result<()> { Err(Error::Unsupported) }
    fn task_name(&self, task: TaskId, output: &mut [u8]) -> Result<usize>;
    fn diagnostic(&self, message: &[u8]);
    fn fatal(&self) -> !;
    fn compare_park(
        &self,
        word: &AtomicI32,
        expected: i32,
        timeout: Option<Duration>,
    ) -> Result<()>;
    fn wake(&self, word: &AtomicI32, wake: Wake) -> Result<usize>;
    fn yield_now(&self);
    fn exit_task(&self) -> !;
}

/// Native virtual access; executable and inaccessible reservations are absent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MappingAccess { ReadOnly, ReadWrite }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileView { Private, Immutable }
/// Affine native view. Drop must quarantine, NEVER reclaim a live foreign view.
/// # Safety
/// Address/length identify exclusive live page-aligned backing. Only successful
/// release_mapping may reclaim it. No backing alias is usable after publication.
pub unsafe trait MappingLease {
    fn base(&self) -> NonNull<u8>;
    fn bytes(&self) -> usize;
    fn access(&self) -> MappingAccess;
}
/// No authority exists in a backend without native virtual-memory capability.
pub enum UnavailableMapping {}
unsafe impl MappingLease for UnavailableMapping {
    fn base(&self)->NonNull<u8>{match *self {}}
    fn bytes(&self)->usize{match *self {}}
    fn access(&self)->MappingAccess{match *self {}}
}


#[cfg(test)]
mod resource_tests {
    use super::CpuTime;

    #[test]
    fn cpu_load_requires_a_monotonic_interval_on_the_same_cpu() {
        let start = CpuTime { cpu: 1, observed_ns: 10, idle_ns: 4 };
        let end = CpuTime { observed_ns: 110, idle_ns: 29, ..start };
        assert_eq!(end.busy_percent_since(start), Some(75));
        assert_eq!(start.busy_percent_since(start), None);
        assert_eq!(start.busy_percent_since(end), None);
        assert_eq!(CpuTime { cpu: 0, ..end }.busy_percent_since(start), None);
        assert_eq!(CpuTime { idle_ns: 110, ..end }.busy_percent_since(start), None);
    }
}
