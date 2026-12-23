// SPDX-License-Identifier: GPL-2.0
//! R615.78.08 userspace RM clients, devices, subdevices, VA spaces and system pages.
//! The caller serializes access and supplies the identity of the open file.
//! Sources: nvos.h, escape.c, rmapi/{entry_points,client}.c, g_resserv_nvoc.h
//! resserv/src/{rs_client,rs_server}.c, cl0080.h, cl2080.h, device.c and
//! subdevice.c, device_share.c, vaspace_api.c and gpu_vaspace.c. This namespace is local
//! to the host RM.
#![forbid(unsafe_code)]

#[cfg(test)]
use super::rm_pte::RM_GR_WINDOW;
use super::{rm_channel, rm_dma, rm_event, rm_fifo};
#[cfg(test)]
use core::sync::atomic::{
    AtomicBool, AtomicI32,
    Ordering::{Acquire, Relaxed, Release},
};
#[cfg(not(test))]
use kernel::sync::atomic::{Acquire, AtomicFlag as AtomicBool, Relaxed, Release};
#[cfg(not(test))]
use nova_core::api::RM_GR_WINDOW;
#[cfg(not(test))]
type AtomicI32 = kernel::sync::atomic::Atomic<i32>;
#[cfg(not(test))]
use kernel::{
    page::Page,
    prelude::{KVVec as Table, __GFP_ZERO, GFP_KERNEL_ACCOUNT},
    sync::Arc,
};
#[cfg(test)]
use std::{sync::Arc, vec::Vec as Table};

pub(crate) const ALLOC_MEMORY: u8 = 0x27;
pub(crate) const ALLOC: u8 = 0x2b;
pub(crate) const FREE: u8 = 0x29;
pub(crate) const DUP_OBJECT: u8 = 0x34;
pub(crate) const ALLOC_CONTEXT_DMA: u8 = 0x54;
pub(crate) const VID_HEAP_CONTROL: u8 = 0x4a;

const ROOT: u32 = 0;
const ROOT_NON_PRIV: u32 = 1;
pub(crate) const ROOT_CLIENT: u32 = 0x41;
pub(crate) const CONTEXT_DMA: u32 = 0x2; // NV01_CONTEXT_DMA, cl0002.h
pub(crate) const DEVICE: u32 = 0x80;
pub(crate) const SUBDEVICE: u32 = 0x2080;
pub(crate) const DISPLAY: u32 = 0x73; // NV04_DISPLAY_COMMON, cl0073.h
pub(crate) const MEMORY_VIRTUAL: u32 = 0x70;
pub(crate) const NV50_MEMORY_VIRTUAL: u32 = 0x50a0;
pub(crate) const THIRD_PARTY_P2P: u32 = 0x503c;
pub(crate) const GT200_DEBUGGER: u32 = 0x83de;
pub(crate) const VA_SPACE: u32 = 0x90f1;
pub(crate) const SYSTEM_MEMORY: u32 = 0x3e;
pub(crate) const OS_DESCRIPTOR: u32 = 0x71;
const LOCAL_PRIVILEGED: u32 = 0x3f;
pub(crate) const LOCAL_USER: u32 = 0x40;
pub(crate) const USERMODE_A: u32 = 0xc361;
pub(crate) const TURING_USERMODE_A: u32 = 0xc461;
pub(crate) const RUSD: u32 = 0xde;
pub(crate) const ZBC: u32 = 0x9096;
pub(crate) const BINAPI: u32 = 0x2081;
pub(crate) const CHANNEL_GROUP: u32 = 0xa06c;
pub(crate) const CONTEXT_SHARE: u32 = 0x9067;
pub(crate) const SEMAPHORE_SURFACE: u32 = 0xda;
pub(crate) const MEMORY_MAPPER: u32 = 0xfe;
pub(crate) const CHANNEL: u32 = rm_channel::CLASS;

pub(crate) fn is_engine(class: u32) -> bool {
    rm_channel::engine_size(class).is_some()
}

const CLIENT_BASE: u32 = 0xc1d0_0000;
const INDEX_COUNT: u32 = 1 << 20;
const BUCKETS: u32 = 1024;
const OBJECT_BASE: u32 = 0xcaf0_0000;
const FW_BASE: u32 = 0xc9f0_0000;
const OBJECT_COUNT: u32 = 0x80000;

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum Error {
    Size,
    Handle,
}

// RM failures are returned in the payload, separately from ioctl errors.
#[repr(u32)]
enum Status {
    Ok = 0,
    DuplicateName = 0x19,
    InsufficientResources = 0x1a,
    InsufficientPermissions = 0x1b,
    InvalidArgument = 0x1f,
    InvalidClass = 0x22,
    InvalidFlags = 0x29,
    InvalidLimit = 0x2e,
    InvalidOffset = 0x37,
    InvalidObjectHandle = 0x33,
    InvalidObjectParent = 0x36,
    InvalidParamStruct = 0x3a,
    InvalidState = 0x40,
    NotSupported = 0x56,
    ObjectNotFound = 0x57,
}

fn append<T>(entries: &mut Table<T>, entry: T) -> Result<(), Status> {
    #[cfg(not(test))]
    entries
        .push(entry, GFP_KERNEL_ACCOUNT)
        .map_err(|_| Status::InsufficientResources)?;
    #[cfg(test)]
    entries.push(entry);
    Ok(())
}

fn word(data: &[u8], offset: usize) -> u32 {
    let mut bytes = [0; 4];
    bytes.copy_from_slice(&data[offset..offset + 4]);
    u32::from_le_bytes(bytes)
}

fn put(data: &mut [u8], offset: usize, value: u32) {
    data[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

fn address(data: &[u8], offset: usize) -> u64 {
    u64::from(word(data, offset)) | (u64::from(word(data, offset + 4)) << 32)
}

/// NVOS21 / NVOS64. Pointer values are only metadata for the uaccess layer.
#[derive(Debug, Eq, PartialEq)]
pub(crate) struct Allocation {
    pub(crate) root: u32,
    pub(crate) parent: u32,
    pub(crate) object: u32,
    pub(crate) class: u32,
    pub(crate) params: u64,
    pub(crate) rights: u64,
    pub(crate) params_size: u32,
    pub(crate) flags: u32,
    status_offset: usize,
}

impl Allocation {
    pub(crate) fn parse(data: &[u8]) -> Result<Self, Error> {
        let (rights, params_size, flags, status_offset) = match data.len() {
            32 => (0, word(data, 24), 0, 28),
            48 => (address(data, 24), word(data, 32), word(data, 36), 40),
            _ => return Err(Error::Size),
        };
        Ok(Self {
            root: word(data, 0),
            parent: word(data, 4),
            object: word(data, 8),
            class: word(data, 12),
            params: address(data, 16),
            rights,
            params_size,
            flags,
            status_offset,
        })
    }

    /// The ICD supplies a null paramsSize even for non-null pAllocParms.
    /// Limit uaccess to the class-specific size, never a user-chosen length.
    // The CUDA legacy C7C0 packet has only a zeroed two-word header.
    // In particular, do not access the following stack words as caps.
    pub(crate) fn legacy_compute(&self, header: &[u8]) -> bool {
        self.class == 0xc7c0 && self.params_size == 0 && self.params != 0
            && header == [0; 8] && self.input().is_some()
    }

    pub(crate) fn input(&self) -> Option<(u64, usize)> {
        let size = match self.class {
            DEVICE | VA_SPACE => 56,
            CONTEXT_DMA => 32, // NV_CONTEXT_DMA_ALLOCATION_PARAMS
            0x40 | 0x3e => 128, // NV_MEMORY_ALLOCATION_PARAMS
            SUBDEVICE | BINAPI | THIRD_PARTY_P2P => 4,
            RUSD => 8, // NV00DE_ALLOC_PARAMETERS.polledDataMask
            CHANNEL_GROUP => 28,
            CONTEXT_SHARE | GT200_DEBUGGER => 12,
            SEMAPHORE_SURFACE => 16,
            MEMORY_MAPPER => rm_event::Mapper::BYTES,
            CHANNEL => rm_channel::BYTES as u32,
            rm_event::EVENT | rm_event::EVENT_OS => 24,
            MEMORY_VIRTUAL => 24,
            NV50_MEMORY_VIRTUAL => 128, // x86-64 NV_MEMORY_ALLOCATION_PARAMS
            class => rm_channel::engine_size(class)?,
        };
        if size == 0
            || self.params == 0
            || self.rights != 0
            || self.flags != 0
            || (self.params_size != 0 && self.params_size != size)
        {
            return None;
        }
        self.params.checked_add(u64::from(size))?;
        Some((self.params, size as usize))
    }

    /// Decode the updated hObjectNew only after a successful RM allocation.
    pub(crate) fn allocated(&self, data: &[u8]) -> Option<u32> {
        let reply = Self::parse(data).ok()?;
        (self.status_offset == reply.status_offset
            && self.root == reply.root
            && self.parent == reply.parent
            && self.params == reply.params
            && (self.class == reply.class
                || (matches!(self.class, ROOT | ROOT_NON_PRIV) && reply.class == ROOT_CLIENT))
            && word(data, reply.status_offset) == 0
            && reply.object != 0)
            .then_some(reply.object)
    }
}

/// One physical DEVICE services all logical RM clients. The last pin
/// deactivates the limit even when RM_FREE or close bypasses explicit unset.
pub(crate) trait CudaLimit: Send + Sync {
    fn set(&self, active: bool) -> Result<(), u32>;
}

// R615 permits several DEVICE objects for the same physical GPU. Only
// subdevice 0 exists on a GA106, at most once under each DEVICE.
struct Device {
    handle: u32,
    subdevice: Option<u32>,
    compute_reservation: bool,
    p2p: Option<P2p>,
    display: Option<u32>,
    mode: u32,
    default_va: Arc<VaPolicy>,
    os_events: Table<OsEvent>,
    events: Table<EventBinding>,
    // SMSKED PTEs must retire while their COMPUTE children, ChIDs and
    // address spaces are still pinned, including on implicit close.
    smsked: Table<SmskedRecord>,
    // Drop child shares and their channel groups before the PDBs.
    groups: Table<FifoGroup>,
    direct_channels: Table<Channel>,
    mappers: Table<MemoryMapper>,
    surfaces: Table<SemaphoreSurface>,
    dma: Table<DmaRecord>,
    // Drop mapped overlays before the underlying sparse entries, even on
    // implicit close. Both must finish before dropping the VA space.
    sparse: Table<SparseRecord>,
    reservations: Table<Reservation>,
    spaces: Table<VaBinding>,
    notifiers: Table<Notifier>,
    heap: Table<HeapBinding>,
    memory: Table<MemoryBinding>,
    ranges: Table<VirtualRange>,
    apertures: Table<Aperture>,
    physical: Table<GpuBinding>,
    rusd: Table<u32>,
    cuda_limit: Option<(u32, Arc<dyn CudaLimit>)>,
    cuda_boost: Option<Arc<dyn CudaLimit>>,
}

// cl503c.h, third_party_p2p.c. Each Subdevice has at most one such
// object. Registration creates a dependency on the VA handle which
// outlives UNREGISTER. Freeing the VA destroys the dependent object.
struct P2p {
    handle: u32,
    spaces: Table<P2pSpace>,
    vidmem: Table<P2pVidmem>,
}

struct P2pSpace {
    handle: u32,
    token: Option<u32>,
}

// ctrl503c.h defines one address namespace per object, shared by its VA
// tokens. CUDA can register a range before mapping the backing through UVM.
// The heap owns the backing and removes this record before reusing a handle.
struct P2pVidmem {
    memory: u32,
    start: u64,
    end: u64,
    _offset: u64,
}

impl P2p {
    fn register_vidmem(&mut self, heap: &[HeapBinding], params: &[u8]) -> Result<(), Status> {
        let memory = word(params, 0);
        let allocation = heap.iter().find(|h| h.handle == memory)
            .ok_or(Status::InvalidObjectHandle)?;
        if allocation.backing.class() != LOCAL_USER {
            return Err(Status::NotSupported);
        }
        let start = address(params, 8);
        let size = address(params, 16);
        let offset = address(params, 24);
        let end = start.checked_add(size).ok_or(Status::InvalidArgument)?;
        if size == 0 || (start | size | offset) & 0xffff != 0
            || offset.checked_add(size).is_none_or(|n| n > allocation.backing.size())
        {
            return Err(Status::InvalidArgument);
        }
        if self.vidmem.iter().any(|r| r.memory == memory || (start < r.end && r.start < end)) {
            return Err(Status::DuplicateName);
        }
        append(&mut self.vidmem, P2pVidmem { memory, start, end, _offset: offset })
    }

    fn unregister_vidmem(&mut self, memory: u32) -> Status {
        let Some(i) = self.vidmem.iter().position(|r| r.memory == memory) else {
            return Status::ObjectNotFound;
        };
        let _ = self.vidmem.remove(i);
        Status::Ok
    }
}

/// A successful driver allocation owns a real, immutable GSP object.
/// The driver chooses its own handle under the physical parent and releases
/// it on Drop, including on rollback. Drop must not re-enter the registry.
pub(crate) trait GpuObject: core::any::Any + Send + Sync {
    fn class(&self) -> u32;
    fn handle(&self) -> u32;
}

struct GpuBinding {
    handle: u32,
    object: Arc<dyn GpuObject>,
}

struct Watch {
    index: u32,
    subscription: Arc<dyn rm_event::Subscription>,
}

struct BoundSurface {
    watches: [Option<Watch>; rm_event::MAX_INDICES],
    handle: u32,
}

#[derive(Clone)]
struct SemaphoreSurface {
    handle: u32,
    memory: Arc<dyn MemoryObject>,
    // R615 duplicates both handles even though GA106 uses 64-bit values
    // and does not consult the optional max-submitted tracking surface.
    _max_submitted: Option<Arc<dyn MemoryObject>>,
}

// R615 memmapperConstruct duplicates the semaphore surface internally,
// but takes a dependency on the notification memory. Cloning the actual
// pins keeps the original surface identity even if its user name is reused.
struct MemoryMapper {
    handle: u32,
    notification: Notifier,
    _surface: SemaphoreSurface,
    // Reserve room for maxQueueSize aligned NV00FE_CTRL_OPERATIONs.
    // Allocation does not arm a wait or execute a submit.
    _queue: Table<[u64; 7]>,
    _capacity: usize,
}

/// Arguments for the physical allocator, with no user handles or pointers.
/// Space requires an isolated, installed PDB before returning the lease.
/// Group uses the physical DEVICE, Share names that group's GSP object.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum FifoRequest {
    Space {
        id: u64,
        base: u64,
        size: u64,
        big_page: u32,
        faulting: bool,
    },
    Group {
        space: u32,
        engine: u32,
    },
    Share {
        group: u32,
        space: u32,
        flags: u32,
        subctx: u32,
    },
}

impl FifoRequest {
    pub(crate) fn class(self) -> u32 {
        match self {
            Self::Space { .. } => VA_SPACE,
            Self::Group { .. } => CHANNEL_GROUP,
            Self::Share { .. } => CONTEXT_SHARE,
        }
    }

    fn create(
        self,
        alloc: &mut impl FnMut(Self) -> Result<Arc<dyn GpuObject>, u32>,
    ) -> Result<Arc<dyn GpuObject>, u32> {
        let valid = |obj: &dyn GpuObject| {
            let name = obj.handle();
            obj.class() == self.class()
                && name >> 24 == 0xd1
                && match self {
                    Self::Space { .. } => true,
                    Self::Group { space, .. } => name != space,
                    Self::Share { group, space, .. } => name != group && name != space,
                }
        };
        match alloc(self) {
            Ok(obj) if valid(&*obj) => Ok(obj),
            Ok(_) | Err(0) => Err(Status::InvalidState as u32),
            Err(status) => Err(status),
        }
    }
}

struct FifoGroup {
    // Release children before their parent, including on client close.
    shares: Table<ContextShare>,
    // R615 legacy COPY TSGs use one firmware-created SYNC share. Its
    // channels inherit the group's PDB, with no guest CTXSHARE handle.
    legacy: Table<Channel>,
    binding: GpuBinding,
    space: u32,
    engine: u32,
}

struct ContextShare {
    channels: Table<Channel>,
    binding: GpuBinding,
    space: u32,
    subctx: u32,
}

struct Channel {
    // Drop children and subscriptions before stopping the channel, before its pins
    // and before the enclosing share, group and DMA mappings.
    children: Table<EngineBinding>,
    surfaces: Table<BoundSurface>,
    binding: GpuBinding,
    engine: u32,
    // The device channel can name an alias distinct from its FIFO's.
    space: u32,
    fifo: Reservation,
    _pin: Arc<ChannelPin>,
    _userd: Arc<dyn MemoryObject>,
    _notifier: Notifier,
}

struct EngineBinding {
    events: Table<EventBinding>,
    // DEVICE children tied to this compute object. Retire them first on
    // implicit engine, channel, TSG or client teardown.
    exceptions: Table<GpuBinding>,
    binding: GpuBinding,
    child: rm_fifo::Child,
}

struct OsEvent {
    file: usize,
    fd: u32,
    endpoint: rm_event::Endpoint,
}

struct EventBinding {
    handle: u32,
    nonstall: Option<rm_event::Signal>,
    _subscription: Arc<dyn rm_event::Subscription>,
}

impl Drop for EventBinding {
    fn drop(&mut self) {
        if let Some(signal) = &self.nonstall {
            signal.set_action(0);
        }
    }
}

/// A None source denotes the owned physical subdevice. An engine event
/// carries a pin on the exact DISP_SW or AMPERE_COMPUTE_B child. The backend
/// must fail unsupported indices and stop delivery on subscription drop.
pub(crate) struct EventRequest {
    pub(crate) source: Option<Arc<dyn GpuObject>>,
    pub(crate) index: u32,
    pub(crate) nonstall: bool,
    pub(crate) signal: rm_event::Signal,
}

/// Retain this request until physical FREE succeeds. In particular, if
/// retirement is uncertain, quarantine the parent along with its child.
pub(crate) struct EngineRequest {
    pub(crate) channel: Arc<dyn GpuObject>,
    pub(crate) class: u32,
    pub(crate) engine: u32,
    // Display head for DISP_SW, prohibitMultipleInstances for C7FA.
    pub(crate) index: u32,
}

pub(crate) struct ChannelRequest {
    pub(crate) args: rm_channel::Request,
    // A delayed physical retirement can own the last references.
    // Preserve child-before-parent release even after registry teardown.
    // Both absent for direct DEVICE copy and OFA channels. The backend owns
    // any internal TSG and context share it needs for such a channel.
    // A group without a share uses R615's legacy SYNC context for COPY.
    pub(crate) share: Option<Arc<dyn GpuObject>>,
    pub(crate) group: Option<Arc<dyn GpuObject>>,
    pub(crate) space: Arc<dyn GpuObject>,
    pub(crate) subctx: u32,
    pub(crate) notifier: Notifier,
    pub(crate) userd: Arc<dyn MemoryObject>,
    pub(crate) fifo: Arc<dyn MemoryObject>,
    pub(crate) fifo_offset: u64,
    // The backend retains this request for the entire hardware lifetime,
    // including quarantine after an unacknowledged FREE.
    _pin: Arc<ChannelPin>,
}

struct ChannelPin(Arc<AtomicI32>);

/// Keep the physical C56F (including RAMIN, parent TSG and PDB) and
/// the original GPFIFO mapping until UVM has stopped this instance.
pub(crate) struct UvmChannel {
    pub(crate) object: Arc<dyn GpuObject>,
    _pin: Arc<ChannelPin>,
}

/// Keep the translation and its backing live until the physical GR context
/// retires. Do not retain the channel here: it owns its group in turn.
#[must_use]
pub(crate) struct ZcullPin {
    _memory: Arc<dyn MemoryObject>,
    _pin: Arc<ChannelPin>,
}

impl Drop for ChannelPin {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Release);
    }
}

impl FifoGroup {
    fn channels(&self) -> impl Iterator<Item = &Channel> {
        self.shares.iter().flat_map(|s| s.channels.iter()).chain(self.legacy.iter())
    }

    // GA106 GR_INFO index 0x2c reports 64 VEIDs. R615 kctxshareInitCommon
    // reserves VEID 0 for SYNC and scans downwards for ASYNC.
    fn subctx(&self, flags: u32, requested: u32) -> Result<u32, u32> {
        let used = self
            .shares
            .iter()
            .fold(0u64, |mask, s| mask | (1 << s.subctx));
        let id = match flags {
            0 => 0,
            1 if used != u64::MAX => 63 - used.leading_ones(),
            1 => return Err(Status::InsufficientResources as u32),
            2 if requested < 64 => requested,
            3 => return Err(Status::NotSupported as u32), // requires lower-VEID capability
            _ => return Err(Status::InvalidArgument as u32),
        };
        if used & (1 << id) != 0 {
            return Err(Status::InsufficientResources as u32);
        }
        Ok(id)
    }
}

// Only usable while the caller holds the registry lock. Lifetime cannot
// outlive the parent chain or be confused with a reused user handle.
#[cfg_attr(not(test), allow(dead_code))] // consumed by the C56F allocator
pub(crate) struct FifoContext<'a> {
    pub(crate) group: &'a dyn GpuObject,
    pub(crate) share: &'a dyn GpuObject,
    pub(crate) space: &'a dyn GpuObject,
    pub(crate) space_id: u64,
    pub(crate) engine: u32,
    pub(crate) subctx: u32,
}

fn release_space(groups: &mut Table<FifoGroup>, direct: &mut Table<Channel>, handle: u32) {
    direct.retain(|c| c.space != handle && c.fifo.space != handle);
    groups.retain(|g| g.space != handle);
    for group in groups.iter_mut() {
        group.shares.retain(|s| s.space != handle);
        for share in group.shares.iter_mut() {
            share.channels.retain(|c| c.fifo.space != handle);
        }
    }
}

// NVOS02 ALLOC_NONE creates a descriptor, never ownership of the entire
// framebuffer or an unrestricted right to read/write device registers.
struct Aperture {
    handle: u32,
    kind: ApertureKind,
}

enum ApertureKind {
    Registers { bytes: u64 },
    Framebuffer { bytes: u64 },
    Usermode { instance: u64, class: u32 },
}

impl ApertureKind {
    fn class(&self) -> u32 {
        match self {
            Self::Registers { .. } => LOCAL_PRIVILEGED,
            Self::Framebuffer { .. } => LOCAL_USER,
            Self::Usermode { class, .. } => *class,
        }
    }
}

/// A pending MAP must revalidate this complete value at consumption under
/// the same registry lock. A reused numeric object name is a new instance.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Usermode {
    pub(crate) offset: u64,
    pub(crate) size: u64,
    instance: u64,
}

// NV01_MEMORY_VIRTUAL is a bounded handle, not a physical allocation.
// Keep the original hVASpace dependency so FREE cannot retarget an old
// range to a new address space with the same numeric handle.
struct VirtualRange {
    handle: u32,
    space: u32,
    offset: u64,
    limit: u64,
}

// NV50_MEMORY_VIRTUAL reserves VA. In contrast, the legacy 0x70 object
// describes addressing limits and does not remove any space from the heap.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Reservation {
    handle: u32,
    instance: u64,
    page_kind: u8,
    pub(crate) space: u32,
    pub(crate) space_id: u64,
    pub(crate) offset: u64,
    pub(crate) size: u64,
}

/// NVOS32 SPARSE, using the same physical PDB as all of the VA aliases.
pub(crate) struct SparseRequest {
    pub(crate) space: Arc<dyn GpuObject>,
    pub(crate) va: u64,
    pub(crate) size: u64,
    pub(crate) page_size: u32,
}

/// A checked hardware sparse range. NVOS47 can target a hole before the
/// first NVOS46. A hole must remain sparse. Release removes the range
/// after all overlays have been unmapped, including their TLB flushes.
pub(crate) trait Sparse: Send + Sync {
    fn unmap(&self, va: u64, size: u64) -> Result<(), u32>;
    fn release(&self) -> Result<(), u32>;
}

struct SparseRecord {
    reservation: Reservation,
    page_size: u32,
    space: Arc<VaSpace>,
    mapping: Option<Arc<dyn Sparse>>,
}

impl SparseRecord {
    fn release(&mut self) -> Result<(), u32> {
        if let Some(mapping) = &self.mapping {
            if self.space.poisoned.load(Relaxed) {
                return Err(Status::InvalidState as u32);
            }
            mapping.release().map_err(nonzero_status)?;
            self.mapping = None;
        }
        Ok(())
    }
}

fn nonzero_status(s: u32) -> u32 {
    if s == 0 {
        Status::InvalidState as u32
    } else {
        s
    }
}

impl Drop for SparseRecord {
    fn drop(&mut self) {
        if self.release().is_err() {
            self.space.poisoned.store(true, Relaxed);
            core::mem::forget(self.mapping.take());
        }
    }
}

/// A real, zero-initialized, pinned physical allocation. The driver owns
/// the concrete type used by MAP and DMA. Its size and class are immutable.
pub(crate) trait MemoryObject: core::any::Any + Send + Sync {
    fn class(&self) -> u32;
    fn size(&self) -> u64;
    /// Only a pinned, physically aligned VRAM allocation can opt in.
    fn big_vram(&self) -> bool {
        false
    }
    /// Only a pinned, 2 MiB-aligned uncompressed VRAM allocation can opt in.
    fn huge_vram(&self) -> bool {
        false
    }
}

// Resolve DEFAULT once, at insertion. Teardown must walk the same leaf
// size even if the original handles have since been removed or reused.
fn default_page(space: &VaSpace, memory: &dyn MemoryObject, va: u64, offset: u64, size: u64) -> u32 {
    if space.big_page == 65536 && (va | offset | size) & 65535 == 0 && memory.big_vram() {
        65536
    } else {
        0
    }
}

/// NVOS39 kernel-mapped write-only notification window. A channel can
/// borrow only this part of the pinned, CPU-accessible system object.
#[derive(Clone)]
pub(crate) struct Notifier {
    pub(crate) handle: u32,
    pub(crate) backing: Arc<dyn MemoryObject>,
    pub(crate) offset: u64,
    pub(crate) size: u64,
}

struct HeapBinding {
    handle: u32,
    backing: Arc<dyn MemoryObject>,
}

/// Only driver-owned, pinned objects reach the mapper. The physical
/// backend must reject unsupported attributes, finish its TLB flush
/// before returning and roll back or quarantine its PDB on a failed map.
#[derive(Clone)]
pub(crate) struct DmaBinding {
    pub(crate) space: Arc<dyn GpuObject>,
    pub(crate) space_id: u64,
    pub(crate) memory: Arc<dyn MemoryObject>,
    pub(crate) va: u64,
    pub(crate) offset: u64,
    pub(crate) size: u64,
    pub(crate) page_size: u32,
    pub(crate) sparse: bool,
    pub(crate) snoop: bool,
    pub(crate) kernel_mapping: bool,
    // NVOS46 PAGE_KIND_VIRTUAL chooses the reservation even for kind 0.
    // Keep that choice across physical aliases, unmap and teardown.
    pub(crate) virtual_kind: Option<u8>,
}

/// Called with the registry locked for explicit unmap or during teardown.
/// Success means no live translation, including in the TLB, remains.
/// Failure leaves both pins held and must be safe to retry.
pub(crate) trait DmaMapping: Send + Sync {
    fn unmap(&self) -> Result<(), u32>;
}

/// One special, GPU-only message page. No CPU-visible memory object or
/// BAR offset exists for this kind. The physical channel owns its ChID.
#[derive(Clone)]
pub(crate) struct SmskedBinding {
    pub(crate) space: Arc<dyn GpuObject>,
    pub(crate) channel: Arc<dyn GpuObject>,
    pub(crate) compute: Arc<dyn GpuObject>,
    pub(crate) va: u64,
}

struct SmskedRecord {
    reservation: Reservation,
    range: u32,
    // FREE of any of these can retire this channel or its virtual range.
    compute: u32,
    channel: u32,
    share: u32,
    group: u32,
    spaces: [u32; 4],
    va_space: Arc<VaSpace>,
    mapping: Option<Arc<dyn DmaMapping>>,
}

impl SmskedRecord {
    fn detach(&mut self) -> Result<(), u32> {
        if let Some(mapping) = &self.mapping {
            mapping.unmap().map_err(nonzero_status)?;
            self.mapping = None;
        }
        Ok(())
    }
}

impl Drop for SmskedRecord {
    fn drop(&mut self) {
        if self.detach().is_err() {
            self.va_space.poisoned.store(true, Relaxed);
            // The mapping owns the physical engine, channel and PDB.
            core::mem::forget(self.mapping.take());
        }
    }
}

pub(crate) struct DmaRecord {
    // A legacy 0x70 object owns the bounds, not a reservation. Each
    // successful NVOS46 owns a separate anonymous region in those bounds.
    range: Option<u32>,
    reservation: Reservation,
    memory: u32,
    va_space: Arc<VaSpace>,
    binding: DmaBinding,
    mapping: Option<Arc<dyn DmaMapping>>,
    channel_users: Option<Arc<AtomicI32>>,
}

impl DmaRecord {
    pub(crate) fn external(va_space: Arc<VaSpace>, memory: u32, binding: DmaBinding,
        mapping: Arc<dyn DmaMapping>) -> Self {
        Self {
            range: None,
            reservation: Reservation {
                handle: 0, instance: 0, space: 0, space_id: binding.space_id,
                offset: binding.va, size: binding.size, page_kind: 0,
            },
            memory, va_space, binding, mapping: Some(mapping), channel_users: None,
        }
    }

    pub(crate) fn bounds(&self) -> (u64, u64) {
        (self.binding.va, self.binding.size)
    }

    // Both the allocation identity and the actual PDB must match. A guest
    // handle may be an alias, and a VA alone is never a capability.
    fn covers(&self, id: u64, pdb: &Arc<dyn GpuObject>, va: u64, end: u64) -> bool {
        self.mapping.is_some()
            && self.binding.space_id == id
            && Arc::ptr_eq(&self.binding.space, pdb)
            && self.binding.va <= va
            && end <= self.binding.va + self.binding.size
    }

    pub(crate) fn in_use(&self) -> bool {
        self.channel_users
            .as_ref()
            .is_some_and(|n| n.load(Acquire) != 0)
    }

    fn pin_channel(&mut self) -> Result<Arc<ChannelPin>, u32> {
        let exhausted = Status::InsufficientResources as u32;
        if self.channel_users.is_none() {
            #[cfg(test)]
            let users = Arc::new(AtomicI32::new(0));
            #[cfg(not(test))]
            let users = Arc::new(AtomicI32::new(0), GFP_KERNEL_ACCOUNT).map_err(|_| exhausted)?;
            self.channel_users = Some(users);
        }
        let count = self.channel_users.as_ref().ok_or(exhausted)?;
        // All increments are serialized by the client registry lock.
        if count.load(Relaxed) == i32::MAX {
            return Err(exhausted);
        }
        count.fetch_add(1, Relaxed);
        let pin = ChannelPin(count.clone());
        #[cfg(test)]
        return Ok(Arc::new(pin));
        #[cfg(not(test))]
        Arc::new(pin, GFP_KERNEL_ACCOUNT).map_err(|_| exhausted)
    }

    pub(crate) fn detach(&mut self) -> Result<(), u32> {
        if self.in_use() {
            return Err(Status::InvalidState as u32);
        }
        if let Some(mapping) = &self.mapping {
            mapping.unmap().map_err(|status| {
                if status == 0 {
                    Status::InvalidState as u32
                } else {
                    status
                }
            })?;
            self.mapping = None;
        }
        Ok(())
    }
}

impl Drop for DmaRecord {
    fn drop(&mut self) {
        if self.detach().is_err() {
            // Last close cannot return a failure. Do not let a surviving
            // alias reuse VA or release memory while PTEs may be live.
            self.va_space.poisoned.store(true, Relaxed);
            core::mem::forget(self.binding.clone());
            core::mem::forget(self.mapping.take());
        }
    }
}

impl Device {
    fn remove_smsked(&mut self, index: usize) -> Result<(), u32> {
        self.smsked[index].detach()?;
        let reservation = self.smsked[index].reservation;
        let _ = self.smsked.remove(index);
        self.reservations.retain(|v| *v != reservation);
        Ok(())
    }

    fn release_smsked(&mut self, handle: u32) -> Result<(), u32> {
        for i in (0..self.smsked.len()).rev() {
            let m = &self.smsked[i];
            if [m.range, m.compute, m.channel, m.share, m.group].contains(&handle)
                || m.spaces.contains(&handle)
                || (self.subdevice == Some(handle)
                    && self
                        .spaces
                        .iter()
                        .any(|b| b.parent == handle && m.spaces.contains(&b.handle)))
            {
                self.remove_smsked(i)?;
            }
        }
        Ok(())
    }

    fn gr_target(&self, handle: u32) -> Result<(&Channel, &VaBinding), u32> {
        let channel = self
            .channels()
            .find(|c| c.binding.handle == handle)
            .ok_or(Status::InvalidObjectHandle as u32)?;
        if channel.engine != 1 {
            return Err(Status::NotSupported as u32);
        }
        let space = self
            .spaces
            .iter()
            .find(|s| s.handle == channel.space)
            .ok_or(Status::InvalidState as u32)?;
        if space.space.poisoned.load(Relaxed) || space.space.id != channel.fifo.space_id {
            return Err(Status::InvalidState as u32);
        }
        Ok((channel, space))
    }

    fn channels(&self) -> impl Iterator<Item = &Channel> {
        self.groups
            .iter()
            .flat_map(FifoGroup::channels)
            .chain(self.direct_channels.iter())
    }

    fn channel_lists_mut(&mut self) -> impl Iterator<Item = &mut Table<Channel>> {
        self.groups
            .iter_mut()
            .flat_map(|g| g.shares.iter_mut().map(|s| &mut s.channels)
                .chain(core::iter::once(&mut g.legacy)))
            .chain(core::iter::once(&mut self.direct_channels))
    }

    fn channels_mut(&mut self) -> impl Iterator<Item = &mut Channel> {
        self.channel_lists_mut().flat_map(|list| list.iter_mut())
    }

    fn detach_dma(&mut self, handle: u32) -> Result<(), u32> {
        if self.dma.iter().any(|m| {
            (m.range == Some(handle) || m.memory == handle || m.reservation.handle == handle || m.reservation.space == handle)
                && m.in_use()
        }) {
            return Err(Status::InvalidState as u32);
        }
        for index in (0..self.dma.len()).rev() {
            let m = &mut self.dma[index];
            if m.range == Some(handle) || m.memory == handle || m.reservation.handle == handle || m.reservation.space == handle
            {
                m.detach()?;
                if m.range.is_some() {
                    self.reservations.retain(|v| *v != m.reservation);
                }
                let _ = self.dma.remove(index);
            }
        }
        for index in (0..self.sparse.len()).rev() {
            let r = self.sparse[index].reservation;
            if handle == r.handle || handle == r.space {
                self.sparse[index].release()?;
                let _ = self.sparse.remove(index);
                // A later failure while releasing the space must not leave
                // this successfully cleared range registered as usable.
                if handle == r.space {
                    self.reservations.retain(|entry| *entry != r);
                }
            }
        }
        Ok(())
    }
}

struct MemoryBinding {
    handle: u32,
    backing: Arc<SystemMemory>,
    token: Option<u64>,
}

// A device object and any live exports hold independent references.
// The final reference releases the owned page through Page::drop.
pub(crate) struct SystemMemory {
    #[cfg(not(test))]
    pub(crate) page: Page,
    #[cfg(test)]
    pub(crate) page: [u8; 4096],
}

impl SystemMemory {
    fn new() -> Result<Arc<Self>, Status> {
        #[cfg(not(test))]
        {
            if kernel::page::PAGE_SIZE != 4096 {
                return Err(Status::NotSupported);
            }
            let page = Page::alloc_page(GFP_KERNEL_ACCOUNT | __GFP_ZERO)
                .map_err(|_| Status::InsufficientResources)?;
            Arc::new(Self { page }, GFP_KERNEL_ACCOUNT).map_err(|_| Status::InsufficientResources)
        }
        #[cfg(test)]
        Ok(Arc::new(Self { page: [0; 4096] }))
    }
}

// Each NVOS55 alias retains the same underlying space independently of the
// source client and source handle. The first FIFO user binds the PDB,
// which is shared by all aliases of the same stable space ID.
struct VaBinding {
    parent: u32,
    handle: u32,
    space: Arc<VaSpace>,
    gpu: Option<Arc<dyn GpuObject>>,
}

pub(crate) struct VaSpace {
    id: u64,
    // All accesses are serialized by the registry, including final drop.
    poisoned: AtomicBool,
    base: u64,
    size: u64,
    big_page: u32,
    uvm: bool,
}

impl VaSpace {
    // NV_VASPACE_ALLOCATION_PARAMETERS, x86-64. R615 vaspace_api.c returns
    // the usable length (inclusive limit + 1 minus the actual base).
    fn new(id: u64, params: &[u8]) -> Result<Arc<Self>, Status> {
        if params.len() != 56 {
            return Err(Status::InvalidParamStruct);
        }
        let index = word(params, 0);
        let flags = word(params, 4);
        let requested_size = address(params, 8);
        let requested_base = address(params, 40);
        let big = word(params, 32);
        const EXTERNAL: u32 = 8;
        const ATS: u32 = 0x10;
        const FAULTING: u32 = 0x40;
        const ALLOW_ZERO: u32 = 0x100;
        const PAGE_TABLE_HINTS: u32 = 1 | 2 | 0x800;
        const FIXED_OFFSET: u32 = 0x1000;
        const LIMIT: u64 = 1 << 49;
        if index == 1 || (flags & (ATS | FAULTING) != 0 && flags & EXTERNAL == 0) {
            // BAR1 is privileged. Fault-capable/ATS spaces require UVM.
            return Err(Status::InvalidArgument);
        }
        if index != 0 {
            return Err(if matches!(index, 3 | 4) {
                Status::NotSupported
            } else {
                Status::InvalidState
            });
        }
        // A UVM-owned VA is a namespace reservation at this point.
        // REGISTER_GPU_VASPACE must later pin exactly this object. No
        // imported PDB, ATS, shared management, FLA, PASID or skip-scrub.
        // Only explicit mappings are resident. HMM remains unavailable.
        let uvm = flags == (EXTERNAL | FAULTING);
        if (!uvm && flags & !(PAGE_TABLE_HINTS | ALLOW_ZERO | FIXED_OFFSET) != 0)
            || address(params, 16) != 0
            || address(params, 24) != 0
            || word(params, 48) != 0
        {
            return Err(Status::NotSupported);
        }
        let big_page = match big {
            0 | 65536 => 65536,
            131072 => 131072,
            _ => return Err(Status::InvalidArgument),
        };
        let end = if requested_size == 0 {
            LIMIT
        } else {
            requested_base
                .checked_add(requested_size)
                .ok_or(Status::InvalidArgument)?
        };
        let base = if requested_base == 0 && flags & ALLOW_ZERO == 0 {
            1 << 20 // gvaspaceGetReservedVaspaceBase
        } else {
            requested_base
        };
        let alignment = if uvm { 4096 } else { u64::from(big_page) };
        if base >= end || end > LIMIT || base % alignment != 0 || end % 4096 != 0 {
            return Err(Status::InvalidArgument);
        }
        let space = Self {
            id,
            poisoned: AtomicBool::new(false),
            base,
            size: end - base,
            big_page,
            uvm,
        };
        #[cfg(not(test))]
        let space =
            Arc::new(space, GFP_KERNEL_ACCOUNT).map_err(|_| Status::InsufficientResources)?;
        #[cfg(test)]
        let space = Arc::new(space);
        Ok(space)
    }
}

// A concrete default VA policy has no back-reference to the sharing
// client. Releasing a source object or reusing its handle cannot rebind it.
struct VaPolicy {
    flags: u32,
    size: u64,
    start: u64,
    limit: u64,
}

impl VaPolicy {
    const SIZE: u32 = 8;
    const GPU_END: u64 = 1 << 49;

    fn end(&self) -> u64 {
        if self.flags & Self::SIZE != 0 {
            self.size
        } else {
            Self::GPU_END
        }
    }

    fn parse(params: &[u8]) -> Result<Self, Status> {
        if word(params, 0) != 0 {
            return Err(Status::InvalidClass);
        }
        // No target-device or vGPU operation is supported.
        if word(params, 8) != 0 || word(params, 12) != 0 {
            return Err(Status::NotSupported);
        }
        let policy = Self {
            flags: word(params, 16),
            size: address(params, 24),
            start: address(params, 32),
            limit: address(params, 40),
        };
        const BIG_PAGE_SIZES: u32 = 0x600;
        const RESTRICT_LIMITS: u32 = 0x800;
        if policy.flags & BIG_PAGE_SIZES == BIG_PAGE_SIZES
            || policy.end() == 0
            || policy.end() > Self::GPU_END
            || (policy.flags & RESTRICT_LIMITS != 0
                && (policy.limit == 0 || policy.limit < policy.start))
        {
            return Err(Status::InvalidArgument);
        }
        // Local page-table options from NV_DEVICE_ALLOCATION_FLAGS_*.
        // Exclude IS_TARGET, HOST_VGPU_DEVICE, PLUGIN_CONTEXT and reserved bits.
        if policy.flags & !0x9f1f != 0 {
            return Err(Status::NotSupported);
        }
        Ok(policy)
    }
}

// The key is supplied by the kernel, never derived from a numeric fd or a
// user pointer. Dropping this client also drops all of its descendants.
struct Client {
    owner: usize,
    pid_rights: Option<u32>,
    handle: u32,
    devices: Table<Device>,
    next_object: u32,
}

impl Client {
    fn class(&self, object: u32) -> Option<u32> {
        if object == 0 {
            return None;
        }
        if object == self.handle {
            return Some(ROOT_CLIENT);
        }
        self.devices.iter().find_map(|device| {
            if device.handle == object {
                Some(DEVICE)
            } else if device.subdevice == Some(object) {
                Some(SUBDEVICE)
            } else if device.p2p.as_ref().is_some_and(|p| p.handle == object) {
                Some(THIRD_PARTY_P2P)
            } else if device.events.iter().any(|e| e.handle == object)
                || device
                    .channels()
                    .flat_map(|c| c.children.iter())
                    .any(|b| b.events.iter().any(|e| e.handle == object))
            {
                Some(rm_event::EVENT_OS)
            } else if device.display == Some(object) {
                Some(DISPLAY)
            } else if device.surfaces.iter().any(|s| s.handle == object) {
                Some(SEMAPHORE_SURFACE)
            } else if device.mappers.iter().any(|m| m.handle == object) {
                Some(MEMORY_MAPPER)
            } else if device.channels().any(|c| c.binding.handle == object) {
                Some(CHANNEL)
            } else if device.channels().flat_map(|c| c.children.iter())
                .any(|e| e.exceptions.iter().any(|b| b.handle == object))
            {
                Some(GT200_DEBUGGER)
            } else if let Some(engine) = device
                .channels()
                .flat_map(|c| c.children.iter())
                .find(|e| e.binding.handle == object)
            {
                Some(engine.child.class)
            } else if object != 0 && device.spaces.iter().any(|b| b.handle == object) {
                Some(VA_SPACE)
            } else if device.ranges.iter().any(|r| r.handle == object) {
                Some(MEMORY_VIRTUAL)
            } else if device.reservations.iter().any(|r| r.handle == object) {
                Some(NV50_MEMORY_VIRTUAL)
            } else if device.notifiers.iter().any(|b| b.handle == object) {
                Some(2)
            } else if let Some(b) = device.heap.iter().find(|b| b.handle == object) {
                Some(b.backing.class())
            } else if device.memory.iter().any(|m| m.handle == object) {
                Some(SYSTEM_MEMORY)
            } else if device.rusd.contains(&object) {
                Some(RUSD)
            } else if device.groups.iter().any(|g| g.binding.handle == object) {
                Some(CHANNEL_GROUP)
            } else if device
                .groups
                .iter()
                .any(|g| g.shares.iter().any(|s| s.binding.handle == object))
            {
                Some(CONTEXT_SHARE)
            } else if let Some(binding) = device.physical.iter().find(|b| b.handle == object) {
                Some(binding.object.class())
            } else {
                device
                    .apertures
                    .iter()
                    .find(|a| a.handle == object)
                    .map(|a| a.kind.class())
            }
        })
    }

    fn va_binding(&self, handle: u32) -> Option<&VaBinding> {
        self.devices
            .iter()
            .flat_map(|d| d.spaces.iter())
            .find(|b| b.handle == handle)
    }

    fn space(&self, handle: u32) -> Option<&Arc<VaSpace>> {
        self.va_binding(handle).map(|b| &b.space)
    }

    fn space_parent(&self, parent: u32) -> Result<usize, Status> {
        let Some(i) = self
            .devices
            .iter()
            .position(|d| d.handle == parent || d.subdevice == Some(parent))
        else {
            return Err(if self.class(parent).is_some() {
                Status::InvalidObjectParent
            } else {
                Status::ObjectNotFound
            });
        };
        if self.devices[i].mode == 1 {
            return Err(Status::InvalidState);
        }
        Ok(i)
    }

    fn bind_space(
        &mut self,
        parent: u32,
        requested: u32,
        space: Arc<VaSpace>,
        gpu: Option<Arc<dyn GpuObject>>,
    ) -> Result<u32, Status> {
        let device = self.space_parent(parent)?;
        let handle = self.object_handle(requested)?;
        append(
            &mut self.devices[device].spaces,
            VaBinding {
                parent,
                handle,
                space,
                gpu,
            },
        )?;
        Ok(handle)
    }

    fn object_handle(&mut self, requested: u32) -> Result<u32, Status> {
        if requested != 0 {
            if requested == self.handle || (FW_BASE..FW_BASE + OBJECT_COUNT).contains(&requested) {
                return Err(Status::InvalidObjectHandle);
            }
            if self.class(requested).is_some() {
                return Err(Status::DuplicateName);
            }
            return Ok(requested);
        }
        for _ in 0..OBJECT_COUNT {
            let handle = OBJECT_BASE + self.next_object;
            self.next_object = (self.next_object + 1) % OBJECT_COUNT;
            if self.class(handle).is_none() {
                return Ok(handle);
            }
        }
        Err(Status::InsufficientResources)
    }

    fn subdevice_index(&self, parent: u32) -> Result<usize, Status> {
        self.devices
            .iter()
            .position(|d| d.subdevice == Some(parent))
            .ok_or_else(|| {
                if self.class(parent).is_some() {
                    Status::InvalidObjectParent
                } else {
                    Status::ObjectNotFound
                }
            })
    }

    // Both classes are multi-instance children of a single Subdevice.
    // R615 ZbcApi takes no parameters. NV2081_BINAPI also has a 4-byte
    // optional reserved field. Accept the zero value and the null form. Never
    // forward a user-selected client, parent, handle or payload into RM.
    fn allocate_gpu(
        &mut self,
        request: &Allocation,
        params: &[u8],
        alloc: impl FnOnce(u32) -> Result<Arc<dyn GpuObject>, u32>,
    ) -> Result<u32, u32> {
        if !matches!(request.class, ZBC | BINAPI) || request.flags != 0 || request.rights != 0 {
            return Err(Status::NotSupported as u32);
        }
        let reserved = request.class == BINAPI && request.input().is_some() && params == [0; 4];
        if !reserved && (request.params != 0 || request.params_size != 0 || !params.is_empty()) {
            return Err(Status::InvalidParamStruct as u32);
        }
        let i = self
            .subdevice_index(request.parent)
            .map_err(|status| status as u32)?;
        let handle = self
            .object_handle(request.object)
            .map_err(|status| status as u32)?;
        let bindings = &mut self.devices[i].physical;
        // Make room before issuing a potentially costly firmware allocation.
        #[cfg(not(test))]
        bindings
            .reserve(1, GFP_KERNEL_ACCOUNT)
            .map_err(|_| Status::InsufficientResources as u32)?;
        let object = match alloc(request.class) {
            Ok(object) if object.class() == request.class && object.handle() != 0 => object,
            Ok(_) | Err(0) => return Err(Status::InvalidState as u32),
            Err(status) => return Err(status),
        };
        append(bindings, GpuBinding { handle, object }).map_err(|status| status as u32)?;
        Ok(handle)
    }

    fn allocate(
        &mut self,
        request: &Allocation,
        params: &[u8],
        last_instance: &mut u64,
    ) -> Result<u32, Status> {
        if matches!(request.class, USERMODE_A | TURING_USERMODE_A) {
            // resource_list.h permits multiple parameterless UserModeApi
            // instances, each strictly below one live Subdevice.
            let i = self.subdevice_index(request.parent)?;
            let instance = last_instance
                .checked_add(1)
                .ok_or(Status::InsufficientResources)?;
            let handle = self.object_handle(request.object)?;
            append(
                &mut self.devices[i].apertures,
                Aperture {
                    handle,
                    kind: ApertureKind::Usermode { instance, class: request.class },
                },
            )?;
            *last_instance = instance;
            return Ok(handle);
        }
        if request.class == THIRD_PARTY_P2P {
            let i = self.subdevice_index(request.parent)?;
            // The proprietary and BAR1 types both allow local VA token
            // registration. GA106 cannot use the NVLink coherent type.
            if !params.is_empty() && !matches!(word(params, 0), 0 | 1) {
                return Err(Status::NotSupported);
            }
            if self.devices[i].p2p.is_some() {
                return Err(Status::DuplicateName);
            }
            let handle = self.object_handle(request.object)?;
            self.devices[i].p2p = Some(P2p {
                handle,
                spaces: Table::new(),
                vidmem: Table::new(),
            });
            return Ok(handle);
        }
        if request.class == MEMORY_VIRTUAL {
            if params.len() != 24 {
                return Err(Status::InvalidParamStruct);
            }
            let i = self
                .devices
                .iter()
                .position(|d| d.handle == request.parent)
                .ok_or(Status::InvalidObjectParent)?;
            let space = word(params, 16);
            let offset = address(params, 0);
            let mut limit = address(params, 8);
            // R615 virt_mem_range.c. The legacy dynamic object has a 40-bit
            // limit and does not permit DMA mappings. Explicit VA spaces must
            // be on this device. The default uses GA106's 49-bit GMMU limit.
            let end = match space {
                0 => self.devices[i].default_va.end(),
                u32::MAX => 1 << 40,
                _ => {
                    let va = self.devices[i]
                        .spaces
                        .iter()
                        .find(|b| b.handle == space)
                        .ok_or(Status::InvalidObjectHandle)?;
                    va.space.base + va.space.size
                }
            };
            if limit >= end {
                return Err(Status::InvalidLimit);
            }
            if limit == 0 {
                limit = end - 1;
            }
            if offset > limit {
                return Err(Status::InvalidOffset);
            }
            let handle = self.object_handle(request.object)?;
            append(
                &mut self.devices[i].ranges,
                VirtualRange {
                    handle,
                    space,
                    offset,
                    limit,
                },
            )?;
            return Ok(handle);
        }
        if request.class == VA_SPACE {
            let id = last_instance
                .checked_add(1)
                .ok_or(Status::InsufficientResources)?;
            let space = VaSpace::new(id, params)?;
            let handle = self.bind_space(request.parent, request.object, space, None)?;
            *last_instance = id;
            return Ok(handle);
        }
        if !matches!(request.class, SUBDEVICE | DISPLAY) {
            return Err(Status::NotSupported);
        }
        if self.class(request.parent).ok_or(Status::ObjectNotFound)? != DEVICE {
            return Err(Status::InvalidObjectParent);
        }
        if !params.is_empty() && word(params, 0) != 0 {
            return Err(Status::InvalidClass);
        }
        let handle = self.object_handle(request.object)?;
        let device = self
            .devices
            .iter_mut()
            .find(|d| d.handle == request.parent)
            .ok_or(Status::ObjectNotFound)?;
        // resource_list.h permits one DispCommon per Device with no
        // parameters. This host handle authorizes read-only dispatch only.
        let slot = if request.class == DISPLAY {
            &mut device.display
        } else {
            &mut device.subdevice
        };
        if slot.is_some() {
            return Err(Status::InsufficientResources);
        }
        *slot = Some(handle);
        Ok(handle)
    }

    // R615 rmapi_deprecated_allocmemory.c, reg_mem.c and phys_mem.c.
    // Restrict NVOS02 to descriptor-only requests on the actual device.
    fn alloc_aperture(&mut self, data: &[u8], bar0: u64, fb: u64) -> Result<u64, Status> {
        let parent = word(data, 4);
        let i = self
            .devices
            .iter()
            .position(|d| d.handle == parent)
            .ok_or_else(|| {
                if self.class(parent).is_some() {
                    Status::InvalidObjectParent
                } else {
                    Status::ObjectNotFound
                }
            })?;
        let kind = match word(data, 12) {
            LOCAL_PRIVILEGED => ApertureKind::Registers { bytes: bar0 },
            LOCAL_USER => ApertureKind::Framebuffer { bytes: fb },
            _ => return Err(Status::NotSupported),
        };
        if word(data, 16) != 0x10000 {
            return Err(Status::InvalidFlags);
        }
        // No pMemory mapping, no mapping fd. The input limit is ignored.
        if address(data, 24) != 0 || word(data, 48) != u32::MAX {
            return Err(Status::InvalidArgument);
        }
        let limit = match kind {
            // The legacy ABI mandates this sentinel, not BAR0 length - 1.
            ApertureKind::Registers { bytes }
                if bytes != 0 && bytes <= 1 << 32 && bytes % 4096 == 0 =>
            {
                u64::from(u32::MAX)
            }
            ApertureKind::Framebuffer { bytes }
                if bytes != 0 && bytes <= VaPolicy::GPU_END && bytes % 4096 == 0 =>
            {
                bytes - 1
            }
            _ => return Err(Status::InvalidLimit),
        };
        // Unlike NVOS21, NVOS02 passes hObjectNew by value.
        let requested = word(data, 8);
        if requested == 0 {
            return Err(Status::InvalidObjectHandle);
        }
        let handle = self.object_handle(requested)?;
        append(&mut self.devices[i].apertures, Aperture { handle, kind })?;
        Ok(limit)
    }

    // NVOS32_PARAMETERS.data.AllocSize (R615 x86-64). Accept exactly
    // TYPE_IMAGE, PCI, non-contiguous, MAP_NOT_REQUIRED, no VA binding.
    // The owner tag is not an authorization token. The caller checked
    // the file and root before dispatching this request.
    fn alloc_system_page(&mut self, data: &[u8]) -> Result<u32, Status> {
        let parent = word(data, 4);
        let device = self
            .devices
            .iter()
            .position(|d| d.handle == parent)
            .ok_or_else(|| {
                if self.class(parent).is_some() {
                    Status::InvalidObjectParent
                } else {
                    Status::ObjectNotFound
                }
            })?;
        if word(data, 40) != self.handle {
            return Err(Status::InvalidArgument);
        }
        if word(data, 52) != 0x8000 {
            return Err(Status::InvalidFlags);
        }
        if word(data, 12) != 0
            || data[16..18] != [0; 2]
            || word(data, 48) != 0
            || word(data, 56) != 0x0a00_0000
            || data[60..68].iter().any(|&v| v != 0)
            || data[72..84].iter().any(|&v| v != 0)
            || address(data, 96) != 0
            || address(data, 104) != 0
            || data[128..152].iter().any(|&v| v != 0)
            || !matches!(word(data, 152), 0 | u32::MAX)
        {
            return Err(Status::NotSupported);
        }
        if address(data, 88) != 4096 {
            return Err(Status::InvalidArgument);
        }
        // No MEMORY_HANDLE_PROVIDED. Ignore the incoming hMemory field.
        let handle = self.object_handle(0)?;
        let backing = SystemMemory::new()?;
        append(
            &mut self.devices[device].memory,
            MemoryBinding {
                handle,
                backing,
                token: None,
            },
        )?;
        Ok(handle)
    }

    fn free(&mut self, handle: u32) -> Status {
        if handle == 0 {
            return Status::ObjectNotFound;
        }
        for device in self.devices.iter_mut() {
            if device.release_smsked(handle).is_err() {
                return Status::InvalidState;
            }
        }
        if let Some(i) = self.devices.iter().position(|d| d.handle == handle) {
            let _ = self.devices.remove(i);
            return Status::Ok;
        }
        if let Some(device) = self
            .devices
            .iter_mut()
            .find(|d| d.subdevice == Some(handle))
        {
            device.ranges.retain(|r| {
                !device
                    .spaces
                    .iter()
                    .any(|b| b.parent == handle && b.handle == r.space)
            });
            for binding in device.spaces.iter().filter(|v| v.parent == handle) {
                release_space(
                    &mut device.groups,
                    &mut device.direct_channels,
                    binding.handle,
                );
                device.dma.retain(|d| d.reservation.space != binding.handle);
                device
                    .sparse
                    .retain(|s| s.reservation.space != binding.handle);
                device.reservations.retain(|r| r.space != binding.handle);
            }
            device.spaces.retain(|binding| binding.parent != handle);
            device
                .apertures
                .retain(|a| !matches!(a.kind, ApertureKind::Usermode { .. }));
            for c in device.channels_mut() {
                c.surfaces.clear();
                for e in c.children.iter_mut() {
                    e.exceptions.clear();
                }
            }
            device.mappers.clear();
            device.surfaces.clear();
            device.events.clear();
            device.physical.clear();
            device.rusd.clear();
            device.p2p = None;
            device.compute_reservation = false;
            device.subdevice = None;
            return Status::Ok;
        }
        for device in self.devices.iter_mut() {
            if device.p2p.as_ref().is_some_and(|p| p.handle == handle) {
                device.p2p = None;
                return Status::Ok;
            }
            if let Some(i) = device.events.iter().position(|e| e.handle == handle) {
                let _ = device.events.remove(i);
                return Status::Ok;
            }
            if let Some(i) = device.mappers.iter().position(|m| m.handle == handle) {
                let _ = device.mappers.remove(i);
                return Status::Ok;
            }
            if let Some(i) = device.surfaces.iter().position(|s| s.handle == handle) {
                for c in device.channels_mut() {
                    c.surfaces.retain(|s| s.handle != handle);
                }
                let _ = device.surfaces.remove(i);
                return Status::Ok;
            }
            if let Some(i) = device
                .groups
                .iter()
                .position(|g| g.binding.handle == handle)
            {
                let _ = device.groups.remove(i);
                return Status::Ok;
            }
            for channels in device.channel_lists_mut() {
                if let Some(i) = channels.iter().position(|c| c.binding.handle == handle) {
                    let _ = channels.remove(i);
                    return Status::Ok;
                }
                for channel in channels.iter_mut() {
                    for engine in channel.children.iter_mut() {
                        if let Some(i) = engine.exceptions.iter().position(|e| e.handle == handle) {
                            let _ = engine.exceptions.remove(i);
                            return Status::Ok;
                        }
                        if let Some(i) = engine.events.iter().position(|e| e.handle == handle) {
                            let _ = engine.events.remove(i);
                            return Status::Ok;
                        }
                    }
                    if let Some(i) = channel
                        .children
                        .iter()
                        .position(|e| e.binding.handle == handle)
                    {
                        let _ = channel.children.remove(i);
                        return Status::Ok;
                    }
                }
            }
            for group in device.groups.iter_mut() {
                if let Some(i) = group.shares.iter().position(|s| s.binding.handle == handle) {
                    let _ = group.shares.remove(i);
                    return Status::Ok;
                }
            }
            if let Some(i) = device.rusd.iter().position(|&id| id == handle) {
                let _ = device.rusd.remove(i);
                return Status::Ok;
            }
            if let Some(i) = device.physical.iter().position(|b| b.handle == handle) {
                let _ = device.physical.remove(i);
                return Status::Ok;
            }
            if let Some(i) = device.apertures.iter().position(|a| a.handle == handle) {
                let _ = device.apertures.remove(i);
                return Status::Ok;
            }
            if device.display == Some(handle) {
                device.display = None;
                return Status::Ok;
            }
            if let Some(i) = device.ranges.iter().position(|r| r.handle == handle) {
                if device.detach_dma(handle).is_err() {
                    return Status::InvalidState;
                }
                let _ = device.ranges.remove(i);
                return Status::Ok;
            }
            if let Some(i) = device.reservations.iter().position(|r| r.handle == handle) {
                if device.detach_dma(handle).is_err() {
                    return Status::InvalidState;
                }
                let _ = device.reservations.remove(i);
                return Status::Ok;
            }
            if let Some(i) = device.notifiers.iter().position(|b| b.handle == handle) {
                let _ = device.notifiers.remove(i);
                return Status::Ok;
            }
            if let Some(i) = device.heap.iter().position(|b| b.handle == handle) {
                if device.detach_dma(handle).is_err() {
                    return Status::InvalidState;
                }
                device.mappers.retain(|m| m.notification.handle != handle);
                if let Some(p) = device.p2p.as_mut() {
                    p.unregister_vidmem(handle);
                }
                let _ = device.heap.remove(i);
                return Status::Ok;
            }
            if let Some(i) = device.memory.iter().position(|m| m.handle == handle) {
                let _ = device.memory.remove(i);
                return Status::Ok;
            }
            if let Some(i) = device
                .spaces
                .iter()
                .position(|binding| binding.handle == handle)
            {
                release_space(&mut device.groups, &mut device.direct_channels, handle);
                if device.detach_dma(handle).is_err() {
                    return Status::InvalidState;
                }
                device.ranges.retain(|r| r.space != handle);
                device.reservations.retain(|r| r.space != handle);
                if device
                    .p2p
                    .as_ref()
                    .is_some_and(|p| p.spaces.iter().any(|s| s.handle == handle))
                {
                    device.p2p = None;
                }
                let _ = device.spaces.remove(i);
                return Status::Ok;
            }
        }
        Status::ObjectNotFound
    }
}

pub(crate) struct Clients {
    entries: Table<Client>,
    next: u32,
    last_instance: u64,
    shared_data: Option<Arc<SystemMemory>>,
}

impl Clients {
    pub(crate) const fn new() -> Self {
        Self {
            entries: Table::new(),
            next: 0,
            last_instance: 0,
            shared_data: None,
        }
    }

    fn find(&self, handle: u32) -> Result<usize, usize> {
        self.entries.binary_search_by_key(&handle, |c| c.handle)
    }

    fn owned_index(&self, owner: usize, handle: u32) -> Option<usize> {
        self.find(handle)
            .ok()
            .filter(|&i| self.entries[i].owner == owner)
    }

    #[cfg(test)]
    fn owns(&self, owner: usize, client: u32) -> bool {
        self.owned_index(owner, client).is_some()
    }

    pub(crate) fn class(&self, owner: usize, root: u32, object: u32) -> Option<u32> {
        self.entries[self.owned_index(owner, root)?].class(object)
    }

    /// Pin exactly the object whose handle was resolved under the registry
    /// lock. An in-flight control remains bound to it even after FREE/reuse.
    #[cfg_attr(not(test), allow(dead_code))] // consumed by the GPU control backend
    pub(crate) fn gpu_object(
        &self,
        owner: usize,
        root: u32,
        handle: u32,
        class: u32,
    ) -> Option<Arc<dyn GpuObject>> {
        let devices = &self.entries[self.owned_index(owner, root)?].devices;
        if class == GT200_DEBUGGER {
            return devices.iter().flat_map(|d| d.channels())
                .flat_map(|c| c.children.iter())
                .flat_map(|e| e.exceptions.iter())
                .find(|b| b.handle == handle && b.object.class() == class)
                .map(|b| b.object.clone());
        }
        devices.iter()
            .flat_map(|d| d.physical.iter())
            .find(|b| b.handle == handle && b.object.class() == class)
            .map(|b| b.object.clone())
    }

    /// One adapter-wide RUSD page, if any client has allocated `RM_USER_SHARED_DATA`.
    pub(crate) fn shared_data(&self) -> Option<Arc<SystemMemory>> {
        self.shared_data.clone()
    }

    /// One zero-initialized RUSD page per adapter. Only the read-only MAP
    /// path can obtain it, never generic memory export or DMA submission.
    pub(crate) fn rusd(
        &self,
        owner: usize,
        root: u32,
        subdevice: u32,
        object: u32,
    ) -> Option<Arc<SystemMemory>> {
        let client = &self.entries[self.owned_index(owner, root)?];
        client
            .devices
            .iter()
            .find(|d| d.subdevice == Some(subdevice) && d.rusd.contains(&object))?;
        self.shared_data.clone()
    }

    /// NV0000_CTRL_CMD_CLIENT_GET_ADDR_SPACE_TYPE. The descriptor type
    /// conveys no permission to map it. RUSD supports the read-only flag.
    pub(crate) fn address_space(
        &self,
        owner: usize,
        root: u32,
        object: u32,
        flags: u32,
    ) -> Result<u32, u32> {
        let client = &self.entries[self
            .owned_index(owner, root)
            .ok_or(Status::InvalidObjectHandle as u32)?];
        let class = client.class(object);
        if flags != 0
            && !(class == Some(RUSD) && matches!(flags, 1 | 0x80001))
            && !(class == Some(TURING_USERMODE_A) && flags == 0x80002)
            && !(matches!(flags, 0x8000 | 0x80000 | 0xc0000 | 0xc8000)
                && matches!(class, Some(SYSTEM_MEMORY | LOCAL_USER))
                && client
                    .devices
                    .iter()
                    .any(|d| d.heap.iter().any(|b| b.handle == object)))
        {
            return Err(Status::NotSupported as u32);
        }
        match class {
            Some(SYSTEM_MEMORY | OS_DESCRIPTOR | RUSD) => Ok(1),          // SYSMEM
            Some(LOCAL_USER) => Ok(2),                    // VIDMEM
            Some(LOCAL_PRIVILEGED | USERMODE_A | TURING_USERMODE_A) => Ok(3), // REGMEM
            Some(_) => Err(Status::InvalidArgument as u32),
            None => Err(Status::ObjectNotFound as u32),
        }
    }

    /// GA106 PF only. gpuGetRegBaseOffset_TU102 uses NV_VIRTUAL_FUNCTION
    /// at the physical VREG base, not the old hardwired clc361.h address.
    /// The caller checks NVOS33 offset, length, flags and destination fd.
    pub(crate) fn usermode(
        &self,
        owner: usize,
        root: u32,
        subdevice: u32,
        object: u32,
        bar0: u64,
    ) -> Option<Usermode> {
        const OFFSET: u64 = 0xb80000 + 0x30000;
        const SIZE: u64 = 0x10000;
        if bar0 < OFFSET + SIZE {
            return None;
        }
        let device = self.entries[self.owned_index(owner, root)?]
            .devices
            .iter()
            .find(|d| d.subdevice == Some(subdevice))?;
        let aperture = device.apertures.iter().find(|a| a.handle == object)?;
        let ApertureKind::Usermode { instance, .. } = aperture.kind else {
            return None;
        };
        Some(Usermode {
            offset: OFFSET,
            size: SIZE,
            instance,
        })
    }

    pub(crate) fn va_caps(
        &self,
        owner: usize,
        root: u32,
        object: u32,
        handle: u32,
    ) -> Result<(u64, u32), u32> {
        let missing = Status::InvalidObjectHandle as u32;
        let client = &self.entries[self.owned_index(owner, root).ok_or(missing)?];
        let device = client
            .devices
            .iter()
            .find(|d| d.handle == object)
            .ok_or(missing)?;
        if handle == 0 {
            // R615 dma.c uses the global VA for this query if the
            // device does not yet have a default address space.
            if device.mode == 2 {
                return Ok((1 << 20, 65536));
            }
            let page = if device.default_va.flags & 0x400 != 0 {
                131072
            } else {
                65536
            };
            return Ok((1 << 20, page));
        }
        let space = client.space(handle).ok_or(missing)?;
        Ok((space.base, space.big_page))
    }

    pub(crate) fn cuda_boost(
        &mut self, owner: usize, root: u32, subdevice: u32, enable: bool,
        create: impl FnOnce() -> Result<Arc<dyn CudaLimit>, u32>,
    ) -> Result<(), u32> {
        let missing = Status::InvalidObjectHandle as u32;
        let i = self.owned_index(owner, root).ok_or(missing)?;
        let j = self.entries[i]
            .devices
            .iter()
            .position(|d| d.subdevice == Some(subdevice))
            .ok_or(missing)?;
        if enable && self.entries[i].devices[j].cuda_boost.is_some() {
            return Ok(());
        }
        if !enable && self.entries[i].devices[j].cuda_boost.is_none() {
            return Ok(());
        }
        let other = self.entries.iter().enumerate().find_map(|(a, client)| {
            client.devices.iter().enumerate().find_map(|(b, d)| {
                if (a, b) == (i, j) {
                    return None;
                }
                d.cuda_boost.clone()
            })
        });
        let slot = &mut self.entries[i].devices[j].cuda_boost;
        if enable {
            let pin = if let Some(other) = other {
                other
            } else {
                let fresh = create()?;
                fresh.set(true)?;
                fresh
            };
            *slot = Some(pin);
        } else {
            if other.is_none() {
                let pin = slot.as_ref().ok_or(Status::InvalidState as u32)?;
                pin.set(false)?;
            }
            *slot = None;
        }
        Ok(())
    }

    pub(crate) fn cuda_limit(
        &mut self, owner: usize, root: u32, device: u32, p: &[u8],
        create: impl FnOnce() -> Result<Arc<dyn CudaLimit>, u32>,
    ) -> Result<(), u32> {
        let (i, j) = self.owned_device(owner, root, device)?;
        let enable = match p {
            [0] => false,
            [1] => true,
            [_] => return Err(Status::InvalidArgument as u32),
            _ => return Err(Status::InvalidParamStruct as u32),
        };
        let current = &mut self.entries[i].devices[j].cuda_limit;
        match current {
            Some((n, _)) if enable => {
                *n = n.checked_add(1).ok_or(Status::InsufficientResources as u32)?;
                return Ok(());
            }
            Some((n, _)) if *n > 1 => {
                *n -= 1;
                return Ok(());
            }
            None if !enable => return Err(0x3f),
            _ => {}
        }
        let other = self.entries.iter().enumerate().find_map(|(a, client)| {
            client.devices.iter().enumerate().find_map(|(b, d)| {
                if (a,b) == (i,j) { return None; }
                d.cuda_limit.as_ref().map(|(_, pin)| pin.clone())
            })
        });
        let slot = &mut self.entries[i].devices[j].cuda_limit;
        if enable {
            let pin = if let Some(other) = other {
                other
            } else {
                let fresh = create()?;
                fresh.set(true)?;
                fresh
            };
            *slot = Some((1, pin));
        } else {
            if other.is_none() {
                let (_, pin) = slot.as_ref().ok_or(Status::InvalidState as u32)?;
                pin.set(false)?;
            }
            *slot = None;
        }
        Ok(())
    }

    // R615 subdevice_ctrl_gpu_kernel.c, COMPUTE_MODE_RULES_NONE.
    // The most recent client owns the reservation, without excluding
    // other compute channels. A stale release cannot clear a new owner.
    pub(crate) fn compute_reservation(
        &mut self, owner: usize, root: u32, subdevice: u32, acquire: bool,
    ) -> u32 {
        let Some(i) = self.owned_index(owner, root) else { return 0x33 };
        let Some(j) = self.entries[i].devices.iter()
            .position(|d| d.subdevice == Some(subdevice)) else { return 0x33 };
        if !acquire && !self.entries[i].devices.iter().any(|d| d.compute_reservation) {
            return 0x63;
        }
        for client in self.entries.iter_mut() {
            for device in client.devices.iter_mut() {
                device.compute_reservation = false;
            }
        }
        self.entries[i].devices[j].compute_reservation = acquire;
        0
    }

    // UVM pins the same identity as FIFO, even across handle reuse.
    pub(crate) fn retain_space(&self, owner: usize, root: u32, object: u32) -> Option<Arc<VaSpace>> {
        self.entries[self.owned_index(owner, root)?].space(object).filter(|v| v.uvm).cloned()
    }

    pub(crate) fn retain_uvm_channel<'a>(
        &self, owner: usize, root: u32, handle: u32, va: &Arc<VaSpace>,
        mappings: impl Iterator<Item = &'a DmaRecord>,
    ) -> Result<UvmChannel, u32> {
        let client = &self.entries[self.owned_index(owner, root).ok_or(0x33u32)?];
        let (dev, ch) = client.devices.iter().find_map(|d|
            d.channels().find(|c| c.binding.handle == handle).map(|c| (d, c))
        ).ok_or(0x21u32)?;
        let pdb = dev.spaces.iter()
            .find(|v| v.handle == ch.space && Arc::ptr_eq(&v.space, va))
            .and_then(|v| v.gpu.as_ref()).ok_or(0x26u32)?;
        if !va.uvm || va.poisoned.load(Relaxed) || ch.fifo.handle != 0 ||
            !ch.children.iter().any(|e| matches!(e.child.class, 0xc7c0 | 0xc7b5)) {
            return Err(0x40);
        }
        // The channel may have been allocated through an alias. Neither
        // the user VA nor a matching pair of handles identifies a mapping.
        // Only accept the exact live record that pinned this channel.
        if !mappings.into_iter().any(|m| m.mapping.is_some()
            && Arc::ptr_eq(&m.va_space, va)
            && Arc::ptr_eq(&m.binding.space, pdb)
            && m.channel_users.as_ref().is_some_and(|users| Arc::ptr_eq(users, &ch._pin.0))) {
            return Err(0x21);
        }
        Ok(UvmChannel { object: ch.binding.object.clone(), _pin: ch._pin.clone() })
    }

    // UVM may establish the first page-table binding before RM allocates
    // any FIFO objects. Publish it to the same set of aliases as FIFO.
    pub(crate) fn uvm_binding(
        &mut self,
        space: &Arc<VaSpace>,
        memory: Arc<dyn MemoryObject>,
        va: u64,
        size: u64,
        offset: u64,
        alloc: impl FnMut(FifoRequest) -> Result<Arc<dyn GpuObject>, u32>,
    ) -> Result<DmaBinding, u32> {
        if offset & 4095 != 0
            || offset.checked_add(size).is_none_or(|end| end > memory.size())
            || !matches!(memory.class(), LOCAL_USER | SYSTEM_MEMORY | OS_DESCRIPTOR)
        {
            return Err(Status::InvalidArgument as u32);
        }
        let gpu = self.uvm_root(space, va, size, alloc)?;
        let page_size = if memory.huge_vram()
            && (va | offset | size) & ((2 << 20) - 1) == 0
            && size >= (2 << 20)
        {
            2 << 20
        } else if memory.big_vram() && (va | offset | size) & 65535 == 0 && size >= 65536 {
            65536
        } else {
            4096
        };
        Ok(DmaBinding {
            space: gpu, space_id: space.id, snoop: matches!(memory.class(), SYSTEM_MEMORY | OS_DESCRIPTOR),
            memory, va, offset, size, page_size,
            sparse: false, kernel_mapping: false, virtual_kind: None,
        })
    }

    // Both memory-backed and reflected UVM translations use this exact
    // retained VA identity. A reflected scheduler page has no RM memory.
    pub(crate) fn uvm_root(
        &mut self,
        space: &Arc<VaSpace>,
        va: u64,
        size: u64,
        mut alloc: impl FnMut(FifoRequest) -> Result<Arc<dyn GpuObject>, u32>,
    ) -> Result<Arc<dyn GpuObject>, u32> {
        if !space.uvm || space.poisoned.load(Relaxed)
            || va < space.base || size == 0 || (va | size) & 4095 != 0
            || va.checked_add(size).is_none_or(|end| end > space.base + space.size)
        {
            return Err(Status::InvalidArgument as u32);
        }
        let binding = self.entries.iter().flat_map(|c| c.devices.iter())
            .flat_map(|d| d.spaces.iter()).find(|b| Arc::ptr_eq(&b.space, space))
            .ok_or(Status::InvalidObjectHandle as u32)?;
        let gpu = if let Some(gpu) = &binding.gpu {
            gpu.clone()
        } else {
            let obj = FifoRequest::Space {
                id: space.id,
                base: space.base,
                size: space.size,
                big_page: space.big_page,
                faulting: space.uvm,
            }.create(&mut alloc)?;
            for b in self.entries.iter_mut().flat_map(|c| c.devices.iter_mut())
                .flat_map(|d| d.spaces.iter_mut()).filter(|b| Arc::ptr_eq(&b.space, space)) {
                b.gpu = Some(obj.clone());
            }
            obj
        };
        Ok(gpu)
    }

    pub(crate) fn space_id(&self, owner: usize, root: u32, object: u32) -> Option<u64> {
        Some(
            self.entries[self.owned_index(owner, root)?]
                .space(object)?
                .id,
        )
    }

    fn owned_device(&self, owner: usize, root: u32, device: u32) -> Result<(usize, usize), u32> {
        let i = self
            .owned_index(owner, root)
            .ok_or(Status::InvalidObjectHandle as u32)?;
        let client = &self.entries[i];
        let j = client
            .devices
            .iter()
            .position(|d| d.handle == device)
            .ok_or_else(|| {
                if client.class(device).is_some() {
                    Status::InvalidObjectParent as u32
                } else {
                    Status::ObjectNotFound as u32
                }
            })?;
        Ok((i, j))
    }

    fn owned_device_or_subdevice(
        &self,
        owner: usize,
        root: u32,
        device: u32,
    ) -> Result<(usize, usize), u32> {
        let i = self
            .owned_index(owner, root)
            .ok_or(Status::InvalidObjectHandle as u32)?;
        let client = &self.entries[i];
        let j = client
            .devices
            .iter()
            .position(|d| d.handle == device || d.subdevice == Some(device))
            .ok_or_else(|| {
                if client.class(device).is_some() {
                    Status::InvalidObjectParent as u32
                } else {
                    Status::ObjectNotFound as u32
                }
            })?;
        Ok((i, j))
    }

    // RM_ALLOC uses NV_MEMORY_ALLOCATION_PARAMS, with the same NVOS32
    // flag bits as the heap ioctl. Only reserve linear, RM-managed VA.
    // No implicit default PDB, physical allocation, sparse PTEs or tags.
    fn allocate_virtual(
        &mut self,
        owner: usize,
        request: &Allocation,
        params: &[u8],
    ) -> Result<u32, u32> {
        const FIXED: u32 = 0x10;
        const ALIGN: u32 = 0x100;
        const RANGE: u32 = 0x20000;
        const VIRTUAL: u32 = 0x80000;
        if request.rights != 0 || request.flags != 0 {
            return Err(Status::NotSupported as u32);
        }
        if request.input() != Some((request.params, params.len())) {
            return Err(Status::InvalidParamStruct as u32);
        }
        let flags = word(params, 8);
        // IGNORE_BANK_PLACEMENT, FORCE_ALIGN_HOST_PAGE, LAZY,
        // MEMORY_HANDLE_PROVIDED and MAP_NOT_REQUIRED are compatible
        // with deferred page table creation and no CPU mapping.
        // Growth direction is immaterial for a fixed interval. Reject
        // descending free searches until the allocator implements them.
        let direction = if flags & FIXED != 0 { 4 } else { 0 };
        if flags & VIRTUAL == 0 || flags & !(VIRTUAL | FIXED | ALIGN | RANGE | direction | 0xc409) != 0 {
            return Err(Status::InvalidFlags as u32);
        }
        let attr = word(params, 24);
        if !matches!(word(params, 4), 0 | 6)
            || params[12..24].iter().any(|&b| b != 0)
            || !matches!(attr, 0 | 0x0080_0000 | 0x0100_0000)
            || !matches!(word(params, 28), 0 | 4 | 8)
            || address(params, 32) != 0
            || word(params, 104) != 0
            || word(params, 112) != 0
            || !matches!(word(params, 120), 0 | u32::MAX)
        {
            return Err(Status::NotSupported as u32);
        }
        let space = word(params, 108);
        let (i, j) = self.owned_device(owner, request.root, request.parent)?;
        let va = self.entries[i].devices[j]
            .spaces
            .iter()
            .find(|v| v.handle == space)
            .ok_or(Status::InvalidObjectHandle as u32)?;
        let page = if attr == 0x0100_0000 {
            u64::from(va.space.big_page)
        } else {
            4096
        };
        let size = address(params, 64)
            .checked_next_multiple_of(page)
            .filter(|&bytes| bytes != 0)
            .ok_or(Status::InvalidLimit as u32)?;
        let alignment = address(params, 72);
        if (flags & ALIGN != 0 && !alignment.is_power_of_two())
            || (flags & ALIGN == 0 && alignment != 0)
        {
            return Err(Status::InvalidArgument as u32);
        }
        self.reserve_va(
            owner,
            request.root,
            request.parent,
            space,
            request.object,
            (flags & FIXED != 0).then(|| address(params, 80)),
            size,
            alignment.max(page),
            (flags & RANGE != 0).then(|| (address(params, 48), address(params, 56))),
        )
        .map(|(handle, _)| handle)
    }

    fn reserve_va(
        &mut self,
        owner: usize,
        root: u32,
        device: u32,
        space: u32,
        requested: u32,
        offset: Option<u64>,
        size: u64,
        alignment: u64,
        range: Option<(u64, u64)>,
    ) -> Result<(u32, u64), u32> {
        self.reserve_va_kind(owner, root, device, space, requested, offset, size, alignment, range, 0)
    }

    /// NVOS32 ALLOC_SIZE, virtual branch. The caller has decoded the
    /// alignment in bytes, inclusive range, page-rounded size and GMMU kind.
    pub(crate) fn reserve_va_kind(
        &mut self,
        owner: usize,
        root: u32,
        device: u32,
        space: u32,
        requested: u32,
        offset: Option<u64>,
        size: u64,
        alignment: u64,
        range: Option<(u64, u64)>,
        page_kind: u8,
    ) -> Result<(u32, u64), u32> {
        self.reserve_region(
            owner,
            root,
            device,
            space,
            Some(requested),
            offset,
            size,
            alignment,
            range,
            page_kind,
        )
        .map(|r| (r.handle, r.offset))
    }

    /// None creates a private reservation for a 0x70 DMA mapping. It
    /// participates in all alias overlap checks but has no user handle.
    fn reserve_region(
        &mut self,
        owner: usize,
        root: u32,
        device: u32,
        space: u32,
        requested: Option<u32>,
        offset: Option<u64>,
        size: u64,
        alignment: u64,
        range: Option<(u64, u64)>,
        page_kind: u8,
    ) -> Result<Reservation, u32> {
        let (i, j) = self.owned_device(owner, root, device)?;
        if !matches!(page_kind, 0..=6 | 8) {
            return Err(Status::NotSupported as u32);
        }
        let va = &self.entries[i].devices[j]
            .spaces
            .iter()
            .find(|b| b.handle == space)
            .ok_or(Status::InvalidObjectHandle as u32)?
            .space;
        if size == 0 || size & 4095 != 0 || (alignment != 0 && !alignment.is_power_of_two()) {
            return Err(Status::InvalidArgument as u32);
        }
        let space_id = va.id;
        if va.poisoned.load(Relaxed) {
            return Err(Status::InvalidState as u32);
        }
        let alignment = alignment.max(4096);
        let (lo, hi) = range.unwrap_or((0, u64::MAX));
        if lo > hi {
            return Err(Status::InvalidLimit as u32);
        }
        let lo = lo.max(va.base);
        let end = hi.saturating_add(1).min(va.base + va.size);
        let exhausted = Status::InsufficientResources as u32;
        let align = |v: u64| v.checked_next_multiple_of(alignment).ok_or(exhausted);
        let mut start = match offset {
            Some(start) if start < lo || start & (alignment - 1) != 0 => {
                return Err(Status::InvalidOffset as u32)
            }
            Some(start) => start,
            None => align(lo)?,
        };
        let last = end.checked_sub(size).ok_or(exhausted)?;
        // The same space may have been duplicated into other clients.
        // Lists are ordered per device. Recheck earlier aliases when a
        // later one moves the candidate; every move strictly increases VA.
        loop {
            let before = start;
            if start > last {
                return Err(exhausted);
            }
            // GR context buffers are mapped privately into each PDB.
            // Check on every pass, including after skipping an alias.
            if start < RM_GR_WINDOW.end && start + size > RM_GR_WINDOW.start {
                if offset.is_some() {
                    return Err(exhausted);
                }
                start = align(RM_GR_WINDOW.end)?;
                continue;
            }
            for d in self.entries.iter().flat_map(|c| c.devices.iter()) {
                // Disjoint intervals sorted by start are also sorted by end.
                let begin = d
                    .reservations
                    .partition_point(|r| (r.space_id, r.offset + r.size) <= (space_id, start));
                for r in &d.reservations[begin..] {
                    if r.space_id != space_id || r.offset >= start + size {
                        break;
                    }
                    let next = r.offset + r.size;
                    if next > start {
                        if offset.is_some() {
                            return Err(exhausted);
                        }
                        start = align(next)?;
                        if start > last {
                            return Err(exhausted);
                        }
                    }
                }
            }
            if before == start {
                break;
            }
        }
        let instance = self.last_instance.checked_add(1).ok_or(exhausted)?;
        let handle = match requested {
            Some(requested) => self.entries[i]
                .object_handle(requested)
                .map_err(|s| s as u32)?,
            None => 0,
        };
        let list = &mut self.entries[i].devices[j].reservations;
        let at = list.partition_point(|r| (r.space_id, r.offset) < (space_id, start));
        append(
            list,
            Reservation {
                handle,
                instance,
                page_kind,
                space,
                space_id,
                offset: start,
                size,
            },
        )
        .map_err(|s| s as u32)?;
        list[at..].rotate_right(1);
        self.last_instance = instance;
        Ok(list[at])
    }

    /// R615 NVOS32 SPARSE prefers the high end of the user range. Work
    /// downwards over the same alias sets and hidden GR window as the
    /// low-end allocator, then revalidate the candidate in reserve_va.
    fn sparse_candidate(
        &self,
        va: &VaSpace,
        size: u64,
        align: u64,
        range: Option<(u64, u64)>,
    ) -> Result<u64, u32> {
        let exhausted = Status::InsufficientResources as u32;
        let (lo, hi) = range.unwrap_or((0, u64::MAX));
        if lo > hi {
            return Err(Status::InvalidLimit as u32);
        }
        let mut end = hi.saturating_add(1).min(va.base + va.size);
        loop {
            let start = end.checked_sub(size).ok_or(exhausted)? & !(align - 1);
            if start < lo.max(va.base) {
                return Err(exhausted);
            }
            if start < RM_GR_WINDOW.end && start + size > RM_GR_WINDOW.start {
                end = RM_GR_WINDOW.start;
                continue;
            }
            let before = end;
            for d in self.entries.iter().flat_map(|c| c.devices.iter()) {
                let i = d
                    .reservations
                    .partition_point(|r| (r.space_id, r.offset) < (va.id, start + size));
                if let Some(r) = d.reservations[..i].last() {
                    if r.space_id == va.id && r.offset + r.size > start {
                        end = end.min(r.offset);
                    }
                }
            }
            if end == before {
                return Ok(start);
            }
        }
    }

    pub(crate) fn reserve_sparse(
        &mut self,
        owner: usize,
        root: u32,
        device: u32,
        space: u32,
        requested: u32,
        offset: Option<u64>,
        size: u64,
        alignment: u64,
        range: Option<(u64, u64)>,
        page_size: u32,
        page_kind: u8,
        install: impl FnOnce(SparseRequest) -> Result<Arc<dyn Sparse>, u32>,
    ) -> Result<(u32, u64), u32> {
        let (i, j) = self.owned_device(owner, root, device)?;
        let binding = self.entries[i].devices[j]
            .spaces
            .iter()
            .find(|b| b.handle == space)
            .ok_or(Status::InvalidObjectHandle as u32)?;
        let va_space = binding.space.clone();
        if page_size != 65536 || page_size != va_space.big_page {
            return Err(Status::NotSupported as u32);
        }
        if size == 0
            || size & (u64::from(page_size) - 1) != 0
            || (alignment != 0 && !alignment.is_power_of_two())
        {
            return Err(Status::InvalidArgument as u32);
        }
        if va_space.poisoned.load(Relaxed) {
            return Err(Status::InvalidState as u32);
        }
        let gpu = binding.gpu.clone().ok_or(Status::InvalidState as u32)?;
        let align = alignment.max(u64::from(page_size));
        let start = match offset {
            Some(start) => start,
            None => self.sparse_candidate(&va_space, size, align, range)?,
        };
        #[cfg(not(test))]
        self.entries[i].devices[j]
            .sparse
            .reserve(1, GFP_KERNEL_ACCOUNT)
            .map_err(|_| Status::InsufficientResources as u32)?;
        let (handle, va) = self.reserve_va_kind(
            owner,
            root,
            device,
            space,
            requested,
            Some(start),
            size,
            align,
            range,
            page_kind,
        )?;
        let device = &mut self.entries[i].devices[j];
        let reservation = *device
            .reservations
            .iter()
            .find(|r| r.handle == handle)
            .ok_or(Status::InvalidState as u32)?;
        // The backend owns rollback or PDB quarantine on installation
        // failure. No handle or pin is published to the user on error.
        let mapping = match install(SparseRequest {
            space: gpu,
            va,
            size,
            page_size,
        }) {
            Ok(mapping) => mapping,
            Err(s) => {
                device.reservations.retain(|r| *r != reservation);
                return Err(nonzero_status(s));
            }
        };
        if let Err(status) = append(
            &mut device.sparse,
            SparseRecord {
                reservation,
                page_size,
                space: va_space,
                mapping: Some(mapping),
            },
        ) {
            device.reservations.retain(|r| *r != reservation);
            return Err(status as u32);
        }
        Ok((handle, va))
    }

    /// Compare the full value (including the private instance) before
    /// using a reservation after dropping the registry lock.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn reservation(
        &self,
        owner: usize,
        root: u32,
        device: u32,
        handle: u32,
    ) -> Option<Reservation> {
        if handle == 0 {
            return None;
        }
        let (i, j) = self.owned_device(owner, root, device).ok()?;
        self.entries[i].devices[j]
            .reservations
            .iter()
            .find(|r| r.handle == handle)
            .copied()
    }

    pub(crate) fn allocate_heap(
        &mut self,
        owner: usize,
        root: u32,
        device: u32,
        requested: u32,
        class: u32,
        size: u64,
        allocate: impl FnOnce() -> Result<Arc<dyn MemoryObject>, u32>,
    ) -> Result<u32, u32> {
        let (i, j) = self.owned_device(owner, root, device)?;
        if !matches!(class, SYSTEM_MEMORY | LOCAL_USER | OS_DESCRIPTOR) {
            return Err(Status::InvalidClass as u32);
        }
        if size == 0 || size & 4095 != 0 || size > 1 << 49 {
            return Err(Status::InvalidArgument as u32);
        }
        let handle = self.entries[i]
            .object_handle(requested)
            .map_err(|s| s as u32)?;
        let heap = &mut self.entries[i].devices[j].heap;
        #[cfg(not(test))]
        heap.reserve(1, GFP_KERNEL_ACCOUNT)
            .map_err(|_| Status::InsufficientResources as u32)?;
        let backing = match allocate() {
            Ok(b) if b.class() == class && b.size() == size => b,
            Ok(_) | Err(0) => return Err(Status::InvalidState as u32),
            Err(s) => return Err(s),
        };
        append(heap, HeapBinding { handle, backing }).map_err(|s| s as u32)?;
        Ok(handle)
    }

    /// MAP uses SUBDEVICE and DMA uses DEVICE. Neither aperture
    /// descriptors nor single-page legacy exports can resolve here.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn heap_object(
        &self, owner: usize, root: u32, handle: u32,
    ) -> Option<Arc<dyn MemoryObject>> {
        self.entries[self.owned_index(owner, root)?].devices.iter()
            .flat_map(|d| d.heap.iter()).find(|b| b.handle == handle)
            .map(|b| b.backing.clone())
    }

    pub(crate) fn heap(
        &self,
        owner: usize,
        root: u32,
        parent: u32,
        handle: u32,
    ) -> Option<Arc<dyn MemoryObject>> {
        self.entries[self.owned_index(owner, root)?]
            .devices
            .iter()
            .find(|d| d.handle == parent || d.subdevice == Some(parent))?
            .heap
            .iter()
            .find(|b| b.handle == handle)
            .map(|b| b.backing.clone())
    }

    pub(crate) fn notifier(
        &self,
        owner: usize,
        root: u32,
        device: u32,
        handle: u32,
    ) -> Option<Notifier> {
        let (i, j) = self.owned_device(owner, root, device).ok()?;
        self.entries[i].devices[j]
            .notifiers
            .iter()
            .find(|n| n.handle == handle)
            .cloned()
    }
    pub(crate) fn allocate_notifier(&mut self, owner: usize, data: &mut [u8]) -> Result<(), Error> {
        if data.len() != 56 {
            return Err(Error::Size);
        }
        let result = (|| {
            let i = self
                .owned_index(owner, word(data, 0))
                .ok_or(Status::InvalidObjectHandle)?;
            let c = &mut self.entries[i];
            if word(data, 4) != 0
                || word(data, 12) != 2
                || word(data, 16) != 0x20100002
                || word(data, 20) != 0
            {
                return Err(Status::NotSupported);
            }
            let mem = word(data, 24);
            let name = c.object_handle(word(data, 8))?;
            let off = address(data, 32);
            let len = address(data, 40)
                .checked_add(1)
                .ok_or(Status::InvalidLimit)?;
            let (dev, backing) = c
                .devices
                .iter_mut()
                .find_map(|d| {
                    let b = d.heap.iter().find(|b| b.handle == mem)?.backing.clone();
                    Some((d, b))
                })
                .ok_or(Status::InvalidObjectHandle)?;
            if backing.class() != SYSTEM_MEMORY
                || off % 16 != 0
                || len % 16 != 0
                || off.checked_add(len).is_none_or(|end| end > backing.size())
            {
                return Err(Status::InvalidLimit);
            }
            append(
                &mut dev.notifiers,
                Notifier {
                    handle: name,
                    backing,
                    offset: off,
                    size: len,
                },
            )?;
            Ok(name)
        })();
        let status = match result {
            Ok(name) => {
                put(data, 8, name);
                Status::Ok
            }
            Err(s) => s,
        };
        put(data, 48, status as u32);
        Ok(())
    }

    pub(crate) fn allocate_context_dma(
        &mut self,
        owner: usize,
        data: &mut [u8],
        input: &[u8],
    ) -> Result<(), Error> {
        let alloc = Allocation::parse(data)?;
        let result = (|| {
            if alloc.class != CONTEXT_DMA || input.len() != 32 {
                return Err(Status::InvalidParamStruct);
            }
            let i = self
                .owned_index(owner, alloc.root)
                .ok_or(Status::InvalidObjectHandle)?;
            let c = &mut self.entries[i];
            let subdev = word(input, 0);
            let flags = word(input, 4);
            let mem = word(input, 8);
            let off = address(input, 16);
            let len = address(input, 24)
                .checked_add(1)
                .ok_or(Status::InvalidLimit)?;
            // NVOS03_FLAGS_ACCESS (bits 1:0 <= 2), MAPPING / HASH_TABLE / CACHE_SNOOP / TYPE.
            if (flags & 3) > 2 {
                return Err(Status::InvalidFlags);
            }
            let name = c.object_handle(alloc.object)?;
            let dev = c
                .devices
                .iter_mut()
                .find(|d| {
                    d.handle == alloc.parent
                        || d.subdevice == Some(alloc.parent)
                        || (alloc.parent == alloc.root && d.heap.iter().any(|b| b.handle == mem))
                })
                .ok_or(Status::InvalidObjectParent)?;
            if subdev != 0 && dev.subdevice != Some(subdev) {
                return Err(Status::InvalidObjectHandle);
            }
            let backing = dev
                .heap
                .iter()
                .find(|b| b.handle == mem)
                .ok_or(Status::InvalidObjectHandle)?
                .backing
                .clone();
            if len == 0 || off.checked_add(len).is_none_or(|end| end > backing.size()) {
                return Err(Status::InvalidLimit);
            }
            append(
                &mut dev.notifiers,
                Notifier {
                    handle: name,
                    backing,
                    offset: off,
                    size: len,
                },
            )?;
            Ok(name)
        })();
        let status = match result {
            Ok(name) => {
                put(data, 8, name);
                Status::Ok
            }
            Err(s) => s,
        };
        put(data, alloc.status_offset, status as u32);
        Ok(())
    }
    /// NV_SEMAPHORE_SURFACE. The caller initializes every monitored fence
    /// in pinned CPU-mapped system memory before publishing the new handle.
    pub(crate) fn allocate_surface(
        &mut self,
        owner: usize,
        data: &mut [u8],
        params: &[u8],
        initialize: impl FnOnce(Arc<dyn MemoryObject>) -> Result<(), u32>,
    ) -> Result<(), Error> {
        let req = Allocation::parse(data)?;
        let result = (|| {
            if req.class != SEMAPHORE_SURFACE {
                return Err(Status::InvalidClass as u32);
            }
            if req.input() != Some((req.params, params.len())) {
                return Err(Status::InvalidParamStruct as u32);
            }
            let args = rm_event::Surface::parse(params)?;
            let missing = Status::InvalidObjectHandle as u32;
            let i = self.owned_index(owner, req.root).ok_or(missing)?;
            let client = &mut self.entries[i];
            let j = client.subdevice_index(req.parent).map_err(|s| s as u32)?;
            let handle = client.object_handle(req.object).map_err(|s| s as u32)?;
            let device = &mut client.devices[j];
            let get = |id| {
                let entry = device.heap.iter().find(|b| b.handle == id).ok_or(missing)?;
                let size = entry.backing.size();
                if entry.backing.class() != SYSTEM_MEMORY
                    || size == 0
                    || size % rm_event::STRIDE as u64 != 0
                {
                    return Err(Status::InvalidArgument as u32);
                }
                Ok(entry.backing.clone())
            };
            let memory = get(args.semaphore)?;
            let max_submitted = match args.max_submitted {
                0 => None,
                id if id == args.semaphore => None,
                id => Some(get(id)?),
            };
            #[cfg(not(test))]
            device
                .surfaces
                .reserve(1, GFP_KERNEL_ACCOUNT)
                .map_err(|_| Status::InsufficientResources as u32)?;
            initialize(memory.clone()).map_err(|s| {
                if s == 0 {
                    Status::InvalidState as u32
                } else {
                    s
                }
            })?;
            append(
                &mut device.surfaces,
                SemaphoreSurface {
                    handle,
                    memory,
                    _max_submitted: max_submitted,
                },
            )
            .map_err(|s| s as u32)?;
            Ok(handle)
        })();
        let status = match result {
            Ok(handle) => {
                put(data, 8, handle);
                0
            }
            Err(s) => s,
        };
        put(data, req.status_offset, status);
        Ok(())
    }

    /// Host-side NV_MEMORY_MAPPER. The surface and status word belong
    /// to the same subdevice. No OS event or GSP object is allocated.
    pub(crate) fn allocate_mapper(
        &mut self,
        owner: usize,
        data: &mut [u8],
        params: &[u8],
    ) -> Result<(), Error> {
        let req = Allocation::parse(data)?;
        let result = (|| {
            if req.class != MEMORY_MAPPER {
                return Err(Status::InvalidClass as u32);
            }
            if req.input() != Some((req.params, params.len())) {
                return Err(Status::InvalidParamStruct as u32);
            }
            let args = rm_event::Mapper::parse(params)?;
            let missing = Status::InvalidObjectHandle as u32;
            let i = self.owned_index(owner, req.root).ok_or(missing)?;
            let client = &mut self.entries[i];
            let j = client.subdevice_index(req.parent).map_err(|s| s as u32)?;
            let handle = client.object_handle(req.object).map_err(|s| s as u32)?;
            let device = &mut client.devices[j];
            let surface = device
                .surfaces
                .iter()
                .find(|s| s.handle == args.surface)
                .ok_or(missing)?;
            let memory = device
                .heap
                .iter()
                .find(|b| b.handle == args.notification)
                .ok_or(missing)?;
            if memory.backing.class() != SYSTEM_MEMORY {
                return Err(Status::NotSupported as u32);
            }
            if !args.fits(memory.backing.size()) {
                return Err(Status::InvalidArgument as u32);
            }
            let mut queue = Table::new();
            #[cfg(not(test))]
            queue
                .reserve(args.capacity, GFP_KERNEL_ACCOUNT)
                .map_err(|_| Status::InsufficientResources as u32)?;
            #[cfg(test)]
            queue
                .try_reserve_exact(args.capacity)
                .map_err(|_| Status::InsufficientResources as u32)?;
            append(
                &mut device.mappers,
                MemoryMapper {
                    handle,
                    notification: Notifier {
                        handle: args.notification,
                        backing: memory.backing.clone(),
                        offset: args.offset,
                        size: rm_event::Mapper::STATUS_BYTES,
                    },
                    _surface: surface.clone(),
                    _queue: queue,
                    _capacity: args.capacity,
                },
            )
            .map_err(|s| s as u32)?;
            Ok(handle)
        })();
        let status = match result {
            Ok(handle) => {
                put(data, 8, handle);
                0
            }
            Err(s) => s,
        };
        put(data, req.status_offset, status);
        Ok(())
    }

    /// Semaphores may only bind to a live channel of this client/device.
    /// Share a single nonstall registration per surface and notifier index.
    /// A zero-length list is a wait-only binding and needs no interrupt.
    #[cfg_attr(not(test), allow(dead_code))]
    /// R615 imports a semaphore by its RM identity. Resolve the file owner
    /// first and keep the original allocation pinned across handle reuse.
    pub(crate) fn semaphore_slot(
        &self, owner: usize, root: u32, surface: u32, size: u64, index: u64,
    ) -> Option<(Arc<dyn MemoryObject>, usize)> {
        let c = &self.entries[self.owned_index(owner, root)?];
        let pin = &c.devices.iter().flat_map(|d| d.surfaces.iter())
            .find(|s| s.handle == surface)?.memory;
        let stride = rm_event::STRIDE as u64;
        if size > pin.size() || size % stride != 0 || index >= size / stride {
            return None;
        }
        Some((pin.clone(), (index * stride).try_into().ok()?))
    }

    pub(crate) fn surface_control(
        &mut self,
        owner: usize,
        root: u32,
        surface: u32,
        cmd: u32,
        params: &[u8],
        mut subscribe: impl FnMut(
            u32,
            Arc<dyn MemoryObject>,
        ) -> Result<Arc<dyn rm_event::Subscription>, u32>,
    ) -> Result<(), u32> {
        let req = rm_event::Control::parse(cmd, params)?;
        let missing = Status::InvalidObjectHandle as u32;
        let i = self.owned_index(owner, root).ok_or(missing)?;
        let d = self.entries[i]
            .devices
            .iter_mut()
            .find(|d| d.surfaces.iter().any(|s| s.handle == surface))
            .ok_or(missing)?;
        let bound = d
            .channels()
            .find(|c| c.binding.handle == req.channel)
            .ok_or(missing)?
            .surfaces
            .iter()
            .position(|b| b.handle == surface);
        if cmd == rm_event::UNBIND {
            let index = bound.ok_or(0x31u32)?; // NV_ERR_INVALID_OBJECT
            let channel = d
                .channels_mut()
                .find(|c| c.binding.handle == req.channel)
                .ok_or(missing)?;
            let _ = channel.surfaces.remove(index);
            return Ok(());
        }
        if bound.is_some() {
            return Err(Status::DuplicateName as u32);
        }
        let m = d
            .surfaces
            .iter()
            .find(|s| s.handle == surface)
            .ok_or(missing)?;
        let mut binding = BoundSurface {
            handle: surface,
            watches: [const { None }; rm_event::MAX_INDICES],
        };
        for (i, &index) in req.indices().iter().enumerate() {
            if binding.watches.iter().flatten().any(|w| w.index == index) {
                continue;
            }
            let existing = d
                .channels()
                .flat_map(|c| c.surfaces.iter())
                .filter(|b| b.handle == surface)
                .flat_map(|b| b.watches.iter().flatten())
                .find(|w| w.index == index);
            let subscription = match existing {
                Some(w) => w.subscription.clone(),
                None => subscribe(index, m.memory.clone()).map_err(|s| {
                    if s == 0 {
                        Status::InvalidState as u32
                    } else {
                        s
                    }
                })?,
            };
            binding.watches[i] = Some(Watch {
                index,
                subscription,
            });
        }
        let channel = d
            .channels_mut()
            .find(|c| c.binding.handle == req.channel)
            .ok_or(missing)?;
        append(&mut channel.surfaces, binding).map_err(|s| s as u32)
    }

    /// Validate channel, USERD and GPFIFO as a single registry transaction.
    /// In particular, a valid VA in a different address space is irrelevant.
    #[cfg(test)]
    pub(crate) fn allocate_channel(
        &mut self,
        owner: usize,
        data: &mut [u8],
        params: &mut [u8],
        allocate: impl FnOnce(ChannelRequest) -> Result<Arc<dyn GpuObject>, u32>,
    ) -> Result<(), Error> {
        self.allocate_channel_with_uvm(owner, data, params, core::iter::empty(), allocate)
    }

    pub(crate) fn allocate_channel_with_uvm<'a>(
        &mut self,
        owner: usize,
        data: &mut [u8],
        params: &mut [u8],
        mut external: impl Iterator<Item = &'a mut DmaRecord>,
        allocate: impl FnOnce(ChannelRequest) -> Result<Arc<dyn GpuObject>, u32>,
    ) -> Result<(), Error> {
        let req = Allocation::parse(data)?;
        let result = (|| {
            if req.class != CHANNEL {
                return Err(Status::InvalidClass as u32);
            }
            if req.input() != Some((req.params, params.len())) {
                return Err(Status::InvalidParamStruct as u32);
            }
            let mut args = rm_channel::Request::parse(params)?;
            let missing = Status::InvalidObjectHandle as u32;
            let invalid = Status::InvalidState as u32;
            let i = self.owned_index(owner, req.root).ok_or(missing)?;
            let client = &mut self.entries[i];
            let (j, g) = client
                .devices
                .iter()
                .enumerate()
                .find_map(|(j, d)| {
                    if args.space != 0
                        || (args.share == 0
                            && matches!(args.engine, 11 | 12 | 19 | 27 | 51)
                            && d.handle == req.parent)
                    {
                        return (d.handle == req.parent).then_some((j, None));
                    }
                    d.groups
                        .iter()
                        .position(|g| g.binding.handle == req.parent)
                        .map(|g| (j, Some(g)))
                })
                .ok_or(Status::InvalidObjectParent as u32)?;
            let handle = client.object_handle(req.object).map_err(|s| s as u32)?;
            let device = client.devices[j].handle;
            let explicit = args.fifo_handle != 0 && g.is_some();
            let notifier = if explicit {
                let backing = self.heap(owner, req.root, device, args.notifier).ok_or(missing)?;
                if backing.class() != SYSTEM_MEMORY || backing.size() != 4096 {
                    return Err(Status::InvalidArgument as u32);
                }
                Notifier { handle: args.notifier, backing, offset: 0, size: 4096 }
            } else {
                self.notifier(owner, req.root, device, args.notifier).ok_or(missing)?
            };
            let userd = self
                .heap(owner, req.root, device, args.userd)
                .ok_or(missing)?;
            if args
                .offset
                .checked_add(512)
                .is_none_or(|end| end > userd.size())
            {
                return Err(Status::InvalidLimit as u32);
            }
            let d = &mut self.entries[i].devices[j];
            // Direct channels have no guest-visible TSG or share. Resolve
            // the explicit hVASpace on this device before looking at FIFO
            // addresses, which need not be unique across different PDBs.
            let (channels, group, share, va, subctx) = match g {
                Some(i) if args.share == 0 => {
                    // kernel_channel.c: TSGs may use legacy or explicit
                    // shares, never a mixture. Only CUDA COPY2/3 on an
                    // explicit, UVM-owned parent VA uses legacy SYNC.
                    let group = &mut d.groups[i];
                    if !explicit || group.space == 0 || !group.shares.is_empty()
                        || !matches!(group.engine, 11 | 12 | 19 | 27)
                    {
                        return Err(Status::NotSupported as u32);
                    }
                    args.engine = group.engine;
                    (&mut group.legacy, Some(&group.binding.object), None, group.space, 0)
                }
                Some(i) => {
                    let group = &mut d.groups[i];
                    if group.engine != args.engine {
                        return Err(Status::NotSupported as u32);
                    }
                    let share = group
                        .shares
                        .iter_mut()
                        .find(|s| s.binding.handle == args.share)
                        .ok_or(missing)?;
                    // R615 resolves the VEID from the explicit CTXSHARE.
                    // A VEID selects a private GR header. The TSG has
                    // two method buffers, indexed by runqueue, not VEID.
                    if share.subctx >= 64 || (!explicit && args.runqueue_one() != (share.subctx != 0)) {
                        return Err(Status::NotSupported as u32);
                    }
                    (
                        &mut share.channels,
                        Some(&group.binding.object),
                        Some(&share.binding.object),
                        share.space,
                        share.subctx,
                    )
                }
                None => (&mut d.direct_channels, None, None, args.space, 0),
            };
            let space = d.spaces.iter().find(|b| b.handle == va).ok_or(missing)?;
            if space.space.poisoned.load(Relaxed) {
                return Err(invalid);
            }
            let gpu = space.gpu.as_ref().ok_or(invalid)?;
            let bytes = u64::from(args.entries) * 8;
            let end = args
                .fifo
                .checked_add(bytes)
                .ok_or(Status::InvalidLimit as u32)?;
            let dma = if explicit {
                if !space.space.uvm {
                    return Err(invalid);
                }
                external.find(|m| m.covers(space.space.id, gpu, args.fifo, end)
                    && Arc::ptr_eq(&m.va_space, &space.space)
                    && Arc::ptr_eq(&m.binding.memory, &userd)
                    && m.memory == args.fifo_handle)
            } else {
                d.dma.iter_mut().find(|m| m.covers(space.space.id, gpu, args.fifo, end))
            }.ok_or(Status::InvalidOffset as u32)?;
            let fifo_offset = dma.binding.offset + (args.fifo - dma.binding.va);
            // CUDA places both regions in one allocation. Check physical
            // offsets, including nonzero UVM mapping offsets, before pinning.
            if Arc::ptr_eq(&dma.binding.memory, &userd)
                && fifo_offset < args.offset + 512 && args.offset < fifo_offset + bytes
            {
                return Err(Status::InvalidOffset as u32);
            }
            let pin = dma.pin_channel()?;
            let request = ChannelRequest {
                args,
                group: group.cloned(),
                share: share.cloned(),
                space: gpu.clone(),
                subctx,
                notifier: notifier.clone(),
                userd: userd.clone(),
                fifo: dma.binding.memory.clone(),
                fifo_offset,
                _pin: pin.clone(),
            };
            #[cfg(not(test))]
            channels
                .reserve(1, GFP_KERNEL_ACCOUNT)
                .map_err(|_| Status::InsufficientResources as u32)?;
            let object = match allocate(request) {
                Ok(channel)
                    if channel.class() == CHANNEL
                        && channel.handle() >> 24 == 0xd1
                        && channel.handle() != gpu.handle()
                        && group.is_none_or(|g| channel.handle() != g.handle())
                        && share.is_none_or(|s| channel.handle() != s.handle()) =>
                {
                    channel
                }
                Ok(_) | Err(0) => return Err(invalid),
                Err(s) => return Err(s),
            };
            append(
                channels,
                Channel {
                    children: Table::new(),
                    surfaces: Table::new(),
                    binding: GpuBinding { handle, object },
                    engine: args.engine,
                    space: va,
                    fifo: dma.reservation,
                    _pin: pin,
                    _userd: userd,
                    _notifier: notifier,
                },
            )
            .map_err(|s| s as u32)?;
            Ok(handle)
        })();
        let status = match result {
            Ok(handle) => {
                put(data, 8, handle);
                0
            }
            Err(s) => s,
        };
        put(data, req.status_offset, status);
        Ok(())
    }

    /// Caller must finish the GPU operation and release this reference
    /// before unlocking the registry. The PDB and DMA mappings are ordered
    /// behind the registry's channel object during teardown.
    pub(crate) fn channel(
        &self,
        owner: usize,
        root: u32,
        channel: u32,
    ) -> Option<Arc<dyn GpuObject>> {
        self.entries[self.owned_index(owner, root)?]
            .devices
            .iter()
            .flat_map(|d| d.channels())
            .find(|c| c.binding.handle == channel)
            .map(|c| c.binding.object.clone())
    }

    /// R615 deviceCtrlCmdFifoGetChannelList looks up channels in the
    /// requesting client, including direct channels and TSG members.
    /// Only publish the private buffer on success. A stale user handle
    /// has a per-entry sentinel, while missing hardware state is an error.
    pub(crate) fn channel_list(
        &self,
        owner: usize,
        root: u32,
        device: u32,
        list: &mut [u8],
        chid: impl Fn(&dyn GpuObject) -> Option<u32>,
    ) -> u32 {
        let i = match self.owned_device(owner, root, device) {
            Ok((i, _)) => i,
            Err(status) => return status,
        };
        if list.is_empty() || list.len() % 4 != 0 {
            return Status::InvalidArgument as u32;
        }
        for item in list.chunks_exact_mut(4) {
            let handle = word(item, 0);
            let channel = self.entries[i]
                .devices
                .iter()
                .flat_map(|d| d.channels())
                .find(|c| c.binding.handle == handle);
            let id = match channel {
                None => u32::MAX,
                Some(c) => match chid(&*c.binding.object) {
                    Some(id) if id < 4096 => id,
                    _ => return Status::InvalidState as u32,
                },
            };
            put(item, 0, id);
        }
        0
    }

    /// RmIdleChannels accepts a device or one of its subdevices. Only a
    /// C56F on that device may be translated. The registry must stay locked
    /// until RM has finished using all of the translated handles.
    pub(crate) fn visit_gr(&self, mut visit: impl FnMut(usize, &dyn GpuObject)) {
        for client in self.entries.iter() {
            for channel in client.devices.iter().flat_map(|d| d.channels()) {
                if channel.engine == 1 {
                    visit(client.owner, &*channel.binding.object);
                }
            }
        }
    }

    pub(crate) fn idle_channel(
        &self,
        owner: usize,
        root: u32,
        device: u32,
        channel: u32,
    ) -> Result<u32, u32> {
        let client = self.owned_index(owner, root).ok_or(Status::InvalidObjectHandle as u32)?;
        let dev = self.entries[client]
            .devices
            .iter()
            .find(|d| d.handle == device || d.subdevice == Some(device))
            .ok_or(Status::ObjectNotFound as u32)?;
        let ch = dev.channels()
            .find(|c| c.binding.handle == channel)
            .ok_or(Status::InvalidObjectHandle as u32)?;
        Ok(ch.binding.object.handle())
    }

    /// Resolve a live TSG under the registry lock. The GSP owns its
    /// runlist. For enable, require all members to be on the group's
    /// engine, with a live VA and any required UVM registration.
    /// Preempt and disable must still work while the group is retiring.
    pub(crate) fn channel_group(
        &self,
        owner: usize,
        root: u32,
        handle: u32,
        enable: bool,
        registered: impl Fn(&Arc<dyn GpuObject>) -> bool,
    ) -> Result<Arc<dyn GpuObject>, u32> {
        let missing = Status::InvalidObjectHandle as u32;
        let invalid = Status::InvalidState as u32;
        let client = &self.entries[self.owned_index(owner, root).ok_or(missing)?];
        let (device, group) = client.devices.iter().find_map(|d| {
            d.groups.iter().find(|g| g.binding.handle == handle).map(|g| (d, g))
        }).ok_or(missing)?;
        if enable {
            let mut active = false;
            for ch in group.channels() {
                let va = device.spaces.iter().find(|s| s.handle == ch.space).ok_or(invalid)?;
                if ch.engine != group.engine
                    || va.space.poisoned.load(Relaxed)
                    || va.space.id != ch.fifo.space_id
                    || va.gpu.is_none()
                    || (va.space.uvm && !registered(&ch.binding.object))
                {
                    return Err(invalid);
                }
                // R615 assigns an unbound member to the common runlist.
                // At least one real engine must have selected that list.
                active |= ch.children.iter().any(|e| e.child.class != 0x9072);
            }
            if !active {
                return Err(invalid);
            }
        }
        Ok(group.binding.object.clone())
    }

    /// GR_SET_CTXSW_PREEMPTION_MODE is addressed to a subdevice, not to
    /// hChannel. Both must belong to this client and to the same device.
    pub(crate) fn gr_channel(
        &self,
        owner: usize,
        root: u32,
        subdevice: u32,
        channel: u32,
    ) -> Result<Arc<dyn GpuObject>, u32> {
        let i = self
            .owned_index(owner, root)
            .ok_or(Status::InvalidObjectHandle as u32)?;
        let client = &self.entries[i];
        let j = client.subdevice_index(subdevice).map_err(|s| s as u32)?;
        // R615 also sends the enclosing TSG in hChannel. The requested
        // mode then applies to the whole group, not an arbitrary member.
        let device = &client.devices[j];
        if let Some(group) = device.groups.iter().find(|g| g.binding.handle == channel) {
            if group.engine != 1 {
                return Err(Status::NotSupported as u32);
            }
            let member = group
                .shares
                .iter()
                .flat_map(|s| s.channels.iter())
                .next()
                .ok_or(Status::InvalidState as u32)?;
            device.gr_target(member.binding.handle)?;
            return Ok(group.binding.object.clone());
        }
        let (target, _) = client.devices[j].gr_target(channel)?;
        Ok(target.binding.object.clone())
    }

    /// GR_CTXSW_ZCULL_BIND, SEPARATE_BUFFER. The caller checks hClient and
    /// mode, supplies size and alignment from the physical GR properties,
    /// and holds the registry lock across the bind and pin publication.
    /// A lost acknowledgement must quarantine the pin with the GR context.
    pub(crate) fn pin_zcull(
        &mut self,
        owner: usize,
        root: u32,
        subdevice: u32,
        channel: u32,
        va: u64,
        size: u32,
        alignment: u32,
    ) -> Result<(Arc<dyn GpuObject>, ZcullPin), u32> {
        if va == 0
            || size == 0
            || !alignment.is_power_of_two()
            || va % u64::from(alignment.max(4096)) != 0
        {
            return Err(Status::InvalidArgument as u32);
        }
        let bytes = u64::from(size).next_multiple_of(4096);
        let end = va.checked_add(bytes).ok_or(Status::InvalidLimit as u32)?;
        let i = self
            .owned_index(owner, root)
            .ok_or(Status::InvalidObjectHandle as u32)?;
        let client = &mut self.entries[i];
        let j = client.subdevice_index(subdevice).map_err(|s| s as u32)?;
        let device = &mut client.devices[j];
        let (target, space) = device.gr_target(channel)?;
        let object = target.binding.object.clone();
        let id = space.space.id;
        let pdb = space.gpu.clone().ok_or(Status::InvalidState as u32)?;
        let dma = device
            .dma
            .iter_mut()
            .find(|m| m.covers(id, &pdb, va, end))
            .ok_or(Status::InvalidOffset as u32)?;
        if dma.binding.memory.class() != LOCAL_USER {
            return Err(Status::NotSupported as u32);
        }
        let pin = ZcullPin {
            _memory: dma.binding.memory.clone(),
            _pin: dma.pin_channel()?,
        };
        Ok((object, pin))
    }

    /// Only publish a child after physical RM_ALLOC and GET_CLASS agree.
    /// NV83DE_ALLOC_PARAMETERS. Limit the session to exception filtering
    /// on the caller's own C7C0. Never resolve a foreign application client.
    pub(crate) fn allocate_exception(
        &mut self,
        owner: usize,
        data: &mut [u8],
        params: &[u8],
        allocate: impl FnOnce(Arc<dyn GpuObject>) -> Result<Arc<dyn GpuObject>, u32>,
    ) -> Result<(), Error> {
        let req = Allocation::parse(data)?;
        let result = (|| {
            if req.class != GT200_DEBUGGER {
                return Err(Status::InvalidClass as u32);
            }
            if req.input() != Some((req.params, params.len())) {
                return Err(Status::InvalidParamStruct as u32);
            }
            if word(params, 0) != 0 {
                return Err(Status::InvalidArgument as u32);
            }
            if word(params, 4) != 0 && word(params, 4) != req.root {
                return Err(Status::InsufficientPermissions as u32);
            }
            let (i, j) = self.owned_device(owner, req.root, req.parent)?;
            let client = &mut self.entries[i];
            let handle = client.object_handle(req.object).map_err(|s| s as u32)?;
            let dev = &mut client.devices[j];
            let parent = Status::InvalidObjectParent as u32;
            dev.subdevice.ok_or(parent)?;
            let engine = dev.channels_mut().filter(|c| c.engine == 1)
                .flat_map(|c| c.children.iter_mut())
                .find(|e| e.binding.handle == word(params, 8)
                    && e.binding.object.class() == 0xc7c0 && e.child.engine == 1)
                .ok_or(parent)?;
            #[cfg(not(test))]
            engine.exceptions.reserve(1, GFP_KERNEL_ACCOUNT)
                .map_err(|_| Status::InsufficientResources as u32)?;
            let object = match allocate(engine.binding.object.clone()) {
                Ok(o) if o.class() == GT200_DEBUGGER && o.handle() >> 24 == 0xd1
                    && o.handle() > engine.binding.object.handle()
                    && !engine.exceptions.iter().any(|b| b.object.handle() == o.handle()) => o,
                Ok(_) | Err(0) => return Err(Status::InvalidState as u32),
                Err(s) => return Err(s),
            };
            append(&mut engine.exceptions, GpuBinding { handle, object }).map_err(|s| s as u32)?;
            Ok(handle)
        })();
        let status = match result {
            Ok(handle) => {
                put(data, 8, handle);
                0
            }
            Err(s) => s,
        };
        put(data, req.status_offset, status);
        Ok(())
    }

    /// The caller retains EngineRequest in the physical object until FREE.
    pub(crate) fn allocate_engine(
        &mut self,
        owner: usize,
        data: &mut [u8],
        params: &mut [u8],
        allocate: impl FnOnce(EngineRequest) -> Result<(Arc<dyn GpuObject>, rm_fifo::Child, u32), u32>,
    ) -> Result<(), Error> {
        let req = Allocation::parse(data)?;
        let result = (|| {
            if !is_engine(req.class) {
                return Err(Status::InvalidClass as u32);
            }
            if req.rights != 0 || req.flags != 0 {
                return Err(Status::NotSupported as u32);
            }
            let legacy = req.legacy_compute(params);
            if (params.is_empty() && (req.params != 0 || req.params_size != 0))
                || (!legacy && !params.is_empty() && req.input() != Some((req.params, params.len())))
            {
                return Err(Status::InvalidParamStruct as u32);
            }
            let args = rm_channel::Engine::parse(req.class, if legacy { &[] } else { params })?;
            let i = self
                .owned_index(owner, req.root)
                .ok_or(Status::InvalidObjectHandle as u32)?;
            let client = &mut self.entries[i];
            let handle = client.object_handle(req.object).map_err(|s| s as u32)?;
            let channel = client
                .devices
                .iter_mut()
                .flat_map(|d| d.channels_mut())
                .find(|c| c.binding.handle == req.parent)
                .ok_or(Status::InvalidObjectParent as u32)?;
            if !args.allowed_on(channel.engine) {
                return Err(Status::NotSupported as u32);
            }
            #[cfg(not(test))]
            channel
                .children
                .reserve(1, GFP_KERNEL_ACCOUNT)
                .map_err(|_| Status::InsufficientResources as u32)?;
            let invalid = Status::InvalidState as u32;
            let (object, child, caps) = allocate(EngineRequest {
                channel: channel.binding.object.clone(),
                class: req.class,
                engine: args.engine,
                index: args.index,
            })
            .map_err(|s| if s == 0 { invalid } else { s })?;
            if object.class() != req.class
                || object.handle() >> 24 != 0xd1
                || object.handle() == channel.binding.object.handle()
                || channel
                    .children
                    .iter()
                    .any(|e| e.binding.object.handle() == object.handle())
                || child.class != req.class
                || !args.accepts(channel.engine, child.engine)
                || !child.valid()
                || (caps != 0
                    && req.class != rm_channel::DISP_SW
                    && !rm_channel::gr_class(req.class))
            {
                return Err(invalid);
            }
            append(
                &mut channel.children,
                EngineBinding {
                    events: Table::new(),
                    exceptions: Table::new(),
                    binding: GpuBinding { handle, object },
                    child,
                },
            )
            .map_err(|s| s as u32)?;
            if req.class == rm_channel::DISP_SW {
                put(params, 8, caps);
            } else if rm_channel::gr_class(req.class) && params.len() == 16 {
                put(params, 12, caps);
            }
            Ok(handle)
        })();
        let status = match result {
            Ok(handle) => {
                put(data, 8, handle);
                0
            }
            Err(s) => s,
        };
        put(data, req.status_offset, status);
        Ok(())
    }

    /// GET_CLASS is scoped to one live channel, including after reuse of
    /// a numeric object name. Only return the validated physical tuple.
    pub(crate) fn child(
        &self,
        owner: usize,
        root: u32,
        channel: u32,
        object: u32,
    ) -> Result<rm_fifo::Child, u32> {
        let missing = Status::ObjectNotFound as u32;
        let i = self.owned_index(owner, root).ok_or(missing)?;
        let parent = self.entries[i]
            .devices
            .iter()
            .flat_map(|d| d.channels())
            .find(|c| c.binding.handle == channel)
            .ok_or(missing)?;
        if object == root {
            return Err(Status::InvalidArgument as u32);
        }
        parent
            .children
            .iter()
            .find(|e| e.binding.handle == object)
            .map(|e| e.child)
            .ok_or(missing)
    }

    /// R615 kgrobjSetComputeMmio: exactly one SMSKED_MESSAGE translation
    /// for the channel owning this C7C0. Reject every memory override.
    fn map_smsked(
        &mut self,
        owner: usize,
        data: &[u8],
        req: &rm_dma::Map,
        install: impl FnOnce(SmskedBinding) -> Result<Arc<dyn DmaMapping>, u32>,
    ) -> Result<u64, u32> {
        let (i, j) = self.owned_device(owner, req.client, req.device)?;
        let d = &self.entries[i].devices[j];
        let missing = Status::InvalidObjectHandle as u32;
        let invalid = Status::InvalidState as u32;
        let range = d
            .ranges
            .iter()
            .find(|r| r.handle == req.reservation)
            .ok_or(missing)?;
        if req.size != 4096 || req.offset != 0 || word(data, 32) != 0 || address(data, 48) != 0 {
            return Err(Status::InvalidArgument as u32);
        }
        let (group, share, channel, compute) = d
            .groups
            .iter()
            .find_map(|g| {
                g.shares.iter().find_map(|s| {
                    s.channels.iter().find_map(|c| {
                        c.children
                            .iter()
                            .find(|e| e.binding.handle == req.memory)
                            .map(|e| (g, s, c, e))
                    })
                })
            })
            .ok_or(missing)?;
        if compute.child.class != 0xc7c0
            || compute.child.engine != 1
            || channel.engine != 1
            || group.engine != 1
        {
            return Err(Status::InvalidClass as u32);
        }
        let (_, space) = d.gr_target(channel.binding.handle)?;
        let gpu = space.gpu.as_ref().ok_or(invalid)?;
        // The channel may name a duplicate of the original VA space.
        // A numeric object name alone cannot establish PDB identity.
        if range.space == 0
            || range.space == u32::MAX
            || !d.spaces.iter().any(|b| {
                b.handle == range.space
                    && b.space.id == space.space.id
                    && b.gpu.as_ref().is_some_and(|p| Arc::ptr_eq(p, gpu))
            })
        {
            return Err(missing);
        }
        if d.smsked.iter().any(|m| m.compute == req.memory) {
            return Err(invalid);
        }
        let bounds = (range.offset.max(4096), range.limit);
        let va_space = space.space.clone();
        let spaces = [range.space, channel.space, channel.fifo.space, group.space];
        let channel_handle = channel.binding.handle;
        let group_handle = group.binding.handle;
        let share_handle = share.binding.handle;
        let mut binding = SmskedBinding {
            space: gpu.clone(),
            channel: channel.binding.object.clone(),
            compute: compute.binding.object.clone(),
            va: 0,
        };
        #[cfg(not(test))]
        self.entries[i].devices[j]
            .smsked
            .reserve(1, GFP_KERNEL_ACCOUNT)
            .map_err(|_| Status::InsufficientResources as u32)?;
        let reservation = self.reserve_region(
            owner,
            req.client,
            req.device,
            spaces[1],
            None,
            None,
            4096,
            4096,
            Some(bounds),
            0,
        )?;
        binding.va = reservation.offset;
        let d = &mut self.entries[i].devices[j];
        let result = install(binding)
            .map_err(nonzero_status)
            .and_then(|mapping| {
                append(
                    &mut d.smsked,
                    SmskedRecord {
                        reservation,
                        range: req.reservation,
                        compute: req.memory,
                        channel: channel_handle,
                        share: share_handle,
                        group: group_handle,
                        spaces,
                        va_space,
                        mapping: Some(mapping),
                    },
                )
                .map_err(|s| s as u32)
            });
        if let Err(s) = result {
            d.reservations.retain(|v| *v != reservation);
            return Err(s);
        }
        Ok(reservation.offset)
    }

    #[cfg(test)]
    fn map_dma(
        &mut self,
        owner: usize,
        data: &mut [u8],
        install: impl FnOnce(DmaBinding) -> Result<Arc<dyn DmaMapping>, u32>,
    ) -> Result<(), Error> {
        self.map_dma_with_smsked(owner, data, install, |_| panic!("unexpected SMSKED"))
    }

    fn map_range_heap(
        &mut self, owner: usize, req: &rm_dma::Map, data: &[u8],
        memory: Arc<dyn MemoryObject>,
        install: impl FnOnce(DmaBinding) -> Result<Arc<dyn DmaMapping>, u32>,
    ) -> Result<u64, u32> {
        if word(data, 32) & !0x8330 != 0
            || req
                .offset
                .checked_add(req.size)
                .is_none_or(|end| end > memory.size())
        {
            return Err(Status::InvalidArgument as u32);
        }
        let (i, j) = self.owned_device_or_subdevice(owner, req.client, req.device)?;
        let d = &mut self.entries[i].devices[j];
        let dev_handle = d.handle;
        let missing = Status::InvalidObjectHandle as u32;
        let range = d.ranges.iter().find(|r| r.handle == req.reservation).ok_or(missing)?;
        let space = d.spaces.iter().find(|v| v.handle == range.space).ok_or(missing)?;
        let va_space = space.space.clone();
        let gpu = space.gpu.clone().ok_or(missing)?;
        let bounds = (range.offset.max(4096), range.limit);
        let space_handle = range.space;
        let fixed_va = (address(data, 48) != 0).then(|| address(data, 48));
        let align = if fixed_va.is_some() || req.size < 65536 { 4096 } else { 65536 };
        #[cfg(not(test))]
        d.dma.reserve(1, GFP_KERNEL_ACCOUNT).map_err(|_| Status::InsufficientResources as u32)?;
        let reservation = self.reserve_region(owner, req.client, dev_handle, space_handle, None, fixed_va,
            req.size, align, Some(bounds), 0)?;
        let d = &mut self.entries[i].devices[j];
        let page_size = if req.page_size == 0 {
            default_page(&va_space, &*memory, reservation.offset, req.offset, req.size)
        } else {
            req.page_size
        };
        if page_size > 4096 && page_size != va_space.big_page {
            d.reservations.retain(|v| *v != reservation);
            return Err(Status::NotSupported as u32);
        }
        let binding = DmaBinding {
            space: gpu, space_id: reservation.space_id, memory, va: reservation.offset,
            offset: req.offset, size: req.size, page_size, sparse: false, snoop: req.snoop,
            kernel_mapping: req.kernel_mapping, virtual_kind: None,
        };
        let result = install(binding.clone()).map_err(nonzero_status).and_then(|mapping| {
            append(&mut d.dma, DmaRecord {
                range: Some(req.reservation), reservation, memory: req.memory, va_space, binding,
                mapping: Some(mapping), channel_users: None,
            }).map_err(|s| s as u32)
        });
        if let Err(status) = result {
            d.reservations.retain(|v| *v != reservation);
            return Err(status);
        }
        Ok(reservation.offset)
    }

    /// Lazily materialize the device's implicit default VA space (`handle == 0`)
    /// when a client maps into a `MEMORY_VIRTUAL` range targeting `hVASpace == 0`.
    pub(crate) fn ensure_default_space_for_map(
        &mut self,
        owner: usize,
        data: &[u8],
        create: impl FnOnce(u64, u64) -> Result<Arc<dyn GpuObject>, u32>,
    ) -> Result<(), u32> {
        let Ok(req) = rm_dma::Map::parse(data) else {
            return Ok(());
        };
        let Ok((i, j)) = self.owned_device_or_subdevice(owner, req.client, req.device) else {
            return Ok(());
        };
        let d = &self.entries[i].devices[j];
        let needs = d
            .ranges
            .iter()
            .any(|r| r.handle == req.reservation && r.space == 0)
            && !d.spaces.iter().any(|b| b.handle == 0);
        if !needs {
            return Ok(());
        }
        let end = d.default_va.end();
        let base = 1u64 << 20;
        let size = end.saturating_sub(base);
        let gpu = create(base, size)?;
        let id = self
            .last_instance
            .checked_add(1)
            .ok_or(Status::InsufficientResources as u32)?;
        let space = VaSpace {
            id,
            poisoned: AtomicBool::new(false),
            base,
            size,
            big_page: 65536,
            uvm: false,
        };
        #[cfg(not(test))]
        let space = Arc::new(space, GFP_KERNEL_ACCOUNT)
            .map_err(|_| Status::InsufficientResources as u32)?;
        #[cfg(test)]
        let space = Arc::new(space);
        let dev_handle = self.entries[i].devices[j].handle;
        append(
            &mut self.entries[i].devices[j].spaces,
            VaBinding {
                parent: dev_handle,
                handle: 0,
                space,
                gpu: Some(gpu),
            },
        )
        .map_err(|s| s as u32)?;
        self.last_instance = id;
        Ok(())
    }

    pub(crate) fn map_dma_with_smsked(
        &mut self,
        owner: usize,
        data: &mut [u8],
        install: impl FnOnce(DmaBinding) -> Result<Arc<dyn DmaMapping>, u32>,
        smsked: impl FnOnce(SmskedBinding) -> Result<Arc<dyn DmaMapping>, u32>,
    ) -> Result<(), Error> {
        if data.len() != rm_dma::MAP_SIZE {
            return Err(Error::Size);
        }
        let result = (|| {
            let req = rm_dma::Map::parse(data)?;
            let (i, j) = self.owned_device_or_subdevice(owner, req.client, req.device)?;
            let dev_handle = self.entries[i].devices[j].handle;
            if self.entries[i].devices[j]
                .ranges
                .iter()
                .any(|r| r.handle == req.reservation)
            {
                if let Some(memory) = self.heap(owner, req.client, req.device, req.memory) {
                    return self.map_range_heap(owner, &req, data, memory, install);
                }
                return self.map_smsked(owner, data, &req, smsked);
            }
            let missing = Status::InvalidObjectHandle as u32;
            let reservation = self
                .reservation(owner, req.client, dev_handle, req.reservation)
                .ok_or(missing)?;
            let memory = self
                .heap(owner, req.client, req.device, req.memory)
                .ok_or(missing)?;
            let va = req.resolve(reservation.offset, reservation.size, memory.size())?;
            let device = &mut self.entries[i].devices[j];
            let space = device
                .spaces
                .iter()
                .find(|b| b.handle == reservation.space && b.space.id == reservation.space_id)
                .ok_or(missing)?;
            if space.space.poisoned.load(Relaxed) {
                return Err(Status::InvalidState as u32);
            }
            let sparse = device.sparse.iter().find(|r| r.reservation == reservation);
            let page_size = if let Some(record) = sparse {
                if req.page_size != 0 && req.page_size != record.page_size {
                    return Err(Status::InvalidArgument as u32);
                }
                if (va | req.size | req.offset) & (u64::from(record.page_size) - 1) != 0 {
                    return Err(Status::InvalidArgument as u32);
                }
                record.page_size
            } else if req.page_size == 0 {
                default_page(&space.space, &*memory, va, req.offset, req.size)
            } else {
                req.page_size
            };
            if page_size > 4096 && page_size != space.space.big_page {
                return Err(Status::NotSupported as u32);
            }
            // reserve_va already excludes every other reservation across
            // all aliases. Only this reservation can contain a collision.
            if device.dma.iter().any(|m| {
                m.reservation == reservation
                    && m.binding.va < va + req.size
                    && va < m.binding.va + m.binding.size
            }) {
                return Err(Status::InvalidState as u32);
            }
            let binding = DmaBinding {
                space: space.gpu.clone().ok_or(Status::InvalidState as u32)?,
                space_id: reservation.space_id,
                memory,
                va,
                offset: req.offset,
                size: req.size,
                page_size,
                sparse: sparse.is_some(),
                snoop: req.snoop,
                kernel_mapping: req.kernel_mapping,
                virtual_kind: req.virtual_kind.then_some(reservation.page_kind),
            };
            // Allocate registry storage before making any PTE visible.
            #[cfg(not(test))]
            device
                .dma
                .reserve(1, GFP_KERNEL_ACCOUNT)
                .map_err(|_| Status::InsufficientResources as u32)?;
            let mapping = install(binding.clone()).map_err(|s| {
                if s == 0 {
                    Status::InvalidState as u32
                } else {
                    s
                }
            })?;
            append(
                &mut device.dma,
                DmaRecord {
                    range: None,
                    reservation,
                    memory: req.memory,
                    va_space: space.space.clone(),
                    binding,
                    mapping: Some(mapping),
                    channel_users: None,
                },
            )
            .map_err(|s| s as u32)?;
            Ok(va)
        })();
        let status = match result {
            Ok(va) => {
                data[48..56].copy_from_slice(&va.to_le_bytes());
                0
            }
            Err(s) => s,
        };
        put(data, 56, status);
        Ok(())
    }

    pub(crate) fn unmap_dma(&mut self, owner: usize, data: &mut [u8]) -> Result<(), Error> {
        if data.len() != rm_dma::UNMAP_SIZE {
            return Err(Error::Size);
        }
        let result = (|| {
            let req = rm_dma::Unmap::parse(data)?;
            let (i, j) = self.owned_device_or_subdevice(owner, req.client, req.device)?;
            let device = &mut self.entries[i].devices[j];
            if device.ranges.iter().any(|r| r.handle == req.reservation) {
                if let Some(index) = device.dma.iter().position(|m|
                    m.range == Some(req.reservation) && m.binding.va == req.va)
                {
                    let m = &mut device.dma[index];
                    if (req.memory != 0 && req.memory != m.memory) ||
                        (req.size != 0 && req.size != m.binding.size) || m.in_use() {
                        return Err(Status::InvalidArgument as u32);
                    }
                    m.detach()?;
                    device.reservations.retain(|v| *v != m.reservation);
                    let _ = device.dma.remove(index);
                    return Ok(());
                }
                // NVOS47 in the R615 ICD specifies just hDma and the exact
                // returned VA. Never allow partial or mismatched unmaps.
                if req.size != 0 || req.memory != 0 {
                    return Err(Status::InvalidArgument as u32);
                }
                let i = device
                    .smsked
                    .iter()
                    .position(|m| m.range == req.reservation && m.reservation.offset == req.va)
                    .ok_or(Status::ObjectNotFound as u32)?;
                return device.remove_smsked(i);
            }
            let index = device.dma.iter().position(|m| {
                m.reservation.handle == req.reservation
                    && m.binding.va == req.va
                    && (req.memory == 0 || m.memory == req.memory)
            });
            let Some(index) = index else {
                let record = device
                    .sparse
                    .iter()
                    .find(|s| s.reservation.handle == req.reservation && req.memory == 0)
                    .ok_or(Status::ObjectNotFound as u32)?;
                let r = record.reservation;
                let end = req
                    .va
                    .checked_add(req.size)
                    .ok_or(Status::InvalidLimit as u32)?;
                if req.va < r.offset
                    || end > r.offset + r.size
                    || req.size == 0
                    || (req.va | req.size) & (u64::from(record.page_size) - 1) != 0
                {
                    return Err(Status::InvalidArgument as u32);
                }
                if record.space.poisoned.load(Relaxed)
                    || device.dma.iter().any(|m| {
                        m.reservation == r
                            && m.binding.va < end
                            && req.va < m.binding.va + m.binding.size
                    })
                {
                    return Err(Status::InvalidState as u32);
                }
                return record
                    .mapping
                    .as_ref()
                    .ok_or(Status::InvalidState as u32)?
                    .unmap(req.va, req.size)
                    .map_err(nonzero_status);
            };
            if device.dma[index].in_use() {
                return Err(Status::InvalidState as u32);
            }
            let mappings = &mut device.dma;
            // NVOS47 size zero means the entire mapping at dmaOffset.
            // Splitting an existing physical pin is not yet supported.
            if req.size != 0 && req.size != mappings[index].binding.size {
                return Err(Status::NotSupported as u32);
            }
            mappings[index].detach()?;
            let _ = mappings.remove(index);
            Ok(())
        })();
        put(data, 40, result.err().unwrap_or(0));
        Ok(())
    }

    /// ctrl503c.h. Local bookkeeping only. No page export or peer mapping.
    pub(crate) fn p2p_control(
        &mut self,
        owner: usize,
        root: u32,
        object: u32,
        cmd: u32,
        params: &mut [u8],
    ) -> u32 {
        let Some(i) = self.owned_index(owner, root) else {
            return Status::InvalidObjectHandle as u32;
        };
        let client = &mut self.entries[i];
        let Some(j) = client.devices.iter().position(|d| {
            d.p2p.as_ref().is_some_and(|p| p.handle == object)
        }) else {
            return Status::InvalidObjectHandle as u32;
        };
        let register = match (cmd, params.len()) {
            (0x503c0102, 16) => true,
            (0x503c0103, 4) => false,
            (0x503c0104, 32) | (0x503c0105, 4) => {
                let device = &mut client.devices[j];
                let Some(p) = device.p2p.as_mut() else {
                    return Status::InvalidObjectHandle as u32;
                };
                return if cmd == 0x503c0104 {
                    p.register_vidmem(&device.heap, params).err().unwrap_or(Status::Ok) as u32
                } else {
                    p.unregister_vidmem(word(params, 0)) as u32
                };
            }
            (0x503c0102..=0x503c0105, _) => return Status::InvalidParamStruct as u32,
            _ => return Status::NotSupported as u32,
        };
        let handle = word(params, 0);
        if register {
            let Some(va) = client.devices[j].spaces.iter().find(|v| v.handle == handle) else {
                return Status::InvalidObjectHandle as u32;
            };
            if va.space.poisoned.load(Relaxed) {
                return Status::InvalidState as u32;
            }
        }
        // Allocate from the R615 token range. Handles may be arbitrary
        // client-chosen numbers, so check live token values for collisions.
        let mut used = [false; 256];
        if register {
            for p in client.devices.iter().filter_map(|d| d.p2p.as_ref()) {
                for token in p.spaces.iter().filter_map(|s| s.token) {
                    used[(token - 0xfe00) as usize] = true;
                }
            }
        }
        let Some(p) = client.devices[j].p2p.as_mut() else {
            return Status::InvalidObjectHandle as u32;
        };
        let entry = p.spaces.iter_mut().find(|s| s.handle == handle);
        if !register {
            return if entry.and_then(|s| s.token.take()).is_some() {
                0
            } else {
                Status::ObjectNotFound as u32
            };
        }
        if entry.as_ref().is_some_and(|s| s.token.is_some()) {
            return Status::DuplicateName as u32;
        }
        let Some(index) = used.iter().position(|&occupied| !occupied) else {
            return Status::InsufficientResources as u32;
        };
        let token = 0xfe00 + index as u32;
        if let Some(s) = entry {
            s.token = Some(token);
        } else if let Err(status) = append(&mut p.spaces, P2pSpace { handle, token: Some(token) }) {
            return status as u32;
        }
        params[8..16].copy_from_slice(&u64::from(token).to_le_bytes());
        0
    }

    pub(crate) fn write_va(
        &self,
        owner: usize,
        root: u32,
        object: u32,
        params: &mut [u8],
    ) -> Result<(), Error> {
        if params.len() == 128 {
            let client = &self.entries[self.owned_index(owner, root).ok_or(Error::Handle)?];
            let r = client
                .devices
                .iter()
                .flat_map(|d| d.reservations.iter())
                .find(|r| object != 0 && r.handle == object && r.space == word(params, 108))
                .ok_or(Error::Handle)?;
            // Same pitch format and uncompressed virtual attributes as
            // NVOS32.AllocSize. The limit is relative, inclusive.
            let attr = word(params, 24);
            let attr2 = word(params, 28);
            put(params, 24, attr | 0x1600_0000);
            put(params, 28, if attr2 == 0 { 5 } else { attr2 | 1 });
            put(params, 32, 6);
            put(params, 40, 0);
            params[64..72].copy_from_slice(&r.size.to_le_bytes());
            params[80..88].copy_from_slice(&r.offset.to_le_bytes());
            params[88..96].copy_from_slice(&(r.size - 1).to_le_bytes());
            params[96..104].fill(0);
            return Ok(());
        }
        if params.len() == 24 {
            let client = &self.entries[self.owned_index(owner, root).ok_or(Error::Handle)?];
            let range = client
                .devices
                .iter()
                .flat_map(|d| d.ranges.iter())
                .find(|r| r.handle == object)
                .ok_or(Error::Handle)?;
            params[..8].copy_from_slice(&range.offset.to_le_bytes());
            params[8..16].copy_from_slice(&range.limit.to_le_bytes());
            return Ok(());
        }
        if params.len() != 56 {
            return Err(Error::Size);
        }
        let i = self.owned_index(owner, root).ok_or(Error::Handle)?;
        let space = self.entries[i].space(object).ok_or(Error::Handle)?;
        params[8..16].copy_from_slice(&space.size.to_le_bytes());
        params[40..48].copy_from_slice(&space.base.to_le_bytes());
        Ok(())
    }

    pub(crate) fn has_device(&self) -> bool {
        self.entries.iter().any(|c| !c.devices.is_empty())
    }

    /// The caller resolves the registered control file and verifies that
    /// fget(fd) is the very GPU file on which the ioctl arrived.
    pub(crate) fn os_event(
        &mut self,
        owner: usize,
        file: usize,
        fd: u32,
        queue: &Arc<rm_event::Queue>,
        cmd: u8,
        data: &mut [u8],
    ) -> Result<(), Error> {
        if data.len() != 16 {
            return Err(Error::Size);
        }
        let result = (|| {
            if owner == file || file == 0 || fd > i32::MAX as u32 || word(data, 8) != fd {
                return Err(Status::InvalidArgument as u32);
            }
            // NV_ESC_ALLOC_OS_EVENT accepts both the device used by
            // Vulkan and its subdevice used by CUDA. Resolve that alias
            // only in the owning client's namespace, only for OS events.
            let root = word(data, 0);
            let target = word(data, 4);
            let i = self.owned_index(owner, root).ok_or(Status::InvalidObjectHandle as u32)?;
            let j = self.entries[i].devices.iter()
                .position(|d| d.subdevice == Some(target))
                .map_or_else(|| self.owned_device(owner, root, target).map(|(_, j)| j), Ok)?;
            let devices = &mut self.entries[i].devices;
            match cmd {
                rm_event::ALLOC_OS_EVENT => {
                    if devices
                        .iter()
                        .flat_map(|d| d.os_events.iter())
                        .any(|e| e.fd == fd || e.file == file)
                    {
                        return Err(Status::InsufficientResources as u32);
                    }
                    let endpoint = rm_event::Endpoint::new(queue)?;
                    append(&mut devices[j].os_events, OsEvent { file, fd, endpoint })
                        .map_err(|s| s as u32)
                }
                rm_event::FREE_OS_EVENT => {
                    let events = &mut devices[j].os_events;
                    let i = events
                        .iter()
                        .position(|e| e.file == file && e.fd == fd)
                        .ok_or(0x28u32)?;
                    let _ = events.remove(i);
                    Ok(())
                }
                _ => Err(Status::NotSupported as u32),
            }
        })();
        put(data, 12, result.err().unwrap_or(0));
        Ok(())
    }

    pub(crate) fn allocate_event(
        &mut self,
        owner: usize,
        file: usize,
        data: &mut [u8],
        params: &[u8],
        subscribe: impl FnOnce(EventRequest) -> Result<Arc<dyn rm_event::Subscription>, u32>,
    ) -> Result<(), Error> {
        let req = Allocation::parse(data)?;
        let result = (|| {
            if !matches!(req.class, rm_event::EVENT | rm_event::EVENT_OS) {
                return Err(Status::InvalidClass as u32);
            }
            if req.input() != Some((req.params, params.len())) {
                return Err(Status::InvalidParamStruct as u32);
            }
            let args = rm_event::Event::parse(req.class, req.root, req.parent, params)?;
            let i = self
                .owned_index(owner, req.root)
                .ok_or(Status::InvalidObjectHandle as u32)?;
            let client = &mut self.entries[i];
            let handle = client.object_handle(req.object).map_err(|s| s as u32)?;
            let (device, mut signal) = client
                .devices
                .iter_mut()
                .find_map(|d| {
                    let e = d
                        .os_events
                        .iter()
                        .find(|e| e.fd == args.fd && (owner == file || e.file == file))?;
                    let signal = e.endpoint.signal(handle, args);
                    Some((d, signal))
                })
                .ok_or(Status::ObjectNotFound as u32)?;
            let (events, source) = if device.subdevice == Some(req.parent) {
                (&mut device.events, None)
            } else {
                let engine = device
                    .channels_mut()
                    .flat_map(|c| c.children.iter_mut())
                    .find(|e| e.binding.handle == req.parent)
                    .ok_or(Status::InvalidObjectParent as u32)?;
                // Gate on the pinned physical source, never on a class
                // or an engine operand supplied in the event payload.
                match engine.binding.object.class() {
                    rm_channel::DISP_SW if !args.nonstall && args.index == 9 => (),
                    0xc7c0 if args.compute() => (),
                    rm_channel::DISP_SW | 0xc7c0 => return Err(Status::NotSupported as u32),
                    _ => return Err(Status::InvalidObjectParent as u32),
                }
                (&mut engine.events, Some(engine.binding.object.clone()))
            };
            #[cfg(not(test))]
            events
                .reserve(1, GFP_KERNEL_ACCOUNT)
                .map_err(|_| Status::InsufficientResources as u32)?;
            let nonstall = if args.nonstall {
                let inherit = events
                    .iter()
                    .filter_map(|e| e.nonstall.as_ref())
                    .find(|s| s.matches(args.index));
                Some(signal.nonstall(inherit)?)
            } else {
                None
            };
            let subscription = subscribe(EventRequest {
                source,
                index: args.index,
                nonstall: args.nonstall,
                signal,
            })
            .map_err(|s| {
                if s == 0 {
                    Status::InvalidState as u32
                } else {
                    s
                }
            })?;
            append(
                events,
                EventBinding {
                    handle,
                    nonstall,
                    _subscription: subscription,
                },
            )
            .map_err(|s| s as u32)?;
            Ok(handle)
        })();
        let status = match result {
            Ok(handle) => {
                put(data, 8, handle);
                0
            }
            Err(s) => s,
        };
        put(data, req.status_offset, status);
        Ok(())
    }

    /// NV2080_CTRL_EVENT_SET_NOTIFICATION and SET_TRIGGER_FIFO. HOST
    /// nonstall listeners are local to the originating client/subdevice.
    pub(crate) fn event_control(
        &self,
        owner: usize,
        root: u32,
        subdevice: u32,
        cmd: u32,
        params: &[u8],
    ) -> u32 {
        let Some(i) = self.owned_index(owner, root) else {
            return Status::InvalidObjectHandle as u32;
        };
        let client = &self.entries[i];
        let j = match client.subdevice_index(subdevice) {
            Ok(j) => j,
            Err(s) => return s as u32,
        };
        let events = &client.devices[j].events;
        match rm_event::Action::parse(cmd, params) {
            Err(status) => return status,
            Ok(rm_event::Action::Set(index, action)) => {
                let listeners = || {
                    events
                        .iter()
                        .filter_map(|e| e.nonstall.as_ref())
                        .filter(|s| s.matches(index))
                };
                if listeners().next().is_none() || (action != 0 && listeners().any(|s| s.armed())) {
                    return Status::InvalidState as u32;
                }
                for s in listeners() {
                    s.set_action(action);
                }
            }
            Ok(rm_event::Action::Trigger(handle)) => {
                let mut found = false;
                for event in events.iter().filter(|e| handle == 0 || e.handle == handle) {
                    if let Some(signal) = event
                        .nonstall
                        .as_ref()
                        .filter(|s| s.matches(rm_event::FIFO_EVENT_MTHD))
                    {
                        signal.post(0, 0);
                        found = true;
                    }
                }
                if !found && handle != 0 {
                    return Status::InvalidObjectHandle as u32;
                }
            }
        }
        0
    }

    pub(crate) fn close(&mut self, owner: usize) {
        self.entries.retain(|c| c.owner != owner);
        for dev in self.entries.iter_mut().flat_map(|c| c.devices.iter_mut()) {
            dev.os_events.retain(|e| e.file != owner);
        }
    }

    fn insert(&mut self, owner: usize, parent: u32) -> Result<u32, Status> {
        // Like R615, advance the global cursor by one, following collisions
        // within a bucket in increments of 1024. Never cross into the GSP
        // internal handle range, even when the 20-bit cursor wraps.
        for offset in 0..BUCKETS {
            let start = (self.next + offset) % INDEX_COUNT;
            let mut index = start;
            while index < INDEX_COUNT {
                let handle = CLIENT_BASE | index;
                let Err(pos) = self.find(handle) else {
                    index += BUCKETS;
                    continue;
                };
                if parent != 0 && parent != handle {
                    return Err(Status::ObjectNotFound);
                }
                let entry = Client {
                    owner,
                    pid_rights: None,
                    handle,
                    devices: Table::new(),
                    next_object: 0,
                };
                append(&mut self.entries, entry)?;
                // In the usual monotonic case this is a one-element slice.
                self.entries[pos..].rotate_right(1);
                self.next = (start + 1) % INDEX_COUNT;
                return Ok(handle);
            }
        }
        Err(Status::InsufficientResources)
    }

    fn allocate_child(
        &mut self,
        i: usize,
        request: &Allocation,
        params: &[u8],
    ) -> Result<u32, Status> {
        if !matches!(
            request.class,
            DEVICE | SUBDEVICE | DISPLAY | VA_SPACE | MEMORY_VIRTUAL | USERMODE_A
                | TURING_USERMODE_A | RUSD | THIRD_PARTY_P2P
        ) || request.rights != 0
            || request.flags != 0
        {
            return Err(Status::NotSupported);
        }
        if request.params == 0 {
            if !params.is_empty() || request.params_size != 0 {
                return Err(Status::InvalidParamStruct);
            }
        } else if request.input() != Some((request.params, params.len())) {
            return Err(Status::InvalidParamStruct);
        }
        if request.class == RUSD {
            // gpu_user_shared_data.c shares one read-only memdesc across
            // all subdevices. Polling needs a live SET_DATA_POLL backend.
            if params.len() != 8 {
                return Err(Status::InvalidParamStruct);
            }
            if address(params, 0) != 0 {
                return Err(Status::NotSupported);
            }
            let client = &mut self.entries[i];
            let device = client.subdevice_index(request.parent)?;
            let handle = client.object_handle(request.object)?;
            if self.shared_data.is_none() {
                self.shared_data = Some(SystemMemory::new()?);
            }
            append(&mut client.devices[device].rusd, handle)?;
            return Ok(handle);
        }
        if request.class != DEVICE {
            return self.entries[i].allocate(request, params, &mut self.last_instance);
        }

        let client = &self.entries[i];
        if client.class(request.parent).ok_or(Status::ObjectNotFound)? != ROOT_CLIENT {
            return Err(Status::InvalidObjectParent);
        }
        // NV0080_ALLOC_PARAMETERS is optional. Only the exact 56-byte copy
        // or the null-pointer defaults can pass the checks above.
        let params = if params.is_empty() { &[0; 56] } else { params };
        let mut policy = VaPolicy::parse(params)?;
        let mode = word(params, 48);
        if mode > 2 {
            return Err(Status::InvalidArgument);
        }
        let share = word(params, 4);
        let default_va = if share == 0 || share == client.handle {
            // A null share uses the GPU's default geometry. Only a
            // self-share requests a new space with custom limits.
            if share == 0 {
                policy.flags &= !VaPolicy::SIZE;
            }
            #[cfg(not(test))]
            let va =
                Arc::new(policy, GFP_KERNEL_ACCOUNT).map_err(|_| Status::InsufficientResources)?;
            #[cfg(test)]
            let va = Arc::new(policy);
            va
        } else {
            // deviceGetByInstance selects the first device for this GPU.
            // We expose only instance 0. Resolve the concrete policy now
            // under the registry lock, never by a saved numeric handle.
            let source = self
                .owned_index(client.owner, share)
                .ok_or(Status::InvalidObjectHandle)?;
            self.entries[source]
                .devices
                .first()
                .ok_or(Status::ObjectNotFound)?
                .default_va
                .clone()
        };
        let client = &mut self.entries[i];
        let handle = client.object_handle(request.object)?;
        append(
            &mut client.devices,
            Device {
                handle,
                subdevice: None,
                compute_reservation: false,
                cuda_limit: None,
                cuda_boost: None,
                p2p: None,
                display: None,
                mode,
                default_va,
                os_events: Table::new(),
                events: Table::new(),
                mappers: Table::new(),
                surfaces: Table::new(),
                groups: Table::new(),
                direct_channels: Table::new(),
                dma: Table::new(),
                smsked: Table::new(),
                sparse: Table::new(),
                reservations: Table::new(),
                spaces: Table::new(),
                notifiers: Table::new(),
                heap: Table::new(),
                memory: Table::new(),
                ranges: Table::new(),
                apertures: Table::new(),
                physical: Table::new(),
                rusd: Table::new(),
            },
        )?;
        Ok(handle)
    }

    #[cfg(test)]
    fn allocate(&mut self, owner: usize, data: &mut [u8]) -> Result<(), Error> {
        self.allocate_with(owner, data, &[])
    }

    /// Only params[8..12] of a successful CONTEXT_SHARE is output.
    /// Keep the registry locked across allocation, but never across uaccess.
    pub(crate) fn allocate_fifo(
        &mut self,
        owner: usize,
        data: &mut [u8],
        params: &mut [u8],
        mut alloc: impl FnMut(FifoRequest) -> Result<Arc<dyn GpuObject>, u32>,
    ) -> Result<(), Error> {
        let req = Allocation::parse(data)?;
        let result = self.bind_fifo(owner, &req, params, &mut alloc);
        let status = match result {
            Ok(handle) => {
                put(data, 8, handle);
                0
            }
            Err(status) => status,
        };
        put(data, req.status_offset, status);
        Ok(())
    }

    fn bind_fifo(
        &mut self,
        owner: usize,
        req: &Allocation,
        params: &mut [u8],
        alloc: &mut impl FnMut(FifoRequest) -> Result<Arc<dyn GpuObject>, u32>,
    ) -> Result<u32, u32> {
        if !matches!(req.class, CHANNEL_GROUP | CONTEXT_SHARE) || req.flags != 0 || req.rights != 0
        {
            return Err(Status::NotSupported as u32);
        }
        if req.input() != Some((req.params, params.len())) {
            return Err(Status::InvalidParamStruct as u32);
        }
        let missing = Status::InvalidObjectHandle as u32;
        let index = self.owned_index(owner, req.root).ok_or(missing)?;
        let client = &mut self.entries[index];
        let parent = client
            .class(req.parent)
            .ok_or(Status::ObjectNotFound as u32)?;
        let handle = client
            .object_handle(req.object)
            .map_err(|status| status as u32)?;
        let (device, share, va) = match (req.class, parent) {
            (CHANNEL_GROUP, DEVICE) => {
                // R615 kernel_channel_group_api.c: no notifier handles,
                // vGPU plugin, TSG ID or private flags from the caller.
                if address(params, 0) != 0 || params[16..].iter().any(|&b| b != 0) {
                    return Err(Status::NotSupported as u32);
                }
                if !matches!(word(params, 12), 1 | 9..=12 | 19 | 27 | 51) {
                    return Err(Status::NotSupported as u32);
                }
                let device = client
                    .devices
                    .iter_mut()
                    .find(|d| d.handle == req.parent)
                    .ok_or(missing)?;
                let va = word(params, 8);
                if va == 0 && device.mode != 2 {
                    return Err(Status::NotSupported as u32);
                }
                (device, None, va)
            }
            (CONTEXT_SHARE, CHANNEL_GROUP) => {
                let (d, g) = client
                    .devices
                    .iter()
                    .enumerate()
                    .find_map(|(i, d)| {
                        d.groups
                            .iter()
                            .position(|g| g.binding.handle == req.parent)
                            .map(|g| (i, g))
                    })
                    .ok_or(missing)?;
                let device = &mut client.devices[d];
                let group = &device.groups[g];
                if !group.legacy.is_empty() {
                    return Err(Status::InvalidState as u32);
                }
                let va = word(params, 0);
                if va == 0 {
                    // Never bind userspace to Core's default VA.
                    return Err(Status::NotSupported as u32);
                }
                let flags = word(params, 4);
                let subctx = group.subctx(flags, word(params, 8))?;
                (device, Some((g, flags, subctx)), va)
            }
            _ => return Err(Status::InvalidObjectParent as u32),
        };

        // Resolve hVASpace on this device only. A second alias created
        // before or after this operation must reuse the very same PDB.
        let mut new_space = None;
        let space = if va == 0 {
            0 // MULTIPLE_VASPACES group, requires a subsequent explicit share
        } else {
            let binding = device
                .spaces
                .iter()
                .find(|b| b.handle == va)
                .ok_or(missing)?;
            let v = &binding.space;
            if v.poisoned.load(Relaxed) {
                return Err(Status::InvalidState as u32);
            }
            if let Some((g, _, _)) = share {
                let parent_va = device.groups[g].space;
                if parent_va != 0
                    && !device
                        .spaces
                        .iter()
                        .any(|b| b.handle == parent_va && b.space.id == v.id)
                {
                    return Err(Status::NotSupported as u32);
                }
            }
            if let Some(obj) = &binding.gpu {
                obj.handle()
            } else {
                let object = FifoRequest::Space {
                    id: v.id,
                    base: v.base,
                    size: v.size,
                    big_page: v.big_page,
                    faulting: v.uvm,
                }
                .create(alloc)?;
                let name = object.handle();
                new_space = Some((v.id, object));
                name
            }
        };
        if let Some((g, flags, subctx)) = share {
            let group = &mut device.groups[g];
            let object = FifoRequest::Share {
                group: group.binding.object.handle(),
                space,
                flags,
                subctx,
            }
            .create(alloc)?;
            append(
                &mut group.shares,
                ContextShare {
                    channels: Table::new(),
                    binding: GpuBinding { handle, object },
                    space: va,
                    subctx,
                },
            )
            .map_err(|s| s as u32)?;
            put(params, 8, subctx);
        } else {
            let engine = word(params, 12);
            let object = FifoRequest::Group { space, engine }.create(alloc)?;
            append(
                &mut device.groups,
                FifoGroup {
                    shares: Table::new(),
                    legacy: Table::new(),
                    binding: GpuBinding { handle, object },
                    engine,
                    space: va,
                },
            )
            .map_err(|s| s as u32)?;
        }
        // Commit the physical VA only after its first child succeeded.
        if let Some((id, object)) = new_space {
            for binding in self
                .entries
                .iter_mut()
                .flat_map(|c| c.devices.iter_mut())
                .flat_map(|d| d.spaces.iter_mut())
            {
                if binding.space.id == id {
                    binding.gpu = Some(object.clone());
                }
            }
        }
        Ok(handle)
    }

    #[cfg_attr(not(test), allow(dead_code))] // consumed by the C56F allocator
    pub(crate) fn fifo_context(
        &self,
        owner: usize,
        root: u32,
        group: u32,
        share: u32,
    ) -> Option<FifoContext<'_>> {
        let client = &self.entries[self.owned_index(owner, root)?];
        let group = client
            .devices
            .iter()
            .flat_map(|d| d.groups.iter())
            .find(|g| g.binding.handle == group)?;
        let share = group.shares.iter().find(|s| s.binding.handle == share)?;
        let va = client.va_binding(share.space)?;
        if va.space.poisoned.load(Relaxed) {
            return None;
        }
        Some(FifoContext {
            group: &*group.binding.object,
            share: &*share.binding.object,
            space: &**va.gpu.as_ref()?,
            space_id: va.space.id,
            engine: group.engine,
            subctx: share.subctx,
        })
    }

    pub(crate) fn allocate_with(
        &mut self,
        owner: usize,
        data: &mut [u8],
        params: &[u8],
    ) -> Result<(), Error> {
        self.allocate_with_gpu(owner, data, params, |_| Err(Status::NotSupported as u32))
    }

    /// Same ABI as allocate_with. Only ZBC and BINAPI can invoke alloc,
    /// after validating the parent, namespace and complete request.
    pub(crate) fn allocate_with_gpu(
        &mut self,
        owner: usize,
        data: &mut [u8],
        params: &[u8],
        alloc: impl FnOnce(u32) -> Result<Arc<dyn GpuObject>, u32>,
    ) -> Result<(), Error> {
        let request = Allocation::parse(data)?;
        let result = if !matches!(request.class, ROOT | ROOT_NON_PRIV | ROOT_CLIENT) {
            self.owned_index(owner, request.root)
                .ok_or(Status::InvalidObjectHandle as u32)
                .and_then(|i| match request.class {
                    ZBC | BINAPI => self.entries[i].allocate_gpu(&request, params, alloc),
                    NV50_MEMORY_VIRTUAL => self.allocate_virtual(owner, &request, params),
                    _ => self
                        .allocate_child(i, &request, params)
                        .map_err(|status| status as u32),
                })
        } else {
            // escape.c always forces a user allocation to NV01_ROOT_CLIENT.
            put(data, 12, ROOT_CLIENT);
            if owner == 0 || request.root != 0 {
                Err(Status::InvalidArgument)
            } else if request.params != 0 || request.rights != 0 || request.flags != 0 {
                // resource_list.h permits an optional output NvHandle. Never
                // report success without writing it, or ignore access rights.
                Err(Status::NotSupported)
            } else if request.params_size != 0 || !params.is_empty() {
                Err(Status::InvalidArgument)
            } else {
                self.insert(owner, request.parent)
            }
            .map_err(|status| status as u32)
        };
        let status = match result {
            Ok(handle) => {
                put(data, 8, handle);
                Status::Ok as u32
            }
            Err(status) => status,
        };
        put(data, request.status_offset, status);
        Ok(())
    }

    /// nv_ioctl_nvos02_parameters_with_fd. The node resolves the GPU
    /// file's registered control file and passes its key as owner.
    /// bar0 and fb are lengths in bytes, never host physical addresses.
    pub(crate) fn alloc_memory(
        &mut self,
        owner: usize,
        data: &mut [u8],
        bar0: u64,
        fb: u64,
    ) -> Result<(), Error> {
        if data.len() != 56 {
            return Err(Error::Size);
        }
        let result = self
            .owned_index(owner, word(data, 0))
            .ok_or(Status::InvalidObjectHandle)
            .and_then(|i| self.entries[i].alloc_aperture(data, bar0, fb));
        let status = match result {
            Ok(limit) => {
                data[32..40].copy_from_slice(&limit.to_le_bytes());
                Status::Ok
            }
            Err(status) => status,
        };
        put(data, 40, status as u32);
        Ok(())
    }

    // The fd at +48 is a destination for an immediate mapping. Only the
    // caller holding a checked file reference can authorize the allocation.
    // The page-aligned cookie is a fresh identifier, never a CPU/DMA address.
    fn alloc_mapped_page(&mut self, owner: usize, data: &[u8]) -> Result<u64, Status> {
        let i = self
            .owned_index(owner, word(data, 0))
            .ok_or(Status::InvalidObjectHandle)?;
        let client = &mut self.entries[i];
        if word(data, 12) != SYSTEM_MEMORY {
            return Err(Status::InvalidClass);
        }
        // NVOS02: PCI, non-contiguous, write combine, default immediate map.
        if word(data, 16) != 0x2010 {
            return Err(Status::InvalidFlags);
        }
        if address(data, 24) != 0 || word(data, 48) > i32::MAX as u32 {
            return Err(Status::InvalidArgument);
        }
        if address(data, 32) != 4095 {
            return Err(Status::InvalidLimit);
        }
        let parent = word(data, 4);
        let device = client
            .devices
            .iter()
            .position(|d| d.handle == parent)
            .ok_or_else(|| {
                if client.class(parent).is_some() {
                    Status::InvalidObjectParent
                } else {
                    Status::ObjectNotFound
                }
            })?;
        let requested = word(data, 8);
        if requested == 0 {
            return Err(Status::InvalidObjectHandle);
        }
        let handle = client.object_handle(requested)?;
        let instance = self
            .last_instance
            .checked_add(1)
            .ok_or(Status::InsufficientResources)?;
        let token = instance
            .checked_mul(4096)
            .ok_or(Status::InsufficientResources)?;
        let backing = SystemMemory::new()?;
        append(
            &mut client.devices[device].memory,
            MemoryBinding {
                handle,
                backing,
                token: Some(token),
            },
        )?;
        self.last_instance = instance;
        Ok(token)
    }

    pub(crate) fn alloc_system_memory(
        &mut self,
        owner: usize,
        data: &mut [u8],
    ) -> Result<(), Error> {
        if data.len() != 56 {
            return Err(Error::Size);
        }
        let status = match self.alloc_mapped_page(owner, data) {
            Ok(token) => {
                data[24..32].copy_from_slice(&token.to_le_bytes());
                Status::Ok
            }
            Err(status) => status,
        };
        put(data, 40, status as u32);
        Ok(())
    }

    /// Validate the complete NVOS02 mapping identity, including handle
    /// reuse. An NVOS32 allocation or a shared RUSD page never matches.
    pub(crate) fn sysmem(
        &self,
        owner: usize,
        root: u32,
        device: u32,
        object: u32,
        token: u64,
    ) -> Option<Arc<SystemMemory>> {
        self.entries[self.owned_index(owner, root)?]
            .devices
            .iter()
            .find(|d| d.handle == device)?
            .memory
            .iter()
            .find(|m| m.handle == object && m.token == Some(token))
            .map(|m| m.backing.clone())
    }

    pub(crate) fn system_memory(
        &self,
        owner: usize,
        root: u32,
        handle: u32,
    ) -> Option<Arc<SystemMemory>> {
        self.entries[self.owned_index(owner, root)?]
            .devices
            .iter()
            .flat_map(|d| d.memory.iter())
            .find(|m| m.handle == handle)
            .map(|m| m.backing.clone())
    }

    /// NVOS32 legacy allocation, rmapi_deprecated_vidheapctrl.c and
    /// system_mem.c. Never return CPU, PCI or kernel addresses to userspace.
    pub(crate) fn vid_heap_control(&mut self, owner: usize, data: &mut [u8]) -> Result<(), Error> {
        if data.len() != 184 {
            return Err(Error::Size);
        }
        let status = if word(data, 8) != 2 {
            Status::NotSupported
        } else {
            let allocation = self
                .owned_index(owner, word(data, 0))
                .ok_or(Status::InvalidObjectHandle)
                .and_then(|i| self.entries[i].alloc_system_page(data));
            match allocation {
                Ok(handle) => {
                    data[24..40].fill(0); // total and free are unused for ALLOC_SIZE
                    put(data, 44, handle);
                    put(data, 68, 0); // no zcull coverage
                    put(data, 72, 256); // legacy partitionStride
                    data[104..128].fill(0); // offset, limit and CPU address
                    put(data, 112, 4095); // inclusive limit
                    Status::Ok
                }
                Err(status) => status,
            }
        };
        put(data, 20, status as u32);
        Ok(())
    }

    /// RS_SHARE_TYPE_PID, replacing or composing the same-process policy.
    /// No grant can extend beyond the opener's process and address space.
    pub(crate) fn inherit_share(&mut self, owner: usize, root: u32, params: &[u8]) -> u32 {
        let Some(i) = self.owned_index(owner, root) else { return 0x33 };
        if params.len() != 12 { return 0x3a; }
        let rights = word(params, 4);
        let action = params[10];
        // RS_ACCESS_COUNT == 4. Inheriting rights never grants an operation
        // unsupported by the resource or raises the caller's privileges.
        if word(params, 0) != root || rights & !15 != 0 || word(params, 8) & 0xffff != 4
            || action & !4 != 0 {
            return 0x56;
        }
        let mask = &mut self.entries[i].pid_rights;
        *mask = Some(if action == 4 { mask.unwrap_or(0) | rights } else { rights });
        0
    }

    /// NVOS55. The destination must belong to this exact open file. For
    /// separate opens, the caller must authorize the source's file identity
    /// under the same registry lock using kernel-owned process information.
    pub(crate) fn duplicate(
        &mut self,
        owner: usize,
        data: &mut [u8],
        allow_source: impl FnOnce(usize, bool) -> bool,
    ) -> Result<(), Error> {
        if data.len() != 28 {
            return Err(Error::Size);
        }
        let result = (|| {
            // REJECT_KERNEL_DUP_PRIVILEGE changes no user-mode permissions.
            if word(data, 20) & !1 != 0 {
                return Err(Status::InvalidFlags);
            }
            let dst = self
                .owned_index(owner, word(data, 0))
                .ok_or(Status::InvalidObjectHandle)?;
            let src = self
                .find(word(data, 12))
                .map_err(|_| Status::InvalidObjectHandle)?;
            let source = &self.entries[src];
            let pid_only = source.pid_rights.is_some();
            if (src != dst && source.pid_rights.is_some_and(|mask| mask & 1 == 0))
                || ((source.owner != owner || pid_only) && !allow_source(source.owner, pid_only)) {
                return Err(Status::InsufficientPermissions);
            }
            let object = word(data, 16);
            if let Some(binding) = source.va_binding(object) {
                let space = binding.space.clone();
                let gpu = binding.gpu.clone();
                let id = space.id;
                let handle =
                    self.entries[dst].bind_space(word(data, 4), word(data, 8), space, gpu)?;
                debug_assert_eq!(self.space_id(owner, word(data, 0), handle), Some(id));
                return Ok(handle);
            }
            let memory = source
                .devices
                .iter()
                .find_map(|d| d.heap.iter().find(|h| h.handle == object))
                .map(|h| h.backing.clone());
            let Some(memory) = memory else {
                return Err(if source.class(object).is_some() {
                    Status::NotSupported
                } else {
                    Status::ObjectNotFound
                });
            };
            let dst_root = word(data, 0);
            let dst_dev = word(data, 4);
            let dst_handle = word(data, 8);
            let class = memory.class();
            let size = memory.size();
            self.allocate_heap(owner, dst_root, dst_dev, dst_handle, class, size, || {
                Ok(memory)
            })
            .map_err(|code| match code {
                0x1a => Status::InsufficientResources,
                0x1f => Status::InvalidArgument,
                0x22 => Status::InvalidClass,
                0x33 => Status::InvalidObjectHandle,
                0x40 => Status::InvalidState,
                _ => Status::InvalidObjectHandle,
            })
        })();
        let status = match result {
            Ok(handle) => {
                put(data, 8, handle);
                Status::Ok
            }
            Err(status) => status,
        };
        put(data, 24, status as u32);
        Ok(())
    }

    pub(crate) fn free(&mut self, owner: usize, data: &mut [u8]) -> Result<(), Error> {
        if data.len() != 16 {
            return Err(Error::Size);
        }
        // _nv01FreeWithSecInfo ignores hObjectParent in NVOS00.
        let root = word(data, 0);
        let status = match self.owned_index(owner, root) {
            None => Status::InvalidObjectHandle,
            Some(i) if word(data, 8) != root => self.entries[i].free(word(data, 8)),
            Some(i) => {
                let _ = self.entries.remove(i);
                Status::Ok
            }
        };
        put(data, 12, status as u32);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new_root(clients: &mut Clients, owner: usize) -> u32 {
        let mut data = [0; 48];
        put(&mut data, 40, u32::MAX);
        clients.allocate(owner, &mut data).unwrap();
        assert_eq!(word(&data, 40), 0);
        let root = word(&data, 8);
        assert!(clients.owns(owner, root));
        root
    }

    fn release(clients: &mut Clients, owner: usize, root: u32, parent: u32, object: u32) -> u32 {
        let mut data = [0; 16];
        for (i, value) in [root, parent, object, u32::MAX].iter().enumerate() {
            put(&mut data, 4 * i, *value);
        }
        let before = data;
        clients.free(owner, &mut data).unwrap();
        assert_eq!(data[..12], before[..12]);
        word(&data, 12)
    }

    #[test]
    fn r615_icd_nvos64_and_nvos00() {
        assert_eq!((ALLOC, FREE), (0x2b, 0x29));
        let mut clients = Clients::new();
        // The captured R615 ICD session began at cursor 16. The absolute
        // index depends on earlier allocations, not the fd or process id.
        clients.next = 16;
        for handle in [0xc1d00010u32, 0xc1d00011] {
            let mut data = [0; 48];
            clients.allocate(5, &mut data).unwrap();
            let mut expected = [0; 48];
            expected[8..12].copy_from_slice(&handle.to_le_bytes());
            expected[12] = 0x41;
            assert_eq!(data, expected);
            assert!(clients.owns(5, handle));
        }
        let h = 0xc1d00011;
        assert_eq!(release(&mut clients, 5, h, h, h), 0);
        assert!(!clients.owns(5, h));
        assert!(clients.owns(5, h - 1));
    }

    #[test]
    fn root_classes_and_legacy_layout() {
        let mut clients = Clients::new();
        for (i, class) in [0, 1, 0x41].iter().enumerate() {
            let mut data = [0; 32];
            put(&mut data, 8, 0xfade0001);
            put(&mut data, 12, *class);
            put(&mut data, 28, u32::MAX);
            clients.allocate(5, &mut data).unwrap();
            assert_eq!(word(&data, 8), 0xc1d00000 + i as u32);
            assert_eq!(word(&data, 12), 0x41);
            assert_eq!(word(&data, 28), 0);
        }
    }

    #[test]
    fn open_identity_and_lifetime() {
        let mut clients = Clients::new();
        let a = new_root(&mut clients, 10);
        let b = new_root(&mut clients, 11);
        let c = new_root(&mut clients, 10);
        assert!(!clients.owns(10, b));
        assert_eq!(release(&mut clients, 10, b, b, b), 0x33);
        assert_eq!(release(&mut clients, 10, a, a, b), 0x57);
        assert!(clients.owns(10, a) && clients.owns(11, b));
        clients.close(10);
        assert!(!clients.owns(10, a) && !clients.owns(10, c));
        assert!(clients.owns(11, b));
        assert_ne!(new_root(&mut clients, 10), a);
        assert_eq!(release(&mut clients, 10, a, a, a), 0x33);
        assert_eq!(release(&mut clients, 11, b, 0, b), 0);
        assert_eq!(release(&mut clients, 11, b, 0, b), 0x33);
    }

    #[test]
    fn nested_fields_and_unsupported_allocations_fail_without_mutation() {
        let mut clients = Clients::new();
        let h = new_root(&mut clients, 17);
        for (offset, value, status) in [
            (0, h, 0x1f),
            (4, h, 0x57),
            (20, 1, 0x56), // high half of pAllocParms
            (28, 1, 0x56), // high half of pRightsRequested
            (32, 4, 0x1f),
            (36, 1, 0x56),
        ] {
            let mut data = [0; 48];
            put(&mut data, offset, value);
            put(&mut data, 44, u32::MAX);
            clients.allocate(17, &mut data).unwrap();
            assert_eq!(word(&data, 8), 0);
            assert_eq!(word(&data, 40), status);
            assert_eq!(word(&data, 44), u32::MAX);
        }
        let mut data = [0; 48];
        put(&mut data, 0, h);
        put(&mut data, 4, h);
        put(&mut data, 8, 0xfade0001);
        put(&mut data, 12, 0x80);
        put(&mut data, 16, 0x80000000);
        put(&mut data, 20, 0x1234);
        let request = Allocation::parse(&data).unwrap();
        assert_eq!(request.params, 0x123480000000);
        assert_eq!(request.object, 0xfade0001);
        clients.allocate(17, &mut data).unwrap();
        assert_eq!(word(&data, 40), 0x3a); // nested pointer without its copy
        clients.allocate(18, &mut data).unwrap();
        assert_eq!(word(&data, 40), 0x33);
        assert_eq!(clients.entries.len(), 1);
        assert!(clients.owns(17, h));
    }

    fn child(root: u32, parent: u32, handle: u32, class: u32) -> [u8; 48] {
        let mut data = [0; 48];
        for (i, value) in [root, parent, handle, class].iter().enumerate() {
            put(&mut data, i * 4, *value);
        }
        put(&mut data, 40, u32::MAX);
        data
    }

    fn alloc_child(clients: &mut Clients, owner: usize, mut data: [u8; 48], params: &[u8]) -> u32 {
        if !params.is_empty() {
            put(&mut data, 16, 0x1000);
        }
        clients.allocate_with(owner, &mut data, params).unwrap();
        word(&data, 40)
    }

    struct TestObject(u32, u32);
    impl GpuObject for TestObject {
        fn class(&self) -> u32 {
            self.0
        }
        fn handle(&self) -> u32 {
            self.1
        }
    }

    fn setup_subdevice(c: &mut Clients, owner: usize) -> u32 {
        let h = new_root(c, owner);
        assert_eq!(alloc_child(c, owner, child(h, h, 1, DEVICE), &[]), 0);
        assert_eq!(alloc_child(c, owner, child(h, 1, 2, SUBDEVICE), &[]), 0);
        h
    }

    #[test]
    fn cuda_limit_nesting_is_per_device_and_shared_until_last_root_close() {
        use std::sync::atomic::{AtomicI32, Ordering::Relaxed};
        struct Limit(Arc<AtomicI32>);
        impl CudaLimit for Limit {
            fn set(&self, active: bool) -> Result<(),u32> {
                self.0.fetch_add(if active { 1 } else { -1 }, Relaxed);
                Ok(())
            }
        }
        impl Drop for Limit {
            fn drop(&mut self) { self.0.store(0, Relaxed); }
        }
        let mut c = Clients::new();
        let a = setup_subdevice(&mut c, 11);
        let b = setup_subdevice(&mut c, 13);
        let count = Arc::new(AtomicI32::new(0));
        let make = || Ok(Arc::new(Limit(count.clone())) as Arc<dyn CudaLimit>);
        assert_eq!(c.cuda_limit(11,b,1,&[1],make),Err(0x33));
        assert_eq!(c.cuda_limit(11,a,1,&[2],make),Err(0x1f));
        assert_eq!(c.cuda_limit(11,a,1,&[1],|| Err(0x56)),Err(0x56));
        assert_eq!(c.cuda_limit(11,a,1,&[0],make),Err(0x3f));
        c.cuda_limit(11,a,1,&[1],make).unwrap();
        c.cuda_limit(11,a,1,&[1],make).unwrap();
        c.cuda_limit(13,b,1,&[1],|| panic!()).unwrap();
        assert_eq!(count.load(Relaxed),1);
        c.cuda_limit(11,a,1,&[0],make).unwrap();
        c.cuda_limit(11,a,1,&[0],make).unwrap();
        assert_eq!(count.load(Relaxed),1);
        assert_eq!(release(&mut c,13,b,b,b),0);
        assert_eq!(count.load(Relaxed),0);
    }

    #[test]
    fn default_compute_policy_replaces_owner_and_rejects_stale_release() {
        let mut c = Clients::new();
        let a = setup_subdevice(&mut c, 11);
        let b = setup_subdevice(&mut c, 13);
        assert_eq!(c.compute_reservation(11, a, 2, true), 0);
        assert_eq!(c.compute_reservation(11, b, 2, true), 0x33);
        assert_eq!(c.compute_reservation(13, b, 2, true), 0);
        assert_eq!(c.compute_reservation(11, a, 2, false), 0x63);
        assert_eq!(c.compute_reservation(13, b, 2, false), 0);
        assert_eq!(c.compute_reservation(13, b, 2, false), 0x63);
    }

    #[test]
    fn nv50_virtual_reserves_the_same_va_as_nvos32_and_releases_it() {
        let mut c = Clients::new();
        let h = setup_subdevice(&mut c, 11);
        assert_eq!(alloc_child(&mut c, 11, child(h, 1, 7, VA_SPACE), &[0; 56]), 0);
        let alloc = child(h, 1, 10, NV50_MEMORY_VIRTUAL);
        let mut p = [0; 128];
        let base = 0xff_ffff_0000u64;
        put(&mut p, 8, 0x80114);
        put(&mut p, 64, 65535);
        put(&mut p, 72, 65536);
        p[80..88].copy_from_slice(&base.to_le_bytes());
        put(&mut p, 108, 7);
        assert_eq!(alloc_child(&mut c, 11, alloc, &p), 0);
        assert_eq!(c.class(11, h, 10), Some(NV50_MEMORY_VIRTUAL));
        let mut reply = p;
        assert_eq!(c.write_va(12, h, 10, &mut reply), Err(Error::Handle));
        c.write_va(11, h, 10, &mut reply).unwrap();
        assert_eq!(address(&reply, 64), 65536);
        assert_eq!(address(&reply, 80), base);
        assert_eq!(address(&reply, 88), 65535);
        assert_eq!(address(&reply, 96), 0);
        assert_eq!(word(&reply, 108), 7);
        let reserve = |c: &mut Clients| c.reserve_va(11, h, 1, 7, 11, Some(base), 4096, 0, None);
        assert_eq!(reserve(&mut c), Err(0x1a));
        assert_eq!(release(&mut c, 11, h, 1, 10), 0);
        assert_eq!(reserve(&mut c), Ok((11, base)));
        assert_eq!(alloc_child(&mut c, 11, alloc, &p), 0x1a);
        assert_eq!(release(&mut c, 11, h, 1, 11), 0);
        assert_eq!(alloc_child(&mut c, 11, alloc, &p), 0);
        assert_eq!(release(&mut c, 11, h, 1, 7), 0);
        assert_eq!(c.class(11, h, 10), None);
    }

    #[test]
    fn nv50_virtual_validates_params_before_reserving() {
        let mut c = Clients::new();
        let h = setup_subdevice(&mut c, 11);
        assert_eq!(alloc_child(&mut c, 11, child(h, 1, 7, VA_SPACE), &[0; 56]), 0);
        let alloc = child(h, 1, 10, NV50_MEMORY_VIRTUAL);
        let mut p = [0; 128];
        put(&mut p, 8, 0xa0000);
        put(&mut p, 48, 0x200000);
        put(&mut p, 56, 0x20ffff);
        put(&mut p, 64, 4096);
        put(&mut p, 108, 7);
        assert_eq!(alloc_child(&mut c, 11, alloc, &p[..127]), 0x3a);
        assert_eq!(alloc_child(&mut c, 11, alloc, &[]), 0x3a);
        assert_eq!(alloc_child(&mut c, 12, alloc, &p), 0x33);
        for (off, value, status) in [
            (4, 2, 0x56), (8, 0x4080000, 0x29), (56, 1, 0x2e),
            (64, 0, 0x2e), (72, 3, 0x1f), (108, 1, 0x33), (112, 1, 0x56),
        ] {
            let mut bad = p;
            put(&mut bad, off, value);
            assert_eq!(alloc_child(&mut c, 11, alloc, &bad), status);
            assert_eq!(c.class(11, h, 10), None);
        }
        assert_eq!(alloc_child(&mut c, 11, alloc, &p), 0);
        c.write_va(11, h, 10, &mut p).unwrap();
        assert_eq!(address(&p, 80), 0x200000);
    }

    #[test]
    fn p2p_va_tokens_are_local_to_the_client_and_depend_on_the_va() {
        let mut c = Clients::new();
        let h = setup_subdevice(&mut c, 11);
        let other = setup_subdevice(&mut c, 11);
        let obj = child(h, 2, 11, THIRD_PARTY_P2P);
        let reg = 0x503c0102;
        let unreg = 0x503c0103;
        let mut p = [0; 16];
        for handle in [7, 8] {
            let va = child(h, 1, handle, VA_SPACE);
            assert_eq!(alloc_child(&mut c, 11, va, &[0; 56]), 0);
        }
        let foreign = child(other, 1, 9, VA_SPACE);
        assert_eq!(alloc_child(&mut c, 11, foreign, &[0; 56]), 0);
        let wrong_parent = child(h, 1, 11, THIRD_PARTY_P2P);
        let second = child(h, 2, 12, THIRD_PARTY_P2P);
        assert_eq!(alloc_child(&mut c, 11, wrong_parent, &[]), 0x36);
        assert_eq!(alloc_child(&mut c, 11, obj, &[2, 0, 0, 0]), 0x56);
        assert_eq!(alloc_child(&mut c, 11, obj, &[1, 0, 0, 0]), 0);
        assert_eq!(alloc_child(&mut c, 11, second, &[]), 0x19);
        assert_eq!(c.p2p_control(11, h, 11, reg, &mut p[..15]), 0x3a);
        assert_eq!(c.p2p_control(11, h, 11, unreg, &mut p), 0x3a);
        assert_eq!(c.p2p_control(11, h, 11, 0x503c0104, &mut p), 0x3a);
        assert_eq!(c.p2p_control(11, h, 11, 0x503c0105, &mut p), 0x3a);
        assert_eq!(c.p2p_control(11, h, 11, 0x503c0106, &mut p), 0x56);
        for bad in [0, 1, 2, 9, 11] {
            put(&mut p, 0, bad);
            assert_eq!(c.p2p_control(11, h, 11, reg, &mut p), 0x33);
        }
        put(&mut p, 0, 7);
        assert_eq!(c.p2p_control(12, h, 11, reg, &mut p), 0x33);
        assert_eq!(c.p2p_control(11, other, 11, reg, &mut p), 0x33);
        assert_eq!(address(&p, 8), 0);
        assert_eq!(c.p2p_control(11, h, 11, reg, &mut p), 0);
        assert_eq!(address(&p, 8), 0xfe00);
        assert_eq!(c.p2p_control(11, h, 11, reg, &mut p), 0x19);
        put(&mut p, 0, 8);
        assert_eq!(c.p2p_control(11, h, 11, reg, &mut p), 0);
        assert_eq!(address(&p, 8), 0xfe01);
        assert_eq!(c.p2p_control(11, h, 11, unreg, &mut p[..4]), 0);
        assert_eq!(c.p2p_control(11, h, 11, unreg, &mut p[..4]), 0x57);
        assert_eq!(release(&mut c, 11, h, 1, 8), 0);
        assert_eq!(c.class(11, h, 11), None);
        assert_eq!(alloc_child(&mut c, 11, obj, &[]), 0);
        put(&mut p, 0, 7);
        assert_eq!(c.p2p_control(11, h, 11, unreg, &mut p[..4]), 0x57);
        assert_eq!(release(&mut c, 11, h, 2, 11), 0);
        assert_eq!(c.class(11, h, 7), Some(VA_SPACE));
        assert_eq!(alloc_child(&mut c, 11, obj, &[]), 0);
        assert_eq!(release(&mut c, 11, h, 1, 2), 0);
        assert_eq!(c.class(11, h, 11), None);
    }

    #[test]
    fn p2p_vidmem_checks_heap_identity_bounds_and_lifetime_before_uvm_map() {
        const REGISTER: u32 = 0x503c0104;
        const UNREGISTER: u32 = 0x503c0105;
        const PAGE: u64 = 65536;
        const BASE: u64 = 0x2_0020_0000;
        let mut c = Clients::new();
        let h = setup_subdevice(&mut c, 11);
        let other = setup_subdevice(&mut c, 11);
        let obj = child(h, 2, 11, THIRD_PARTY_P2P);
        assert_eq!(alloc_child(&mut c, 11, obj, &[]), 0);
        assert_eq!(alloc_child(&mut c, 11, child(h, h, 3, DEVICE), &[]), 0);
        let allocate = |c: &mut Clients, root, dev, handle, class| {
            c.allocate_heap(11, root, dev, handle, class, 4 * PAGE, || {
                Ok(Arc::new(TestMemory(class, 4 * PAGE)))
            }).unwrap();
        };
        allocate(&mut c, h, 1, 5, SYSTEM_MEMORY);
        allocate(&mut c, h, 1, 6, LOCAL_USER);
        allocate(&mut c, h, 1, 7, LOCAL_USER);
        allocate(&mut c, h, 3, 8, LOCAL_USER);
        allocate(&mut c, other, 1, 9, LOCAL_USER);
        let register = |c: &mut Clients, handle, va: u64, size: u64, offset: u64| {
            let mut p = [0; 32];
            put(&mut p, 0, handle);
            p[8..16].copy_from_slice(&va.to_le_bytes());
            p[16..24].copy_from_slice(&size.to_le_bytes());
            p[24..].copy_from_slice(&offset.to_le_bytes());
            c.p2p_control(11, h, 11, REGISTER, &mut p)
        };
        let unregister = |c: &mut Clients, handle: u32| {
            c.p2p_control(11, h, 11, UNREGISTER, &mut handle.to_le_bytes())
        };
        for bad in [0, 1, 2, 8, 9, 11] {
            assert_eq!(register(&mut c, bad, BASE, PAGE, 0), 0x33);
        }
        assert_eq!(register(&mut c, 5, BASE, PAGE, 0), 0x56);
        for (start, size, offset) in [
            (BASE, 0, 0), (BASE + 1, PAGE, 0), (BASE, PAGE - 1, 0),
            (BASE, PAGE, 1), (BASE, PAGE * 2, PAGE * 3),
            (0u64.wrapping_sub(PAGE), PAGE, 0), (BASE, PAGE, 0u64.wrapping_sub(PAGE)),
        ] {
            assert_eq!(register(&mut c, 6, start, size, offset), 0x1f);
        }
        for va in [12, 13] {
            assert_eq!(alloc_child(&mut c, 11, child(h, 1, va, VA_SPACE), &[0; 56]), 0);
            let mut p = [0; 16];
            put(&mut p, 0, va);
            assert_eq!(c.p2p_control(11, h, 11, 0x503c0102, &mut p), 0);
        }
        assert_eq!(register(&mut c, 6, BASE, 2 * PAGE, 2 * PAGE), 0);
        assert_eq!(register(&mut c, 6, BASE + 2 * PAGE, PAGE, 0), 0x19);
        for va in [BASE - PAGE, BASE, BASE + PAGE] {
            assert_eq!(register(&mut c, 7, va, 2 * PAGE, 0), 0x19);
        }
        assert_eq!(register(&mut c, 7, BASE + 2 * PAGE, PAGE, 0), 0);
        assert_eq!(c.p2p_control(12, h, 11, UNREGISTER, &mut 7u32.to_le_bytes()), 0x33);
        assert_eq!(unregister(&mut c, 7), 0);
        assert_eq!(unregister(&mut c, 7), 0x57);
        assert_eq!(release(&mut c, 11, h, 1, 6), 0);
        allocate(&mut c, h, 1, 6, LOCAL_USER);
        assert_eq!(unregister(&mut c, 6), 0x57);
        assert_eq!(register(&mut c, 6, BASE, PAGE, 0), 0);
        assert_eq!(release(&mut c, 11, h, 1, 12), 0);
        assert_eq!(c.class(11, h, 11), None);
        assert_eq!(alloc_child(&mut c, 11, obj, &[]), 0);
        assert_eq!(unregister(&mut c, 6), 0x57);
        assert!(c.heap(11, h, 1, 6).is_some());
    }

    #[test]
    fn p2p_tokens_are_unique_across_devices_and_reusable_after_unregister() {
        let mut c = Clients::new();
        let h = setup_subdevice(&mut c, 11);
        assert_eq!(alloc_child(&mut c, 11, child(h, h, 3, DEVICE), &[]), 0);
        assert_eq!(alloc_child(&mut c, 11, child(h, 3, 4, SUBDEVICE), &[]), 0);
        let mut p = [0; 16];
        for (dev, sub, obj) in [(1, 2, 5), (3, 4, 6)] {
            let alloc = child(h, sub, obj, THIRD_PARTY_P2P);
            assert_eq!(alloc_child(&mut c, 11, alloc, &[]), 0);
            for i in 0..128 {
                let id = (obj << 8) | i;
                let va = child(h, dev, id, VA_SPACE);
                assert_eq!(alloc_child(&mut c, 11, va, &[0; 56]), 0);
                put(&mut p, 0, id);
                assert_eq!(c.p2p_control(11, h, obj, 0x503c0102, &mut p), 0);
                let expected = 0xfe00 + (obj - 5) * 128 + i;
                assert_eq!(address(&p, 8), u64::from(expected));
            }
        }
        let va = child(h, 1, 7, VA_SPACE);
        assert_eq!(alloc_child(&mut c, 11, va, &[0; 56]), 0);
        put(&mut p, 0, 7);
        assert_eq!(c.p2p_control(11, h, 6, 0x503c0102, &mut p), 0x33);
        assert_eq!(c.p2p_control(11, h, 5, 0x503c0102, &mut p), 0x1a);
        let mut old = 0x605u32.to_le_bytes();
        assert_eq!(c.p2p_control(11, h, 6, 0x503c0103, &mut old), 0);
        assert_eq!(c.p2p_control(11, h, 5, 0x503c0102, &mut p), 0);
        assert_eq!(address(&p, 8), 0xfe85);
    }

    #[test]
    fn nvos32_fixed_va_is_exclusive_across_aliases_until_free() {
        let mut c = Clients::new();
        let h = setup_subdevice(&mut c, 11);
        let other = setup_subdevice(&mut c, 13);
        let source = 0xfade0003;
        let alias = 0xbeef0300;
        assert_eq!(
            alloc_child(&mut c, 11, child(h, 1, source, VA_SPACE), &[0; 56]),
            0
        );
        let mut data = dup_packet([other, 1, alias, h, source, 0]);
        c.duplicate(13, &mut data, |o, _| o == 11).unwrap();
        assert_eq!(word(&data, 24), 0);
        // 0x80110, the ICD's last 64 KiB below the 40-bit boundary.
        let base = 0xff_ffff_0000;
        let fixed = |clients: &mut Clients| {
            clients.reserve_va(13, other, 1, alias, 0, Some(base), 65536, 65536, None)
        };
        assert_eq!(fixed(&mut c), Ok((OBJECT_BASE, base)));
        assert_eq!(c.class(13, other, OBJECT_BASE), Some(NV50_MEMORY_VIRTUAL));
        assert!(c.reservation(11, other, 1, OBJECT_BASE).is_none());
        assert!(c.reservation(13, other, 2, OBJECT_BASE).is_none());
        let r = c.reservation(13, other, 1, OBJECT_BASE).unwrap();
        assert_eq!((r.offset, r.size, r.space), (base, 65536, alias));
        assert_eq!(Some(r.space_id), c.space_id(11, h, source));
        for (start, size) in [
            (base - 4096, 8192),
            (base, 65536),
            (base + 61440, 8192),
            (base - 65536, 196608),
        ] {
            assert_eq!(
                c.reserve_va(11, h, 1, source, 5, Some(start), size, 0, None),
                Err(0x1a)
            );
        }
        assert_eq!(release(&mut c, 13, other, 1, OBJECT_BASE), 0);
        assert_eq!(
            c.reserve_va(
                13,
                other,
                1,
                alias,
                OBJECT_BASE,
                Some(base),
                65536,
                65536,
                None
            ),
            Ok((OBJECT_BASE, base))
        );
        assert_ne!(c.reservation(13, other, 1, OBJECT_BASE), Some(r));
        assert_eq!(release(&mut c, 13, other, 1, alias), 0);
        assert_eq!(c.class(13, other, OBJECT_BASE), None);
        assert_eq!(
            c.reserve_va(11, h, 1, source, 5, Some(base), 65536, 65536, None),
            Ok((5, base))
        );
        assert_eq!(
            c.reserve_va(11, h, 1, source, 0, Some(base + 65536), 65536, 65536, None),
            Ok((OBJECT_BASE, base + 65536))
        );
    }

    #[test]
    fn nvos32_skips_private_graphics_window_and_preserves_fixed_top_page() {
        let mut c = Clients::new();
        let h = setup_subdevice(&mut c, 11);
        assert_eq!(
            alloc_child(&mut c, 11, child(h, 2, 3, VA_SPACE), &[0; 56]),
            0
        );
        let lo = RM_GR_WINDOW.start;
        let hi = RM_GR_WINDOW.end;
        let mut fixed =
            |name, start, size| c.reserve_va(11, h, 1, 3, name, Some(start), size, 0, None);
        assert_eq!(fixed(4, lo - 4096, 8192), Err(0x1a));
        assert_eq!(fixed(4, lo, 4096), Err(0x1a));
        assert_eq!(fixed(4, hi - 4096, 4096), Err(0x1a));
        assert_eq!(fixed(4, lo - 4096, 4096), Ok((4, lo - 4096)));
        assert_eq!(fixed(5, 0xffffff0000, 65536), Ok((5, 0xffffff0000)));
        let mut dynamic =
            |last| c.reserve_va(11, h, 1, 3, 6, None, 4096, 4096, Some((lo - 4096, last)));
        assert_eq!(dynamic(hi + 4094), Err(0x1a));
        assert_eq!(dynamic(hi + 4095), Ok((6, hi)));
    }

    #[test]
    fn nvos32_dynamic_va_respects_alignment_aliases_and_inclusive_limits() {
        let mut c = Clients::new();
        let h = setup_subdevice(&mut c, 11);
        let other = setup_subdevice(&mut c, 13);
        assert_eq!(
            alloc_child(&mut c, 11, child(h, 2, 3, VA_SPACE), &[0; 56]),
            0
        );
        let mut dup = dup_packet([other, 1, 3, h, 3, 0]);
        c.duplicate(13, &mut dup, |_, _| true).unwrap();
        let lo = 0x0400_0000;
        let step = 0x20000;
        let range = Some((lo, lo + 3 * step - 1));
        assert_eq!(
            c.reserve_va(11, h, 1, 3, 5, Some(lo + step), step, 4096, None),
            Ok((5, lo + step))
        );
        assert_eq!(
            c.reserve_va(13, other, 1, 3, 4, None, step, step, range),
            Ok((4, lo))
        );
        assert_eq!(
            c.reserve_va(11, h, 1, 3, 6, None, step, step, range),
            Ok((6, lo + 2 * step))
        );
        assert_eq!(
            c.reserve_va(11, h, 1, 3, 7, None, 4096, 1, range),
            Err(0x1a)
        );
        c.close(13);
        assert_eq!(
            c.reserve_va(11, h, 1, 3, 7, None, step, step, range),
            Ok((7, lo))
        );
        for (base, size, align) in [
            (lo, 0, 0),
            (lo, 1, 0),
            (lo, 4096, 3),
            (lo + 1, 4096, 0),
            (0, 4096, 0),
            (u64::MAX - 4095, 8192, 0),
            (1 << 49, 4096, 0),
        ] {
            assert!(c
                .reserve_va(11, h, 1, 3, 8, Some(base), size, align, None)
                .is_err());
        }
        assert!(c.reserve_va(13, h, 1, 3, 8, None, 4096, 0, None).is_err());
        assert!(c
            .reserve_va(11, h, 1, 3, 8, None, 4096, 0, Some((4, 1)))
            .is_err());
        assert_eq!(release(&mut c, 11, h, 1, 2), 0);
        for obj in [3, 5, 6, 7, 8] {
            assert_eq!(c.class(11, h, obj), None);
        }
    }

    struct TestMemory(u32, u64);
    impl MemoryObject for TestMemory {
        fn class(&self) -> u32 {
            self.0
        }
        fn big_vram(&self) -> bool {
            self.0 == LOCAL_USER && self.1 % 65536 == 0
        }
        fn size(&self) -> u64 {
            self.1
        }
    }

    #[test]
    fn os_descriptor_follows_heap_lifetime_but_does_not_grant_another_cpu_map() {
        let mut c = Clients::new();
        let h = setup_subdevice(&mut c, 11);
        assert!(c.allocate_heap(12, h, 1, 4, OS_DESCRIPTOR, 4096, || panic!()).is_err());
        let mem = Arc::new(TestMemory(OS_DESCRIPTOR, 4096));
        assert_eq!(c.allocate_heap(11, h, 1, 4, OS_DESCRIPTOR, 4096, || Ok(mem.clone())), Ok(4));
        assert_eq!(c.address_space(11, h, 4, 0), Ok(1));
        assert_eq!(c.address_space(11, h, 4, 0x8000), Err(0x56));
        assert_eq!(c.class(11, h, 4), Some(OS_DESCRIPTOR));
        let gpu = c.heap(11, h, 1, 4).unwrap();
        assert_eq!(release(&mut c, 11, h, 1, 4), 0);
        assert_eq!(Arc::strong_count(&mem), 2);
        drop(gpu);
        assert_eq!(Arc::strong_count(&mem), 1);
    }

    #[test]
    fn nvkms_export_pins_the_original_heap_across_free_and_handle_reuse() {
        let mut c = Clients::new();
        let h = setup_subdevice(&mut c, 11);
        for class in [LOCAL_USER, SYSTEM_MEMORY] {
            let size = 0x40000;
            let allocate = || Ok(Arc::new(TestMemory(class, size)) as Arc<dyn MemoryObject>);
            assert_eq!(c.allocate_heap(11, h, 1, 4, class, size, allocate), Ok(4));
            let fd = c.heap_object(11, h, 4).unwrap();
            assert!(c.heap_object(12, h, 4).is_none());
            assert!(c.heap_object(11, 0, 4).is_none());
            assert!(c.heap(11, h, 3, 4).is_none());
            assert!(Arc::ptr_eq(&fd, &c.heap(11, h, 1, 4).unwrap()));
            let gem = fd.clone();
            drop(fd);
            assert_eq!(release(&mut c, 11, h, 1, 4), 0);
            assert!(c.heap_object(11, h, 4).is_none());
            assert_eq!(c.allocate_heap(11, h, 1, 4, class, size, allocate), Ok(4));
            assert!(!Arc::ptr_eq(&gem, &c.heap_object(11, h, 4).unwrap()));
            assert_eq!(release(&mut c, 11, h, 1, 4), 0);
            assert_eq!((gem.class(), gem.size(), Arc::strong_count(&gem)), (class, size, 1));
        }
    }

    #[test]
    fn nvos32_physical_memory_checks_lifetime_class_and_both_lookup_parents() {
        let mut c = Clients::new();
        let h = setup_subdevice(&mut c, 11);
        let size = 0x20000;
        for (owner, parent, name, class, len) in [
            (13, 1, 4, 0x3e, size),
            (11, 2, 4, 0x3e, size),
            (11, 1, 4, 0x3f, size),
            (11, 1, 4, 0x3e, 0x2100),
            (11, 1, 2, 0x3e, size),
        ] {
            assert!(c
                .allocate_heap(owner, h, parent, name, class, len, || panic!())
                .is_err());
        }
        for result in [
            Ok(TestMemory(0x40, size)),
            Ok(TestMemory(0x3e, size - 4096)),
            Err(0),
        ] {
            assert_eq!(
                c.allocate_heap(11, h, 1, 4, 0x3e, size, || result
                    .map(|m| Arc::new(m) as Arc<dyn MemoryObject>)),
                Err(0x40)
            );
        }
        assert_eq!(c.class(11, h, 4), None);
        assert_eq!(
            c.allocate_heap(11, h, 1, 4, 0x3e, size, || Ok(Arc::new(TestMemory(
                0x3e, size
            )))),
            Ok(4)
        );
        assert_eq!(c.address_space(11, h, 4, 0x8000), Ok(1));
        assert_eq!(c.address_space(11, h, 4, 0xc0000), Ok(1));
        let map = c.heap(11, h, 2, 4).unwrap();
        assert!(Arc::ptr_eq(&map, &c.heap(11, h, 1, 4).unwrap()));
        assert!((&*map as &dyn core::any::Any)
            .downcast_ref::<TestMemory>()
            .is_some());
        assert!(c.heap(11, h, 3, 4).is_none());
        assert!(c.heap(12, h, 1, 4).is_none());
        assert!(c.system_memory(11, h, 4).is_none());
        assert_eq!(release(&mut c, 11, h, 1, 4), 0);
        assert_eq!(Arc::strong_count(&map), 1);
        assert!(c.heap(11, h, 2, 4).is_none());
        assert_eq!(
            c.allocate_heap(11, h, 1, 4, 0x40, size, || Ok(Arc::new(TestMemory(
                0x40, size
            )))),
            Ok(4)
        );
        assert_eq!(c.address_space(11, h, 4, 0x8000), Ok(2));
        assert_eq!(c.address_space(11, h, 4, 0x10000), Err(0x56));
        assert!(!Arc::ptr_eq(&map, &c.heap(11, h, 1, 4).unwrap()));
        assert_eq!(c.class(11, h, 4), Some(0x40));
        assert_eq!(release(&mut c, 11, h, 1, 2), 0);
        assert!(c.heap(11, h, 2, 4).is_none());
        assert!(c.heap(11, h, 1, 4).is_some());
        c.close(11);
        assert!(c.heap(11, h, 1, 4).is_none());
    }

    fn fifo_packet(h: u32, parent: u32, name: u32, class: u32) -> [u8; 48] {
        let mut data = child(h, parent, name, class);
        put(&mut data, 16, 0x1000);
        data
    }

    fn group_args(va: u32) -> [u8; 28] {
        let mut p = [0; 28];
        put(&mut p, 8, va);
        put(&mut p, 12, 1);
        p
    }

    #[derive(Default)]
    struct MockMapping {
        attempts: std::sync::atomic::AtomicU32,
        fail: AtomicBool,
    }

    impl DmaMapping for MockMapping {
        fn unmap(&self) -> Result<(), u32> {
            self.attempts.fetch_add(1, Relaxed);
            if self.fail.load(Relaxed) {
                Err(0x56)
            } else {
                Ok(())
            }
        }
    }

    #[test]
    fn notifier_cannot_outlive_its_pin_or_exceed_the_parent_page() {
        let mut c = Clients::new();
        let h = setup_subdevice(&mut c, 11);
        let mut data = [0u8; 56];
        c.allocate_heap(11, h, 1, 8, SYSTEM_MEMORY, 4096, || {
            Ok(Arc::new(TestMemory(SYSTEM_MEMORY, 4096)))
        })
        .unwrap();
        for (i, w) in [h, 0, 0xbeef000c, 2, 0x20100002, 0, 8, 0, 0x50, 0, 0xfaf]
            .into_iter()
            .enumerate()
        {
            put(&mut data, 4 * i, w);
        }
        c.allocate_notifier(12, &mut data).unwrap();
        assert_eq!(word(&data, 48), 0x33);
        put(&mut data, 40, 0xfbf);
        c.allocate_notifier(11, &mut data).unwrap();
        assert_eq!(word(&data, 48), 0x2e);
        put(&mut data, 40, 0xfaf);
        c.allocate_notifier(11, &mut data).unwrap();
        assert_eq!(word(&data, 48), 0);
        let n = c.notifier(11, h, 1, 0xbeef000c).unwrap();
        assert_eq!((n.offset, n.size, n.backing.size()), (80, 4016, 4096));
        assert_eq!(release(&mut c, 11, h, 1, 8), 0);
        assert!(Arc::ptr_eq(
            &n.backing,
            &c.notifier(11, h, 1, n.handle).unwrap().backing
        ));
        assert_eq!(release(&mut c, 11, h, 1, n.handle), 0);
        assert!(c.notifier(11, h, 1, n.handle).is_none());
    }
    fn dma_fixture(c: &mut Clients) -> (u32, [u8; 64], [u8; 48]) {
        const BASE: u64 = 0x4000000;
        const SIZE: u64 = 0x20000;
        let h = setup_subdevice(c, 11);
        assert_eq!(alloc_child(c, 11, child(h, 1, 3, VA_SPACE), &[0; 56]), 0);
        let mut group = fifo_packet(h, 1, 4, CHANNEL_GROUP);
        c.allocate_fifo(11, &mut group, &mut group_args(3), |r| {
            Ok(Arc::new(TestObject(r.class(), 0xd1000000 | r.class())))
        })
        .unwrap();
        assert_eq!(word(&group, 40), 0);
        assert_eq!(
            c.reserve_va(11, h, 1, 3, 5, Some(BASE), SIZE, 0, None),
            Ok((5, BASE))
        );
        assert_eq!(
            c.allocate_heap(11, h, 1, 6, SYSTEM_MEMORY, SIZE, || Ok(Arc::new(
                TestMemory(SYSTEM_MEMORY, SIZE)
            ))),
            Ok(6)
        );
        let mut map = [0; 64];
        for (i, w) in [h, 1, 5, 6, 0, 0, SIZE as u32].into_iter().enumerate() {
            put(&mut map, 4 * i, w);
        }
        let mut unmap = [0; 48];
        for (i, w) in [h, 1, 5, 0, 0, 0, BASE as u32].into_iter().enumerate() {
            put(&mut unmap, 4 * i, w);
        }
        (h, map, unmap)
    }

    #[derive(Default)]
    struct MockSparse {
        holes: std::sync::Mutex<Vec<(u64, u64)>>,
        releases: std::sync::atomic::AtomicU32,
        fail: AtomicBool,
        overlay: Option<Arc<MockMapping>>,
    }

    impl Sparse for MockSparse {
        fn unmap(&self, va: u64, size: u64) -> Result<(), u32> {
            self.holes.lock().unwrap().push((va, size));
            Ok(())
        }

        fn release(&self) -> Result<(), u32> {
            if let Some(overlay) = &self.overlay {
                assert_eq!(overlay.attempts.load(Relaxed), 1);
            }
            self.releases.fetch_add(1, Relaxed);
            if self.fail.load(Relaxed) {
                Err(0x56)
            } else {
                Ok(())
            }
        }
    }

    #[test]
    fn default_dma_page_size_respects_backing_and_explicit_small_pages() {
        for (flags, delta, offset, size, expected) in [
            (0, 0, 0, 131072, 65536),
            (8, 0, 65536, 65536, 65536),
            (0x100, 0, 0, 65536, 4096),
            (0, 4096, 0, 65536, 0),
            (0, 0, 4096, 65536, 0),
            (0, 0, 0, 61440, 0),
        ] {
            let mut c = Clients::new();
            let (h, mut map, _) = dma_fixture(&mut c);
            c.allocate_heap(11, h, 1, 7, LOCAL_USER, 131072,
                || Ok(Arc::new(TestMemory(LOCAL_USER, 131072)))).unwrap();
            for (handle, page) in [(7, expected), (6, if flags == 0x100 { 4096 } else { 0 })] {
                for (i, v) in [(12, handle), (16, offset), (24, size), (32, flags), (48, delta)] {
                    put(&mut map, i, v);
                }
                c.map_dma(11, &mut map, |b| {
                    assert_eq!(b.page_size, page);
                    Err(0x1a) // Roll back before testing the other backing.
                }).unwrap();
                assert_eq!(word(&map, 56), 0x1a);
            }
        }
    }

    #[test]
    fn nvos46_virtual_kind_is_per_reservation_and_requires_the_flag() {
        let mut c = Clients::new();
        let (h, mut map, _) = dma_fixture(&mut c);
        let size = address(&map, 24);
        assert!(c.reserve_va_kind(11, h, 1, 3, 7, None, size, 0, None, 7).is_err());
        for (name, kind, flags, expected) in [
            (7, 1, 0, None),
            (8, 0, 8, Some(0)),
            (9, 4, 8, Some(4)),
            (10, 8, 8, Some(8)),
        ] {
            c.reserve_va_kind(11, h, 1, 3, name, None, size, 0, None, kind).unwrap();
            put(&mut map, 8, name);
            put(&mut map, 32, flags);
            map[48..56].fill(0);
            c.map_dma(11, &mut map, |b| {
                assert_eq!(b.virtual_kind, expected);
                assert!(!b.sparse);
                Ok(Arc::new(MockMapping::default()))
            })
            .unwrap();
            assert_eq!(word(&map, 56), 0);
        }
    }

    #[test]
    fn sparse_icd_sequence_checks_holes_then_binds_big_pages_and_releases_in_order() {
        const BASE: u64 = 0xdf_fe00_0000;
        const RANGE: Option<(u64, u64)> = Some((0x4000000, 0xdf_ffff_ffff));
        for close in [false, true] {
            let mut c = Clients::new();
            let (h, mut map, mut unmap) = dma_fixture(&mut c);
            let overlay = Arc::new(MockMapping::default());
            let sparse = Arc::new(MockSparse {
                overlay: Some(overlay.clone()),
                ..Default::default()
            });
            assert_eq!(
                c.reserve_sparse(
                    11,
                    h,
                    1,
                    3,
                    0x48,
                    None,
                    32 << 20,
                    65536,
                    RANGE,
                    65536,
                    1,
                    |r| {
                        assert_eq!((r.va, r.size, r.page_size), (BASE, 32 << 20, 65536));
                        assert_eq!(r.space.handle(), 0xd10090f1);
                        Ok(sparse.clone())
                    }
                ),
                Ok((0x48, BASE))
            );
            // #852: hMemory=0, already sparse, prior to first overlay.
            put(&mut unmap, 8, 0x48);
            put(&mut unmap, 32, 65536);
            for (who, va) in [
                (12, BASE),
                (11, BASE - 65536),
                (11, BASE + 4096),
                (11, BASE + (32 << 20)),
            ] {
                unmap[24..32].copy_from_slice(&va.to_le_bytes());
                c.unmap_dma(who, &mut unmap).unwrap();
                assert_ne!(word(&unmap, 40), 0);
            }
            unmap[24..32].copy_from_slice(&BASE.to_le_bytes());
            c.unmap_dma(11, &mut unmap).unwrap();
            assert_eq!(word(&unmap, 40), 0);
            assert_eq!(*sparse.holes.lock().unwrap(), [(BASE, 65536)]);
            // #853: page size DEFAULT must inherit BIG, flag 8 selects
            // virtual kind. Neither explicit SMALL nor 4K offsets may bind.
            put(&mut map, 8, 0x48);
            put(&mut map, 24, 65536);
            for (flags, off) in [(0x108, 0), (8, 4096)] {
                put(&mut map, 32, flags);
                put(&mut map, 16, off);
                c.map_dma(11, &mut map, |_| panic!()).unwrap();
                assert_ne!(word(&map, 56), 0);
            }
            put(&mut map, 16, 0);
            c.map_dma(11, &mut map, |b| {
                assert_eq!((b.va, b.page_size), (BASE, 65536));
                assert!(b.sparse);
                assert_eq!(b.virtual_kind, Some(1));
                Ok(overlay.clone())
            })
            .unwrap();
            assert_eq!(word(&map, 56), 0);
            assert_eq!(address(&map, 48), BASE);
            if close {
                c.close(11);
            } else {
                sparse.fail.store(true, Relaxed);
                assert_ne!(release(&mut c, 11, h, 1, 0x48), 0);
                assert_eq!(c.reservation(11, h, 1, 0x48).unwrap().offset, BASE);
                assert!(c
                    .reserve_va(11, h, 1, 3, 7, Some(BASE), 4096, 0, None)
                    .is_err());
                sparse.fail.store(false, Relaxed);
                assert_eq!(release(&mut c, 11, h, 1, 0x48), 0);
                assert!(c
                    .reserve_va(11, h, 1, 3, 7, Some(BASE), 4096, 0, None)
                    .is_ok());
            }
            assert_eq!(sparse.releases.load(Relaxed), if close { 1 } else { 2 });
        }
    }

    #[test]
    fn sparse_respects_aliases_hidden_window_alignment_and_failed_installation() {
        let mut c = Clients::new();
        let (h, _, _) = dma_fixture(&mut c);
        let other = setup_subdevice(&mut c, 13);
        let mut dup = dup_packet([other, 1, 9, h, 3, 0]);
        c.duplicate(13, &mut dup, |o, _| o == 11).unwrap();
        assert_eq!(word(&dup, 24), 0);
        let end = RM_GR_WINDOW.start;
        c.reserve_va(13, other, 1, 9, 10, Some(end - 65536), 65536, 0, None)
            .unwrap();
        let range = Some((end - 131072, RM_GR_WINDOW.end - 1));
        for (owner, size, page) in [(12, 65536, 65536), (11, 4096, 65536), (11, 65536, 4096)] {
            assert!(c
                .reserve_sparse(owner, h, 1, 3, 7, None, size, 0, range, page, 0, |_| panic!())
                .is_err());
        }
        assert_eq!(
            c.reserve_sparse(11, h, 1, 3, 7, None, 65536, 0, range, 65536, 0, |_| Err(0x56)),
            Err(0x56)
        );
        assert!(c.reservation(11, h, 1, 7).is_none());
        let sparse = Arc::new(MockSparse::default());
        assert_eq!(
            c.reserve_sparse(11, h, 1, 3, 7, None, 65536, 0, range, 65536, 0, |_| Ok(
                sparse.clone()
            )),
            Ok((7, end - 131072))
        );
        assert!(c
            .reserve_sparse(11, h, 1, 3, 8, None, 65536, 0, range, 65536, 0, |_| panic!())
            .is_err());
        assert_eq!(release(&mut c, 11, h, 1, 3), 0);
        assert_eq!(sparse.releases.load(Relaxed), 1);
        assert!(c.reservation(11, h, 1, 7).is_none());
        assert!(c
            .reserve_va(13, other, 1, 9, 11, Some(end - 131072), 65536, 0, None)
            .is_ok());
    }

    fn channel_fixture(c: &mut Clients) -> (u32, [u8; 376], [u8; 48], Arc<MockMapping>) {
        let (h, mut map, unmap) = dma_fixture(c);
        let token = Arc::new(MockMapping::default());
        c.map_dma(11, &mut map, |_| Ok(token.clone())).unwrap();
        assert_eq!(word(&map, 56), 0);
        for (name, class, size) in [(7, LOCAL_USER, 0x80000), (8, SYSTEM_MEMORY, 4096)] {
            c.allocate_heap(11, h, 1, name, class, size, || {
                Ok(Arc::new(TestMemory(class, size)))
            })
            .unwrap();
        }
        let mut notifier = [0; 56];
        for (i, w) in [h, 0, 0xbeef000c, 2, 0x20100002, 0, 8, 0, 0x50, 0, 0xfaf]
            .into_iter()
            .enumerate()
        {
            put(&mut notifier, 4 * i, w);
        }
        c.allocate_notifier(11, &mut notifier).unwrap();
        assert_eq!(word(&notifier, 48), 0);
        let mut a = fifo_packet(h, 4, 0xcef00000, CONTEXT_SHARE);
        let mut share = [0; 12];
        put(&mut share, 0, 3);
        c.allocate_fifo(11, &mut a, &mut share, |r| {
            Ok(Arc::new(TestObject(r.class(), 0xd1009067)))
        })
        .unwrap();
        assert_eq!(word(&a, 40), 0);
        let mut args = [0; 376];
        for (off, value) in [
            (0, 0xbeef000c),
            (8, 0x4010000),
            (16, 8192),
            (24, 0xcef00000),
            (36, 7),
            (72, 0x7fe00),
            (136, 1),
        ] {
            put(&mut args, off, value);
        }
        (h, args, unmap, token)
    }

    #[test]
    fn channel_list_reports_live_chids_in_order_with_per_handle_misses() {
        let mut c = Clients::new();
        let (h, mut args, _, _) = channel_fixture(&mut c);
        let mut group = fifo_packet(h, 4, 9, CHANNEL);
        c.allocate_channel(11, &mut group, &mut args, |_| {
            Ok(Arc::new(TestObject(CHANNEL, 0xd1000050)))
        })
        .unwrap();
        assert_eq!(word(&group, 40), 0);
        let mut copy = fifo_packet(h, 1, 10, CHANNEL);
        for (off, value) in [(8, 0x4000000), (24, 0), (28, 3), (72, 0x7fc00), (136, 11)] {
            put(&mut args, off, value);
        }
        c.allocate_channel(11, &mut copy, &mut args, |_| {
            Ok(Arc::new(TestObject(CHANNEL, 0xd1000051)))
        })
        .unwrap();
        assert_eq!(word(&copy, 40), 0);
        let resolve = |object: &dyn GpuObject| match object.handle() {
            0xd1000050 => Some(79),
            0xd1000051 => Some(86),
            _ => panic!(),
        };
        let other = setup_subdevice(&mut c, 11);
        let mut handles = [10u32, 4, 9, 0xd1000050, 9, 0]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect::<Vec<_>>();
        let original = handles.clone();
        assert_eq!(c.channel_list(12, h, 1, &mut handles, resolve), 0x33);
        assert_eq!(c.channel_list(11, h, 99, &mut handles, resolve), 0x57);
        assert_ne!(c.channel_list(11, h, 2, &mut handles, resolve), 0);
        assert_eq!(handles, original);
        assert_eq!(c.channel_list(11, h, 1, &mut handles, resolve), 0);
        let miss = u32::MAX;
        let ids = |p: &[u8]| [0, 4, 8, 12, 16, 20].map(|i| word(p, i));
        assert_eq!(ids(&handles), [86, miss, 79, miss, 79, miss]);
        handles.copy_from_slice(&original);
        assert_eq!(c.channel_list(11, other, 1, &mut handles, resolve), 0);
        assert_eq!(ids(&handles), [miss; 6]);
        assert_eq!(release(&mut c, 11, h, 4, 9), 0);
        handles.copy_from_slice(&original);
        assert_eq!(c.channel_list(11, h, 1, &mut handles, |_| None), 0x40);
        assert_eq!(c.channel_list(11, h, 1, &mut handles, |_| Some(4096)), 0x40);
        assert_eq!(c.channel_list(11, h, 1, &mut handles, resolve), 0);
        assert_eq!(ids(&handles), [86, miss, miss, miss, miss, miss]);
    }

    #[test]
    fn idle_requires_a_live_channel_of_the_owned_device_or_subdevice() {
        let mut c = Clients::new();
        let (h, mut args, _, _) = channel_fixture(&mut c);
        let mut req = fifo_packet(h, 4, 9, CHANNEL);
        c.allocate_channel(11, &mut req, &mut args, |_| {
            Ok(Arc::new(TestObject(CHANNEL, 0xd100c56f)))
        }).unwrap();
        assert_eq!(word(&req, 40), 0);
        assert_eq!(c.idle_channel(11, h, 1, 9), Ok(0xd100c56f));
        assert_eq!(c.idle_channel(11, h, 2, 9), Ok(0xd100c56f));
        assert!(c.idle_channel(12, h, 1, 9).is_err());
        assert!(c.idle_channel(11, h, 3, 9).is_err());
        assert!(c.idle_channel(11, h, 1, 4).is_err());
        assert!(c.idle_channel(11, h, 1, 0xd100c56f).is_err());
        assert_eq!(release(&mut c, 11, h, 4, 9), 0);
        assert!(c.idle_channel(11, h, 1, 9).is_err());
    }

    #[test]
    fn gr_runqueue_tracks_the_selected_share_before_pinning() {
        let mut c = Clients::new();
        let (h, mut args, mut unmap, _) = channel_fixture(&mut c);
        for id in [1, 2] {
            let mut req = fifo_packet(h, 4, 0xcef000c0 + id, CONTEXT_SHARE);
            let mut share = [0; 12];
            put(&mut share, 0, 3);
            put(&mut share, 4, 2); // explicit subcontext
            put(&mut share, 8, id);
            c.allocate_fifo(11, &mut req, &mut share, |r| {
                Ok(Arc::new(TestObject(r.class(), 0xd1009067 + id)))
            })
            .unwrap();
            assert_eq!(word(&req, 40), 0);
        }
        let mut req = fifo_packet(h, 4, 9, CHANNEL);
        for (share, flags) in [
            (0xcef00000, 0x1000_0010),
            (0xcef000c1, 0),
            (0xcef000c2, 0),

        ] {
            put(&mut args, 20, flags);
            put(&mut args, 24, share);
            c.allocate_channel(11, &mut req, &mut args, |_| panic!())
                .unwrap();
            assert_eq!(word(&req, 40), Status::NotSupported as u32);
        }
        put(&mut args, 20, 0x1000_0010);
        put(&mut args, 24, 0xcef000c2);
        c.allocate_channel(11, &mut req, &mut args, |r| {
            assert!(r.args.runqueue_one());
            assert_eq!(r.subctx, 2);
            assert_eq!(r.share.as_ref().unwrap().handle(), 0xd1009069);
            Ok(Arc::new(TestObject(CHANNEL, 0xd100c56f)))
        })
        .unwrap();
        assert_eq!(word(&req, 40), 0);
        c.unmap_dma(11, &mut unmap).unwrap();
        assert_eq!(word(&unmap, 40), 0x40);
        assert_eq!(release(&mut c, 11, h, 4, 0xcef000c2), 0);
        c.unmap_dma(11, &mut unmap).unwrap();
        assert_eq!(word(&unmap, 40), 0);
    }

    #[test]
    fn channel_pins_the_covered_fifo_and_uses_physical_objects() {
        let mut c = Clients::new();
        let (h, mut args, mut unmap, token) = channel_fixture(&mut c);
        let mut req = fifo_packet(h, 4, 9, CHANNEL);
        assert_eq!(
            Allocation::parse(&req).unwrap().input(),
            Some((0x1000, 376))
        );
        c.allocate_channel(12, &mut req, &mut args, |_| panic!())
            .unwrap();
        assert_eq!(word(&req, 40), 0x33);
        for (off, value) in [
            (0, 2),
            (8, 0x4020000),
            (16, 16384),
            (24, 5),
            (36, 4),
            (72, 0x80000),
        ] {
            let mut bad = args;
            put(&mut bad, off, value);
            c.allocate_channel(11, &mut req, &mut bad, |_| panic!())
                .unwrap();
            assert_ne!(word(&req, 40), 0);
        }
        c.allocate_channel(11, &mut req, &mut args, |_| Err(0x56))
            .unwrap();
        assert_eq!(word(&req, 40), 0x56);
        let mut retained = None;
        c.allocate_channel(11, &mut req, &mut args, |r| {
            assert_eq!(r.group.as_ref().unwrap().handle(), 0xd100a06c);
            assert_eq!(r.share.as_ref().unwrap().handle(), 0xd1009067);
            assert_eq!(r.space.handle(), 0xd10090f1);
            assert_eq!(r.subctx, 0);
            assert_eq!((r.fifo.size(), r.fifo_offset), (0x20000, 0x10000));
            assert_eq!(r.args.offset + 512, r.userd.size());
            assert_eq!((r.notifier.offset, r.notifier.size), (80, 4016));
            retained = Some(r);
            Ok(Arc::new(TestObject(CHANNEL, 0xd100c56f)))
        })
        .unwrap();
        assert_eq!(word(&req, 40), 0);
        assert_eq!(c.channel(11, h, 9).unwrap().handle(), 0xd100c56f);
        assert_eq!(c.class(11, h, 9), Some(CHANNEL));
        assert!(c.channel(12, h, 9).is_none());
        assert_eq!(release(&mut c, 11, h, 1, 6), 0x40);
        assert_eq!(release(&mut c, 11, h, 1, 5), 0x40);
        c.unmap_dma(11, &mut unmap).unwrap();
        assert_eq!(word(&unmap, 40), 0x40);
        assert_eq!(release(&mut c, 11, h, 1, 4), 0);
        assert_eq!(c.class(11, h, 9), None);
        // Simulate delayed GSP channel retirement after group destruction.
        c.unmap_dma(11, &mut unmap).unwrap();
        assert_eq!(word(&unmap, 40), 0x40);
        assert_eq!(token.attempts.load(Relaxed), 0);
        drop(retained);
        c.unmap_dma(11, &mut unmap).unwrap();
        assert_eq!(word(&unmap, 40), 0);
        assert_eq!(token.attempts.load(Relaxed), 1);
    }

    #[test]
    fn zcull_pin_outlives_the_channel_and_protects_the_entire_vram_range() {
        let mut c = Clients::new();
        let (h, mut args, _, _) = channel_fixture(&mut c);
        let mut req = fifo_packet(h, 4, 9, CHANNEL);
        c.allocate_channel(11, &mut req, &mut args, |_| {
            Ok(Arc::new(TestObject(CHANNEL, 0xd100c56f)))
        })
        .unwrap();
        assert_eq!(word(&req, 40), 0);
        let channel = c.gr_channel(11, h, 2, 9).unwrap();
        assert_eq!(channel.handle(), 0xd100c56f);
        assert!(c.gr_channel(12, h, 2, 9).is_err());
        assert!(c.gr_channel(11, h, 1, 9).is_err());
        assert_eq!(c.gr_channel(11, h, 2, 4).unwrap().handle(), 0xd100a06c);
        assert!(c.gr_channel(12, h, 2, 4).is_err());

        // GA106 R615: 0x78600 bytes, 4 KiB aligned, in a 512 KiB allocation.
        // Use an alias of the channel PDB to exercise physical identity.
        const VA: u64 = 0x4280000;
        const SIZE: u32 = 0x78600;
        let mut dup = dup_packet([h, 1, 10, h, 3, 0]);
        c.duplicate(11, &mut dup, |_, _| false).unwrap();
        assert_eq!(word(&dup, 24), 0);
        c.reserve_va(11, h, 1, 10, 11, Some(VA), 0x80000, 4096, None)
            .unwrap();
        c.allocate_heap(11, h, 1, 12, LOCAL_USER, 0x80000, || {
            Ok(Arc::new(TestMemory(LOCAL_USER, 0x80000)))
        })
        .unwrap();
        assert!(c.pin_zcull(11, h, 2, 9, VA, SIZE, 4096).is_err());
        let token = Arc::new(MockMapping::default());
        let mut map = [0; 64];
        for (i, w) in [h, 1, 11, 12, 0, 0, 0x80000].into_iter().enumerate() {
            put(&mut map, 4 * i, w);
        }
        c.map_dma(11, &mut map, |_| Ok(token.clone())).unwrap();
        assert_eq!(word(&map, 56), 0);
        assert_eq!(address(&map, 48), VA);
        assert!(c.pin_zcull(12, h, 2, 9, VA, SIZE, 4096).is_err());
        assert!(c.pin_zcull(11, h, 1, 9, VA, SIZE, 4096).is_err());
        for (base, size, align, status) in [
            (VA, 0, 4096, 0x1f),
            (VA, SIZE, 3, 0x1f),
            (VA + 256, SIZE, 256, 0x1f),
            (VA + 4096, SIZE, 65536, 0x1f),
            (u64::MAX - 4095, SIZE, 4096, 0x2e),
            (VA + 0x8000, SIZE, 4096, 0x37),
            (0x4000000, 4096, 4096, 0x56), // system memory
        ] {
            assert_eq!(
                c.pin_zcull(11, h, 2, 9, base, size, align).err(),
                Some(status)
            );
        }
        let (target, pin) = c.pin_zcull(11, h, 2, 9, VA, SIZE, 4096).unwrap();
        assert!(Arc::ptr_eq(&target, &channel));
        // Exactly the last 121 pages remain available.
        let (_, second) = c.pin_zcull(11, h, 2, 9, VA + 0x7000, SIZE, 4096).unwrap();
        drop((target, channel, second));
        assert_eq!(release(&mut c, 11, h, 1, 4), 0);
        assert!(c.gr_channel(11, h, 2, 4).is_err());
        assert!(c.gr_channel(11, h, 2, 9).is_err());
        assert_eq!(release(&mut c, 11, h, 1, 12), 0x40);
        assert_eq!(release(&mut c, 11, h, 1, 11), 0x40);
        let mut unmap = [0; 48];
        for (i, w) in [h, 1, 11, 0, 0, 0, VA as u32].into_iter().enumerate() {
            put(&mut unmap, 4 * i, w);
        }
        c.unmap_dma(11, &mut unmap).unwrap();
        assert_eq!(word(&unmap, 40), 0x40);
        assert_eq!(token.attempts.load(Relaxed), 0);
        drop(pin);
        c.unmap_dma(11, &mut unmap).unwrap();
        assert_eq!(word(&unmap, 40), 0);
        assert_eq!(token.attempts.load(Relaxed), 1);
    }

    #[test]
    fn direct_ofa_requires_a_validated_c7fa_child_on_the_owned_channel() {
        let mut c = Clients::new();
        let (h, mut args, mut unmap, token) = channel_fixture(&mut c);
        // NVOS64 from the R615 game trace. The pointer is non-null even
        // though paramsSize is zero. Nested parameters use the SDK layout.
        let channel = 0xbefb010f;
        let name = 0xbefb8600;
        let mut alloc = fifo_packet(h, channel, name, 0xc7fa);
        assert_eq!(Allocation::parse(&alloc).unwrap().input(), Some((0x1000, 12)));
        let mut p = [0; 12];
        put(&mut p, 0, 12);
        put(&mut p, 4, 1);
        put(&mut args, 24, 0);
        put(&mut args, 28, 3);
        put(&mut args, 136, 51);
        let mut req = fifo_packet(h, 1, channel, CHANNEL);
        c.allocate_channel(11, &mut req, &mut args, |r| {
            assert!(r.group.is_none() && r.share.is_none());
            assert_eq!((r.args.engine, r.args.space, r.subctx), (51, 3, 0));
            Ok(Arc::new(TestObject(CHANNEL, 0xd100c56f)))
        })
        .unwrap();
        assert_eq!(word(&req, 40), 0);
        assert!(c.gr_channel(11, h, 2, channel).is_err());
        c.allocate_engine(12, &mut alloc, &mut p, |_| panic!()).unwrap();
        assert_eq!(word(&alloc, 40), Status::InvalidObjectHandle as u32);
        let child = rm_fifo::Child {
            class: 0xc7fa,
            engine: 51,
            operand: 0xc7fa,
        };
        c.allocate_engine(11, &mut alloc, &mut p, |r| {
            Ok((Arc::new(TestObject(r.class, 0xd100c7fa)), child, 1))
        })
        .unwrap();
        assert_eq!(word(&alloc, 40), Status::InvalidState as u32);
        assert!(c.child(11, h, channel, name).is_err());
        for reply in [
            rm_fifo::Child { engine: 62, ..child },
            rm_fifo::Child { operand: 0xc7b5, ..child },
            rm_fifo::Child { class: 0xc7b5, ..child },
        ] {
            c.allocate_engine(11, &mut alloc, &mut p, |r| {
                Ok((Arc::new(TestObject(r.class, 0xd100c7fa)), reply, 0))
            })
            .unwrap();
            assert_eq!(word(&alloc, 40), Status::InvalidState as u32);
            assert!(c.child(11, h, channel, name).is_err());
        }
        c.allocate_engine(11, &mut alloc, &mut p, |r| {
            assert_eq!(r.channel.handle(), 0xd100c56f);
            assert_eq!((r.class, r.engine, r.index), (0xc7fa, 51, 1));
            Ok((Arc::new(TestObject(r.class, 0xd100c7fa)), child, 0))
        })
        .unwrap();
        assert_eq!(word(&alloc, 40), 0);
        assert_eq!(c.child(11, h, channel, name), Ok(child));
        assert!(c.child(12, h, channel, name).is_err());
        c.unmap_dma(11, &mut unmap).unwrap();
        assert_eq!(word(&unmap, 40), Status::InvalidState as u32);
        assert_eq!(release(&mut c, 11, h, 1, channel), 0);
        assert_eq!(c.class(11, h, name), None);
        c.unmap_dma(11, &mut unmap).unwrap();
        assert_eq!(word(&unmap, 40), 0);
        assert_eq!(token.attempts.load(Relaxed), 1);
    }

    #[test]
    fn device_copy_channels_resolve_the_explicit_space_and_pin_the_fifo() {
        let mut c = Clients::new();
        let (h, mut args, mut unmap, token) = channel_fixture(&mut c);
        put(&mut args, 24, 0);
        put(&mut args, 28, 3);
        put(&mut args, 136, 11);
        let mut req = fifo_packet(h, 4, 9, CHANNEL);
        c.allocate_channel(11, &mut req, &mut args, |_| panic!())
            .unwrap();
        assert_eq!(word(&req, 40), Status::InvalidObjectParent as u32);
        put(&mut req, 4, 1);
        for (off, value) in [(28, 4), (8, 0x4020000), (36, 5), (72, 0x80000)] {
            let mut bad = args;
            put(&mut bad, off, value);
            c.allocate_channel(11, &mut req, &mut bad, |_| panic!())
                .unwrap();
            assert_ne!(word(&req, 40), 0);
        }
        c.allocate_channel(11, &mut req, &mut args, |r| {
            Ok(Arc::new(TestObject(CHANNEL, r.space.handle())))
        })
        .unwrap();
        assert_eq!(word(&req, 40), Status::InvalidState as u32);
        assert_eq!(c.class(11, h, 9), None);

        // The CE queues need no guest TSG. The second queue names an
        // alias of the PDB through which its FIFO was originally mapped.
        assert_eq!(release(&mut c, 11, h, 1, 4), 0);
        let mut alias = dup_packet([h, 1, 4, h, 3, 0]);
        c.duplicate(11, &mut alias, |_, _| false).unwrap();
        assert_eq!(word(&alias, 24), 0);
        for (engine, va, fifo, offset, channel, child) in [
            (11, 3, 0x4000000, 0x7fc00, 9, 10),
            (12, 4, 0x4010000, 0x7fa00, 11, 12),
        ] {
            put(&mut req, 8, channel);
            put(&mut args, 8, fifo);
            put(&mut args, 28, va);
            put(&mut args, 72, offset);
            put(&mut args, 136, engine);
            c.allocate_channel(11, &mut req, &mut args, |r| {
                assert!(r.group.is_none() && r.share.is_none());
                assert_eq!((r.args.engine, r.args.space, r.subctx), (engine, va, 0));
                assert_eq!(r.space.handle(), 0xd10090f1);
                assert_eq!(r.fifo_offset, u64::from(fifo - 0x4000000));
                Ok(Arc::new(TestObject(CHANNEL, 0xd1000000 | channel)))
            })
            .unwrap();
            assert_eq!(word(&req, 40), 0);
            assert_eq!(c.class(11, h, channel), Some(CHANNEL));
            assert_eq!(c.gr_channel(11, h, 2, channel).err(), Some(0x56));
            assert_eq!(
                c.pin_zcull(11, h, 2, channel, 0x4280000, 0x78600, 4096)
                    .err(),
                Some(0x56)
            );
            let mut alloc = fifo_packet(h, channel, child, 0xc7b5);
            let mut p = [0; 8];
            put(&mut p, 0, 1);
            put(&mut p, 4, 9);
            c.allocate_engine(11, &mut alloc, &mut p, |_| panic!())
                .unwrap();
            assert_eq!(word(&alloc, 40), Status::NotSupported as u32);
            put(&mut p, 4, engine);
            let result = rm_fifo::Child {
                class: 0xc7b5,
                engine,
                operand: 0xc7b5,
            };
            c.allocate_engine(11, &mut alloc, &mut p, |r| {
                assert_eq!(r.channel.handle(), 0xd1000000 | channel);
                Ok((Arc::new(TestObject(r.class, 0xd1000000 | child)), result, 0))
            })
            .unwrap();
            assert_eq!(word(&alloc, 40), 0);
            assert_eq!(c.child(11, h, channel, child), Ok(result));
        }
        assert_eq!(release(&mut c, 11, h, 9, 10), 0);
        assert_eq!(release(&mut c, 11, h, 1, 9), 0);
        c.unmap_dma(11, &mut unmap).unwrap();
        assert_eq!(word(&unmap, 40), Status::InvalidState as u32);
        assert_eq!(token.attempts.load(Relaxed), 0);
        assert_eq!(release(&mut c, 11, h, 1, 4), 0);
        assert_eq!(c.class(11, h, 11), None);
        assert_eq!(c.class(11, h, 12), None);
        c.unmap_dma(11, &mut unmap).unwrap();
        assert_eq!(word(&unmap, 40), 0);
        assert_eq!(token.attempts.load(Relaxed), 1);
    }

    #[test]
    fn fifo_nonstall_local_timeline_trigger_and_irq_share_the_os_event() {
        use rm_event::{Queue, ALLOC_OS_EVENT, EVENT, EVENT_OS, SET_NOTIFICATION, TRIGGER_FIFO};
        struct Registration;
        impl rm_event::Subscription for Registration {}
        let q = Queue::new().unwrap();
        let mut c = Clients::new();
        let h = setup_subdevice(&mut c, 11);
        let mut io = [0; 16];
        put(&mut io, 0, h);
        put(&mut io, 4, 1);
        put(&mut io, 8, 18);
        c.os_event(11, 100, 18, &q, ALLOC_OS_EVENT, &mut io)
            .unwrap();
        assert_eq!(word(&io, 12), 0);
        let mut req = fifo_packet(h, 2, 0x30, EVENT);
        let mut p = [0; 24];
        put(&mut p, 8, EVENT_OS);
        put(&mut p, 12, 0x0800_0023);
        put(&mut p, 16, 18);
        let mut irq = None;
        c.allocate_event(11, 11, &mut req, &p, |r| {
            assert!(r.nonstall && r.source.is_none());
            assert_eq!(r.index, 35);
            irq = Some(r.signal);
            Ok(Arc::new(Registration))
        })
        .unwrap();
        assert_eq!(word(&req, 40), 0);
        let irq = irq.unwrap();
        let set = |c: &Clients, action| {
            let mut p = [0; 20];
            put(&mut p, 0, 35);
            put(&mut p, 4, action);
            c.event_control(11, h, 2, SET_NOTIFICATION, &p)
        };
        let trigger =
            |c: &Clients, id: u32| c.event_control(11, h, 2, TRIGGER_FIFO, &id.to_le_bytes());
        assert_eq!(set(&c, 2), 0);
        assert_eq!(set(&c, 2), 0x40);
        assert_eq!(trigger(&c, 0x31), 0x33);
        assert_ne!(c.event_control(12, h, 2, TRIGGER_FIFO, &[0; 4]), 0);
        assert!(irq.post(0, 0));
        assert_eq!(trigger(&c, 0x30), 0);
        assert_eq!(trigger(&c, 0), 0);
        let mut read = [0; 16];
        put(&mut read, 0, 4096);
        for _ in 0..3 {
            let (_, record) = q.get_event(&mut read).unwrap().unwrap();
            assert_eq!((word(&record, 0), word(&record, 4)), (0x30, 35));
        }
        assert_eq!(set(&c, 0), 0);
        assert!(!irq.post(0, 0));
        assert_eq!(set(&c, 1), 0);
        assert_eq!(trigger(&c, 0), 0);
        assert!(!irq.post(0, 0));
        assert_eq!(set(&c, 2), 0);
        assert_eq!(release(&mut c, 11, h, 2, 0x30), 0);
        assert!(!irq.post(0, 0));
        assert_eq!(set(&c, 2), 0x40);
    }

    #[test]
    fn os_event_subdevice_alias_is_scoped_to_the_owner() {
        let q = rm_event::Queue::new().unwrap();
        let mut c = Clients::new();
        let h = setup_subdevice(&mut c, 11);
        let mut io = [0; 16];
        put(&mut io, 0, h);
        put(&mut io, 4, 2);
        put(&mut io, 8, 17);
        c.os_event(12, 100, 17, &q, rm_event::ALLOC_OS_EVENT, &mut io).unwrap();
        assert_ne!(word(&io, 12), 0);
        c.os_event(11, 100, 17, &q, rm_event::ALLOC_OS_EVENT, &mut io).unwrap();
        assert_eq!(word(&io, 12), 0);
        put(&mut io, 4, 1);
        c.os_event(11, 100, 17, &q, rm_event::FREE_OS_EVENT, &mut io).unwrap();
        assert_eq!(word(&io, 12), 0);
    }

    #[test]
    fn os_events_are_tied_to_an_open_file_and_real_source() {
        use rm_event::{Queue, ALLOC_OS_EVENT, EVENT, EVENT_OS, FREE_OS_EVENT};
        struct Registration;
        impl rm_event::Subscription for Registration {}
        let q = Queue::new().unwrap();
        let mut c = Clients::new();
        let h = setup_subdevice(&mut c, 11);
        let mut io = [0; 16];
        put(&mut io, 0, h);
        put(&mut io, 4, 1);
        put(&mut io, 8, 17);
        let mut os = |c: &mut Clients, owner, file, fd, cmd| {
            c.os_event(owner, file, fd, &q, cmd, &mut io).unwrap();
            word(&io, 12)
        };
        assert_ne!(os(&mut c, 12, 100, 17, ALLOC_OS_EVENT), 0);
        assert_ne!(os(&mut c, 11, 100, 18, ALLOC_OS_EVENT), 0);
        assert_ne!(os(&mut c, 11, 11, 17, ALLOC_OS_EVENT), 0);
        assert_eq!(os(&mut c, 11, 100, 17, ALLOC_OS_EVENT), 0);
        assert_eq!(os(&mut c, 11, 101, 17, ALLOC_OS_EVENT), 0x1a);
        assert_eq!(os(&mut c, 11, 101, 17, FREE_OS_EVENT), 0x28);
        let mut req = fifo_packet(h, 2, 0xbeef0404, EVENT_OS);
        let mut p = [0; 24];
        put(&mut p, 8, EVENT_OS);
        put(&mut p, 12, 0x0800000c);
        put(&mut p, 16, 17);
        assert_eq!(Allocation::parse(&req).unwrap().input(), Some((4096, 24)));
        c.allocate_event(11, 101, &mut req, &p, |_| panic!())
            .unwrap();
        assert_eq!(word(&req, 40), 0x57);
        c.allocate_event(11, 100, &mut req, &p, |_| Err(0x56))
            .unwrap();
        assert_eq!(word(&req, 40), 0x56);
        let mut delayed = None;
        c.allocate_event(11, 100, &mut req, &p, |r| {
            assert!(r.source.is_none() && r.nonstall);
            assert_eq!(r.index, 12);
            delayed = Some(r.signal);
            Ok(Arc::new(Registration))
        })
        .unwrap();
        assert_eq!(word(&req, 40), 0);
        let old = delayed.unwrap();
        assert!(old.post(8, 3));
        assert_eq!(c.class(11, h, 0xbeef0404), Some(EVENT_OS));
        assert_eq!(os(&mut c, 11, 100, 17, FREE_OS_EVENT), 0);
        assert_eq!(os(&mut c, 11, 100, 17, FREE_OS_EVENT), 0x28);
        assert_eq!(os(&mut c, 11, 100, 17, ALLOC_OS_EVENT), 0);
        assert!(!old.post(8, 3));
        assert_eq!(release(&mut c, 11, h, 2, 0xbeef0404), 0);
        let mut req = fifo_packet(h, 2, 0x32, EVENT);
        let token = Arc::new(Registration);
        c.allocate_event(11, 11, &mut req, &p, |r| {
            assert!(r.signal.post(0, 0));
            Ok(token.clone())
        })
        .unwrap();
        assert_eq!(word(&req, 40), 0);
        assert_eq!(Arc::strong_count(&token), 2);
        let mut header = [0; 16];
        put(&mut header, 0, 4096);
        let (_, record) = q.get_event(&mut header).unwrap().unwrap();
        assert_eq!(word(&record, 0), 0x32);
        assert_eq!(release(&mut c, 11, h, 1, 2), 0);
        assert_eq!(Arc::strong_count(&token), 1);
        assert_eq!(c.class(11, h, 0x32), None);
        c.close(100);
        assert_eq!(os(&mut c, 11, 100, 17, FREE_OS_EVENT), 0x28);
        assert_eq!(os(&mut c, 11, 100, 17, ALLOC_OS_EVENT), 0);
        c.close(11);
        assert!(rm_event::Endpoint::new(&q).is_ok());
    }

    #[test]
    fn icd_channel_descendants_publish_only_physical_class_operands() {
        let mut c = Clients::new();
        let (h, mut args, _, _) = channel_fixture(&mut c);
        let parent = 0xbeef0100;
        let mut req = fifo_packet(h, 4, parent, CHANNEL);
        c.allocate_channel(11, &mut req, &mut args, |_| {
            Ok(Arc::new(TestObject(CHANNEL, 0xd100c56f)))
        })
        .unwrap();
        assert_eq!(word(&req, 40), 0);
        // KvbEt781: per-head GF100_DISP_SW followed by 2D, CE, I2M,
        // graphics and compute. Nested values are mock inputs.
        for (i, (name, class, engine, n)) in [
            (0xbeef4900, 0x9072, 0x22, 12),
            (0xbeef4901, 0x9072, 0x22, 12),
            (0xbeef4902, 0x9072, 0x22, 12),
            (0xbeef4903, 0x9072, 0x22, 12),
            (0xbeef502d, 0x902d, 1, 0),
            (0xbeefa0b5, 0xc7b5, 9, 8),
            (0xbeef3901, 0xa140, 1, 0),
            (0xbeef9097, 0xc797, 1, 0),
            (0xbeef90c0, 0xc7c0, 1, 0),
        ]
        .into_iter()
        .enumerate()
        {
            let mut alloc = child(h, parent, name, class);
            let mut p = [0; 12];
            if n > 0 {
                put(&mut alloc, 16, 0x1000);
                assert_eq!(
                    Allocation::parse(&alloc).unwrap().input(),
                    Some((0x1000, n))
                );
            } else {
                assert_eq!(Allocation::parse(&alloc).unwrap().input(), None);
            }
            if n == 12 {
                put(&mut p, 0, i as u32);
                put(&mut p, 8, u32::MAX);
            } else if n == 8 {
                put(&mut p, 0, 1);
                put(&mut p, 4, 11);
            }
            let result = rm_fifo::Child {
                class,
                engine,
                operand: if n == 8 {
                    0x3c7b5
                } else if n == 12 {
                    i as u32 + 1
                } else {
                    class
                },
            };
            c.allocate_engine(11, &mut alloc, &mut p[..n], |r| {
                assert_eq!(r.channel.handle(), 0xd100c56f);
                assert_eq!(r.class, class);
                assert_eq!(r.engine, if n == 8 { 11 } else { engine });
                assert_eq!(r.index, if n == 12 { i as u32 } else { 0 });
                Ok((
                    Arc::new(TestObject(class, 0xd1000100 + i as u32)),
                    result,
                    if n == 12 { 0xab } else { 0 },
                ))
            })
            .unwrap();
            assert_eq!(word(&alloc, 40), 0);
            if n == 12 {
                assert_eq!(word(&p, 8), 0xab);
            }
            assert_eq!(c.child(11, h, parent, name), Ok(result));
            assert_eq!(c.child(11, h, parent + 1, name), Err(0x57));
            assert_eq!(c.child(12, h, parent, name), Err(0x57));
            assert_eq!(c.class(11, h, name), Some(class));
            c.allocate_engine(11, &mut alloc, &mut p[..n], |_| panic!())
                .unwrap();
            assert_eq!(word(&alloc, 40), 0x19);
        }
        assert_eq!(c.child(11, h, parent, h), Err(0x1f));
        // The ICD registers vblank under a specific DISP_SW child.
        struct Vblank;
        impl rm_event::Subscription for Vblank {}
        let token = Arc::new(Vblank);
        let queue = rm_event::Queue::new().unwrap();
        let mut io = [0; 16];
        put(&mut io, 0, h);
        put(&mut io, 4, 1);
        put(&mut io, 8, 18);
        c.os_event(11, 102, 18, &queue, rm_event::ALLOC_OS_EVENT, &mut io)
            .unwrap();
        assert_eq!(word(&io, 12), 0);
        let mut event = fifo_packet(h, 0xbeef4900, 0xbeef0400, rm_event::EVENT_OS);
        let mut p = [0; 24];
        put(&mut p, 16, 18);
        c.allocate_event(11, 102, &mut event, &p, |_| panic!())
            .unwrap();
        assert_eq!(word(&event, 40), 0x56);
        put(&mut p, 12, 9);
        c.allocate_event(11, 102, &mut event, &p, |r| {
            assert_eq!(r.source.unwrap().handle(), 0xd1000100);
            assert!(!r.nonstall);
            assert_eq!(r.index, 9);
            Ok(token.clone())
        })
        .unwrap();
        assert_eq!(word(&event, 40), 0);
        assert_eq!(c.class(11, h, 0xbeef0400), Some(rm_event::EVENT_OS));
        assert_eq!(Arc::strong_count(&token), 2);
        assert_eq!(release(&mut c, 11, h, parent, 0xbeef4900), 0);
        assert_eq!(Arc::strong_count(&token), 1);
        assert_eq!(c.class(11, h, 0xbeef0400), None);
        assert_eq!(c.child(11, h, parent, 0xbeef4900), Err(0x57));
        assert!(c.child(11, h, parent, 0xbeef4901).is_ok());
        assert_eq!(release(&mut c, 11, h, 4, parent), 0);
        assert_eq!(c.class(11, h, 0xbeef4901), None);
        assert_eq!(c.child(11, h, parent, 0xbeef9097), Err(0x57));
    }

    const MESSAGE_VA: u64 = 0x1_200f_e000;

    fn message_fixture(c: &mut Clients) -> (u32, [u8; 64], [u8; 48]) {
        let (h, mut args, _, _) = channel_fixture(c);
        let mut channel = fifo_packet(h, 4, 9, CHANNEL);
        c.allocate_channel(11, &mut channel, &mut args, |_| {
            Ok(Arc::new(TestObject(CHANNEL, 0xd100c56f)))
        })
        .unwrap();
        assert_eq!(word(&channel, 40), 0);
        for (name, class) in [(10, 0xc7c0), (11, 0xc797)] {
            let mut object = child(h, 9, name, class);
            c.allocate_engine(11, &mut object, &mut [], |_| {
                Ok((
                    Arc::new(TestObject(class, 0xd1000000 | class)),
                    rm_fifo::Child {
                        class,
                        engine: 1,
                        operand: class,
                    },
                    0,
                ))
            })
            .unwrap();
            assert_eq!(word(&object, 40), 0);
        }
        let mut dup = dup_packet([h, 1, 12, h, 3, 0]);
        c.duplicate(11, &mut dup, |_, _| false).unwrap();
        assert_eq!(word(&dup, 24), 0);
        let mut range = [0; 24];
        range[..8].copy_from_slice(&MESSAGE_VA.to_le_bytes());
        range[8..16].copy_from_slice(&(MESSAGE_VA + 8191).to_le_bytes());
        put(&mut range, 16, 12);
        assert_eq!(
            alloc_child(c, 11, child(h, 1, 13, MEMORY_VIRTUAL), &range),
            0
        );
        let mut map = [0; 64];
        for (i, w) in [h, 1, 13, 10, 0, 0, 4096].into_iter().enumerate() {
            put(&mut map, i * 4, w);
        }
        let mut unmap = [0; 48];
        unmap[..12].copy_from_slice(&map[..12]);
        unmap[24..32].copy_from_slice(&MESSAGE_VA.to_le_bytes());
        (h, map, unmap)
    }

    #[test]
    fn exception_session_requires_an_owned_live_compute_and_device() {
        let mut c = Clients::new();
        let (h, _, _) = message_fixture(&mut c);
        let other = setup_subdevice(&mut c, 11);
        assert_eq!(alloc_child(&mut c, 11, child(h, h, 14, DEVICE), &[]), 0);
        assert_eq!(alloc_child(&mut c, 11, child(h, 14, 15, SUBDEVICE), &[]), 0);
        let mut p = [0; 12];
        put(&mut p, 8, 10);
        let mut req = fifo_packet(h, 1, 16, GT200_DEBUGGER);
        assert_eq!(Allocation::parse(&req).unwrap().input(), Some((4096, 12)));
        for (owner, parent, old, client, target, n, expected) in [
            (12, 1, 0, h, 10, 12, 0x33), (11, 2, 0, h, 10, 12, 0x36),
            (11, 14, 0, h, 10, 12, 0x36), (11, 1, 0, other, 10, 12, 0x1b),
            (11, 1, 1, h, 10, 12, 0x1f), (11, 1, 0, 0, 11, 12, 0x36),
            (11, 1, 0, h, 9, 12, 0x36), (11, 1, 0, h, 10, 8, 0x3a),
        ] {
            let mut bad = fifo_packet(h, parent, 16, GT200_DEBUGGER);
            let mut params = p;
            put(&mut params, 0, old);
            put(&mut params, 4, client);
            put(&mut params, 8, target);
            c.allocate_exception(owner, &mut bad, &params[..n], |_| panic!()).unwrap();
            assert_eq!(word(&bad, 40), expected);
        }
        c.allocate_exception(11, &mut req, &p, |_| Err(0x56)).unwrap();
        assert_eq!(word(&req, 40), 0x56);
        assert_eq!(c.class(11, h, 16), None);
        for (class, handle) in [(0xc7c0, 0xd1010000), (GT200_DEBUGGER, 0xd100c7c0),
                                (GT200_DEBUGGER, 0x5c000073)] {
            c.allocate_exception(11, &mut req, &p, |_| Ok(Arc::new(TestObject(class, handle)))).unwrap();
            assert_eq!(word(&req, 40), 0x40);
        }
        for (client, physical) in [(0, 0xd1010001), (h, 0xd1010002)] {
            put(&mut p, 4, client);
            let session = Arc::new(TestObject(GT200_DEBUGGER, physical));
            c.allocate_exception(11, &mut req, &p, |source| {
                assert_eq!((source.class(), source.handle()), (0xc7c0, 0xd100c7c0));
                Ok(session.clone())
            }).unwrap();
            assert_eq!(word(&req, 40), 0);
            assert_eq!(c.class(11, h, 16), Some(GT200_DEBUGGER));
            assert_eq!(c.gpu_object(11, h, 16, GT200_DEBUGGER).unwrap().handle(), physical);
            assert!(c.gpu_object(12, h, 16, GT200_DEBUGGER).is_none());
            assert!(c.gpu_object(11, h, 16, ZBC).is_none());
            assert_eq!(Arc::strong_count(&session), 2);
            if client == 0 {
                assert_eq!(release(&mut c, 11, h, 1, 16), 0);
                assert_eq!(c.class(11, h, 10), Some(0xc7c0));
            } else {
                assert_eq!(release(&mut c, 11, h, 9, 10), 0);
            }
            assert_eq!(Arc::strong_count(&session), 1);
            assert_eq!(c.class(11, h, 16), None);
        }
        c.allocate_exception(11, &mut req, &p, |_| panic!()).unwrap();
        assert_eq!(word(&req, 40), 0x36);
    }

    #[test]
    fn cuda_compute_events_hold_the_physical_child_and_retire_with_it() {
        struct Registration {
            _source: Arc<dyn GpuObject>,
            _signal: rm_event::Signal,
        }
        impl rm_event::Subscription for Registration {}
        let mut c = Clients::new();
        let (h, _, _) = message_fixture(&mut c);
        let mut io = [0; 16];
        put(&mut io, 0, h);
        put(&mut io, 4, 2);
        let mut p = [0; 24];
        put(&mut p, 0, h);
        put(&mut p, 8, rm_event::EVENT_OS);
        let mut subscriptions = Vec::new();
        for i in 1..=4 {
            let fd = 21 + 2 * i;
            let file = 100 + i as usize;
            let q = rm_event::Queue::new().unwrap();
            put(&mut io, 8, fd);
            c.os_event(11, file, fd, &q, rm_event::ALLOC_OS_EVENT, &mut io).unwrap();
            assert_eq!(word(&io, 12), 0);
            put(&mut p, 16, fd);
            let mut req = fifo_packet(h, 10, 0x79 + i, rm_event::EVENT_OS);
            for index in [0, 5, 9, 0x0800000c] {
                put(&mut p, 12, 0x30000000 | index);
                c.allocate_event(11, file, &mut req, &p, |_| panic!()).unwrap();
                assert_eq!(word(&req, 40), 0x56);
            }
            put(&mut p, 12, 0x30000000 | i);
            let mut other = fifo_packet(h, 11, 0x79 + i, rm_event::EVENT_OS);
            c.allocate_event(11, file, &mut other, &p, |_| panic!()).unwrap();
            assert_eq!(word(&other, 40), 0x36); // C797, same channel
            c.allocate_event(11, file, &mut req, &p, |_| Err(0x40)).unwrap();
            assert_eq!(word(&req, 40), 0x40);
            assert_eq!(c.class(11, h, 0x79 + i), None);
            c.allocate_event(11, file, &mut req, &p, |event| {
                assert!(!event.nonstall);
                assert_eq!(event.index, i);
                let source = event.source.unwrap();
                assert_eq!((source.class(), source.handle()), (0xc7c0, 0xd100c7c0));
                let sub = Arc::new(Registration { _source: source, _signal: event.signal });
                subscriptions.push(Arc::downgrade(&sub));
                Ok(sub)
            }).unwrap();
            assert_eq!(word(&req, 40), 0);
            assert_eq!(c.class(11, h, 0x79 + i), Some(rm_event::EVENT_OS));
        }
        assert!(subscriptions.iter().all(|s| s.upgrade().is_some()));
        assert_eq!(release(&mut c, 11, h, 10, 0x7b), 0);
        assert!(subscriptions[1].upgrade().is_none());
        assert!(subscriptions[0].upgrade().is_some());
        assert_eq!(release(&mut c, 11, h, 9, 10), 0);
        assert!(subscriptions.iter().all(|s| s.upgrade().is_none()));
        assert_eq!(c.class(11, h, 0x7a), None);
        assert_eq!(c.class(11, h, 11), Some(0xc797));
    }

    #[test]
    fn smsked_requires_owned_compute_same_pdb_and_exact_nvos46_nvos47() {
        let mut c = Clients::new();
        let (h, mut map, mut unmap) = message_fixture(&mut c);
        assert_eq!(
            alloc_child(&mut c, 11, child(h, 1, 14, VA_SPACE), &[0; 56]),
            0
        );
        let mut range = [0; 24];
        put(&mut range, 16, 14);
        assert_eq!(
            alloc_child(&mut c, 11, child(h, 1, 15, MEMORY_VIRTUAL), &range),
            0
        );
        for (owner, off, v) in [
            (12, 12, 10),
            (11, 4, 2),
            (11, 8, 15),
            (11, 12, 11),
            (11, 12, 9), // channel, not the compute object
            (11, 16, 4096),
            (11, 24, 8192),
            (11, 32, 8),
            (11, 32, 0x100),
            (11, 48, 4096),
        ] {
            let mut bad = map;
            put(&mut bad, off, v);
            c.map_dma_with_smsked(
                owner,
                &mut bad,
                |_| panic!("unexpected heap mapping for owner={owner}, field={off}, value={v}"),
                |_| panic!("unexpected SMSKED mapping for owner={owner}, field={off}, value={v}"),
            )
            .unwrap();
            assert_ne!(word(&bad, 56), 0);
        }
        // A heap handle selects range mapping, even with an SMSKED-sized
        // payload. A failed install must return the range to the next user.
        let mut heap = map;
        put(&mut heap, 12, 6);
        let mut installed = false;
        c.map_dma_with_smsked(
            11,
            &mut heap,
            |binding| {
                assert_eq!((binding.size, binding.offset), (4096, 0));
                installed = true;
                Err(0x56)
            },
            |_| panic!("heap dispatched as SMSKED"),
        )
        .unwrap();
        assert!(installed);
        assert_eq!(word(&heap, 56), 0x56);
        c.map_dma_with_smsked(11, &mut map, |_| panic!(), |_| Err(0x56))
            .unwrap();
        assert_eq!(word(&map, 56), 0x56);
        let token = Arc::new(MockMapping::default());
        c.map_dma_with_smsked(
            11,
            &mut map,
            |_| panic!(),
            |b| {
                assert_eq!(
                    (b.channel.handle(), b.compute.handle(), b.space.handle()),
                    (0xd100c56f, 0xd100c7c0, 0xd10090f1)
                );
                assert_eq!(b.va, MESSAGE_VA);
                Ok(token.clone())
            },
        )
        .unwrap();
        assert_eq!(word(&map, 56), 0);
        assert_eq!(address(&map, 48), MESSAGE_VA);
        assert_eq!(c.class(11, h, 0), None);
        assert!(c.reservation(11, h, 1, 0).is_none());
        assert_ne!(release(&mut c, 11, h, 1, 0), 0);
        assert!(c
            .reserve_va(11, h, 1, 12, 16, Some(MESSAGE_VA), 4096, 0, None)
            .is_err());
        for (owner, off, v) in [
            (12, 12, 0),
            (11, 8, 15),
            (11, 12, 10),
            (11, 16, 1),
            (11, 24, 0x200ff000),
            (11, 32, 4096),
        ] {
            let mut bad = unmap;
            put(&mut bad, off, v);
            c.unmap_dma(owner, &mut bad).unwrap();
            assert_ne!(word(&bad, 40), 0);
        }
        assert_eq!(token.attempts.load(Relaxed), 0);
        token.fail.store(true, Relaxed);
        c.unmap_dma(11, &mut unmap).unwrap();
        assert_eq!(word(&unmap, 40), 0x56);
        assert_ne!(release(&mut c, 11, h, 9, 10), 0);
        assert_eq!(c.class(11, h, 10), Some(0xc7c0));
        token.fail.store(false, Relaxed);
        c.unmap_dma(11, &mut unmap).unwrap();
        assert_eq!(word(&unmap, 40), 0);
        assert!(c
            .reserve_va(11, h, 1, 12, 16, Some(MESSAGE_VA), 4096, 0, None)
            .is_ok());
        c.unmap_dma(11, &mut unmap).unwrap();
        assert_ne!(word(&unmap, 40), 0);
        c.close(11);
        assert_eq!(token.attempts.load(Relaxed), 3);
    }

    #[test]
    fn smsked_cascades_before_compute_channel_group_space_range_and_client() {
        for target in [10, 9, 0xcef00000, 4, 3, 12, 13, 1, 0] {
            let mut c = Clients::new();
            let (h, mut map, _) = message_fixture(&mut c);
            let token = Arc::new(MockMapping::default());
            c.map_dma_with_smsked(11, &mut map, |_| panic!(), |_| Ok(token.clone()))
                .unwrap();
            assert_eq!(word(&map, 56), 0);
            if target == 0 {
                c.close(11);
            } else {
                assert_eq!(release(&mut c, 11, h, 1, target), 0);
            }
            assert_eq!(token.attempts.load(Relaxed), 1);
            c.close(11);
            assert_eq!(token.attempts.load(Relaxed), 1);
        }
    }

    #[test]
    fn cuda_gr_params_copy_only_caps_and_keep_null_vulkan_allocations() {
        let mut c = Clients::new();
        let (h, mut args, _, _) = channel_fixture(&mut c);
        let mut req = fifo_packet(h, 4, 9, CHANNEL);
        c.allocate_channel(11, &mut req, &mut args, |_| {
            Ok(Arc::new(TestObject(CHANNEL, 0xd100c56f)))
        })
        .unwrap();
        assert_eq!(word(&req, 40), 0);
        let mut p = [0; 16];
        put(&mut p, 0, 2);
        put(&mut p, 8, 16);
        put(&mut p, 12, u32::MAX);
        let original = p;
        let mut alloc = fifo_packet(h, 9, 10, 0xc7c0);
        put(&mut alloc, 32, 12);
        assert_eq!(Allocation::parse(&alloc).unwrap().input(), None);
        c.allocate_engine(11, &mut alloc, &mut [], |_| panic!()).unwrap();
        assert_eq!(word(&alloc, 40), 0x3a);
        put(&mut alloc, 32, 0);
        c.allocate_engine(11, &mut alloc, &mut p, |_| Err(0x56)).unwrap();
        assert_eq!(word(&alloc, 40), 0x56);
        assert_eq!(c.class(11, h, 10), None);
        assert_eq!(p, original);
        let legacy = Allocation::parse(&alloc).unwrap();
        assert!(legacy.legacy_compute(&[0; 8]));
        assert!(!legacy.legacy_compute(&[0; 7]));
        assert!(!legacy.legacy_compute(&[1; 8]));
        c.allocate_engine(11, &mut alloc, &mut [0; 8], |_| Err(0x56)).unwrap();
        assert_eq!(word(&alloc, 40), 0x56);
        for (name, class, size, ptr) in [
            (10, 0xc7c0, 0, 0x1000), // CUDA, implicit NVOS64 length
            (11, 0xc797, 16, 0x1000),
            (12, 0xc7c0, 0, 0), // Vulkan
        ] {
            let mut alloc = child(h, 9, name, class);
            put(&mut alloc, 16, ptr);
            put(&mut alloc, 32, size);
            let input = Allocation::parse(&alloc).unwrap().input();
            assert_eq!(input, (ptr != 0).then_some((0x1000, 16)));
            let n = input.map_or(0, |(_, n)| n);
            let caps = 0x80000000 | name;
            p = original;
            c.allocate_engine(11, &mut alloc, &mut p[..n], |r| {
                assert_eq!((r.class, r.engine, r.index), (class, 1, 0));
                Ok((
                    Arc::new(TestObject(class, 0xd1000000 | name)),
                    rm_fifo::Child { class, engine: 1, operand: class },
                    caps,
                ))
            })
            .unwrap();
            assert_eq!(word(&alloc, 40), 0);
            assert_eq!(c.class(11, h, name), Some(class));
            assert_eq!(&p[..12], &original[..12]);
            assert_eq!(word(&p, 12), if ptr == 0 { u32::MAX } else { caps });
        }
    }

    #[test]
    fn engine_errors_never_publish_or_retarget_a_child() {
        let mut c = Clients::new();
        let (h, mut args, _, _) = channel_fixture(&mut c);
        let mut req = fifo_packet(h, 4, 9, CHANNEL);
        c.allocate_channel(11, &mut req, &mut args, |_| {
            Ok(Arc::new(TestObject(CHANNEL, 0xd100c56f)))
        })
        .unwrap();
        let mut alloc = child(h, 9, 10, 0xc797);
        c.allocate_engine(12, &mut alloc, &mut [], |_| panic!())
            .unwrap();
        assert_eq!(word(&alloc, 40), 0x33);
        for (at, v, status) in [
            (4, 4, 0x36),
            (12, 0x9080, 0x22),
            (16, 1, 0x3a),
            (24, 1, 0x56),
            (32, 4, 0x3a),
            (36, 1, 0x56),
        ] {
            let mut bad = alloc;
            put(&mut bad, at, v);
            c.allocate_engine(11, &mut bad, &mut [], |_| panic!())
                .unwrap();
            assert_eq!(word(&bad, 40), status);
        }
        for (class, name, engine, operand, caps) in [
            (0xc7c0, 0xd1000010, 1, 0xc797, 0),
            (0xc797, 0xd100c56f, 1, 0xc797, 0),
            (0xc797, 0xbeef9097, 1, 0xc797, 0),
            (0xc797, 0xd1000010, 9, 0xc797, 0),
            (0xc797, 0xd1000010, 1, 0xc7c0, 0),
        ] {
            c.allocate_engine(11, &mut alloc, &mut [], |_| {
                Ok((
                    Arc::new(TestObject(class, name)),
                    rm_fifo::Child {
                        class: 0xc797,
                        engine,
                        operand,
                    },
                    caps,
                ))
            })
            .unwrap();
            assert_eq!(word(&alloc, 40), 0x40);
            assert_eq!(c.class(11, h, 10), None);
        }
        for e in [0, 0x56] {
            c.allocate_engine(11, &mut alloc, &mut [], |_| Err(e))
                .unwrap();
            assert_eq!(word(&alloc, 40), if e == 0 { 0x40 } else { e });
            assert_eq!(c.child(11, h, 9, 10), Err(0x57));
        }
    }

    #[test]
    fn delayed_engine_retirement_keeps_parent_and_dma_alive() {
        struct LiveChannel(ChannelRequest);
        impl GpuObject for LiveChannel {
            fn class(&self) -> u32 {
                CHANNEL
            }
            fn handle(&self) -> u32 {
                0xd100c56f
            }
        }
        let mut c = Clients::new();
        let (h, mut args, mut unmap, token) = channel_fixture(&mut c);
        let mut req = fifo_packet(h, 4, 9, CHANNEL);
        c.allocate_channel(11, &mut req, &mut args, |r| Ok(Arc::new(LiveChannel(r))))
            .unwrap();
        let mut alloc = child(h, 9, 10, 0xc797);
        let mut retiring = None;
        c.allocate_engine(11, &mut alloc, &mut [], |r| {
            let live = (&*r.channel as &dyn core::any::Any)
                .downcast_ref::<LiveChannel>()
                .unwrap();
            assert_eq!(live.0.fifo_offset, 0x10000);
            retiring = Some(r);
            Ok((
                Arc::new(TestObject(0xc797, 0xd1000010)),
                rm_fifo::Child {
                    class: 0xc797,
                    engine: 1,
                    operand: 0xc797,
                },
                0,
            ))
        })
        .unwrap();
        assert_eq!(word(&alloc, 40), 0);
        assert_eq!(release(&mut c, 11, h, 1, 4), 0);
        assert_eq!(c.class(11, h, 10), None);
        c.unmap_dma(11, &mut unmap).unwrap();
        assert_eq!(word(&unmap, 40), 0x40);
        assert_eq!(token.attempts.load(Relaxed), 0);
        drop(retiring);
        c.unmap_dma(11, &mut unmap).unwrap();
        assert_eq!(word(&unmap, 40), 0);
        assert_eq!(token.attempts.load(Relaxed), 1);
    }

    #[test]
    fn channel_teardown_precedes_dma_even_on_direct_close() {
        for handle in [0, 1, 3, 4, 0xcef00000, 9] {
            let mut c = Clients::new();
            let (h, mut args, _, token) = channel_fixture(&mut c);
            let mut req = fifo_packet(h, 4, 9, CHANNEL);
            c.allocate_channel(11, &mut req, &mut args, |_| {
                Ok(Arc::new(TestObject(CHANNEL, 0xd100c56f)))
            })
            .unwrap();
            assert_eq!(word(&req, 40), 0);
            if handle != 0 {
                assert_eq!(release(&mut c, 11, h, 1, handle), 0);
                assert_eq!(c.class(11, h, 9), None);
            }
            c.close(11);
            assert_eq!(token.attempts.load(Relaxed), 1);
        }
    }

    #[test]
    fn mapper_requires_own_surface_and_pinned_notification_and_preserves_identity() {
        let mut c = Clients::new();
        let h = setup_subdevice(&mut c, 11);
        for (id, class) in [
            (0x1c, SYSTEM_MEMORY),
            (0x1d, SYSTEM_MEMORY),
            (7, LOCAL_USER),
        ] {
            c.allocate_heap(11, h, 1, id, class, 4096, || {
                Ok(Arc::new(TestMemory(class, 4096)))
            })
            .unwrap();
        }
        let mut surface = fifo_packet(h, 2, 0x1e, SEMAPHORE_SURFACE);
        let mut sp = [0; 16];
        put(&mut sp, 0, 0x1d);
        c.allocate_surface(11, &mut surface, &sp, |_| Ok(()))
            .unwrap();
        assert_eq!(word(&surface, 40), 0);
        let original = c.heap(11, h, 2, 0x1d).unwrap();
        let notify = c.heap(11, h, 2, 0x1c).unwrap();
        let mut params = [0; 24];
        put(&mut params, 0, 0x1e);
        put(&mut params, 4, 4096);
        put(&mut params, 8, 0x1c);
        put(&mut params, 16, 4092);
        let mut req = fifo_packet(h, 2, 0x1b, MEMORY_MAPPER);
        assert_eq!(Allocation::parse(&req).unwrap().input(), Some((0x1000, 24)));
        for (owner, parent, offset, value, expected) in [
            (12, 2, 0, 0x1e, 0x33),
            (11, 1, 0, 0x1e, 0x36),
            (11, 2, 0, 0x1c, 0x33),
            (11, 2, 8, 7, 0x56),
            (11, 2, 8, 0x77, 0x33),
            (11, 2, 16, 4096, 0x1f),
            (11, 2, 20, 1, 0x1f),
        ] {
            let mut bad = params;
            put(&mut bad, offset, value);
            let mut request = fifo_packet(h, parent, 0x1b, MEMORY_MAPPER);
            c.allocate_mapper(owner, &mut request, &bad).unwrap();
            assert_eq!(word(&request, 40), expected);
            assert_eq!(c.class(11, h, 0x1b), None);
        }
        c.allocate_mapper(11, &mut req, &params[..23]).unwrap();
        assert_eq!(word(&req, 40), 0x3a);
        c.allocate_mapper(11, &mut req, &params).unwrap();
        assert_eq!(word(&req, 40), 0);
        assert_eq!(c.class(11, h, 0x1b), Some(MEMORY_MAPPER));
        assert_eq!(c.class(12, h, 0x1b), None);
        c.allocate_mapper(11, &mut req, &params).unwrap();
        assert_eq!(word(&req, 40), 0x19);
        assert_eq!(release(&mut c, 11, h, 2, 0x1e), 0);
        assert_eq!(release(&mut c, 11, h, 1, 0x1d), 0);
        assert_eq!(Arc::strong_count(&original), 2);
        c.allocate_heap(11, h, 1, 0x1d, SYSTEM_MEMORY, 4096, || {
            Ok(Arc::new(TestMemory(SYSTEM_MEMORY, 4096)))
        })
        .unwrap();
        c.allocate_surface(11, &mut surface, &sp, |_| Ok(()))
            .unwrap();
        assert_eq!(word(&surface, 40), 0);
        let mapper = &c.entries[0].devices[0].mappers[0];
        assert!(Arc::ptr_eq(&mapper._surface.memory, &original));
        assert!(Arc::ptr_eq(&mapper.notification.backing, &notify));
        assert_eq!(
            (mapper.notification.offset, mapper.notification.size),
            (4092, 4)
        );
        assert!(mapper._queue.capacity() >= 4096);
        assert_eq!(mapper._queue.len(), 0);
        assert_eq!(release(&mut c, 11, h, 1, 0x1c), 0);
        assert_eq!(c.class(11, h, 0x1b), None);
        assert_eq!(Arc::strong_count(&original), 1);
        assert_eq!(Arc::strong_count(&notify), 1);
        put(&mut params, 8, 0x1d);
        put(&mut req, 8, 0);
        c.allocate_mapper(11, &mut req, &params).unwrap();
        let generated = word(&req, 8);
        assert_ne!(generated, 0);
        assert_eq!(release(&mut c, 11, h, 2, generated), 0);
        c.allocate_mapper(11, &mut req, &params).unwrap();
        assert_eq!(word(&req, 40), 0);
        assert_eq!(release(&mut c, 11, h, 1, 2), 0);
        assert_eq!(c.class(11, h, generated), None);
    }

    #[test]
    fn surface_requires_sysmem_and_shares_actual_nonstall_subscriptions() {
        use rm_event::{BIND, INITIAL_THRESHOLD, STRIDE, THRESHOLD, UNBIND};
        struct Registration;
        impl rm_event::Subscription for Registration {}
        let mut c = Clients::new();
        let (h, mut args, _, _) = channel_fixture(&mut c);
        let mut req = fifo_packet(h, 2, 10, SEMAPHORE_SURFACE);
        let mut params = [0; 16];
        put(&mut params, 0, 7);
        c.allocate_surface(11, &mut req, &params, |_| panic!())
            .unwrap();
        assert_eq!(word(&req, 40), 0x1f);
        put(&mut params, 0, 8);
        c.allocate_surface(11, &mut req, &params, |_| Err(0x56))
            .unwrap();
        assert_eq!(word(&req, 40), 0x56);
        assert_eq!(c.class(11, h, 10), None);
        let pin = c.heap(11, h, 1, 8).unwrap();
        let mut page = [0u8; 4096];
        c.allocate_surface(11, &mut req, &params, |memory| {
            assert!(Arc::ptr_eq(&pin, &memory));
            for offset in (THRESHOLD..memory.size() as usize).step_by(STRIDE) {
                page[offset..offset + 8].copy_from_slice(&INITIAL_THRESHOLD.to_le_bytes());
            }
            Ok(())
        })
        .unwrap();
        assert_eq!(word(&req, 40), 0);
        let (slot, off) = c.semaphore_slot(11, h, 10, 4096, 127).unwrap();
        assert!(Arc::ptr_eq(&slot, &pin));
        assert_eq!(off, 4096 - STRIDE);
        drop(slot);
        for (owner, size, index) in [(12, 4096, 0), (11, 0, 0), (11, 8192, 0),
            (11, 33, 0), (11, 4096, 128), (11, 4096, u64::MAX)] {
            assert!(c.semaphore_slot(owner, h, 10, size, index).is_none());
        }
        assert!(page
            .chunks_exact(32)
            .all(|s| address(s, 16) == u64::MAX && address(s, 0) == 0 && address(s, 24) == 0));
        assert_eq!(release(&mut c, 11, h, 1, 8), 0);
        let mut data = [0; 40];
        put(&mut data, 0, 11);
        assert_eq!(
            c.surface_control(11, h, 10, BIND, &data, |_, _| panic!()),
            Err(0x33)
        );
        for id in [11, 12] {
            let mut chan = fifo_packet(h, 4, id, CHANNEL);
            put(&mut args, 72, 0x80000 - (id - 10) * 512);
            c.allocate_channel(11, &mut chan, &mut args, |_| {
                Ok(Arc::new(TestObject(CHANNEL, 0xd1004000 + id)))
            })
            .unwrap();
            assert_eq!(word(&chan, 40), 0);
        }
        c.surface_control(11, h, 10, BIND, &data, |_, _| panic!())
            .unwrap(); // wait only
        assert_eq!(
            c.surface_control(11, h, 10, BIND, &data, |_, _| panic!()),
            Err(0x19)
        );
        c.surface_control(11, h, 10, UNBIND, &data, |_, _| panic!())
            .unwrap();
        assert_eq!(
            c.surface_control(11, h, 10, UNBIND, &data, |_, _| panic!()),
            Err(0x31)
        );
        let registration = Arc::new(Registration);
        put(&mut data, 4, 2);
        put(&mut data, 8, 12);
        put(&mut data, 12, 35);
        assert_eq!(
            c.surface_control(11, h, 10, BIND, &data, |i, _| {
                if i == 12 {
                    Ok(registration.clone())
                } else {
                    Err(0x56)
                }
            }),
            Err(0x56)
        );
        assert_eq!(Arc::strong_count(&registration), 1);
        put(&mut data, 4, 1);
        c.surface_control(11, h, 10, BIND, &data, |index, memory| {
            assert_eq!(index, 12);
            assert!(Arc::ptr_eq(&memory, &pin));
            Ok(registration.clone())
        })
        .unwrap();
        put(&mut data, 0, 12);
        c.surface_control(11, h, 10, BIND, &data, |_, _| panic!())
            .unwrap();
        assert_eq!(Arc::strong_count(&registration), 3);
        assert_eq!(release(&mut c, 11, h, 4, 11), 0);
        assert_eq!(Arc::strong_count(&registration), 2);
        assert_eq!(release(&mut c, 11, h, 2, 10), 0);
        assert_eq!(Arc::strong_count(&registration), 1);
        assert_eq!(c.class(11, h, 12), Some(CHANNEL));
    }

    #[test]
    fn legacy_wsi_range_owns_each_anonymous_mapping_until_detach() {
        let mut c = Clients::new();
        let (h, mut map, mut unmap) = dma_fixture(&mut c);
        let mut args = [0; 24];
        put(&mut args, 0, 0x4000000);
        put(&mut args, 8, 0x405ffff);
        put(&mut args, 16, 3);
        assert_eq!(alloc_child(&mut c, 11, child(h,1,7,MEMORY_VIRTUAL), &args),0);
        put(&mut map,8,7);
        put(&mut unmap,8,7);
        c.map_dma(11, &mut map, |_| Err(0x1a)).unwrap();
        assert_eq!(word(&map,56),0x1a);
        for va in [0x4020000,0x4040000] {
            map[48..56].fill(0);
            c.map_dma(11,&mut map,|_| Ok(Arc::new(MockMapping::default()))).unwrap();
            assert_eq!(word(&map,56),0);
            assert_eq!(address(&map,48),va);
        }
        put(&mut unmap,24,0x4020000);
        c.unmap_dma(11,&mut unmap).unwrap();
        assert_eq!(word(&unmap,40),0);
        assert_eq!(release(&mut c,11,h,1,7),0);
        assert_eq!(c.reserve_va(11,h,1,3,8,Some(0x4020000),0x40000,0,None),Ok((8,0x4020000)));
    }

    #[test]
    fn real_dma_objects_only_and_explicit_unmap_retries() {
        let mut c = Clients::new();
        let (h, mut map, mut unmap) = dma_fixture(&mut c);
        let pin = c.heap(11, h, 1, 6).unwrap();
        let record = Arc::new(MockMapping::default());
        c.map_dma(11, &mut map, |_| Err(0x1a)).unwrap();
        assert_eq!(word(&map, 56), 0x1a);
        assert_eq!(address(&map, 48), 0);
        assert_eq!(Arc::strong_count(&pin), 2);
        put(&mut map, 32, 0x130);
        c.map_dma(11, &mut map, |b| {
            assert_eq!(b.space.handle(), 0xd10090f1);
            assert_eq!(b.space.class(), VA_SPACE);
            assert_eq!(b.space_id, 1);
            assert_eq!((b.va, b.size, b.offset), (0x4000000, 0x20000, 0));
            assert!(b.snoop && b.kernel_mapping && b.virtual_kind.is_none() && b.page_size == 4096);
            assert!(Arc::ptr_eq(&pin, &b.memory));
            Ok(record.clone())
        })
        .unwrap();
        assert_eq!(word(&map, 56), 0);
        assert_eq!(address(&map, 48), 0x4000000);
        assert_eq!(Arc::strong_count(&pin), 3);
        for (at, w, expected) in [
            (12, 7, 0x57),
            (8, 4, 0x57),
            (24, 0x4001000, 0x57),
            (32, 4096, 0x56),
            (16, 1, 0x56),
        ] {
            let mut bad = unmap;
            put(&mut bad, at, w);
            c.unmap_dma(11, &mut bad).unwrap();
            assert_eq!(word(&bad, 40), expected);
        }
        c.unmap_dma(12, &mut unmap).unwrap();
        assert_eq!(word(&unmap, 40), 0x33);
        assert_eq!(record.attempts.load(Relaxed), 0);
        record.fail.store(true, Relaxed);
        c.unmap_dma(11, &mut unmap).unwrap();
        assert_eq!(word(&unmap, 40), 0x56);
        assert_eq!(release(&mut c, 11, h, 1, 6), 0x40);
        assert_eq!(c.class(11, h, 6), Some(SYSTEM_MEMORY));
        assert_eq!(Arc::strong_count(&pin), 3);
        record.fail.store(false, Relaxed);
        c.unmap_dma(11, &mut unmap).unwrap();
        assert_eq!(word(&unmap, 40), 0);
        assert_eq!(record.attempts.load(Relaxed), 3);
        assert_eq!(Arc::strong_count(&pin), 2);
        c.unmap_dma(11, &mut unmap).unwrap();
        assert_eq!(word(&unmap, 40), 0x57);
        assert_eq!(record.attempts.load(Relaxed), 3);
    }

    #[test]
    fn dma_bounds_and_ownership_checked_before_mapping() {
        let mut c = Clients::new();
        let (_, mut map, mut unmap) = dma_fixture(&mut c);
        assert_eq!(
            c.map_dma(11, &mut map[..63], |_| panic!()),
            Err(Error::Size)
        );
        assert_eq!(c.unmap_dma(11, &mut unmap[..47]), Err(Error::Size));
        c.map_dma(12, &mut map, |_| panic!()).unwrap();
        assert_eq!(word(&map, 56), 0x33);
        // Handle 2 is this client's subdevice, which aliases the device for
        // heap mappings. Neither handle is valid for a different client.
        let mut subdevice = map;
        put(&mut subdevice, 4, 2);
        c.map_dma(12, &mut subdevice, |_| panic!()).unwrap();
        assert_eq!(word(&subdevice, 56), 0x33);
        let mut installed = false;
        c.map_dma(11, &mut subdevice, |binding| {
            assert_eq!((binding.va, binding.size), (0x4000000, 0x20000));
            installed = true;
            Err(0x56)
        })
        .unwrap();
        assert!(installed);
        assert_eq!(word(&subdevice, 56), 0x56);
        for (at, w) in [
            (4, 3), // VA space is not a device
            (8, 3),
            (12, 4),
            (24, 0x21000),
            (16, 4096),
            (48, 4096),
            (32, 0x8000),
        ] {
            let mut bad = map;
            put(&mut bad, at, w);
            c.map_dma(11, &mut bad, |_| {
                panic!("unexpected mapping for field={at}, value={w}")
            })
            .unwrap();
            assert_ne!(word(&bad, 56), 0);
        }
        put(&mut map, 24, 0x10000);
        let token = Arc::new(MockMapping::default());
        for offset in [0, 0x10000] {
            put(&mut map, 48, offset);
            c.map_dma(11, &mut map, |_| Ok(token.clone())).unwrap();
            assert_eq!(word(&map, 56), 0);
        }
        put(&mut map, 48, 4096);
        c.map_dma(11, &mut map, |_| panic!()).unwrap();
        assert_eq!(word(&map, 56), 0x40);
        put(&mut unmap, 12, 6);
        put(&mut unmap, 32, 0x10000);
        c.unmap_dma(11, &mut unmap).unwrap();
        assert_eq!(word(&unmap, 40), 0);
        assert_eq!(token.attempts.load(Relaxed), 1);
        c.close(11);
        assert_eq!(token.attempts.load(Relaxed), 2);
    }

    #[test]
    fn dma_teardown_detaches_exactly_once_before_either_pin_is_released() {
        for handle in [1, 3, 5, 6, 0] {
            let mut c = Clients::new();
            let (h, mut map, mut unmap) = dma_fixture(&mut c);
            let token = Arc::new(MockMapping::default());
            c.map_dma(11, &mut map, |_| Ok(token.clone())).unwrap();
            assert_eq!(word(&map, 56), 0);
            if handle == 0 {
                c.close(11);
            } else {
                assert_eq!(release(&mut c, 11, h, 1, handle), 0);
            }
            assert_eq!(token.attempts.load(Relaxed), 1);
            c.unmap_dma(11, &mut unmap).unwrap();
            assert_ne!(word(&unmap, 40), 0);
            c.close(11);
            assert_eq!(token.attempts.load(Relaxed), 1);
        }
    }

    #[test]
    fn fifo_rewrites_aliases_and_frees_the_real_space_last() {
        use std::sync::Mutex;
        struct Object(u32, u32, Arc<Mutex<Vec<u32>>>);
        impl GpuObject for Object {
            fn class(&self) -> u32 {
                self.0
            }
            fn handle(&self) -> u32 {
                self.1
            }
        }
        impl Drop for Object {
            fn drop(&mut self) {
                self.2.lock().unwrap().push(self.1);
            }
        }
        let drops = Arc::new(Mutex::new(Vec::new()));
        let mut c = Clients::new();
        let h = setup_subdevice(&mut c, 11);
        let other = setup_subdevice(&mut c, 13);
        let original = 0xfade0003;
        let alias = 0xbeef0300;
        assert_eq!(
            alloc_child(&mut c, 11, child(h, 1, original, VA_SPACE), &[0; 56]),
            0
        );
        let id = c.space_id(11, h, original).unwrap();
        let mut dup = dup_packet([other, 1, alias, h, original, 0]);
        c.duplicate(13, &mut dup, |o, _| o == 11).unwrap();
        assert_eq!(word(&dup, 24), 0);
        let mut requests = Vec::new();
        let mut alloc = |req: FifoRequest| -> Result<Arc<dyn GpuObject>, u32> {
            let name = 0xd1000000 | requests.len() as u32;
            requests.push(req);
            Ok(Arc::new(Object(req.class(), name, drops.clone())))
        };
        let group = 0xcef80000;
        let mut a = fifo_packet(other, 1, group, CHANNEL_GROUP);
        assert_eq!(Allocation::parse(&a).unwrap().input(), Some((0x1000, 28)));
        let mut args = group_args(alias);
        c.allocate_fifo(13, &mut a, &mut args, &mut alloc).unwrap();
        assert_eq!(word(&a, 40), 0);
        assert_eq!(args, group_args(alias));
        let mut b = fifo_packet(other, group, 0xcef00000, CONTEXT_SHARE);
        assert_eq!(Allocation::parse(&b).unwrap().input(), Some((0x1000, 12)));
        let mut params = [0; 12];
        put(&mut params, 0, alias);
        put(&mut params, 4, 1);
        c.allocate_fifo(13, &mut b, &mut params, &mut alloc)
            .unwrap();
        assert_eq!(word(&b, 40), 0);
        assert_eq!(word(&params, 0), alias);
        assert_eq!(word(&params, 8), 63);
        let ctx = c.fifo_context(13, other, group, 0xcef00000).unwrap();
        assert_eq!((ctx.engine, ctx.subctx, ctx.space_id), (1, 63, id));
        assert_eq!(ctx.group.handle(), 0xd1000001);
        assert_eq!(ctx.share.handle(), 0xd1000002);
        assert_eq!(ctx.space.handle(), 0xd1000000);
        assert!(c.fifo_context(11, other, group, 0xcef00000).is_none());
        // A later duplicate must inherit the same installed directory.
        let mut dup = dup_packet([h, 1, 7, other, alias, 0]);
        c.duplicate(11, &mut dup, |o, _| o == 13).unwrap();
        let mut data = fifo_packet(h, 1, 8, CHANNEL_GROUP);
        c.allocate_fifo(11, &mut data, &mut group_args(7), &mut alloc)
            .unwrap();
        assert_eq!(word(&data, 40), 0);
        assert_eq!(
            requests,
            [
                FifoRequest::Space {
                    id,
                    base: 1 << 20,
                    size: (1 << 49) - (1 << 20),
                    big_page: 65536,
                    faulting: false,
                },
                FifoRequest::Group {
                    space: 0xd1000000,
                    engine: 1
                },
                FifoRequest::Share {
                    group: 0xd1000001,
                    space: 0xd1000000,
                    flags: 1,
                    subctx: 63
                },
                FifoRequest::Group {
                    space: 0xd1000000,
                    engine: 1
                },
            ]
        );
        assert_eq!(release(&mut c, 13, other, 1, alias), 0);
        assert_eq!(c.class(13, other, group), None);
        assert_eq!(c.class(13, other, 0xcef00000), None);
        assert_eq!(*drops.lock().unwrap(), [0xd1000002, 0xd1000001]);
        c.close(11);
        assert_eq!(
            *drops.lock().unwrap(),
            [0xd1000002, 0xd1000001, 0xd1000003, 0xd1000000]
        );
    }

    #[test]
    fn fifo_failed_or_malformed_allocations_publish_nothing() {
        let mut c = Clients::new();
        let h = setup_subdevice(&mut c, 11);
        assert_eq!(
            alloc_child(&mut c, 11, child(h, 1, 3, VA_SPACE), &[0; 56]),
            0
        );
        for (owner, parent, va, expected) in [
            (12, 1, 3, 0x33),
            (11, 1, 0, 0x56),
            (11, 2, 3, 0x36),
            (11, 1, 2, 0x33),
            (11, 1, 4, 0x33),
        ] {
            let mut data = fifo_packet(h, parent, 4, CHANNEL_GROUP);
            c.allocate_fifo(owner, &mut data, &mut group_args(va), |_| panic!())
                .unwrap();
            assert_eq!(word(&data, 40), expected);
        }
        let mut data = fifo_packet(h, 1, 4, CHANNEL_GROUP);
        c.allocate_fifo(11, &mut data, &mut [0; 27], |_| panic!())
            .unwrap();
        assert_eq!(word(&data, 40), 0x3a);
        for index in [0, 4, 12, 16, 20, 24] {
            let mut args = group_args(3);
            put(&mut args, index, 0x1234);
            c.allocate_fifo(11, &mut data, &mut args, |_| panic!())
                .unwrap();
            assert_eq!(word(&data, 40), 0x56);
        }
        let space = Arc::new(TestObject(VA_SPACE, 0xd1000001));
        for (class, name, status) in [
            (CHANNEL_GROUP, 0x00000004, 0x40),
            (CONTEXT_SHARE, 0xd1000002, 0x40),
            (CHANNEL_GROUP, 0xd1000001, 0x40),
            (0, 0, 0x1a),
        ] {
            c.allocate_fifo(11, &mut data, &mut group_args(3), |r| match r {
                FifoRequest::Space { .. } => Ok(space.clone()),
                FifoRequest::Group { .. } if class == 0 => Err(0x1a),
                FifoRequest::Group { .. } => Ok(Arc::new(TestObject(class, name))),
                _ => panic!(),
            })
            .unwrap();
            assert_eq!(word(&data, 40), status);
            assert_eq!(Arc::strong_count(&space), 1);
            assert_eq!(c.class(11, h, 4), None);
        }
    }

    #[test]
    fn fifo_veids_are_scoped_to_the_group_and_reusable_only_after_free() {
        let mut c = Clients::new();
        let h = setup_subdevice(&mut c, 11);
        for name in [3, 4] {
            assert_eq!(
                alloc_child(&mut c, 11, child(h, 2, name, VA_SPACE), &[0; 56]),
                0
            );
        }
        let mut serial = 0xd1000000;
        let mut alloc = |req: FifoRequest| -> Result<Arc<dyn GpuObject>, u32> {
            serial += 1;
            Ok(Arc::new(TestObject(req.class(), serial)))
        };
        let mut data = fifo_packet(h, 1, 5, CHANNEL_GROUP);
        c.allocate_fifo(11, &mut data, &mut group_args(3), &mut alloc)
            .unwrap();
        assert_eq!(word(&data, 40), 0);
        let mut params = [0; 12];
        put(&mut params, 0, 3);
        let mut a = fifo_packet(h, 5, 6, CONTEXT_SHARE);
        c.allocate_fifo(11, &mut a, &mut params, &mut alloc)
            .unwrap();
        assert_eq!(word(&a, 40), 0);
        assert_eq!(word(&params, 8), 0);
        let mut b = fifo_packet(h, 5, 7, CONTEXT_SHARE);
        for (va, flags, id, expected) in [
            (3, 0, 0, 0x1a),
            (3, 2, 0, 0x1a),
            (3, 2, 64, 0x1f),
            (3, 4, 0, 0x1f),
            (4, 1, 0, 0x56),
            (0, 1, 0, 0x56),
        ] {
            put(&mut params, 0, va);
            put(&mut params, 4, flags);
            put(&mut params, 8, id);
            c.allocate_fifo(11, &mut b, &mut params, |_| panic!())
                .unwrap();
            assert_eq!(word(&b, 40), expected);
            assert_eq!(word(&params, 8), id);
        }
        assert_eq!(release(&mut c, 11, h, 5, 6), 0);
        assert!(c.fifo_context(11, h, 5, 6).is_none());
        put(&mut params, 0, 3);
        put(&mut params, 4, 2);
        c.allocate_fifo(11, &mut b, &mut params, &mut alloc)
            .unwrap();
        assert_eq!(word(&b, 40), 0);
        assert_eq!(c.fifo_context(11, h, 5, 7).unwrap().subctx, 0);
        assert_eq!(release(&mut c, 11, h, 2, 2), 0);
        assert!(c.fifo_context(11, h, 5, 7).is_none());
        assert_eq!(c.class(11, h, 5), None);
    }

    #[test]
    fn icd_zbc_and_binary_api_bind_only_real_subdevice_children() {
        let mut c = Clients::new();
        let h = setup_subdevice(&mut c, 11);
        for (class, handle) in [(0x9096, 0xbeef9960), (0x2081, 0xbeef0032)] {
            let mut data = child(h, 2, handle, class);
            assert_eq!(alloc_child(&mut c, 11, data, &[]), 0x56);
            assert!(c.class(11, h, handle).is_none());
            let physical = Arc::new(TestObject(class, 0x30000000 | class));
            let live = Arc::downgrade(&physical);
            c.allocate_with_gpu(11, &mut data, &[], |requested| {
                assert_eq!(class, requested);
                Ok(physical)
            })
            .unwrap();
            assert_eq!(word(&data, 40), 0);
            assert_eq!(word(&data, 8), handle);
            assert_eq!(c.class(11, h, handle), Some(class));
            assert!(c.gpu_object(13, h, handle, class).is_none());
            assert!(c.gpu_object(11, h, handle, USERMODE_A).is_none());
            c.allocate_with_gpu(11, &mut data, &[], |_| unreachable!())
                .unwrap();
            assert_eq!(word(&data, 40), 0x19);
            let in_flight = c.gpu_object(11, h, handle, class).unwrap();
            assert_eq!(release(&mut c, 11, h, 2, handle), 0);
            assert!(c.gpu_object(11, h, handle, class).is_none());
            c.allocate_with_gpu(11, &mut data, &[], |_| {
                Ok(Arc::new(TestObject(class, 0x77)))
            })
            .unwrap();
            assert_eq!(c.gpu_object(11, h, handle, class).unwrap().handle(), 0x77);
            assert_eq!(in_flight.handle(), 0x30000000 | class);
            assert!(live.upgrade().is_some());
            drop(in_flight);
            assert!(live.upgrade().is_none());
            assert_eq!(release(&mut c, 11, h, 2, handle), 0);
        }
    }

    #[test]
    fn gpu_alloc_validation_precedes_driver_call_and_errors_do_not_publish() {
        let mut c = Clients::new();
        let h = setup_subdevice(&mut c, 11);
        let original = child(h, 2, 3, ZBC);
        for (owner, off, v, status) in [
            (12, 4, 2, 0x33),
            (11, 4, 1, 0x36),
            (11, 4, 5, 0x57),
            (11, 8, 2, 0x19),
            (11, 12, 0x2082, 0x56),
            (11, 16, 1, 0x3a),
            (11, 24, 1, 0x56),
            (11, 32, 1, 0x3a),
            (11, 36, 1, 0x56),
        ] {
            let mut data = original;
            put(&mut data, off, v);
            c.allocate_with_gpu(owner, &mut data, &[], |_| unreachable!())
                .unwrap();
            assert_eq!(word(&data, 40), status);
            assert!(c.class(11, h, 3).is_none());
        }
        let mut data = child(h, 2, 3, BINAPI);
        put(&mut data, 16, 0x1000);
        assert_eq!(Allocation::parse(&data).unwrap().input(), Some((0x1000, 4)));
        c.allocate_with_gpu(11, &mut data, &[1; 4], |_| unreachable!())
            .unwrap();
        assert_eq!(word(&data, 40), 0x3a);
        c.allocate_with_gpu(11, &mut data, &[0; 4], |class| {
            assert_eq!(class, BINAPI);
            Err(0x5c)
        }).unwrap();
        assert_eq!(word(&data, 40), 0x5c);
        for (failure, expected) in [(0x5c, 0x5c), (0, 0x40)] {
            let mut data = original;
            c.allocate_with_gpu(11, &mut data, &[], |_| Err(failure))
                .unwrap();
            assert_eq!(word(&data, 40), expected);
            assert!(c.class(11, h, 3).is_none());
        }
        for (class, id) in [(BINAPI, 9), (ZBC, 0)] {
            let mut data = original;
            let wrong = Arc::new(TestObject(class, id));
            let live = Arc::downgrade(&wrong);
            c.allocate_with_gpu(11, &mut data, &[], |_| Ok(wrong))
                .unwrap();
            assert_eq!(word(&data, 40), 0x40);
            assert!(live.upgrade().is_none());
            assert!(c.class(11, h, 3).is_none());
        }
    }

    #[test]
    fn gpu_free_cascades_and_releases_multiple_instances() {
        for depth in 0..4 {
            let mut c = Clients::new();
            let h = setup_subdevice(&mut c, 11);
            let mut live = vec![];
            for class in [ZBC, ZBC, BINAPI] {
                let mut data = child(h, 2, 0, class);
                let obj = Arc::new(TestObject(class, live.len() as u32 + 1));
                live.push(Arc::downgrade(&obj));
                c.allocate_with_gpu(11, &mut data[..32], &[], |_| Ok(obj))
                    .unwrap();
                assert_eq!(word(&data, 28), 0);
                assert_eq!(c.class(11, h, word(&data, 8)), Some(class));
            }
            assert!(live.iter().all(|obj| obj.upgrade().is_some()));
            match depth {
                0 => assert_eq!(release(&mut c, 11, h, 1, 2), 0),
                1 => assert_eq!(release(&mut c, 11, h, h, 1), 0),
                2 => assert_eq!(release(&mut c, 11, h, h, h), 0),
                _ => c.close(11),
            }
            assert!(live.iter().all(|obj| obj.upgrade().is_none()));
        }
    }

    fn nvos02(root: u32, parent: u32, object: u32, class: u32) -> [u8; 56] {
        let mut data = [0; 56];
        data[..48].copy_from_slice(&child(root, parent, object, class));
        put(&mut data, 16, 0x10000);
        put(&mut data, 48, u32::MAX);
        data
    }

    #[test]
    fn shared_data_is_one_read_only_page_per_gpu() {
        let mut c = Clients::new();
        let h = setup_subdevice(&mut c, 11);
        let other = setup_subdevice(&mut c, 13);
        let req = child(h, 2, 3, RUSD);
        assert_eq!(alloc_child(&mut c, 11, req, &[]), 0x3a);
        assert_eq!(alloc_child(&mut c, 11, req, &[0; 4]), 0x3a);
        assert_eq!(alloc_child(&mut c, 11, req, &[1; 8]), 0x56);
        assert_eq!(alloc_child(&mut c, 11, child(h, 1, 3, RUSD), &[0; 8]), 0x36);
        assert!(c.shared_data.is_none());
        for (root, owner) in [(h, 11), (other, 13)] {
            assert_eq!(
                alloc_child(&mut c, owner, child(root, 2, 3, RUSD), &[0; 8]),
                0
            );
            assert_eq!(c.address_space(owner, root, 3, 1), Ok(1));
            assert_eq!(c.address_space(owner, root, 3, 2), Err(0x56));
            assert!(c.system_memory(owner, root, 3).is_none());
            assert!(c.sysmem(owner, root, 1, 3, 0).is_none());
        }
        let a = c.rusd(11, h, 2, 3).unwrap();
        assert_eq!(a.page, [0; 4096]);
        assert!(Arc::ptr_eq(&a, &c.rusd(13, other, 2, 3).unwrap()));
        assert!(c.rusd(11, h, 1, 3).is_none());
        assert!(c.rusd(13, h, 2, 3).is_none());
        assert_eq!(release(&mut c, 11, h, 1, 2), 0);
        assert!(c.rusd(11, h, 2, 3).is_none());
        assert_eq!(release(&mut c, 13, other, 2, 3), 0);
        assert!(c.rusd(13, other, 2, 3).is_none());
        let mut second = Clients::new();
        let root = setup_subdevice(&mut second, 11);
        assert_eq!(
            alloc_child(&mut second, 11, child(root, 2, 3, RUSD), &[0; 8]),
            0
        );
        assert!(!Arc::ptr_eq(&a, &second.rusd(11, root, 2, 3).unwrap()));
    }

    fn immediate_page(h: u32) -> [u8; 56] {
        let mut data = nvos02(h, 1, 0xbeef0014, 0x3e);
        put(&mut data, 16, 0x2010);
        put(&mut data, 32, 4095);
        put(&mut data, 48, 15);
        data
    }

    #[test]
    fn nvos02_immediate_mapping_retains_the_exact_page_across_reuse() {
        let mut c = Clients::new();
        let h = setup_subdevice(&mut c, 11);
        let obj = 0xbeef0014;
        let mut data = immediate_page(h);
        c.alloc_system_memory(11, &mut data).unwrap();
        let token = address(&data, 24);
        assert_ne!(token, 0);
        assert_eq!(token % 4096, 0);
        let mut expected = immediate_page(h);
        expected[24..32].copy_from_slice(&token.to_le_bytes());
        put(&mut expected, 40, 0);
        assert_eq!(data, expected);
        let page = c.sysmem(11, h, 1, obj, token).unwrap();
        assert_eq!(page.page, [0; 4096]);
        assert!(Arc::ptr_eq(&page, &c.system_memory(11, h, obj).unwrap()));
        assert!(c.sysmem(13, h, 1, obj, token).is_none());
        assert!(c.sysmem(11, h, 2, obj, token).is_none());
        assert!(c.sysmem(11, h, 1, obj, 0).is_none());
        assert_eq!(release(&mut c, 11, h, 1, obj), 0);
        let mut new = immediate_page(h);
        c.alloc_system_memory(11, &mut new).unwrap();
        let fresh = address(&new, 24);
        assert_ne!(fresh, token);
        assert!(c.sysmem(11, h, 1, obj, token).is_none());
        assert!(!Arc::ptr_eq(
            &page,
            &c.sysmem(11, h, 1, obj, fresh).unwrap()
        ));
        c.close(11);
        assert!(c.sysmem(11, h, 1, obj, fresh).is_none());
        assert_eq!(Arc::strong_count(&page), 1);
    }

    #[test]
    fn nvos02_mapping_rejects_bad_requests_and_cookie_overflow() {
        let mut c = Clients::new();
        let h = setup_subdevice(&mut c, 11);
        assert_eq!(c.alloc_system_memory(11, &mut [0; 48]), Err(Error::Size));
        for (owner, off, v, status) in [
            (13, 4, 1, 0x33),
            (11, 4, 2, 0x36),
            (11, 8, 0, 0x33),
            (11, 8, 1, 0x19),
            (11, 12, 0x40, 0x22),
            (11, 16, 0x10, 0x29),
            (11, 24, 1, 0x1f),
            (11, 32, 4096, 0x2e),
            (11, 36, 1, 0x2e),
            (11, 48, u32::MAX, 0x1f),
        ] {
            let mut data = immediate_page(h);
            put(&mut data, off, v);
            let mut expected = data;
            put(&mut expected, 40, status);
            c.alloc_system_memory(owner, &mut data).unwrap();
            assert_eq!(data, expected);
        }
        c.last_instance = u64::MAX >> 12;
        let mut data = immediate_page(h);
        c.alloc_system_memory(11, &mut data).unwrap();
        assert_eq!(word(&data, 40), 0x1a);
        assert!(c.system_memory(11, h, 0xbeef0014).is_none());
    }

    #[test]
    fn icd_nvos02_limits_are_not_mapping_permissions() {
        assert_eq!(ALLOC_MEMORY, 0x27);
        let mut c = Clients::new();
        let h = new_root(&mut c, 11);
        let d = 0xbeef0003;
        let sub = 0xbeef0004;
        assert_eq!(alloc_child(&mut c, 11, child(h, h, d, DEVICE), &[]), 0);
        assert_eq!(alloc_child(&mut c, 11, child(h, d, sub, SUBDEVICE), &[]), 0);
        for (object, class, incoming, limit, space) in [
            (0xbeef0026, 0x3f, 0, 0xffff_ffff, 3),
            (0xbeef0013, 0x40, u32::MAX, 0x1_7f9f_ffff, 2),
        ] {
            let mut data = nvos02(h, d, object, class);
            put(&mut data, 32, incoming);
            let mut expected = data;
            c.alloc_memory(11, &mut data, 1 << 24, 6138 << 20).unwrap();
            put(&mut expected, 40, 0);
            expected[32..40].copy_from_slice(&u64::to_le_bytes(limit));
            assert_eq!(data, expected);
            assert_eq!(c.address_space(11, h, object, 0), Ok(space));
            assert_eq!(c.address_space(13, h, object, 0), Err(0x33));
            assert_eq!(c.class(11, h, object), Some(class));
            assert_eq!(c.usermode(11, h, sub, object, 1 << 24), None);
            assert_eq!(
                alloc_child(&mut c, 11, child(h, sub, object, USERMODE_A), &[]),
                0x19
            );
            c.alloc_memory(11, &mut data, 1 << 24, 6138 << 20).unwrap();
            assert_eq!(word(&data, 40), 0x19);
        }
        assert_eq!(release(&mut c, 11, h, d, sub), 0);
        assert_eq!(c.address_space(11, h, 0xbeef0013, 0), Ok(2));
        assert_eq!(release(&mut c, 11, h, d, 0xbeef0026), 0);
        assert_eq!(c.address_space(11, h, 0xbeef0026, 0), Err(0x57));
        assert_eq!(release(&mut c, 11, h, h, d), 0);
        assert_eq!(c.address_space(11, h, 0xbeef0013, 0), Err(0x57));
    }

    #[test]
    fn nvos02_rejects_bad_envelopes_owners_and_sizes() {
        let mut c = Clients::new();
        let h = new_root(&mut c, 11);
        assert_eq!(alloc_child(&mut c, 11, child(h, h, 1, DEVICE), &[]), 0);
        let original = nvos02(h, 1, 3, LOCAL_PRIVILEGED);
        assert_eq!(
            c.alloc_memory(11, &mut [0; 48], 1 << 24, 6138 << 20),
            Err(Error::Size)
        );
        for (owner, off, v, status) in [
            (13, 4, 1, 0x33),
            (11, 4, h, 0x36),
            (11, 4, 2, 0x57),
            (11, 8, 0, 0x33),
            (11, 8, 1, 0x19),
            (11, 12, 0x3e, 0x56),
            (11, 16, 0x10001, 0x29),
            (11, 24, 1, 0x1f),
            (11, 28, 2, 0x1f),
            (11, 48, 3, 0x1f),
        ] {
            let mut data = original;
            put(&mut data, off, v);
            let mut expected = data;
            put(&mut expected, 40, status);
            c.alloc_memory(owner, &mut data, 1 << 24, 6138 << 20)
                .unwrap();
            assert_eq!(data, expected);
            assert_eq!(c.class(11, h, 3), None);
        }
        for class in [LOCAL_PRIVILEGED, LOCAL_USER] {
            for size in [0, 1, u64::MAX, 1 << 54] {
                let mut data = nvos02(h, 1, 3, class);
                c.alloc_memory(11, &mut data, size, size).unwrap();
                assert_eq!(word(&data, 40), 0x2e);
                assert_eq!(c.class(11, h, 3), None);
            }
        }
    }

    #[test]
    fn turing_usermode_retains_class_and_fixed_aperture() {
        let mut c = Clients::new();
        let h = setup_subdevice(&mut c, 11);
        assert_eq!(alloc_child(&mut c, 11, child(h, 2, 5, TURING_USERMODE_A), &[]), 0);
        assert_eq!(c.class(11, h, 5), Some(0xc461));
        assert_eq!(c.address_space(11, h, 5, 0), Ok(3));
        assert_eq!(c.usermode(11, h, 2, 5, 1 << 24).unwrap().offset, 0xbb0000);
        assert!(c.usermode(12, h, 2, 5, 1 << 24).is_none());
    }

    #[test]
    fn usermode_is_scoped_to_one_live_subdevice_and_instance() {
        let mut c = Clients::new();
        let h = new_root(&mut c, 11);
        let bar0 = 1 << 24;
        let object = 0xbeefc360;
        for d in [1, 3] {
            assert_eq!(alloc_child(&mut c, 11, child(h, h, d, DEVICE), &[]), 0);
            assert_eq!(
                alloc_child(&mut c, 11, child(h, d, d + 1, SUBDEVICE), &[]),
                0
            );
        }
        assert_eq!(
            alloc_child(&mut c, 11, child(h, 1, object, USERMODE_A), &[]),
            0x36
        );
        let req = child(h, 2, object, 0xc361);
        assert_eq!(alloc_child(&mut c, 11, req, &[0; 4]), 0x3a);
        assert_eq!(alloc_child(&mut c, 11, req, &[]), 0);
        assert_eq!(alloc_child(&mut c, 11, child(h, 2, 5, 0xc361), &[]), 0);
        assert_eq!(c.address_space(11, h, object, 0), Ok(3));
        assert_eq!(c.address_space(11, h, object, 0x100), Err(0x56));
        assert_eq!(c.usermode(11, h, 2, object, 0xbbffff), None);
        assert_eq!(c.usermode(13, h, 2, object, bar0), None);
        assert_eq!(c.usermode(11, h, 4, object, bar0), None);
        let first = c.usermode(11, h, 2, object, bar0).unwrap();
        assert_eq!((first.offset, first.size), (0xbb0000, 0x10000));
        assert_eq!(release(&mut c, 11, h, 2, object), 0);
        assert_eq!(c.usermode(11, h, 2, object, bar0), None);
        assert_eq!(alloc_child(&mut c, 11, req, &[]), 0);
        assert_ne!(c.usermode(11, h, 2, object, bar0).unwrap(), first);
        assert_eq!(release(&mut c, 11, h, 1, 2), 0);
        assert_eq!(c.class(11, h, 5), None);
        assert_eq!(c.class(11, h, object), None);
        assert_eq!(alloc_child(&mut c, 11, child(h, 1, 2, SUBDEVICE), &[]), 0);
        assert_eq!(c.usermode(11, h, 2, object, bar0), None);
        assert_eq!(alloc_child(&mut c, 11, req, &[]), 0);
        c.close(11);
        assert_eq!(c.usermode(11, h, 2, object, bar0), None);
    }

    #[test]
    fn virtual_ranges_are_bounded_and_follow_their_parent_space() {
        let mut clients = Clients::new();
        let root = new_root(&mut clients, 3);
        assert_eq!(
            alloc_child(&mut clients, 3, child(root, root, 1, DEVICE), &[]),
            0
        );
        let mut va = [0; 56];
        put(&mut va, 8, 1 << 25);
        assert_eq!(
            alloc_child(&mut clients, 3, child(root, 1, 2, VA_SPACE), &va),
            0
        );
        assert_eq!(clients.va_caps(3, root, 1, 0), Ok((1 << 20, 65536)));
        assert_eq!(clients.va_caps(3, root, 1, 2), Ok((1 << 20, 65536)));
        assert_eq!(clients.va_caps(4, root, 1, 2), Err(0x33));
        assert_eq!(clients.va_caps(3, root, 2, 2), Err(0x33));
        let mut args = [0; 24];
        let request = child(root, 1, 3, MEMORY_VIRTUAL);
        for (space, offset, limit, code) in [
            (7, 0, 0, 0x33),
            (2, 0, 1 << 25, 0x2e),
            (2, 10, 9, 0x37),
            (2, 7, 0, 0),
        ] {
            put(&mut args, 16, space);
            put(&mut args, 0, offset);
            put(&mut args, 8, limit);
            assert_eq!(alloc_child(&mut clients, 3, request, &args), code);
        }
        clients.write_va(3, root, 3, &mut args).unwrap();
        assert_eq!((address(&args, 0), address(&args, 8)), (7, (1 << 25) - 1));
        assert_eq!(clients.class(3, root, 3), Some(MEMORY_VIRTUAL));
        assert_eq!(release(&mut clients, 3, root, 1, 2), 0);
        assert_eq!(clients.class(3, root, 3), None);
        for (space, bits) in [(0, 49), (u32::MAX, 40)] {
            args.fill(0);
            put(&mut args, 16, space);
            assert_eq!(alloc_child(&mut clients, 3, request, &args), 0);
            clients.write_va(3, root, 3, &mut args).unwrap();
            assert_eq!(address(&args, 8), (1 << bits) - 1);
            assert_eq!(release(&mut clients, 3, root, 1, 3), 0);
        }
    }

    #[test]
    fn icd_device_and_subdevice_inputs_are_bounded_by_class() {
        let mut clients = Clients::new();
        let root = new_root(&mut clients, 3);
        let d = 0xfade0001;
        let s = 0xfade0002;
        // The two NVOS64 envelopes at lines 783/797 have zero paramsSize.
        // The trace shows pointers only. Use instance 0 for each pointee.
        for (parent, object, class, ptr, len) in [
            (root, d, 0x80, 0x7fff251ce270u64, 56),
            (d, s, 0x2080, 0x7fff251ce1bc, 4),
        ] {
            let mut data = child(root, parent, object, class);
            data[16..24].copy_from_slice(&ptr.to_le_bytes());
            assert_eq!(Allocation::parse(&data).unwrap().input(), Some((ptr, len)));
            let mut expected = data;
            put(&mut expected, 40, 0);
            clients
                .allocate_with(3, &mut data, &[0; 56][..len])
                .unwrap();
            assert_eq!(data, expected);
            assert_eq!(clients.class(3, root, object), Some(class));
            assert_eq!(clients.class(11, root, object), None);
        }
        assert_eq!(clients.class(3, root, root), Some(ROOT_CLIENT));
        assert!(clients.has_device());
        assert_eq!(release(&mut clients, 11, root, root, d), 0x33);
        assert_eq!(release(&mut clients, 3, root, root, d), 0);
        assert_eq!(clients.class(3, root, s), None);
        assert_eq!(release(&mut clients, 3, root, d, s), 0x57);
        assert!(!clients.has_device());
    }

    #[test]
    fn independent_namespaces_and_cascade() {
        let mut clients = Clients::new();
        let a = new_root(&mut clients, 3);
        let b = new_root(&mut clients, 3);
        let c = new_root(&mut clients, 11);
        for (owner, root) in [(3, a), (3, b), (11, c)] {
            for d in [1, 3] {
                assert_eq!(
                    alloc_child(&mut clients, owner, child(root, root, d, DEVICE), &[]),
                    0
                );
                assert_eq!(
                    alloc_child(&mut clients, owner, child(root, d, d + 1, SUBDEVICE), &[]),
                    0
                );
            }
        }
        assert_eq!(release(&mut clients, 3, a, 1, 2), 0);
        assert_eq!(clients.class(3, a, 1), Some(DEVICE));
        assert_eq!(clients.class(3, a, 2), None);
        assert_eq!(clients.class(3, a, 4), Some(SUBDEVICE));
        assert_eq!(
            alloc_child(&mut clients, 3, child(a, 1, 2, SUBDEVICE), &[]),
            0
        );
        assert_eq!(release(&mut clients, 3, a, a, a), 0);
        assert_eq!(clients.class(3, a, 2), None);
        assert_eq!(clients.class(3, b, 2), Some(SUBDEVICE));
        clients.close(3);
        assert!(clients.has_device());
        assert_eq!(clients.class(3, b, 2), None);
        assert_eq!(clients.class(11, c, 2), Some(SUBDEVICE));
        clients.close(11);
        assert!(!clients.has_device());
    }

    #[test]
    fn validate_parent_handle_and_single_subdevice_instance() {
        let mut clients = Clients::new();
        let h = new_root(&mut clients, 7);
        for (parent, handle, class, expected) in [
            (h, 1, DEVICE, 0),
            (1, 2, SUBDEVICE, 0),
            (h, 1, DEVICE, 0x19),
            (h, 2, DEVICE, 0x19),
            (h, h, DEVICE, 0x33),
            (h, 0xc9f00000, DEVICE, 0x33),
            (h, 0xc9f7ffff, DEVICE, 0x33),
            (1, 3, SUBDEVICE, 0x1a),
            (1, 3, DEVICE, 0x36),
            (2, 3, SUBDEVICE, 0x36),
            (h, 3, SUBDEVICE, 0x36),
            (404, 3, SUBDEVICE, 0x57),
            (h, 3, 0x90f2, 0x56),
        ] {
            assert_eq!(
                alloc_child(&mut clients, 7, child(h, parent, handle, class), &[]),
                expected
            );
        }
        assert_eq!(clients.class(7, h, 3), None);
        let p = 1u32.to_le_bytes();
        assert_eq!(
            alloc_child(&mut clients, 7, child(h, 1, 3, SUBDEVICE), &p),
            0x22
        );
    }

    #[test]
    fn reject_invalid_or_unsupported_device_parameters() {
        let mut clients = Clients::new();
        let h = new_root(&mut clients, 7);
        let other = new_root(&mut clients, 11);
        let data = child(h, h, 1, DEVICE);
        for (offset, value, status) in [
            (0, 1, 0x22),
            (4, other, 0x33),
            (8, h, 0x56),
            (12, 1, 0x56),
            (16, 8, 0x1f),
            (16, 0x600, 0x1f),
            (16, 0x800, 0x1f),
            (16, 0x4000, 0x56),
            (48, 3, 0x1f),
        ] {
            let mut params = [0; 56];
            put(&mut params, offset, value);
            assert_eq!(alloc_child(&mut clients, 7, data, &params), status);
        }
        let mut params = [0; 56];
        put(&mut params, 4, h);
        put(&mut params, 16, 0x80c);
        put(&mut params, 28, 1); // 4 GiB
        put(&mut params, 32, 0x2000);
        put(&mut params, 40, 0x1000);
        put(&mut params, 48, 2);
        assert_eq!(alloc_child(&mut clients, 7, data, &params), 0x1f);
        assert!(!clients.has_device());
        put(&mut params, 40, 0x2fff);
        assert_eq!(alloc_child(&mut clients, 7, data, &params), 0);
    }

    #[test]
    fn checked_sizes_legacy_and_auto_handles() {
        let mut clients = Clients::new();
        let h = new_root(&mut clients, 3);
        let mut data = child(h, h, 0, DEVICE);
        assert_eq!(Allocation::parse(&data).unwrap().input(), None);
        for len in [1, 4, 55, 57] {
            assert_eq!(alloc_child(&mut clients, 3, data, &[0; 57][..len]), 0x3a);
        }
        data[16..24].copy_from_slice(&u64::MAX.to_le_bytes());
        assert_eq!(Allocation::parse(&data).unwrap().input(), None);
        clients.allocate_with(3, &mut data, &[0; 56]).unwrap();
        assert_eq!(word(&data, 40), 0x3a);
        data[16..24].copy_from_slice(&0x1000u64.to_le_bytes());
        put(&mut data, 24, 57);
        let legacy = &mut data[..32];
        assert_eq!(Allocation::parse(legacy).unwrap().input(), None);
        clients.allocate_with(3, legacy, &[0; 56]).unwrap();
        assert_eq!(word(legacy, 28), 0x3a);
        assert!(!clients.has_device());
        assert_eq!(
            alloc_child(&mut clients, 3, child(h, h, 0xcaf00000, DEVICE), &[]),
            0
        );
        put(legacy, 24, 56);
        assert_eq!(
            Allocation::parse(legacy).unwrap().input(),
            Some((0x1000, 56))
        );
        clients.allocate_with(3, legacy, &[0; 56]).unwrap();
        assert_eq!(word(legacy, 28), 0);
        assert_eq!(word(legacy, 8), 0xcaf00001);
    }

    #[test]
    fn icd_shared_space_survives_both_source_handle_and_source_open() {
        assert_eq!(DUP_OBJECT, 0x34);
        let mut clients = Clients::new();
        clients.next = 16;
        let a = new_root(&mut clients, 3);
        clients.next = 19;
        let b = new_root(&mut clients, 3);
        let c = new_root(&mut clients, 11);
        let (da, db, dc) = (0xfade0001, 0xbfef0300, 0xbeef0003);
        let (va, vb, vc) = (0xfade0003, 0xbfef0001, 0xbeef0300);
        for (owner, root, d) in [(3, a, da), (3, b, db), (11, c, dc)] {
            assert_eq!(
                alloc_child(&mut clients, owner, child(root, root, d, DEVICE), &[]),
                0
            );
        }
        // run.BkqSe2bZ lines 798, 856 and 1018. strace sees only the outer
        // allocation, so request the default VA geometry in its pointee.
        let mut packet = child(a, da, va, 0x90f1);
        packet[16..24].copy_from_slice(&0x7fff251ce140u64.to_le_bytes());
        let alloc = Allocation::parse(&packet).unwrap();
        assert_eq!(alloc.input(), Some((0x7fff251ce140, 56)));
        clients.allocate_with(3, &mut packet, &[0; 56]).unwrap();
        assert_eq!(alloc.allocated(&packet), Some(va));
        let id = clients.space_id(3, a, va).unwrap();
        let mut one = dup_packet([b, db, vb, a, va, 0]);
        clients.duplicate(3, &mut one, |_, _| panic!()).unwrap();
        assert_eq!(word(&one, 24), 0);
        let mut two = dup_packet([c, dc, vc, a, va, 0]);
        clients.duplicate(11, &mut two, |src, _| src == 3).unwrap();
        assert_eq!(word(&two, 24), 0);
        assert_eq!(clients.space_id(3, b, vb), Some(id));
        assert_eq!(clients.space_id(11, c, vc), Some(id));
        assert_eq!(clients.space_id(3, c, vc), None);
        assert!(Arc::ptr_eq(
            clients.entries[0].space(va).unwrap(),
            clients.entries[2].space(vc).unwrap()
        ));
        assert_eq!(release(&mut clients, 3, a, da, va), 0);
        assert_eq!(clients.space_id(3, a, va), None);
        assert_eq!(
            alloc_child(&mut clients, 3, child(a, da, va, VA_SPACE), &[0; 56]),
            0
        );
        assert_ne!(clients.space_id(3, a, va), Some(id));
        clients.close(3);
        let mut params = [0xab; 56];
        clients.write_va(11, c, vc, &mut params).unwrap();
        assert_eq!(address(&params, 40), 1 << 20);
        assert_eq!(address(&params, 8), (1 << 49) - (1 << 20));
        assert_eq!(params[16..40], [0xab; 24]);
        assert_eq!(params[48..], [0xab; 8]);
        assert_eq!(Arc::strong_count(clients.entries[0].space(vc).unwrap()), 1);
        assert_eq!(release(&mut clients, 11, c, c, dc), 0);
        assert_eq!(clients.space_id(11, c, vc), None);
        assert_eq!(clients.write_va(11, c, vc, &mut params), Err(Error::Handle));
    }

    fn dup_packet(fields: [u32; 6]) -> [u8; 28] {
        let mut data = [0xff; 28];
        for (i, v) in fields.into_iter().enumerate() {
            put(&mut data, i * 4, v);
        }
        data
    }

    #[test]
    fn duplicate_requires_both_opens_valid_object_and_valid_parent() {
        let mut clients = Clients::new();
        let src = new_root(&mut clients, 1);
        let dst = new_root(&mut clients, 2);
        for (owner, root) in [(1, src), (2, dst)] {
            assert_eq!(
                alloc_child(&mut clients, owner, child(root, root, 5, DEVICE), &[]),
                0
            );
        }
        assert_eq!(
            alloc_child(&mut clients, 1, child(src, 5, 6, VA_SPACE), &[0; 56]),
            0
        );
        for (owner, fields, allow, status) in [
            (2, [dst, 5, 8, src, 6, 0], false, 0x1b),
            (1, [dst, 5, 8, src, 6, 0], true, 0x33),
            (2, [dst, 5, 8, src, 6, 2], true, 0x29),
            (2, [dst, 5, 8, src, 5, 0], true, 0x56),
            (2, [dst, 5, 8, src, 8, 0], true, 0x57),
            (2, [dst, dst, 8, src, 6, 0], true, 0x36),
            (2, [dst, 7, 8, src, 6, 0], true, 0x57),
            (2, [dst, 5, 5, src, 6, 0], true, 0x19),
            (2, [dst, 5, dst, src, 6, 0], true, 0x33),
            // run.Yos8X92W retries DUP after the source failed to allocate.
            (2, [dst, 5, 8, dst, 8, 0], true, 0x57),
        ] {
            let mut data = dup_packet(fields);
            clients.duplicate(owner, &mut data, |_, _| allow).unwrap();
            assert_eq!(word(&data, 24), status);
            assert_eq!(clients.class(2, dst, 8), None);
        }
        let mut policy = [0; 12];
        put(&mut policy, 0, src);
        put(&mut policy, 4, 1);
        put(&mut policy, 8, 1);
        assert_eq!(clients.inherit_share(1, src, &policy), 0x56);
        put(&mut policy, 8, 4);
        assert_eq!(clients.inherit_share(2, src, &policy), 0x33);
        assert_eq!(clients.inherit_share(1, src, &policy), 0);
        put(&mut policy, 4, 4);
        put(&mut policy, 8, 0x40004);
        assert_eq!(clients.inherit_share(1, src, &policy), 0);
        assert_eq!(clients.entries[clients.owned_index(1,src).unwrap()].pid_rights,Some(5));
        let mut data = dup_packet([dst, 5, 0, src, 6, 1]);
        clients.duplicate(2, &mut data, |_, pid_only| !pid_only).unwrap();
        assert_eq!(word(&data, 24), 0x1b);
        clients.duplicate(2, &mut data, |s, pid_only| s == 1 && pid_only).unwrap();
        assert_eq!(word(&data, 24), 0);
        assert_eq!(word(&data, 8), OBJECT_BASE);
        assert_eq!(clients.class(2, dst, OBJECT_BASE), Some(VA_SPACE));
    }

    #[test]
    fn uvm_owned_space_has_a_small_page_floor_and_separate_identity() {
        let mut c = Clients::new();
        let h = setup_subdevice(&mut c, 11);
        let mut p = [0; 56];
        put(&mut p, 4, 0x48);
        put(&mut p, 40, 4096);
        assert_eq!(alloc_child(&mut c, 11, child(h, 2, 3, VA_SPACE), &p), 0);
        let v = c.retain_space(11, h, 3).unwrap();
        assert_eq!((v.base, v.size), (4096, (1 << 49) - 4096));
        assert!(c.retain_space(13, h, 3).is_none());
        assert_eq!(alloc_child(&mut c, 11, child(h, 2, 4, VA_SPACE), &[0;56]), 0);
        assert!(c.retain_space(11, h, 4).is_none());
        put(&mut p, 40, 4095);
        assert_eq!(alloc_child(&mut c, 11, child(h, 2, 5, VA_SPACE), &p), 0x1f);
    }

    #[test]
    fn tsg_schedule_checks_identity_engine_and_pdb_before_enabling() {
        let mut c = Clients::new();
        let (h, _, _) = message_fixture(&mut c);
        let group = |c: &Clients, owner, handle, enable| {
            c.channel_group(owner, h, handle, enable, |_| panic!("RM-only channel"))
                .map(|obj| obj.handle())
        };
        assert_eq!(group(&c, 12, 4, true), Err(0x33));
        assert_eq!(group(&c, 11, 9, true), Err(0x33));
        assert_eq!(group(&c, 11, 4, true), Ok(0xd100a06c));
        let va = &c.entries[0].devices[0].spaces[0].space;
        va.poisoned.store(true, Release);
        assert_eq!(group(&c, 11, 4, true), Err(0x40));
        assert_eq!(group(&c, 11, 4, false), Ok(0xd100a06c));
        va.poisoned.store(false, Release);
        assert_eq!(release(&mut c, 11, h, 9, 10), 0);
        assert_eq!(release(&mut c, 11, h, 9, 11), 0);
        assert_eq!(group(&c, 11, 4, true), Err(0x40));
        assert_eq!(release(&mut c, 11, h, 1, 4), 0);
        assert_eq!(group(&c, 11, 4, false), Err(0x33));
    }

    fn cuda_mapping(c: &mut Clients, size: u64, offset: u64)
        -> (u32, Arc<VaSpace>, DmaRecord, Arc<MockMapping>, [u8; 56])
    {
        let h = setup_subdevice(c, 11);
        let mut params = [0; 56];
        put(&mut params, 4, 0x48);
        put(&mut params, 40, 4096);
        assert_eq!(alloc_child(c, 11, child(h, 2, 3, VA_SPACE), &params), 0);
        let space = c.retain_space(11, h, 3).unwrap();
        for (name, class, size) in [(7, LOCAL_USER, 0x200000), (8, SYSTEM_MEMORY, 4096)] {
            c.allocate_heap(11, h, 1, name, class, size, || {
                Ok(Arc::new(TestMemory(class, size)))
            }).unwrap();
        }
        let mem = c.heap(11, h, 1, 7).unwrap();
        let b = c.uvm_binding(&space, mem, 0x200200000, size, offset, |req| {
            Ok(Arc::new(TestObject(req.class(), 0xd1000010)))
        }).unwrap();
        let token = Arc::new(MockMapping::default());
        let dma = DmaRecord::external(space.clone(), 7, b, token.clone());
        (h, space, dma, token, params)
    }

    #[test]
    fn cuda_host_registration_uses_snooped_pages_and_checks_the_pinned_extent() {
        let mut c = Clients::new();
        let (h, space, _dma, _, _) = cuda_mapping(&mut c, 0x40000, 0);
        let host = Arc::new(TestMemory(OS_DESCRIPTOR, 0x200000));
        c.allocate_heap(11, h, 1, 10, OS_DESCRIPTOR, 0x200000, || Ok(host.clone())).unwrap();
        assert!(c.heap(12, h, 1, 10).is_none());
        let mem = c.heap(11, h, 1, 10).unwrap();
        assert!(c.uvm_binding(&space, mem.clone(), 0x300000000, 0x200000, 4096,
            |_| panic!("already bound")).is_err());
        let binding = c.uvm_binding(&space, mem, 0x300000000, 0x200000, 0,
            |_| panic!("already bound")).unwrap();
        assert!(binding.snoop);
        assert_eq!(binding.page_size,4096);
        assert_eq!(release(&mut c, 11, h, 1, 10), 0);
        assert_eq!(Arc::strong_count(&host),2);
        drop(binding);
        assert_eq!(Arc::strong_count(&host),1);
    }

    #[test]
    fn legacy_copy_groups_resolve_their_own_va_and_hold_external_mappings() {
        let mut c = Clients::new();
        let (h, space, mut dma, _, _) = cuda_mapping(&mut c, 0x40000, 0);
        for (engine, group, channel, start) in [(11, 4, 9, 0x18000), (12, 5, 11, 0x24000)] {
            let mut alloc = fifo_packet(h, 1, group, CHANNEL_GROUP);
            let mut p = group_args(3);
            put(&mut p, 12, engine);
            c.allocate_fifo(11, &mut alloc, &mut p, |r| {
                assert!(matches!(r, FifoRequest::Group { space: 0xd1000010, engine: e } if e == engine));
                Ok(Arc::new(TestObject(CHANNEL_GROUP, 0xd1000000 | group)))
            }).unwrap();
            assert_eq!(word(&alloc, 40), 0);
            let mut args = [0; 376];
            for (off, value) in [(0, 8), (4, 7), (8, 0x200000 + start), (12, 2),
                                 (16, 1024), (36, 7), (72, start + 8192)] {
                put(&mut args, off, value);
            }
            let mut req = fifo_packet(h, group, channel, CHANNEL);
            c.allocate_channel_with_uvm(11, &mut req, &mut args, core::iter::once(&mut dma), |r| {
                assert_eq!(r.group.unwrap().handle(), 0xd1000000 | group);
                assert!(r.share.is_none());
                assert_eq!((r.args.engine, r.subctx, r.space.handle()), (engine, 0, 0xd1000010));
                assert_eq!(r.fifo_offset, u64::from(start));
                Ok(Arc::new(TestObject(CHANNEL, 0xd1000000 | channel)))
            }).unwrap();
            assert_eq!(word(&req, 40), 0);
            let mut share = fifo_packet(h, group, 15, CONTEXT_SHARE);
            let mut a = [0; 12];
            put(&mut a, 0, 3);
            c.allocate_fifo(11, &mut share, &mut a, |_| panic!("mixed contexts")).unwrap();
            assert_eq!(word(&share, 40), 0x40);
            let mut req = fifo_packet(h, channel, channel + 1, 0xc7b5);
            let mut p = [0; 8];
            put(&mut p, 0, 1);
            put(&mut p, 4, engine);
            c.allocate_engine(11, &mut req, &mut p, |r| {
                let result = rm_fifo::Child { class: r.class, engine, operand: 0xc7b5 };
                Ok((Arc::new(TestObject(r.class, 0xd1000001 + channel)), result, 0))
            }).unwrap();
            assert_eq!(word(&req, 40), 0);
            let active = c.retain_uvm_channel(11, h, channel, &space, core::iter::once(&dma)).unwrap();
            assert_eq!(c.channel_group(11, h, group, true, |_| false).err(), Some(0x40));
            assert!(c.channel_group(11, h, group, true, |ch| Arc::ptr_eq(ch, &active.object)).is_ok());
        }
        assert_eq!(release(&mut c, 11, h, 4, 9), 0);
        assert!(c.channel(11, h, 9).is_none());
        assert_eq!(dma.detach(), Err(0x40));
        assert_eq!(release(&mut c, 11, h, 1, 5), 0);
        assert!(c.channel(11, h, 11).is_none());
        assert_eq!(dma.detach(), Ok(()));
    }

    #[test]
    fn cuda_fifo_and_userd_share_an_external_mapping_until_retirement() {
        let mut c = Clients::new();
        let (h, space, mut dma, token, params) = cuda_mapping(&mut c, 65536, 4096);
        let mut group = fifo_packet(h, 1, 4, CHANNEL_GROUP);
        c.allocate_fifo(11, &mut group, &mut group_args(3), |r| {
            Ok(Arc::new(TestObject(r.class(), 0xd1000000 | r.class())))
        }).unwrap();
        assert_eq!(word(&group, 40), 0);
        let mut share = fifo_packet(h, 4, 5, CONTEXT_SHARE);
        let mut a = [0; 12];
        put(&mut a, 0, 3);
        put(&mut a, 4, 1); // ASYNC, shared VEID 63 for both runqueues
        c.allocate_fifo(11, &mut share, &mut a, |r| {
            Ok(Arc::new(TestObject(r.class(), 0xd1009067)))
        }).unwrap();
        assert_eq!(word(&share, 40), 0);
        let mut req = fifo_packet(h, 4, 9, CHANNEL);
        let mut args = [0; 376];
        for (off, value) in [(0, 8), (4, 7), (8, 0x200000), (12, 2),
                             (16, 1024), (24, 5), (36, 7), (72, 8192)] {
            put(&mut args, off, value);
        }
        c.allocate_channel_with_uvm(11, &mut req, &mut args, core::iter::once(&mut dma),
            |_| panic!("overlapping USERD")).unwrap();
        assert_ne!(word(&req, 40), 0);
        put(&mut args, 72, 12288);
        c.allocate_channel(11, &mut req, &mut args, |_| panic!("no mapping")).unwrap();
        assert_ne!(word(&req, 40), 0);
        let mut retained = None;
        c.allocate_channel_with_uvm(11, &mut req, &mut args, core::iter::once(&mut dma), |r| {
            assert_eq!(r.fifo_offset, 4096);
            assert_eq!((r.subctx, r.args.queue_flags), (63, 0));
            assert_eq!((r.notifier.offset, r.notifier.size), (0, 4096));
            retained = Some(r);
            Ok(Arc::new(TestObject(CHANNEL, 0xd100c56f)))
        }).unwrap();
        assert_eq!(word(&req, 40), 0);
        // The next CUDA C56F uses the same share and a separate 12 KiB
        // slice of the mapped FB object, with its own error notifier.
        c.allocate_heap(11, h, 1, 11, SYSTEM_MEMORY, 4096, || {
            Ok(Arc::new(TestMemory(SYSTEM_MEMORY, 4096)))
        }).unwrap();
        let mut next = fifo_packet(h, 4, 12, CHANNEL);
        for (off, value) in [(0, 11), (8, 0x203000), (20, 0x10), (72, 0x6000)] {
            put(&mut args, off, value);
        }
        c.allocate_channel_with_uvm(11, &mut next, &mut args, core::iter::once(&mut dma), |r| {
            assert_eq!((r.fifo_offset, r.args.offset), (0x4000, 0x6000));
            assert_eq!((r.subctx, r.args.queue_flags), (63, 0x10));
            let first = retained.as_ref().unwrap();
            assert!(Arc::ptr_eq(r.share.as_ref().unwrap(), first.share.as_ref().unwrap()));
            assert!(Arc::ptr_eq(&r.fifo, &first.fifo));
            Ok(Arc::new(TestObject(CHANNEL, 0xd100c570)))
        }).unwrap();
        assert_eq!(word(&next, 40), 0);
        assert_eq!(release(&mut c, 11, h, 4, 12), 0);
        assert_eq!(dma.detach(), Err(0x40));
        assert_eq!(c.retain_uvm_channel(11, h, 9, &space, core::iter::once(&dma)).err(), Some(0x40));
        let mut compute = child(h, 9, 10, 0xc7c0);
        c.allocate_engine(11, &mut compute, &mut [], |_| {
            Ok((
                Arc::new(TestObject(0xc7c0, 0xd100c7c0)),
                rm_fifo::Child { class: 0xc7c0, engine: 1, operand: 0xc7c0 },
                0,
            ))
        }).unwrap();
        assert_eq!(word(&compute, 40), 0);
        assert_eq!(c.channel_group(11, h, 4, true, |_| false).err(), Some(0x40));
        let other = VaSpace::new(space.id, &params).map_err(|s| s as u32).unwrap();
        let records = || core::iter::once(&dma);
        assert_eq!(c.retain_uvm_channel(12, h, 9, &space, records()).err(), Some(0x33));
        assert_eq!(c.retain_uvm_channel(11, h, 10, &space, records()).err(), Some(0x21));
        assert_eq!(c.retain_uvm_channel(11, h, 9, &other, records()).err(), Some(0x26));
        assert_eq!(c.retain_uvm_channel(11, h, 9, &space, core::iter::empty()).err(), Some(0x21));
        let active = c.retain_uvm_channel(11, h, 9, &space, records()).unwrap();
        assert!(Arc::ptr_eq(&active.object, &c.channel(11, h, 9).unwrap()));
        assert!(c.channel_group(11, h, 4, true, |ch| Arc::ptr_eq(ch, &active.object)).is_ok());
        assert!(c.channel_group(11, h, 4, false, |_| panic!("retiring")).is_ok());
        assert_eq!(dma.detach(), Err(0x40));
        assert_eq!(release(&mut c, 11, h, 1, 4), 0);
        assert_eq!(dma.detach(), Err(0x40));
        drop(retained);
        assert_eq!(active.object.handle(), 0xd100c56f);
        assert!(c.channel(11, h, 9).is_none());
        assert_eq!(dma.detach(), Err(0x40));
        drop(active);
        assert_eq!(dma.detach(), Ok(()));
        assert_eq!(token.attempts.load(Relaxed), 1);
    }

    #[test]
    fn external_memory_requires_live_space_and_reuses_one_gpu_directory() {
        let mut c = Clients::new();
        let h = setup_subdevice(&mut c, 11);
        let mut params = [0; 56];
        put(&mut params, 4, 0x48);
        put(&mut params, 40, 4096);
        assert_eq!(alloc_child(&mut c, 11, child(h, 2, 3, VA_SPACE), &params), 0);
        let space = c.retain_space(11, h, 3).unwrap();
        let mem: Arc<dyn MemoryObject> = Arc::new(TestMemory(LOCAL_USER, 8192));
        for (addr, size, offset) in [
            (0, 4096, 0), (1 << 49, 4096, 0), (4096, 4095, 0),
            (4096, 0, 0), (4096, 4096, 1), (4096, 8192, 4096),
        ] {
            assert!(c.uvm_binding(&space, mem.clone(), addr, size, offset, |_| panic!()).is_err());
        }
        let a = c.uvm_binding(&space, mem, 4096, 4096, 4096, |req| {
            assert!(matches!(req, FifoRequest::Space { base: 4096, .. }));
            Ok(Arc::new(TestObject(req.class(), 0xd100_0010)))
        }).unwrap();
        let host = Arc::new(TestMemory(SYSTEM_MEMORY, 4096));
        let b = c.uvm_binding(&space, host, 8192, 4096, 0, |_| panic!()).unwrap();
        assert!(Arc::ptr_eq(&a.space, &b.space));
        let pdb = c.uvm_root(&space, 65536, 65536, |_| panic!()).unwrap();
        assert!(Arc::ptr_eq(&a.space, &pdb));
        assert!(Clients::new().uvm_root(&space, 65536, 65536, |_| panic!()).is_err());
        assert!(c.uvm_root(&space, 0, 4096, |_| panic!()).is_err());
        assert!(c.uvm_root(&space, 1 << 49, 4096, |_| panic!()).is_err());
        assert_eq!((a.offset, a.page_size, a.snoop, b.snoop), (4096, 4096, false, true));
        assert!(Clients::new().uvm_binding(&space, b.memory.clone(), 8192, 4096, 0, |_| panic!()).is_err());
    }

    #[test]
    fn checked_va_geometry_and_modes() {
        let mut clients = Clients::new();
        let h = new_root(&mut clients, 3);
        assert_eq!(alloc_child(&mut clients, 3, child(h, h, 1, DEVICE), &[]), 0);
        assert_eq!(
            alloc_child(&mut clients, 3, child(h, 1, 2, SUBDEVICE), &[]),
            0
        );
        let request = child(h, 2, 3, VA_SPACE);
        for len in [0, 4, 55, 57] {
            assert_eq!(alloc_child(&mut clients, 3, request, &[0; 57][..len]), 0x3a);
        }
        for (off, value, status) in [
            (0, 1, 0x1f),
            (0, 2, 0x40),
            (0, 3, 0x56),
            (0, 4, 0x56),
            (4, 0x10, 0x1f),
            (4, 0x40, 0x1f),
            (4, 0x58, 0x56),
            (4, 0x4, 0x56),
            (4, 0x8, 0x56),
            (4, 0x400, 0x56),
            (4, 0x80000000, 0x56),
            (8, 0x100000, 0x1f),
            (12, 1 << 18, 0x1f),
            (16, 1, 0x56),
            (24, 1, 0x56),
            (32, 4096, 0x1f),
            (40, 4096, 0x1f),
            (48, 1, 0x56),
        ] {
            let mut params = [0; 56];
            put(&mut params, off, value);
            assert_eq!(alloc_child(&mut clients, 3, request, &params), status);
        }
        let mut params = [0; 56];
        params[8..16].copy_from_slice(&u64::MAX.to_le_bytes());
        put(&mut params, 40, 0x400000);
        assert_eq!(alloc_child(&mut clients, 3, request, &params), 0x1f);
        assert_eq!(clients.class(3, h, 3), None);
        params[8..16].copy_from_slice(&(1u64 << 33).to_le_bytes());
        put(&mut params, 32, 131072);
        put(&mut params, 4, 0x1002);
        assert_eq!(alloc_child(&mut clients, 3, request, &params), 0);
        let mut out = [0; 56];
        assert_eq!(clients.write_va(3, h, 3, &mut out[..55]), Err(Error::Size));
        clients.write_va(3, h, 3, &mut out).unwrap();
        assert_eq!(address(&out, 40), 0x400000);
        assert_eq!(address(&out, 8), 1 << 33);
        // A DEVICE alias survives deleting the original SUBDEVICE parent.
        let mut alias = dup_packet([h, 1, 4, h, 3, 0]);
        clients.duplicate(3, &mut alias, |_, _| false).unwrap();
        let id = clients.space_id(3, h, 3).unwrap();
        assert_eq!(release(&mut clients, 3, h, 1, 2), 0);
        assert_eq!(clients.space_id(3, h, 3), None);
        assert_eq!(clients.space_id(3, h, 4), Some(id));
        assert_eq!(release(&mut clients, 3, h, h, 1), 0);
        assert_eq!(clients.space_id(3, h, 4), None);
    }

    #[test]
    fn explicit_va_rejects_single_space_device_and_id_wrap() {
        let mut clients = Clients::new();
        let h = new_root(&mut clients, 4);
        let mut device = [0; 56];
        put(&mut device, 48, 1);
        assert_eq!(
            alloc_child(&mut clients, 4, child(h, h, 1, DEVICE), &device),
            0
        );
        assert_eq!(
            alloc_child(&mut clients, 4, child(h, 1, 2, VA_SPACE), &[0; 56]),
            0x40
        );
        assert_eq!(clients.last_instance, 0);
        assert_eq!(alloc_child(&mut clients, 4, child(h, h, 3, DEVICE), &[]), 0);
        let mut params = [0; 56];
        put(&mut params, 4, 0x100);
        let request = child(h, 3, 4, VA_SPACE);
        assert_eq!(alloc_child(&mut clients, 4, request, &params), 0);
        clients.write_va(4, h, 4, &mut params).unwrap();
        assert_eq!(address(&params, 40), 0);
        assert_eq!(address(&params, 8), 1 << 49);
        clients.last_instance = u64::MAX;
        assert_eq!(
            alloc_child(&mut clients, 4, child(h, 3, 5, VA_SPACE), &[0; 56]),
            0x1a
        );
        assert_eq!(clients.space_id(4, h, 5), None);
        assert_eq!(clients.space_id(4, h, 4), Some(1));
    }

    #[test]
    fn bad_envelopes_do_not_touch_state_or_reply() {
        let mut clients = Clients::new();
        for n in 0..=64 {
            let mut data = [0xa5; 64];
            if !matches!(n, 32 | 48) {
                assert_eq!(clients.allocate(5, &mut data[..n]), Err(Error::Size));
            }
            if n != 16 {
                assert_eq!(clients.free(5, &mut data[..n]), Err(Error::Size));
            }
            if n != 28 {
                assert_eq!(
                    clients.duplicate(5, &mut data[..n], |_, _| panic!()),
                    Err(Error::Size)
                );
            }
            assert_eq!(data, [0xa5; 64]);
        }
        let mut data = [0; 48];
        clients.allocate(0, &mut data).unwrap();
        assert_eq!(word(&data, 40), 0x1f);
        assert!(clients.entries.is_empty());
    }

    #[test]
    fn cursor_wrap_and_bucket_collisions_do_not_alias_existing_roots() {
        let mut clients = Clients::new();
        let first = new_root(&mut clients, 1);
        clients.next = INDEX_COUNT - 1;
        let last = new_root(&mut clients, 2);
        assert_eq!(last, 0xc1dfffff);
        let collided = new_root(&mut clients, 3);
        assert_eq!(collided, first + 1024);
        assert_eq!(new_root(&mut clients, 4), first + 1);
        assert!(clients.owns(1, first) && clients.owns(2, last));
        assert!(clients.owns(3, collided));
    }

    fn pci_request(root: u32) -> [u8; 184] {
        let mut data = [0; 184];
        for (off, val) in [
            (0, root),
            (4, 0xfade0001),
            (8, 2),
            (40, root),
            (52, 0x8000),
            (56, 0x0a00_0000),
            (88, 0x1000),
        ] {
            put(&mut data, off, val);
        }
        data
    }

    #[test]
    fn pci_page_follows_device_and_export_lifetimes() {
        assert_eq!(VID_HEAP_CONTROL, 0x4a);
        for free in [0, 1, 2, 3] {
            let mut clients = Clients::new();
            let root = new_root(&mut clients, 3);
            let d = 0xfade0001;
            assert_eq!(
                alloc_child(&mut clients, 3, child(root, root, d, DEVICE), &[]),
                0
            );
            let mut data = pci_request(root);
            data[112..128].fill(0xff);
            clients.vid_heap_control(3, &mut data).unwrap();
            let mem = word(&data, 44);
            assert_eq!(mem, OBJECT_BASE);
            assert_eq!((word(&data, 20), word(&data, 72)), (0, 256));
            assert_eq!(
                (
                    address(&data, 88),
                    address(&data, 104),
                    address(&data, 112),
                    address(&data, 120)
                ),
                (4096, 0, 4095, 0)
            );
            assert_eq!(clients.class(3, root, mem), Some(0x3e));
            assert!(clients.system_memory(4, root, mem).is_none());
            assert!(clients.system_memory(3, root, d).is_none());
            assert_eq!(release(&mut clients, 4, root, d, mem), 0x33);
            let exported = clients.system_memory(3, root, mem).unwrap();
            let weak = Arc::downgrade(&exported);
            assert!(exported.page.iter().all(|&b| b == 0));
            assert_eq!(Arc::strong_count(&exported), 2);
            match free {
                0 => assert_eq!(release(&mut clients, 3, root, d, mem), 0),
                1 => assert_eq!(release(&mut clients, 3, root, root, d), 0),
                2 => assert_eq!(release(&mut clients, 3, root, 0, root), 0),
                _ => clients.close(3),
            }
            assert!(clients.system_memory(3, root, mem).is_none());
            assert_eq!(Arc::strong_count(&exported), 1);
            drop(exported);
            assert!(weak.upgrade().is_none());
        }
    }

    #[test]
    fn pci_page_rejects_bad_owner_and_unsupported_layouts() {
        let mut clients = Clients::new();
        let root = new_root(&mut clients, 3);
        assert_eq!(
            alloc_child(&mut clients, 3, child(root, root, 0xfade0001, DEVICE), &[]),
            0
        );
        let mut malformed = [0; 185];
        for len in [0, 96, 183, 185] {
            assert_eq!(
                clients.vid_heap_control(3, &mut malformed[..len]),
                Err(Error::Size)
            );
        }
        for (owner, off, val, code) in [
            (4, 0, root, 0x33),
            (3, 4, root, 0x36),
            (3, 4, 0, 0x57),
            (3, 8, 3, 0x56),
            (3, 40, 0, 0x1f),
            (3, 52, 0, 0x29),
            (3, 56, 0, 0x56),
            (3, 88, 0, 0x1f),
            (3, 88, 8192, 0x1f),
            (3, 92, 1, 0x1f),
            (3, 96, 1, 0x56),
            (3, 144, 1, 0x56),
            (3, 152, 1, 0x56),
        ] {
            let mut data = pci_request(root);
            put(&mut data, off, val);
            let mut expected = data;
            put(&mut expected, 20, code);
            clients.vid_heap_control(owner, &mut data).unwrap();
            assert_eq!(data, expected);
        }
        assert!(clients.entries[0].devices[0].memory.is_empty());
        assert_eq!(clients.entries[0].next_object, 0);
    }

    fn device_params(share: u32) -> [u8; 56] {
        let mut p = [0; 56];
        put(&mut p, 4, share);
        put(&mut p, 16, 4);
        p
    }

    #[test]
    fn icd_device_share_preserves_first_device_policy_after_reuse() {
        let mut clients = Clients::new();
        let a = new_root(&mut clients, 3);
        let _ = new_root(&mut clients, 3);
        let b = new_root(&mut clients, 3);
        assert_eq!((a, b), (0xc1d00000, 0xc1d00002));
        let src = 0xfade0001;
        let dst = 0xbfef0300;
        // A self-share chooses a 4 GiB default space in single-VA mode.
        // The destination in run.RGlLX200 uses flags 4, vaMode 0.
        let mut p = device_params(a);
        put(&mut p, 16, 12);
        put(&mut p, 28, 1);
        put(&mut p, 48, 1);
        assert_eq!(
            alloc_child(&mut clients, 3, child(a, a, src, DEVICE), &p),
            0
        );
        assert_eq!(
            alloc_child(&mut clients, 3, child(a, a, 2, DEVICE), &device_params(a)),
            0
        );
        assert_eq!(
            alloc_child(&mut clients, 3, child(b, b, dst, DEVICE), &device_params(a)),
            0
        );
        let policy = |clients: &Clients, root: u32| {
            clients.entries[clients.find(root).unwrap()].devices[0]
                .default_va
                .clone()
        };
        let old = Arc::downgrade(&policy(&clients, a));
        assert!(Arc::ptr_eq(&policy(&clients, a), &policy(&clients, b)));
        // vaMode is device-local. New explicit VA objects aren't shared.
        assert_eq!(
            alloc_child(&mut clients, 3, child(a, src, 3, VA_SPACE), &[0; 56]),
            0x40
        );
        assert_eq!(
            alloc_child(&mut clients, 3, child(b, dst, 3, VA_SPACE), &[0; 56]),
            0
        );
        assert!(clients.space_id(3, a, 3).is_none());
        assert_eq!(release(&mut clients, 3, a, a, src), 0);
        assert!(!Arc::ptr_eq(&policy(&clients, a), &policy(&clients, b)));
        assert_eq!(release(&mut clients, 3, a, 0, a), 0);
        clients.next = 0;
        assert_eq!(new_root(&mut clients, 3), a);
        assert_eq!(
            alloc_child(&mut clients, 3, child(a, a, src, DEVICE), &device_params(a)),
            0
        );
        assert!(!Arc::ptr_eq(&policy(&clients, a), &policy(&clients, b)));
        // New ranges on the alias still use the original 4 GiB policy.
        let mut range = [0; 24];
        put(&mut range, 12, 1);
        let req = child(b, dst, 4, MEMORY_VIRTUAL);
        assert_eq!(alloc_child(&mut clients, 3, req, &range), 0x2e);
        range.fill(0);
        assert_eq!(alloc_child(&mut clients, 3, req, &range), 0);
        clients.write_va(3, b, 4, &mut range).unwrap();
        assert_eq!(address(&range, 8), u32::MAX as u64);
        assert_eq!(release(&mut clients, 3, b, b, dst), 0);
        assert!(old.upgrade().is_none());
    }

    #[test]
    fn device_share_requires_owned_live_root_and_concrete_device() {
        let mut clients = Clients::new();
        let a = new_root(&mut clients, 3);
        let b = new_root(&mut clients, 3);
        let other = new_root(&mut clients, 9);
        assert_eq!(
            alloc_child(&mut clients, 9, child(other, other, 1, DEVICE), &[]),
            0
        );
        let req = child(b, b, 1, DEVICE);
        for (root, code) in [(0xc1dff000, 0x33), (other, 0x33), (a, 0x57)] {
            assert_eq!(
                alloc_child(&mut clients, 3, req, &device_params(root)),
                code
            );
            assert!(clients.class(3, b, 1).is_none());
        }
        assert_eq!(alloc_child(&mut clients, 3, child(a, a, 1, DEVICE), &[]), 0);
        for (offset, val, code) in [
            (0, 1, 0x22),
            (8, b, 0x56),
            (12, 1, 0x56),
            (16, 0x20, 0x56),
            (48, 3, 0x1f),
        ] {
            let mut p = device_params(a);
            put(&mut p, offset, val);
            assert_eq!(alloc_child(&mut clients, 3, req, &p), code);
        }
        assert_eq!(alloc_child(&mut clients, 3, req, &device_params(a)), 0);
        let retained = Arc::downgrade(&clients.entries[0].devices[0].default_va);
        clients.close(3);
        assert!(retained.upgrade().is_none());
        assert_eq!(clients.class(9, other, 1), Some(DEVICE));
    }

    #[test]
    fn icd_display_common_is_parameterless_and_unique_per_device() {
        let mut clients = Clients::new();
        clients.next = 0x13;
        let root = new_root(&mut clients, 3);
        let d = 0xbfef0300;
        let h = 0xbfef0073;
        assert_eq!(root, 0xc1d00013);
        assert_eq!(
            alloc_child(&mut clients, 3, child(root, root, d, DEVICE), &[]),
            0
        );
        assert_eq!(
            alloc_child(&mut clients, 3, child(root, d, 2, SUBDEVICE), &[]),
            0
        );
        let req = child(root, d, h, 0x73);
        assert_eq!(alloc_child(&mut clients, 3, req, &[0; 4]), 0x3a);
        assert_eq!(alloc_child(&mut clients, 4, req, &[]), 0x33);
        for parent in [root, 2] {
            assert_eq!(
                alloc_child(&mut clients, 3, child(root, parent, h, DISPLAY), &[]),
                0x36
            );
        }
        assert_eq!(alloc_child(&mut clients, 3, req, &[]), 0);
        assert_eq!(clients.class(3, root, h), Some(DISPLAY));
        assert_eq!(clients.class(4, root, h), None);
        assert_eq!(alloc_child(&mut clients, 3, req, &[]), 0x19);
        assert_eq!(
            alloc_child(&mut clients, 3, child(root, d, 3, DISPLAY), &[]),
            0x1a
        );
        assert_eq!(release(&mut clients, 4, root, d, h), 0x33);
        assert_eq!(release(&mut clients, 3, root, d, 2), 0);
        assert_eq!(clients.class(3, root, h), Some(DISPLAY));
        assert_eq!(release(&mut clients, 3, root, d, h), 0);
        assert_eq!(clients.class(3, root, h), None);
        assert_eq!(alloc_child(&mut clients, 3, req, &[]), 0);
        assert_eq!(release(&mut clients, 3, root, root, d), 0);
        assert_eq!(clients.class(3, root, h), None);
    }
}
