//! SASOS multi-process Win64 core: fixed-slot process table, per-CPU PID
//! binding, disjoint 2 MiB-aligned VA slices inside the shared CR3, per-process
//! Win32 handle tables with inheritance and cross-process `DuplicateHandle`,
//! and zero-copy shared-CR3 IPC (anonymous/named pipes and shared sections).
#![forbid(unsafe_code)]

use alloc::{
    boxed::Box,
    collections::BTreeMap,
    string::String,
    vec,
    vec::Vec,
};
use core::sync::atomic::{AtomicU32, AtomicU64, Ordering};

/// Maximum concurrent Win64 processes hosted inside the shared CR3.
pub const MAX_PROCESSES: usize = 64;

/// Maximum logical CPUs tracked in per-process `cpu_mask` and per-CPU PID slots.
pub const MAX_CPUS: usize = 64;

/// Win32 `STILL_ACTIVE` exit status returned by `GetExitCodeProcess`.
pub const STILL_ACTIVE: u32 = 259;

/// Win32 `INVALID_HANDLE_VALUE` (`-1isize as u64`).
pub const INVALID_HANDLE_VALUE: u64 = u64::MAX;

/// Win32 `GetCurrentProcess()` pseudo-handle (`-1isize as u64`).
pub const CURRENT_PROCESS_HANDLE: u64 = !0u64;

/// Win32 `GetCurrentThread()` pseudo-handle (`-2isize as u64`).
pub const CURRENT_THREAD_HANDLE: u64 = !1u64;

/// Win32 standard stream selectors for `GetStdHandle` / `SetStdHandle`.
pub const STD_INPUT_HANDLE: u32 = (-10i32) as u32;
pub const STD_OUTPUT_HANDLE: u32 = (-11i32) as u32;
pub const STD_ERROR_HANDLE: u32 = (-12i32) as u32;

/// Win32 `DuplicateHandle` options.
pub const DUPLICATE_CLOSE_SOURCE: u32 = 0x0000_0001;
pub const DUPLICATE_SAME_ACCESS: u32 = 0x0000_0002;

/// Win32 `PIPE_UNLIMITED_INSTANCES`.
pub const PIPE_UNLIMITED_INSTANCES: u32 = 255;

/// Default ring buffer capacity for anonymous and named pipes (64 KiB).
pub const DEFAULT_PIPE_CAPACITY: usize = 64 * 1024;

/// Maximum ring buffer capacity for a single pipe channel (16 MiB).
pub const MAX_PIPE_CAPACITY: usize = 16 * 1024 * 1024;

/// Maximum handles per process handle table.
pub const MAX_HANDLES_PER_PROCESS: usize = 16_384;

/// First numeric handle issued by `ProcessHandleTable` (matches `objects::HandleTable`).
pub const HANDLE_BASE: u64 = 0x100;

/// Step between consecutive Win32 handle values.
pub const HANDLE_STEP: u64 = 4;

/// AluminOS owned-mapping VA window bounds (`arch/{x86_64,aarch64}/owned_bounds.rs`).
pub const OWNED_WINDOW_START: u64 = 0x0000_0400_0000_0000;
pub const OWNED_WINDOW_END: u64 = 0x0000_1400_0000_0000;

/// Win64 canonical user-space upper bound (`MAX_USER_VA`).
pub const MAX_USER_VA: u64 = 0x0000_7FFF_FFFF_0000;

/// Required alignment for per-process VA slices (2 MiB huge page).
pub const VA_SLICE_ALIGN: u64 = 2 * 1024 * 1024;

/// Default base of the multi-process VA slice partition (upper 8 TiB of the
/// 16 TiB owned-mapping window, leaving `[4 TiB, 12 TiB)` for kernel/shared
/// allocations and shared section backing mappings).
pub const DEFAULT_VA_SLICE_BASE: u64 = 0x0000_0C00_0000_0000;

/// Default VA slice size per Win64 process (128 GiB; 64 * 128 GiB = 8 TiB).
pub const DEFAULT_VA_SLICE_SIZE: u64 = 128 * 1024 * 1024 * 1024;

const MIN_PID_GENERATION: u32 = 4;
const MAX_PID_GENERATION: u32 = 0x00FF_FFFF;
const PID_SLOT_MASK: u32 = (MAX_PROCESSES as u32) - 1;

const OBJ_DOMAIN_SHIFT: u32 = 56;
const OBJ_DOMAIN_PROCESS: u64 = 0x01;
const OBJ_DOMAIN_THREAD: u64 = 0x02;
const OBJ_DOMAIN_PIPE: u64 = 0x03;
const OBJ_DOMAIN_SECTION: u64 = 0x04;
const OBJ_SEQ_MASK: u64 = (1u64 << OBJ_DOMAIN_SHIFT) - 1;

const _: () = {
    assert!(MAX_PROCESSES.is_power_of_two() && MAX_PROCESSES <= 64);
    assert!(MAX_CPUS == 64);
    assert!(DEFAULT_VA_SLICE_BASE >= OWNED_WINDOW_START);
    assert!(DEFAULT_VA_SLICE_BASE % VA_SLICE_ALIGN == 0);
    assert!(DEFAULT_VA_SLICE_SIZE % VA_SLICE_ALIGN == 0);
    assert!(
        DEFAULT_VA_SLICE_BASE + (MAX_PROCESSES as u64) * DEFAULT_VA_SLICE_SIZE
            == OWNED_WINDOW_END
    );
    assert!(OWNED_WINDOW_END <= MAX_USER_VA);
};

/// Returns `true` if `handle` is `GetCurrentProcess()` or `GetCurrentThread()`.
#[inline]
pub const fn is_pseudo_handle(handle: u64) -> bool {
    handle == CURRENT_PROCESS_HANDLE || handle == CURRENT_THREAD_HANDLE
}

/// Returns `true` if `handle` is the `GetCurrentProcess()` pseudo-handle.
#[inline]
pub const fn is_current_process_handle(handle: u64) -> bool {
    handle == CURRENT_PROCESS_HANDLE
}

/// Returns `true` if `handle` is the `GetCurrentThread()` pseudo-handle.
#[inline]
pub const fn is_current_thread_handle(handle: u64) -> bool {
    handle == CURRENT_THREAD_HANDLE
}

// ---------------------------------------------------------------------------
// Process identity & per-CPU binding
// ---------------------------------------------------------------------------

/// Generation-tagged, Windows-aligned (multiple of 4) process identifier.
///
/// Bit layout (32 bits):
/// - bits `0..2`: `0` (multiple of 4, matching Windows PIDs)
/// - bits `2..8`: `slot_index` (`0..64`) for O(1) indexing into `ProcessTable`
/// - bits `8..32`: 24-bit generation (`>= 4`) preventing stale-PID aliasing
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ProcessId(u32);

impl ProcessId {
    /// Sentinel value representing "no Win64 process".
    pub const INVALID: Self = Self(0);

    #[inline]
    pub(crate) const fn from_parts(slot: usize, generation: u32) -> Self {
        let raw = (generation << 8) | (((slot as u32) & PID_SLOT_MASK) << 2);
        Self(raw)
    }

    /// Reconstructs a `ProcessId` from a raw `u32`, rejecting malformed values.
    #[inline]
    pub const fn from_raw(raw: u32) -> Option<Self> {
        if raw == 0 || (raw & 0x3) != 0 || (raw >> 8) < MIN_PID_GENERATION {
            None
        } else {
            Some(Self(raw))
        }
    }

    /// Raw Win32 `DWORD` PID value.
    #[inline]
    pub const fn raw(self) -> u32 {
        self.0
    }

    /// O(1) slot index (`0..MAX_PROCESSES`) in `ProcessTable`.
    #[inline]
    pub const fn slot_index(self) -> usize {
        ((self.0 >> 2) & PID_SLOT_MASK) as usize
    }

    /// Generation tag encoded in this PID.
    #[inline]
    pub const fn generation(self) -> u32 {
        self.0 >> 8
    }
}

#[repr(align(64))]
struct CpuPidCell {
    pid: AtomicU32,
}

impl CpuPidCell {
    const fn new() -> Self {
        Self {
            pid: AtomicU32::new(0),
        }
    }
}

/// Lock-free, cache-line-padded per-CPU current-PID table.
///
/// Designed for `static CURRENT_PID: PerCpuCurrentPid = PerCpuCurrentPid::new();`
/// in the kernel so every syscall/fault handler resolves its current process in
/// O(1) without touching a global lock.
pub struct PerCpuCurrentPid {
    cells: [CpuPidCell; MAX_CPUS],
}

impl Default for PerCpuCurrentPid {
    fn default() -> Self {
        Self::new()
    }
}

impl PerCpuCurrentPid {
    pub const fn new() -> Self {
        Self {
            cells: [const { CpuPidCell::new() }; MAX_CPUS],
        }
    }

    #[inline]
    pub fn get(&self, cpu: usize) -> Option<ProcessId> {
        let cell = self.cells.get(cpu)?;
        ProcessId::from_raw(cell.pid.load(Ordering::Acquire))
    }

    #[inline]
    pub fn set(&self, cpu: usize, pid: Option<ProcessId>) {
        if let Some(cell) = self.cells.get(cpu) {
            let raw = pid.map_or(0, ProcessId::raw);
            cell.pid.store(raw, Ordering::Release);
        }
    }

    #[inline]
    pub fn swap(&self, cpu: usize, pid: Option<ProcessId>) -> Option<ProcessId> {
        let cell = self.cells.get(cpu)?;
        let raw = pid.map_or(0, ProcessId::raw);
        let prev = cell.pid.swap(raw, Ordering::AcqRel);
        ProcessId::from_raw(prev)
    }

    #[inline]
    pub fn clear(&self, cpu: usize) {
        self.set(cpu, None);
    }
}

// ---------------------------------------------------------------------------
// Error types
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcessError {
    ProcessTableFull,
    VaSpaceExhausted,
    InvalidPid,
    InvalidVaSlice,
    StillRunning,
    AlreadyExited,
    InvalidHandle,
    HandleTableFull,
    HandleProtected,
    HandleCollision,
    InvalidParameter,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PipeError {
    WouldBlock,
    BrokenPipe,
    Eof,
    InvalidPipe,
    InvalidName,
    InvalidCapacity,
    NotFound,
    NoInstances,
    NotConnected,
    LimitExceeded,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SectionError {
    InvalidName,
    InvalidSize,
    InvalidRange,
    InvalidSection,
    NotFound,
    LimitExceeded,
}

// ---------------------------------------------------------------------------
// Disjoint per-process VA slice allocator
// ---------------------------------------------------------------------------

/// Non-overlapping, 2 MiB-aligned VA slice assigned to a single Win64 process
/// inside the shared 64-bit CR3.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VaSlice {
    pub slot: u16,
    pub generation: u64,
    pub base: u64,
    pub size: u64,
    /// `true` when this slice was previously owned by an exited process and no
    /// full cross-CPU TLB shootdown barrier has been recorded since its release.
    pub needs_tlb_barrier: bool,
}

impl VaSlice {
    #[inline]
    pub const fn end(&self) -> u64 {
        self.base + self.size
    }

    #[inline]
    pub const fn contains(&self, addr: u64) -> bool {
        addr >= self.base && addr < self.base + self.size
    }

    #[inline]
    pub const fn contains_range(&self, addr: u64, len: u64) -> bool {
        if len == 0 {
            return self.contains(addr);
        }
        match addr.checked_add(len) {
            Some(end) => addr >= self.base && end <= self.base + self.size,
            None => false,
        }
    }

    #[inline]
    pub const fn is_huge_aligned(&self) -> bool {
        (self.base % VA_SLICE_ALIGN) == 0 && (self.size % VA_SLICE_ALIGN) == 0
    }
}

#[derive(Debug, Clone, Copy)]
struct VaSliceSlot {
    in_use: bool,
    ever_used: bool,
    generation: u64,
    released_at_tlb_epoch: u64,
}

impl VaSliceSlot {
    const fn new() -> Self {
        Self {
            in_use: false,
            ever_used: false,
            generation: 0,
            released_at_tlb_epoch: 0,
        }
    }
}

/// Fixed-capacity allocator partitioning the Win64 VA space into `MAX_PROCESSES`
/// disjoint, 2 MiB-aligned slices with reuse generation and TLB-barrier tracking.
pub struct VaSlicePool {
    base: u64,
    slice_size: u64,
    /// Monotonic epoch stamped on each `release()` and incremented by
    /// `begin_global_tlb_barrier()` so releases occurring mid-shootdown get a
    /// strictly newer epoch than the in-flight barrier.
    release_epoch: u64,
    /// Highest `release_epoch` covered by a completed global TLB shootdown.
    tlb_epoch: u64,
    in_use_count: usize,
    slots: [VaSliceSlot; MAX_PROCESSES],
}

impl Default for VaSlicePool {
    fn default() -> Self {
        Self::new()
    }
}

impl VaSlicePool {
    /// Creates a pool over the default AluminOS Win64 multi-process VA window
    /// (`[0x0000_0C00_0000_0000, 0x0000_1400_0000_0000)`, 64 x 128 GiB slices).
    pub const fn new() -> Self {
        Self {
            base: DEFAULT_VA_SLICE_BASE,
            slice_size: DEFAULT_VA_SLICE_SIZE,
            release_epoch: 1,
            tlb_epoch: 0,
            in_use_count: 0,
            slots: [VaSliceSlot::new(); MAX_PROCESSES],
        }
    }

    /// Creates a pool over a custom 2 MiB-aligned `[base, base + 64 * slice_size)` window.
    pub fn with_range(base: u64, slice_size: u64) -> Option<Self> {
        if slice_size == 0
            || (base % VA_SLICE_ALIGN) != 0
            || (slice_size % VA_SLICE_ALIGN) != 0
        {
            return None;
        }
        let total = slice_size.checked_mul(MAX_PROCESSES as u64)?;
        let _end = base.checked_add(total)?;
        Some(Self {
            base,
            slice_size,
            release_epoch: 1,
            tlb_epoch: 0,
            in_use_count: 0,
            slots: [VaSliceSlot::new(); MAX_PROCESSES],
        })
    }

    #[inline]
    pub const fn base(&self) -> u64 {
        self.base
    }

    #[inline]
    pub const fn slice_size(&self) -> u64 {
        self.slice_size
    }

    #[inline]
    pub const fn total_end(&self) -> u64 {
        self.base + self.slice_size * (MAX_PROCESSES as u64)
    }

    #[inline]
    pub const fn tlb_epoch(&self) -> u64 {
        self.tlb_epoch
    }

    #[inline]
    pub const fn in_use_count(&self) -> usize {
        self.in_use_count
    }

    #[inline]
    pub const fn available_count(&self) -> usize {
        MAX_PROCESSES - self.in_use_count
    }

    /// O(1) reverse lookup: returns the slice index containing `addr`, if any.
    #[inline]
    pub const fn slice_for_address(&self, addr: u64) -> Option<u16> {
        if addr < self.base || addr >= self.total_end() {
            return None;
        }
        Some(((addr - self.base) / self.slice_size) as u16)
    }

    /// Allocates a disjoint VA slice.
    ///
    /// Allocation preference order minimizes TLB shootdowns:
    /// 1. A never-used slice (`needs_tlb_barrier == false`).
    /// 2. A released slice already covered by a subsequent global TLB barrier
    ///    (`released_at_tlb_epoch < tlb_epoch`, `needs_tlb_barrier == false`).
    /// 3. Any remaining free slice (`needs_tlb_barrier == true`).
    pub fn allocate(&mut self) -> Option<VaSlice> {
        if self.in_use_count >= MAX_PROCESSES {
            return None;
        }
        let mut chosen_clean: Option<usize> = None;
        let mut chosen_dirty: Option<usize> = None;

        for (idx, slot) in self.slots.iter().enumerate() {
            if slot.in_use {
                continue;
            }
            if !slot.ever_used {
                chosen_clean = Some(idx);
                break;
            }
            if slot.released_at_tlb_epoch <= self.tlb_epoch {
                if chosen_clean.is_none() {
                    chosen_clean = Some(idx);
                }
            } else if chosen_dirty.is_none() {
                chosen_dirty = Some(idx);
            }
        }

        let idx = chosen_clean.or(chosen_dirty)?;
        let slot = &mut self.slots[idx];
        let needs_tlb_barrier = slot.ever_used && slot.released_at_tlb_epoch > self.tlb_epoch;
        slot.in_use = true;
        slot.ever_used = true;
        slot.generation = slot.generation.wrapping_add(1).max(1);
        self.in_use_count += 1;

        Some(VaSlice {
            slot: idx as u16,
            generation: slot.generation,
            base: self.base + (idx as u64) * self.slice_size,
            size: self.slice_size,
            needs_tlb_barrier,
        })
    }

    /// Releases a previously allocated `VaSlice` back to the pool.
    ///
    /// Rejects stale generations, double-frees, and out-of-range slices.
    pub fn release(&mut self, slice: VaSlice) -> Result<(), ProcessError> {
        let idx = usize::from(slice.slot);
        let slot = self.slots.get_mut(idx).ok_or(ProcessError::InvalidVaSlice)?;
        let expected_base = self.base + (idx as u64) * self.slice_size;
        if !slot.in_use
            || slot.generation != slice.generation
            || slice.base != expected_base
            || slice.size != self.slice_size
        {
            return Err(ProcessError::InvalidVaSlice);
        }
        slot.in_use = false;
        slot.released_at_tlb_epoch = self.release_epoch;
        self.in_use_count -= 1;
        Ok(())
    }

    /// Begins a global cross-CPU TLB shootdown (`target_mask == u64::MAX`) and
    /// returns a barrier token covering all slices released *before* this call.
    ///
    /// Any slice released while the shootdown is in flight receives a newer
    /// `release_epoch` and will still require a subsequent barrier.
    pub fn begin_global_tlb_barrier(&mut self) -> u64 {
        let covered = self.release_epoch;
        self.release_epoch = self.release_epoch.wrapping_add(1).max(1);
        covered
    }

    /// Marks the global shootdown started by `begin_global_tlb_barrier` complete.
    pub fn complete_global_tlb_barrier(&mut self, started_epoch: u64) -> u64 {
        if started_epoch > self.tlb_epoch {
            self.tlb_epoch = started_epoch;
        }
        self.tlb_epoch
    }

    /// Convenience helper when the caller already serialized the full cross-CPU
    /// shootdown under exclusive lock (no concurrent `release()` calls).
    pub fn record_global_tlb_barrier(&mut self) -> u64 {
        let token = self.begin_global_tlb_barrier();
        self.complete_global_tlb_barrier(token)
    }

    /// Clears `needs_tlb_barrier` on a slice after the caller executes the
    /// required cross-CPU shootdown before populating the new process's mappings.
    #[inline]
    pub fn acknowledge_slice_tlb_barrier(slice: &mut VaSlice) {
        slice.needs_tlb_barrier = false;
    }
}

// ---------------------------------------------------------------------------
// Kernel object identity, rights, flags, and per-process handle table
// ---------------------------------------------------------------------------

/// Globally unique kernel object identifier (domain-tagged in bits `56..64`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct KernelObjectId(pub u64);

impl KernelObjectId {
    #[inline]
    pub const fn from_raw(raw: u64) -> Self {
        Self(raw)
    }

    #[inline]
    pub const fn raw(self) -> u64 {
        self.0
    }

    #[inline]
    pub const fn for_process(pid: ProcessId) -> Self {
        Self((OBJ_DOMAIN_PROCESS << OBJ_DOMAIN_SHIFT) | (pid.raw() as u64))
    }

    #[inline]
    pub const fn for_thread(tid: u64) -> Self {
        Self((OBJ_DOMAIN_THREAD << OBJ_DOMAIN_SHIFT) | (tid & OBJ_SEQ_MASK))
    }

    #[inline]
    const fn for_pipe(seq: u64) -> Self {
        Self((OBJ_DOMAIN_PIPE << OBJ_DOMAIN_SHIFT) | (seq & OBJ_SEQ_MASK))
    }

    #[inline]
    const fn for_section(seq: u64) -> Self {
        Self((OBJ_DOMAIN_SECTION << OBJ_DOMAIN_SHIFT) | (seq & OBJ_SEQ_MASK))
    }
}

/// Discriminant for kernel objects referenced by a process handle table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ObjectKind {
    File,
    PipeRead,
    PipeWrite,
    Section,
    Event,
    Mutex,
    Semaphore,
    WaitableTimer,
    Process(ProcessId),
    Thread(u64),
}

/// Win32 `ACCESS_MASK` bitset stored per handle entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HandleRights(pub u32);

impl HandleRights {
    pub const NONE: Self = Self(0);
    pub const SYNCHRONIZE: Self = Self(0x0010_0000);
    pub const GENERIC_ALL: Self = Self(0x1000_0000);
    pub const GENERIC_EXECUTE: Self = Self(0x2000_0000);
    pub const GENERIC_WRITE: Self = Self(0x4000_0000);
    pub const GENERIC_READ: Self = Self(0x8000_0000);
    pub const PROCESS_ALL_ACCESS: Self = Self(0x001F_FFFF);
    pub const THREAD_ALL_ACCESS: Self = Self(0x001F_FFFF);
    pub const SECTION_ALL_ACCESS: Self = Self(0x000F_001F);
    pub const FILE_ALL_ACCESS: Self = Self(0x001F_01FF);

    #[inline]
    pub const fn raw(self) -> u32 {
        self.0
    }

    #[inline]
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    #[inline]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    #[inline]
    pub const fn intersection(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }
}

/// Per-handle Win32 flags (`HANDLE_FLAG_INHERIT`, `HANDLE_FLAG_PROTECT_FROM_CLOSE`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HandleFlags(pub u32);

impl HandleFlags {
    pub const NONE: Self = Self(0);
    pub const INHERIT: Self = Self(0x0000_0001);
    pub const PROTECT_FROM_CLOSE: Self = Self(0x0000_0002);
    const VALID_MASK: u32 = Self::INHERIT.0 | Self::PROTECT_FROM_CLOSE.0;

    #[inline]
    pub const fn raw(self) -> u32 {
        self.0
    }

    #[inline]
    pub const fn is_inheritable(self) -> bool {
        (self.0 & Self::INHERIT.0) != 0
    }

    #[inline]
    pub const fn is_protected_from_close(self) -> bool {
        (self.0 & Self::PROTECT_FROM_CLOSE.0) != 0
    }

    #[inline]
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    #[inline]
    pub const fn union(self, other: Self) -> Self {
        Self((self.0 | other.0) & Self::VALID_MASK)
    }

    #[inline]
    pub const fn without(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }
}

/// Single slot entry in a process's Win32 handle table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HandleEntry {
    pub object_id: KernelObjectId,
    pub kind: ObjectKind,
    pub rights: HandleRights,
    pub flags: HandleFlags,
}

/// Outcome of a `DuplicateHandle` operation, including the exact object
/// refcount delta (`+1` when a new reference was created, `0` when
/// `DUPLICATE_CLOSE_SOURCE` transferred the existing reference).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DuplicateHandleResult {
    pub handle: u64,
    pub object_id: KernelObjectId,
    pub kind: ObjectKind,
    pub rights: HandleRights,
    pub flags: HandleFlags,
    pub closed_source: bool,
    pub refcount_delta: i32,
}

/// Per-process Win32 handle table with O(1) allocation/lookup and exact-number
/// handle inheritance for `CreateProcess(..., bInheritHandles = TRUE)`.
pub struct ProcessHandleTable {
    entries: Vec<Option<HandleEntry>>,
    free_slots: Vec<usize>,
    live_count: usize,
}

impl Default for ProcessHandleTable {
    fn default() -> Self {
        Self::new()
    }
}

impl ProcessHandleTable {
    pub const fn new() -> Self {
        Self {
            entries: Vec::new(),
            free_slots: Vec::new(),
            live_count: 0,
        }
    }

    #[inline]
    pub const fn slot_to_handle(slot: usize) -> Option<u64> {
        let Some(scaled) = (slot as u64).checked_mul(HANDLE_STEP) else {
            return None;
        };
        scaled.checked_add(HANDLE_BASE)
    }

    #[inline]
    pub const fn handle_to_slot(handle: u64) -> Option<usize> {
        let Some(offset) = handle.checked_sub(HANDLE_BASE) else {
            return None;
        };
        if offset % HANDLE_STEP != 0 {
            return None;
        }
        let slot = offset / HANDLE_STEP;
        if slot > usize::MAX as u64 {
            return None;
        }
        Some(slot as usize)
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.live_count
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.live_count == 0
    }

    /// Allocates a handle in O(1) time.
    pub fn insert(
        &mut self,
        object_id: KernelObjectId,
        kind: ObjectKind,
        rights: HandleRights,
        flags: HandleFlags,
    ) -> Result<u64, ProcessError> {
        if self.live_count >= MAX_HANDLES_PER_PROCESS {
            return Err(ProcessError::HandleTableFull);
        }
        let entry = HandleEntry {
            object_id,
            kind,
            rights,
            flags: HandleFlags(flags.0 & HandleFlags::VALID_MASK),
        };
        let slot = if let Some(reused) = self.free_slots.pop() {
            self.entries[reused] = Some(entry);
            reused
        } else {
            let next = self.entries.len();
            if next >= MAX_HANDLES_PER_PROCESS {
                return Err(ProcessError::HandleTableFull);
            }
            self.entries.push(Some(entry));
            next
        };
        self.live_count += 1;
        Self::slot_to_handle(slot).ok_or(ProcessError::HandleTableFull)
    }

    /// O(1) handle lookup.
    #[inline]
    pub fn get(&self, handle: u64) -> Option<&HandleEntry> {
        let slot = Self::handle_to_slot(handle)?;
        self.entries.get(slot)?.as_ref()
    }

    /// O(1) mutable handle lookup.
    #[inline]
    pub fn get_mut(&mut self, handle: u64) -> Option<&mut HandleEntry> {
        let slot = Self::handle_to_slot(handle)?;
        self.entries.get_mut(slot)?.as_mut()
    }

    /// Implements `GetHandleInformation`.
    #[inline]
    pub fn get_flags(&self, handle: u64) -> Option<HandleFlags> {
        self.get(handle).map(|e| e.flags)
    }

    /// Implements `SetHandleInformation(handle, mask, flags)`.
    pub fn set_flags(
        &mut self,
        handle: u64,
        mask: HandleFlags,
        flags: HandleFlags,
    ) -> Result<(), ProcessError> {
        let entry = self.get_mut(handle).ok_or(ProcessError::InvalidHandle)?;
        let m = mask.0 & HandleFlags::VALID_MASK;
        let f = flags.0 & HandleFlags::VALID_MASK;
        entry.flags = HandleFlags((entry.flags.0 & !m) | (f & m));
        Ok(())
    }

    /// Implements `CloseHandle`, enforcing `HANDLE_FLAG_PROTECT_FROM_CLOSE`.
    pub fn close(&mut self, handle: u64) -> Result<HandleEntry, ProcessError> {
        if is_pseudo_handle(handle) {
            return Err(ProcessError::InvalidHandle);
        }
        let slot = Self::handle_to_slot(handle).ok_or(ProcessError::InvalidHandle)?;
        let cell = self.entries.get_mut(slot).ok_or(ProcessError::InvalidHandle)?;
        let Some(existing) = cell.as_ref() else {
            return Err(ProcessError::InvalidHandle);
        };
        if existing.flags.is_protected_from_close() {
            return Err(ProcessError::HandleProtected);
        }
        let removed = cell.take().ok_or(ProcessError::InvalidHandle)?;
        self.free_slots.push(slot);
        self.live_count -= 1;
        Ok(removed)
    }

    /// Force-closes all handles during process teardown (ignoring `PROTECT_FROM_CLOSE`),
    /// returning every `(KernelObjectId, ObjectKind)` whose refcount must be decremented.
    pub fn close_all_force(&mut self) -> Vec<(KernelObjectId, ObjectKind)> {
        let mut closed = Vec::with_capacity(self.live_count);
        for entry in self.entries.drain(..).flatten() {
            closed.push((entry.object_id, entry.kind));
        }
        self.free_slots.clear();
        self.live_count = 0;
        closed
    }

    /// Copies all `INHERIT`-flagged handles into `child`, preserving their exact
    /// numeric handle values (as required by Windows `CreateProcess` with
    /// `bInheritHandles == TRUE`).
    ///
    /// Returns the list of `(KernelObjectId, ObjectKind)` whose refcounts must
    /// be incremented by the caller. Atomic on collision: `child` is unmodified
    /// if any inherited handle number already exists in `child`.
    pub fn inherit_into(
        &self,
        child: &mut ProcessHandleTable,
    ) -> Result<Vec<(KernelObjectId, ObjectKind)>, ProcessError> {
        let mut to_copy: Vec<(usize, HandleEntry)> = Vec::new();
        let mut max_slot = 0usize;
        for (slot, maybe) in self.entries.iter().enumerate() {
            if let Some(entry) = maybe {
                if entry.flags.is_inheritable() {
                    if child.entries.get(slot).is_some_and(Option::is_some) {
                        return Err(ProcessError::HandleCollision);
                    }
                    max_slot = max_slot.max(slot);
                    to_copy.push((slot, *entry));
                }
            }
        }
        if to_copy.is_empty() {
            return Ok(Vec::new());
        }
        if child.live_count + to_copy.len() > MAX_HANDLES_PER_PROCESS
            || max_slot >= MAX_HANDLES_PER_PROCESS
        {
            return Err(ProcessError::HandleTableFull);
        }

        let needed_len = max_slot + 1;
        if child.entries.len() < needed_len {
            let old_len = child.entries.len();
            child.entries.resize(needed_len, None);
            for gap in old_len..needed_len {
                child.free_slots.push(gap);
            }
        }

        let mut inherited_objects = Vec::with_capacity(to_copy.len());
        for (slot, entry) in to_copy {
            child.entries[slot] = Some(entry);
            child.live_count += 1;
            inherited_objects.push((entry.object_id, entry.kind));
        }
        // Remove newly occupied slots from `child.free_slots`.
        child
            .free_slots
            .retain(|&slot| child.entries.get(slot).is_some_and(Option::is_none));

        Ok(inherited_objects)
    }

    /// Iterates over all `(handle_value, &HandleEntry)` pairs currently open.
    pub fn iter(&self) -> impl Iterator<Item = (u64, &HandleEntry)> {
        self.entries.iter().enumerate().filter_map(|(slot, entry)| {
            let entry = entry.as_ref()?;
            let handle = Self::slot_to_handle(slot)?;
            Some((handle, entry))
        })
    }

    /// Duplicates a handle from `src` (owned by `src_pid`) into `dst` (for a
    /// distinct destination table). Use `duplicate_local` when `src` and `dst`
    /// are the same process, or call `ProcessTable::duplicate_handle` which
    /// dispatches both cases automatically.
    #[allow(clippy::too_many_arguments)]
    pub fn duplicate_between(
        src: &mut ProcessHandleTable,
        src_pid: ProcessId,
        src_handle: u64,
        dst: &mut ProcessHandleTable,
        desired_access: HandleRights,
        inherit: bool,
        options: u32,
        current_tid: Option<u64>,
    ) -> Result<DuplicateHandleResult, ProcessError> {
        let close_source = (options & DUPLICATE_CLOSE_SOURCE) != 0;
        let same_access = (options & DUPLICATE_SAME_ACCESS) != 0;

        let (src_entry, is_pseudo) =
            resolve_source_entry(src, src_pid, src_handle, current_tid)?;

        if close_source && !is_pseudo && src_entry.flags.is_protected_from_close() {
            return Err(ProcessError::HandleProtected);
        }

        let new_rights = if same_access {
            src_entry.rights
        } else {
            desired_access
        };
        let new_flags = if inherit {
            HandleFlags::INHERIT
        } else {
            HandleFlags::NONE
        };

        let new_handle = dst.insert(src_entry.object_id, src_entry.kind, new_rights, new_flags)?;

        let closed_source = if close_source && !is_pseudo {
            let _ = src.close(src_handle)?;
            true
        } else {
            false
        };

        Ok(DuplicateHandleResult {
            handle: new_handle,
            object_id: src_entry.object_id,
            kind: src_entry.kind,
            rights: new_rights,
            flags: new_flags,
            closed_source,
            refcount_delta: if closed_source { 0 } else { 1 },
        })
    }

    /// Duplicates a handle within the same process handle table.
    pub fn duplicate_local(
        &mut self,
        owner_pid: ProcessId,
        src_handle: u64,
        desired_access: HandleRights,
        inherit: bool,
        options: u32,
        current_tid: Option<u64>,
    ) -> Result<DuplicateHandleResult, ProcessError> {
        let close_source = (options & DUPLICATE_CLOSE_SOURCE) != 0;
        let same_access = (options & DUPLICATE_SAME_ACCESS) != 0;

        let (src_entry, is_pseudo) =
            resolve_source_entry(self, owner_pid, src_handle, current_tid)?;

        if close_source && !is_pseudo && src_entry.flags.is_protected_from_close() {
            return Err(ProcessError::HandleProtected);
        }

        let new_rights = if same_access {
            src_entry.rights
        } else {
            desired_access
        };
        let new_flags = if inherit {
            HandleFlags::INHERIT
        } else {
            HandleFlags::NONE
        };

        let new_handle = self.insert(src_entry.object_id, src_entry.kind, new_rights, new_flags)?;

        let closed_source = if close_source && !is_pseudo {
            let _ = self.close(src_handle)?;
            true
        } else {
            false
        };

        Ok(DuplicateHandleResult {
            handle: new_handle,
            object_id: src_entry.object_id,
            kind: src_entry.kind,
            rights: new_rights,
            flags: new_flags,
            closed_source,
            refcount_delta: if closed_source { 0 } else { 1 },
        })
    }
}

fn resolve_source_entry(
    table: &ProcessHandleTable,
    owner_pid: ProcessId,
    src_handle: u64,
    current_tid: Option<u64>,
) -> Result<(HandleEntry, bool), ProcessError> {
    if is_current_process_handle(src_handle) {
        return Ok((
            HandleEntry {
                object_id: KernelObjectId::for_process(owner_pid),
                kind: ObjectKind::Process(owner_pid),
                rights: HandleRights::PROCESS_ALL_ACCESS,
                flags: HandleFlags::NONE,
            },
            true,
        ));
    }
    if is_current_thread_handle(src_handle) {
        let tid = current_tid.ok_or(ProcessError::InvalidHandle)?;
        return Ok((
            HandleEntry {
                object_id: KernelObjectId::for_thread(tid),
                kind: ObjectKind::Thread(tid),
                rights: HandleRights::THREAD_ALL_ACCESS,
                flags: HandleFlags::NONE,
            },
            true,
        ));
    }
    let entry = *table.get(src_handle).ok_or(ProcessError::InvalidHandle)?;
    Ok((entry, false))
}

// ---------------------------------------------------------------------------
// Process records & fixed-slot ProcessTable
// ---------------------------------------------------------------------------

/// Standard stream handles attached to a Win64 process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StdHandles {
    pub stdin: u64,
    pub stdout: u64,
    pub stderr: u64,
}

impl Default for StdHandles {
    fn default() -> Self {
        Self {
            stdin: INVALID_HANDLE_VALUE,
            stdout: INVALID_HANDLE_VALUE,
            stderr: INVALID_HANDLE_VALUE,
        }
    }
}

impl StdHandles {
    #[inline]
    pub const fn new(stdin: u64, stdout: u64, stderr: u64) -> Self {
        Self {
            stdin,
            stdout,
            stderr,
        }
    }

    #[inline]
    pub const fn get(&self, kind: u32) -> Option<u64> {
        match kind {
            STD_INPUT_HANDLE => Some(self.stdin),
            STD_OUTPUT_HANDLE => Some(self.stdout),
            STD_ERROR_HANDLE => Some(self.stderr),
            _ => None,
        }
    }

    #[inline]
    pub fn set(&mut self, kind: u32, handle: u64) -> bool {
        match kind {
            STD_INPUT_HANDLE => {
                self.stdin = handle;
                true
            }
            STD_OUTPUT_HANDLE => {
                self.stdout = handle;
                true
            }
            STD_ERROR_HANDLE => {
                self.stderr = handle;
                true
            }
            _ => false,
        }
    }
}

/// Lifecycle state of a Win64 process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcessState {
    Running,
    Exited(u32),
}

/// Per-process state record inside AluminOS's shared-CR3 SASOS runtime.
pub struct ProcessRecord {
    pub pid: ProcessId,
    pub parent_pid: Option<ProcessId>,
    pub state: ProcessState,
    pub va_slice: VaSlice,
    /// Bitmask of CPUs currently executing at least one thread of THIS process.
    pub cpu_mask: AtomicU64,
    cpu_thread_counts: [AtomicU32; MAX_CPUS],
    /// Sticky bitmask of CPUs that have executed this process since the last
    /// full TLB invalidation (for sound `Shootdown::flush_masked` calls).
    tlb_resident_mask: AtomicU64,
    pub image_path: String,
    pub command_line: String,
    pub cwd: String,
    pub environment: Vec<(String, String)>,
    pub std_handles: StdHandles,
    /// Monotonically bumped on process exit for `WaitForSingleObject` wakeups.
    pub exit_generation: AtomicU64,
    pub handles: ProcessHandleTable,
}

impl ProcessRecord {
    fn new(pid: ProcessId, va_slice: VaSlice, spec: SpawnSpec) -> Self {
        Self {
            pid,
            parent_pid: spec.parent_pid,
            state: ProcessState::Running,
            va_slice,
            cpu_mask: AtomicU64::new(0),
            cpu_thread_counts: [const { AtomicU32::new(0) }; MAX_CPUS],
            tlb_resident_mask: AtomicU64::new(0),
            image_path: spec.image_path,
            command_line: spec.command_line,
            cwd: spec.cwd,
            environment: spec.environment,
            std_handles: spec.std_handles,
            exit_generation: AtomicU64::new(0),
            handles: ProcessHandleTable::new(),
        }
    }

    #[inline]
    pub const fn is_running(&self) -> bool {
        matches!(self.state, ProcessState::Running)
    }

    /// Implements `GetExitCodeProcess`: returns `STILL_ACTIVE` (259) while
    /// running, or the exit status once exited.
    #[inline]
    pub const fn exit_code(&self) -> u32 {
        match self.state {
            ProcessState::Running => STILL_ACTIVE,
            ProcessState::Exited(code) => code,
        }
    }

    #[inline]
    pub fn exit_generation_snapshot(&self) -> u64 {
        self.exit_generation.load(Ordering::Acquire)
    }

    /// Transitions `Running -> Exited(code)` and bumps `exit_generation`.
    pub fn mark_exited(&mut self, code: u32) -> Result<u64, ProcessError> {
        if !self.is_running() {
            return Err(ProcessError::AlreadyExited);
        }
        self.state = ProcessState::Exited(code);
        let next = self.exit_generation.fetch_add(1, Ordering::AcqRel) + 1;
        Ok(next)
    }

    /// Records a thread of THIS process entering `cpu`.
    ///
    /// Returns `true` if `cpu` newly joined `cpu_mask`, signalling that the
    /// kernel must flush the local TLB after this `SeqCst` publication before
    /// executing guest instructions (Dekker pair with `Shootdown::flush_masked`).
    pub fn enter_cpu(&self, cpu: usize) -> bool {
        if cpu >= MAX_CPUS {
            return false;
        }
        let bit = 1u64 << cpu;
        self.cpu_thread_counts[cpu].fetch_add(1, Ordering::SeqCst);
        let prev = self.cpu_mask.fetch_or(bit, Ordering::SeqCst);
        self.tlb_resident_mask.fetch_or(bit, Ordering::SeqCst);
        (prev & bit) == 0
    }

    /// Records a thread of THIS process leaving `cpu`.
    ///
    /// Clears bit `cpu` from `cpu_mask` only when the last active thread of
    /// this process leaves `cpu`. Returns `true` when bit `cpu` transitioned
    /// from `1 -> 0`.
    pub fn leave_cpu(&self, cpu: usize) -> bool {
        if cpu >= MAX_CPUS {
            return false;
        }
        let counter = &self.cpu_thread_counts[cpu];
        let prev_count = loop {
            let cur = counter.load(Ordering::Acquire);
            if cur == 0 {
                return false;
            }
            if counter
                .compare_exchange_weak(cur, cur - 1, Ordering::SeqCst, Ordering::Relaxed)
                .is_ok()
            {
                break cur;
            }
        };
        if prev_count != 1 {
            return false;
        }
        let bit = 1u64 << cpu;
        self.cpu_mask.fetch_and(!bit, Ordering::SeqCst);
        // Dekker re-check against a concurrent `enter_cpu(cpu)`.
        if counter.load(Ordering::SeqCst) > 0 {
            self.cpu_mask.fetch_or(bit, Ordering::SeqCst);
            return false;
        }
        true
    }

    /// Returns the number of active threads of this process currently on `cpu`.
    #[inline]
    pub fn active_threads_on_cpu(&self, cpu: usize) -> u32 {
        self.cpu_thread_counts
            .get(cpu)
            .map_or(0, |c| c.load(Ordering::Acquire))
    }

    /// Exact mask of CPUs currently running threads of this process.
    #[inline]
    pub fn active_cpu_mask(&self) -> u64 {
        self.cpu_mask.load(Ordering::SeqCst)
    }

    /// Mask of CPUs currently running this process or known to have executed it
    /// since the last TLB flush.
    ///
    /// Note on shared-CR3 speculation: when multiple processes share a single
    /// hardware page table (CR3), hardware prefetchers or speculative execution
    /// on another CPU could theoretically walk a live mapping in this process's
    /// VA slice unless prevented by hardware/OS bounds; callers reclaiming
    /// physical frames in a shared CR3 should use a global shootdown barrier on
    /// slice/frame reuse unless per-slice isolation is enforced.
    #[inline]
    pub fn shootdown_mask(&self) -> u64 {
        self.cpu_mask.load(Ordering::SeqCst) | self.tlb_resident_mask.load(Ordering::SeqCst)
    }

    /// Records that `cpu` performed a local TLB flush while no thread of this
    /// process is active on `cpu`, allowing `cpu` to be dropped from
    /// `shootdown_mask()`.
    pub fn note_cpu_tlb_flushed(&self, cpu: usize) {
        if cpu >= MAX_CPUS {
            return;
        }
        if self.cpu_thread_counts[cpu].load(Ordering::SeqCst) == 0 {
            let bit = 1u64 << cpu;
            self.tlb_resident_mask.fetch_and(!bit, Ordering::SeqCst);
            if self.cpu_thread_counts[cpu].load(Ordering::SeqCst) > 0 {
                self.tlb_resident_mask.fetch_or(bit, Ordering::SeqCst);
            }
        }
    }

    /// Clears bits in `tlb_resident_mask` that were flushed by `flushed_mask`
    /// and are not currently active in `cpu_mask`, without clobbering any CPU
    /// that concurrently entered this process during the shootdown.
    pub fn reset_tlb_resident_to_active(&self, flushed_mask: u64) {
        loop {
            let cur = self.tlb_resident_mask.load(Ordering::SeqCst);
            let active = self.cpu_mask.load(Ordering::SeqCst);
            let next = (cur & !flushed_mask) | active;
            if self
                .tlb_resident_mask
                .compare_exchange_weak(cur, next, Ordering::SeqCst, Ordering::SeqCst)
                .is_ok()
            {
                break;
            }
        }
        // Dekker re-check so any CPU that entered right before the CAS stays set.
        let active_after = self.cpu_mask.load(Ordering::SeqCst);
        self.tlb_resident_mask.fetch_or(active_after, Ordering::SeqCst);
    }

    /// ASCII case-insensitive environment variable lookup (Windows semantics).
    pub fn env_get(&self, key: &str) -> Option<&str> {
        self.environment
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| v.as_str())
    }

    /// ASCII case-insensitive environment variable insert/update.
    pub fn env_set(&mut self, key: impl Into<String>, value: impl Into<String>) {
        let key = key.into();
        let value = value.into();
        if let Some((_, v)) = self
            .environment
            .iter_mut()
            .find(|(k, _)| k.eq_ignore_ascii_case(&key))
        {
            *v = value;
        } else {
            self.environment.push((key, value));
        }
    }

    /// ASCII case-insensitive environment variable removal.
    pub fn env_remove(&mut self, key: &str) -> bool {
        if let Some(pos) = self
            .environment
            .iter()
            .position(|(k, _)| k.eq_ignore_ascii_case(key))
        {
            self.environment.swap_remove(pos);
            true
        } else {
            false
        }
    }
}

/// Parameters for spawning a new Win64 process in `ProcessTable`.
#[derive(Debug, Clone)]
pub struct SpawnSpec {
    pub parent_pid: Option<ProcessId>,
    pub image_path: String,
    pub command_line: String,
    pub cwd: String,
    pub environment: Vec<(String, String)>,
    pub std_handles: StdHandles,
    pub inherit_handles: bool,
}

impl SpawnSpec {
    pub fn new(image_path: impl Into<String>, command_line: impl Into<String>) -> Self {
        Self {
            parent_pid: None,
            image_path: image_path.into(),
            command_line: command_line.into(),
            cwd: String::new(),
            environment: Vec::new(),
            std_handles: StdHandles::default(),
            inherit_handles: false,
        }
    }
}

/// Metadata returned when a new Win64 process is spawned.
#[derive(Debug, Clone)]
pub struct SpawnOutcome {
    pub pid: ProcessId,
    pub va_slice: VaSlice,
    /// List of inherited `(KernelObjectId, ObjectKind)` whose kernel refcounts
    /// must be incremented by the caller.
    pub inherited_objects: Vec<(KernelObjectId, ObjectKind)>,
}

/// Metadata returned when a Win64 process exits (before `reap()`).
///
/// Closing handles at exit time matches Windows semantics so pipe write ends
/// deliver EOF immediately to a parent waiting on stdout before reaping.
#[derive(Debug, Clone)]
pub struct ProcessExitOutcome {
    pub exit_generation: u64,
    /// Open handles closed at process exit whose kernel refcounts must be decremented.
    pub closed_objects: Vec<(KernelObjectId, ObjectKind)>,
}

/// Metadata returned when an exited Win64 process is reaped from `ProcessTable`.
#[derive(Debug, Clone)]
pub struct ReapedProcess {
    pub pid: ProcessId,
    pub exit_code: u32,
    pub va_slice: VaSlice,
    /// Any remaining handles closed during teardown (normally empty after `exit()`).
    pub closed_objects: Vec<(KernelObjectId, ObjectKind)>,
}

/// One fixed slot in `ProcessTable`.
pub struct ProcessSlot {
    generation: u32,
    record: Option<Box<ProcessRecord>>,
}

impl ProcessSlot {
    const fn new() -> Self {
        Self {
            generation: MIN_PID_GENERATION - 1,
            record: None,
        }
    }

    fn next_generation(&mut self) -> u32 {
        let next = if self.generation >= MAX_PID_GENERATION {
            MIN_PID_GENERATION
        } else {
            self.generation + 1
        };
        self.generation = next;
        next
    }
}

/// Fixed-slot O(1) process table owning `MAX_PROCESSES` slots and a `VaSlicePool`.
pub struct ProcessTable {
    slots: [ProcessSlot; MAX_PROCESSES],
    va_pool: VaSlicePool,
    live_count: usize,
    next_scan: usize,
}

impl Default for ProcessTable {
    fn default() -> Self {
        Self::new()
    }
}

impl ProcessTable {
    pub const fn new() -> Self {
        Self::with_va_pool(VaSlicePool::new())
    }

    pub const fn with_va_pool(va_pool: VaSlicePool) -> Self {
        Self {
            slots: [const { ProcessSlot::new() }; MAX_PROCESSES],
            va_pool,
            live_count: 0,
            next_scan: 0,
        }
    }

    #[inline]
    pub const fn live_count(&self) -> usize {
        self.live_count
    }

    pub fn running_count(&self) -> usize {
        self.slots
            .iter()
            .filter_map(|s| s.record.as_deref())
            .filter(|r| r.is_running())
            .count()
    }

    #[inline]
    pub const fn va_pool(&self) -> &VaSlicePool {
        &self.va_pool
    }

    #[inline]
    pub fn va_pool_mut(&mut self) -> &mut VaSlicePool {
        &mut self.va_pool
    }

    /// Spawns a new Win64 process in an O(1)-indexed slot with a disjoint VA slice.
    ///
    /// If `spec.inherit_handles` is `true` and `spec.parent_pid` is `Some(parent)`,
    /// copies all `INHERIT`-flagged handles from `parent` preserving their exact
    /// handle numbers.
    pub fn spawn(&mut self, spec: SpawnSpec) -> Result<SpawnOutcome, ProcessError> {
        if self.live_count >= MAX_PROCESSES {
            return Err(ProcessError::ProcessTableFull);
        }

        // Validate parent before allocating any resources.
        if let Some(parent_pid) = spec.parent_pid {
            if self.get(parent_pid).is_none() {
                return Err(ProcessError::InvalidPid);
            }
        }

        let mut free_idx = None;
        for offset in 0..MAX_PROCESSES {
            let idx = (self.next_scan + offset) % MAX_PROCESSES;
            if self.slots[idx].record.is_none() {
                free_idx = Some(idx);
                break;
            }
        }
        let idx = free_idx.ok_or(ProcessError::ProcessTableFull)?;

        let va_slice = self
            .va_pool
            .allocate()
            .ok_or(ProcessError::VaSpaceExhausted)?;

        let inherit_handles = spec.inherit_handles;
        let parent_pid = spec.parent_pid;
        let generation = self.slots[idx].next_generation();
        let pid = ProcessId::from_parts(idx, generation);
        let mut record = Box::new(ProcessRecord::new(pid, va_slice, spec));

        let inherited_objects = if inherit_handles {
            if let Some(ppid) = parent_pid {
                let Some(parent) = self.get(ppid) else {
                    let _ = self.va_pool.release(va_slice);
                    return Err(ProcessError::InvalidPid);
                };
                match parent.handles.inherit_into(&mut record.handles) {
                    Ok(objs) => objs,
                    Err(err) => {
                        let _ = self.va_pool.release(va_slice);
                        return Err(err);
                    }
                }
            } else {
                Vec::new()
            }
        } else {
            Vec::new()
        };

        self.slots[idx].record = Some(record);
        self.live_count += 1;
        self.next_scan = (idx + 1) % MAX_PROCESSES;

        Ok(SpawnOutcome {
            pid,
            va_slice,
            inherited_objects,
        })
    }

    /// O(1) lookup by generation-tagged `ProcessId`.
    #[inline]
    pub fn get(&self, pid: ProcessId) -> Option<&ProcessRecord> {
        if ProcessId::from_raw(pid.raw()).is_none() {
            return None;
        }
        let slot = self.slots.get(pid.slot_index())?;
        if slot.generation != pid.generation() {
            return None;
        }
        slot.record.as_deref()
    }

    /// O(1) mutable lookup by generation-tagged `ProcessId`.
    #[inline]
    pub fn get_mut(&mut self, pid: ProcessId) -> Option<&mut ProcessRecord> {
        if ProcessId::from_raw(pid.raw()).is_none() {
            return None;
        }
        let slot = self.slots.get_mut(pid.slot_index())?;
        if slot.generation != pid.generation() {
            return None;
        }
        slot.record.as_deref_mut()
    }

    /// Marks `pid` as exited with `exit_code`, bumps `exit_generation`, and
    /// immediately closes all open handles owned by the process so pipes and
    /// IPC peers observe EOF without waiting for `reap(pid)`.
    /// The record remains queryable by `get_exit_code` until `reap(pid)`.
    pub fn exit(&mut self, pid: ProcessId, exit_code: u32) -> Result<ProcessExitOutcome, ProcessError> {
        let proc_rec = self.get_mut(pid).ok_or(ProcessError::InvalidPid)?;
        let exit_generation = proc_rec.mark_exited(exit_code)?;
        let closed_objects = proc_rec.handles.close_all_force();
        Ok(ProcessExitOutcome {
            exit_generation,
            closed_objects,
        })
    }

    /// Implements `GetExitCodeProcess` (`STILL_ACTIVE` while running).
    pub fn get_exit_code(&self, pid: ProcessId) -> Result<u32, ProcessError> {
        let proc_rec = self.get(pid).ok_or(ProcessError::InvalidPid)?;
        Ok(proc_rec.exit_code())
    }

    /// Reaps an exited process, releasing its slot, `VaSlice`, and open handles.
    pub fn reap(&mut self, pid: ProcessId) -> Result<ReapedProcess, ProcessError> {
        if ProcessId::from_raw(pid.raw()).is_none() {
            return Err(ProcessError::InvalidPid);
        }
        let idx = pid.slot_index();
        let slot = self.slots.get_mut(idx).ok_or(ProcessError::InvalidPid)?;
        if slot.generation != pid.generation() {
            return Err(ProcessError::InvalidPid);
        }
        let Some(rec_ref) = slot.record.as_deref() else {
            return Err(ProcessError::InvalidPid);
        };
        let ProcessState::Exited(exit_code) = rec_ref.state else {
            return Err(ProcessError::StillRunning);
        };
        let mut record = slot.record.take().ok_or(ProcessError::InvalidPid)?;
        self.live_count -= 1;

        let va_slice = record.va_slice;
        let _ = self.va_pool.release(va_slice);
        let closed_objects = record.handles.close_all_force();

        Ok(ReapedProcess {
            pid,
            exit_code,
            va_slice,
            closed_objects,
        })
    }

    /// Implements cross-process and intra-process Win32 `DuplicateHandle`.
    ///
    /// Supports `CURRENT_PROCESS_HANDLE`, `DUPLICATE_SAME_ACCESS`,
    /// `DUPLICATE_CLOSE_SOURCE`, and enforces `PROTECT_FROM_CLOSE`.
    pub fn duplicate_handle(
        &mut self,
        src_pid: ProcessId,
        src_handle: u64,
        dst_pid: ProcessId,
        desired_access: HandleRights,
        inherit: bool,
        options: u32,
    ) -> Result<DuplicateHandleResult, ProcessError> {
        self.duplicate_handle_for_thread(
            src_pid,
            src_handle,
            dst_pid,
            desired_access,
            inherit,
            options,
            None,
        )
    }

    /// Variant of `duplicate_handle` supplying the caller's thread ID so
    /// `CURRENT_THREAD_HANDLE` (`GetCurrentThread()`) can also be duplicated.
    #[allow(clippy::too_many_arguments)]
    pub fn duplicate_handle_for_thread(
        &mut self,
        src_pid: ProcessId,
        src_handle: u64,
        dst_pid: ProcessId,
        desired_access: HandleRights,
        inherit: bool,
        options: u32,
        current_tid: Option<u64>,
    ) -> Result<DuplicateHandleResult, ProcessError> {
        if src_pid == dst_pid {
            let proc_rec = self.get_mut(src_pid).ok_or(ProcessError::InvalidPid)?;
            return proc_rec.handles.duplicate_local(
                src_pid,
                src_handle,
                desired_access,
                inherit,
                options,
                current_tid,
            );
        }

        // Validate both endpoints exist before mutating either table.
        let close_source = (options & DUPLICATE_CLOSE_SOURCE) != 0;
        let same_access = (options & DUPLICATE_SAME_ACCESS) != 0;

        let (src_entry, is_pseudo) = {
            let src_proc = self.get(src_pid).ok_or(ProcessError::InvalidPid)?;
            resolve_source_entry(&src_proc.handles, src_pid, src_handle, current_tid)?
        };
        if self.get(dst_pid).is_none() {
            return Err(ProcessError::InvalidPid);
        }

        if close_source && !is_pseudo && src_entry.flags.is_protected_from_close() {
            return Err(ProcessError::HandleProtected);
        }

        let new_rights = if same_access {
            src_entry.rights
        } else {
            desired_access
        };
        let new_flags = if inherit {
            HandleFlags::INHERIT
        } else {
            HandleFlags::NONE
        };

        let new_handle = {
            let dst_proc = self.get_mut(dst_pid).ok_or(ProcessError::InvalidPid)?;
            dst_proc
                .handles
                .insert(src_entry.object_id, src_entry.kind, new_rights, new_flags)?
        };

        let closed_source = if close_source && !is_pseudo {
            let src_proc = self.get_mut(src_pid).ok_or(ProcessError::InvalidPid)?;
            let _ = src_proc.handles.close(src_handle)?;
            true
        } else {
            false
        };

        Ok(DuplicateHandleResult {
            handle: new_handle,
            object_id: src_entry.object_id,
            kind: src_entry.kind,
            rights: new_rights,
            flags: new_flags,
            closed_source,
            refcount_delta: if closed_source { 0 } else { 1 },
        })
    }

    /// Iterates over all live (running or exited-unreaped) processes.
    pub fn iter(&self) -> impl Iterator<Item = &ProcessRecord> {
        self.slots.iter().filter_map(|s| s.record.as_deref())
    }

    /// Returns all currently live `ProcessId`s.
    pub fn pids(&self) -> Vec<ProcessId> {
        self.iter().map(|r| r.pid).collect()
    }
}

// ---------------------------------------------------------------------------
// Zero-copy SASOS IPC: Anonymous & Named Pipes
// ---------------------------------------------------------------------------

/// Ring-buffer pipe channel with reader/writer reference counts.
pub struct PipeChannel {
    buf: Vec<u8>,
    head: usize,
    len: usize,
    pub readers: u32,
    pub writers: u32,
    read_generation: u64,
    write_generation: u64,
}

impl PipeChannel {
    /// Creates a new pipe ring buffer with `capacity` bytes and `readers = 1, writers = 1`.
    pub fn new(capacity: usize) -> Result<Self, PipeError> {
        Self::with_counts(capacity, 1, 1)
    }

    /// Creates a pipe ring buffer with explicit initial `readers` and `writers` counts.
    pub fn with_counts(capacity: usize, readers: u32, writers: u32) -> Result<Self, PipeError> {
        if capacity == 0 || capacity > MAX_PIPE_CAPACITY {
            return Err(PipeError::InvalidCapacity);
        }
        Ok(Self {
            buf: vec![0u8; capacity],
            head: 0,
            len: 0,
            readers,
            writers,
            read_generation: 0,
            write_generation: 0,
        })
    }

    #[inline]
    pub fn capacity(&self) -> usize {
        self.buf.len()
    }

    #[inline]
    pub fn available(&self) -> usize {
        self.len
    }

    #[inline]
    pub fn free_space(&self) -> usize {
        self.buf.len() - self.len
    }

    #[inline]
    pub fn read_generation(&self) -> u64 {
        self.read_generation
    }

    #[inline]
    pub fn write_generation(&self) -> u64 {
        self.write_generation
    }

    #[inline]
    pub fn is_orphaned(&self) -> bool {
        self.readers == 0 && self.writers == 0
    }

    /// Reads up to `dst.len()` bytes from the ring buffer.
    ///
    /// Returns:
    /// - `Ok(n)` with bytes copied into `dst[..n]`
    /// - `Err(PipeError::Eof)` when empty and `writers == 0`
    /// - `Err(PipeError::WouldBlock)` when empty and `writers > 0`
    pub fn read(&mut self, dst: &mut [u8]) -> Result<usize, PipeError> {
        if dst.is_empty() {
            return if self.len == 0 && self.writers == 0 {
                Err(PipeError::Eof)
            } else {
                Ok(0)
            };
        }
        if self.len == 0 {
            return if self.writers == 0 {
                Err(PipeError::Eof)
            } else {
                Err(PipeError::WouldBlock)
            };
        }
        let n = self.len.min(dst.len());
        let cap = self.buf.len();
        let first = n.min(cap - self.head);
        dst[..first].copy_from_slice(&self.buf[self.head..self.head + first]);
        if n > first {
            dst[first..n].copy_from_slice(&self.buf[..n - first]);
        }
        self.head = (self.head + n) % cap;
        self.len -= n;
        self.read_generation = self.read_generation.wrapping_add(1);
        Ok(n)
    }

    /// Copies up to `dst.len()` buffered bytes without advancing the read cursor.
    ///
    /// Returns `Ok(n)` when data is buffered, `Err(PipeError::Eof)` when empty
    /// with no writers, or `Err(PipeError::WouldBlock)` when empty with active writers.
    pub fn peek(&self, dst: &mut [u8]) -> Result<usize, PipeError> {
        if self.len == 0 {
            return if self.writers == 0 {
                Err(PipeError::Eof)
            } else {
                Err(PipeError::WouldBlock)
            };
        }
        let n = self.len.min(dst.len());
        let cap = self.buf.len();
        let first = n.min(cap - self.head);
        dst[..first].copy_from_slice(&self.buf[self.head..self.head + first]);
        if n > first {
            dst[first..n].copy_from_slice(&self.buf[..n - first]);
        }
        Ok(n)
    }

    /// Writes up to `src.len()` bytes into the ring buffer.
    ///
    /// Returns:
    /// - `Err(PipeError::BrokenPipe)` when `readers == 0`
    /// - `Err(PipeError::WouldBlock)` when buffer is full and `readers > 0`
    /// - `Ok(n)` with bytes written
    pub fn write(&mut self, src: &[u8]) -> Result<usize, PipeError> {
        if self.readers == 0 {
            return Err(PipeError::BrokenPipe);
        }
        if src.is_empty() {
            return Ok(0);
        }
        let space = self.buf.len() - self.len;
        if space == 0 {
            return Err(PipeError::WouldBlock);
        }
        let n = space.min(src.len());
        let cap = self.buf.len();
        let tail = (self.head + self.len) % cap;
        let first = n.min(cap - tail);
        self.buf[tail..tail + first].copy_from_slice(&src[..first]);
        if n > first {
            self.buf[..n - first].copy_from_slice(&src[first..n]);
        }
        self.len += n;
        self.write_generation = self.write_generation.wrapping_add(1);
        Ok(n)
    }

    /// Increments the reader handle reference count.
    #[inline]
    pub fn add_reader(&mut self) {
        self.readers = self.readers.saturating_add(1);
    }

    /// Increments the writer handle reference count.
    #[inline]
    pub fn add_writer(&mut self) {
        self.writers = self.writers.saturating_add(1);
    }

    /// Decrements the reader count; returns `true` if both ends are now closed.
    #[inline]
    pub fn close_read(&mut self) -> bool {
        self.readers = self.readers.saturating_sub(1);
        self.is_orphaned()
    }

    /// Decrements the writer count; returns `true` if both ends are now closed.
    #[inline]
    pub fn close_write(&mut self) -> bool {
        self.writers = self.writers.saturating_sub(1);
        self.is_orphaned()
    }
}

/// Normalizes a Windows named pipe path (`\\.\pipe\<name>`, `\\?\pipe\<name>`,
/// or forward-slash equivalents) into a canonical ASCII-lowercase pipe name.
pub fn normalize_pipe_name(raw: &str) -> Result<String, PipeError> {
    if raw.is_empty() || raw.bytes().any(|b| b == 0) {
        return Err(PipeError::InvalidName);
    }
    let lower: String = raw
        .chars()
        .map(|c| if c == '/' { '\\' } else { c.to_ascii_lowercase() })
        .collect();
    let suffix = lower
        .strip_prefix(r"\\.\pipe\")
        .or_else(|| lower.strip_prefix(r"\\?\pipe\"))
        .ok_or(PipeError::InvalidName)?;
    if suffix.is_empty() || suffix.starts_with('\\') {
        return Err(PipeError::InvalidName);
    }
    Ok(String::from(suffix))
}

/// Returned by `PipeTable::create_anonymous_pipe`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AnonymousPipePair {
    pub pipe_id: u64,
    pub read_object: KernelObjectId,
    pub write_object: KernelObjectId,
}

/// Lifecycle state of a named pipe server instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NamedPipeState {
    Listening,
    Connected,
    Disconnected,
}

/// Returned by `PipeTable::create_named_pipe`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamedPipeServerHandle {
    pub instance_id: u64,
    pub server_object: KernelObjectId,
    pub canonical_name: String,
}

/// Returned by `PipeTable::connect_named_pipe`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NamedPipeClientHandle {
    pub instance_id: u64,
    pub client_object: KernelObjectId,
    pub server_pid: ProcessId,
}

struct AnonymousPipe {
    read_object: KernelObjectId,
    write_object: KernelObjectId,
    channel: PipeChannel,
}

struct NamedPipeInstance {
    canonical_name: String,
    state: NamedPipeState,
    server_pid: ProcessId,
    client_pid: Option<ProcessId>,
    server_object: KernelObjectId,
    client_object: Option<KernelObjectId>,
    server_refs: u32,
    client_refs: u32,
    server_to_client: PipeChannel,
    client_to_server: PipeChannel,
}

struct NamedPipeGroup {
    max_instances: u32,
    instances: Vec<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PipeEndpoint {
    AnonymousRead(u64),
    AnonymousWrite(u64),
    NamedServer(u64),
    NamedClient(u64),
}

/// Registry for anonymous pipes and multi-instance Windows named pipes
/// (`\\.\pipe\<name>`).
pub struct PipeTable {
    next_seq: u64,
    next_pipe_id: u64,
    anonymous: BTreeMap<u64, AnonymousPipe>,
    named_instances: BTreeMap<u64, NamedPipeInstance>,
    named_groups: BTreeMap<String, NamedPipeGroup>,
    endpoints: BTreeMap<KernelObjectId, PipeEndpoint>,
}

impl Default for PipeTable {
    fn default() -> Self {
        Self::new()
    }
}

impl PipeTable {
    pub const fn new() -> Self {
        Self {
            next_seq: 1,
            next_pipe_id: 1,
            anonymous: BTreeMap::new(),
            named_instances: BTreeMap::new(),
            named_groups: BTreeMap::new(),
            endpoints: BTreeMap::new(),
        }
    }

    fn alloc_object_id(&mut self) -> KernelObjectId {
        let seq = self.next_seq;
        self.next_seq = self.next_seq.wrapping_add(1).max(1);
        KernelObjectId::for_pipe(seq)
    }

    fn alloc_pipe_id(&mut self) -> u64 {
        let id = self.next_pipe_id;
        self.next_pipe_id = self.next_pipe_id.wrapping_add(1).max(1);
        id
    }

    /// Creates a unidirectional anonymous pipe (`CreatePipe`).
    pub fn create_anonymous_pipe(
        &mut self,
        capacity: Option<usize>,
    ) -> Result<AnonymousPipePair, PipeError> {
        let cap = capacity.unwrap_or(DEFAULT_PIPE_CAPACITY);
        let channel = PipeChannel::new(cap)?;
        let pipe_id = self.alloc_pipe_id();
        let read_object = self.alloc_object_id();
        let write_object = self.alloc_object_id();

        self.anonymous.insert(
            pipe_id,
            AnonymousPipe {
                read_object,
                write_object,
                channel,
            },
        );
        self.endpoints
            .insert(read_object, PipeEndpoint::AnonymousRead(pipe_id));
        self.endpoints
            .insert(write_object, PipeEndpoint::AnonymousWrite(pipe_id));

        Ok(AnonymousPipePair {
            pipe_id,
            read_object,
            write_object,
        })
    }

    /// Creates a listening server instance for `\\.\pipe\<name>` (`CreateNamedPipeW`).
    ///
    /// Supports multiple concurrent instances up to `max_instances`
    /// (`PIPE_UNLIMITED_INSTANCES = 255` permits up to 255 instances).
    pub fn create_named_pipe(
        &mut self,
        raw_name: &str,
        server_pid: ProcessId,
        max_instances: u32,
        out_capacity: Option<usize>,
        in_capacity: Option<usize>,
    ) -> Result<NamedPipeServerHandle, PipeError> {
        if max_instances == 0 || max_instances > PIPE_UNLIMITED_INSTANCES {
            return Err(PipeError::LimitExceeded);
        }
        let canonical = normalize_pipe_name(raw_name)?;
        if let Some(group) = self.named_groups.get(&canonical) {
            if group.instances.len() >= group.max_instances as usize {
                return Err(PipeError::LimitExceeded);
            }
        }
        let out_cap = out_capacity.unwrap_or(DEFAULT_PIPE_CAPACITY);
        let in_cap = in_capacity.unwrap_or(DEFAULT_PIPE_CAPACITY);
        // Server holds write end of `server_to_client` and read end of `client_to_server`.
        let server_to_client = PipeChannel::with_counts(out_cap, 0, 1)?;
        let client_to_server = PipeChannel::with_counts(in_cap, 1, 0)?;

        let instance_id = self.alloc_pipe_id();
        let server_object = self.alloc_object_id();

        self.named_instances.insert(
            instance_id,
            NamedPipeInstance {
                canonical_name: canonical.clone(),
                state: NamedPipeState::Listening,
                server_pid,
                client_pid: None,
                server_object,
                client_object: None,
                server_refs: 1,
                client_refs: 0,
                server_to_client,
                client_to_server,
            },
        );
        self.endpoints
            .insert(server_object, PipeEndpoint::NamedServer(instance_id));

        let group = self
            .named_groups
            .entry(canonical.clone())
            .or_insert_with(|| NamedPipeGroup {
                max_instances,
                instances: Vec::new(),
            });
        group.instances.push(instance_id);

        Ok(NamedPipeServerHandle {
            instance_id,
            server_object,
            canonical_name: canonical,
        })
    }

    /// Connects a client to the first listening instance of `\\.\pipe\<name>`
    /// (`CreateFileW` on a named pipe).
    pub fn connect_named_pipe(
        &mut self,
        raw_name: &str,
        client_pid: ProcessId,
    ) -> Result<NamedPipeClientHandle, PipeError> {
        let canonical = normalize_pipe_name(raw_name)?;
        let group = self
            .named_groups
            .get(&canonical)
            .ok_or(PipeError::NotFound)?;

        let listening_id = group
            .instances
            .iter()
            .copied()
            .find(|id| {
                self.named_instances
                    .get(id)
                    .is_some_and(|inst| inst.state == NamedPipeState::Listening)
            })
            .ok_or(PipeError::NoInstances)?;

        let client_object = self.alloc_object_id();
        let inst = self
            .named_instances
            .get_mut(&listening_id)
            .ok_or(PipeError::InvalidPipe)?;
        inst.state = NamedPipeState::Connected;
        inst.client_pid = Some(client_pid);
        inst.client_object = Some(client_object);
        inst.client_refs = 1;
        inst.server_to_client.add_reader();
        inst.client_to_server.add_writer();
        let server_pid = inst.server_pid;

        self.endpoints
            .insert(client_object, PipeEndpoint::NamedClient(listening_id));

        Ok(NamedPipeClientHandle {
            instance_id: listening_id,
            client_object,
            server_pid,
        })
    }

    /// Implements Win32 `DisconnectNamedPipe` on a server endpoint: severs any
    /// connected client and transitions the server instance to `Disconnected`
    /// so it can be reused via `reconnect_named_pipe`.
    pub fn disconnect_named_pipe(&mut self, server_object: KernelObjectId) -> Result<(), PipeError> {
        let endpoint = *self.endpoints.get(&server_object).ok_or(PipeError::InvalidPipe)?;
        let PipeEndpoint::NamedServer(id) = endpoint else {
            return Err(PipeError::InvalidPipe);
        };
        let old_client = {
            let inst = self
                .named_instances
                .get_mut(&id)
                .ok_or(PipeError::InvalidPipe)?;
            inst.state = NamedPipeState::Disconnected;
            inst.client_pid = None;
            let client_obj = inst.client_object.take();
            inst.client_refs = 0;
            inst.server_to_client.readers = 0;
            inst.client_to_server.writers = 0;
            client_obj
        };
        if let Some(client_obj) = old_client {
            self.endpoints.remove(&client_obj);
        }
        Ok(())
    }

    /// Transitions a disconnected named pipe server instance back to `Listening`
    /// with fresh ring buffers so a subsequent client can connect to the same
    /// server handle (Win32 `ConnectNamedPipe` after `DisconnectNamedPipe`).
    pub fn reconnect_named_pipe(&mut self, server_object: KernelObjectId) -> Result<(), PipeError> {
        let endpoint = *self.endpoints.get(&server_object).ok_or(PipeError::InvalidPipe)?;
        let PipeEndpoint::NamedServer(id) = endpoint else {
            return Err(PipeError::InvalidPipe);
        };
        let inst = self
            .named_instances
            .get_mut(&id)
            .ok_or(PipeError::InvalidPipe)?;
        if inst.state == NamedPipeState::Connected {
            return Err(PipeError::NoInstances);
        }
        let out_cap = inst.server_to_client.capacity();
        let in_cap = inst.client_to_server.capacity();
        let refs = inst.server_refs.max(1);
        inst.server_to_client = PipeChannel::with_counts(out_cap, 0, refs)?;
        inst.client_to_server = PipeChannel::with_counts(in_cap, refs, 0)?;
        inst.client_pid = None;
        inst.client_object = None;
        inst.client_refs = 0;
        inst.state = NamedPipeState::Listening;
        Ok(())
    }

    /// Returns whether at least one listening instance exists for `raw_name`
    /// (`WaitNamedPipeW` readiness check).
    pub fn has_listening_instance(&self, raw_name: &str) -> Result<bool, PipeError> {
        let canonical = normalize_pipe_name(raw_name)?;
        let group = self
            .named_groups
            .get(&canonical)
            .ok_or(PipeError::NotFound)?;
        Ok(group.instances.iter().any(|id| {
            self.named_instances
                .get(id)
                .is_some_and(|inst| inst.state == NamedPipeState::Listening)
        }))
    }

    /// Reads bytes from an anonymous read endpoint or a connected named pipe endpoint.
    pub fn read(&mut self, object_id: KernelObjectId, dst: &mut [u8]) -> Result<usize, PipeError> {
        let endpoint = *self.endpoints.get(&object_id).ok_or(PipeError::InvalidPipe)?;
        match endpoint {
            PipeEndpoint::AnonymousRead(id) => self
                .anonymous
                .get_mut(&id)
                .ok_or(PipeError::InvalidPipe)?
                .channel
                .read(dst),
            PipeEndpoint::AnonymousWrite(_) => Err(PipeError::InvalidPipe),
            PipeEndpoint::NamedServer(id) => {
                let inst = self
                    .named_instances
                    .get_mut(&id)
                    .ok_or(PipeError::InvalidPipe)?;
                if inst.state == NamedPipeState::Listening {
                    return Err(PipeError::NotConnected);
                }
                inst.client_to_server.read(dst)
            }
            PipeEndpoint::NamedClient(id) => self
                .named_instances
                .get_mut(&id)
                .ok_or(PipeError::InvalidPipe)?
                .server_to_client
                .read(dst),
        }
    }

    /// Peeks buffered bytes without consuming them (`PeekNamedPipe`).
    pub fn peek(&self, object_id: KernelObjectId, dst: &mut [u8]) -> Result<usize, PipeError> {
        let endpoint = *self.endpoints.get(&object_id).ok_or(PipeError::InvalidPipe)?;
        match endpoint {
            PipeEndpoint::AnonymousRead(id) => self
                .anonymous
                .get(&id)
                .ok_or(PipeError::InvalidPipe)?
                .channel
                .peek(dst),
            PipeEndpoint::AnonymousWrite(_) => Err(PipeError::InvalidPipe),
            PipeEndpoint::NamedServer(id) => {
                let inst = self
                    .named_instances
                    .get(&id)
                    .ok_or(PipeError::InvalidPipe)?;
                if inst.state == NamedPipeState::Listening {
                    return Err(PipeError::NotConnected);
                }
                inst.client_to_server.peek(dst)
            }
            PipeEndpoint::NamedClient(id) => self
                .named_instances
                .get(&id)
                .ok_or(PipeError::InvalidPipe)?
                .server_to_client
                .peek(dst),
        }
    }

    /// Returns total unread bytes available on a readable pipe endpoint.
    pub fn available(&self, object_id: KernelObjectId) -> Result<usize, PipeError> {
        let endpoint = *self.endpoints.get(&object_id).ok_or(PipeError::InvalidPipe)?;
        match endpoint {
            PipeEndpoint::AnonymousRead(id) => Ok(self
                .anonymous
                .get(&id)
                .ok_or(PipeError::InvalidPipe)?
                .channel
                .available()),
            PipeEndpoint::AnonymousWrite(_) => Err(PipeError::InvalidPipe),
            PipeEndpoint::NamedServer(id) => Ok(self
                .named_instances
                .get(&id)
                .ok_or(PipeError::InvalidPipe)?
                .client_to_server
                .available()),
            PipeEndpoint::NamedClient(id) => Ok(self
                .named_instances
                .get(&id)
                .ok_or(PipeError::InvalidPipe)?
                .server_to_client
                .available()),
        }
    }

    /// Writes bytes to an anonymous write endpoint or a connected named pipe endpoint.
    pub fn write(&mut self, object_id: KernelObjectId, src: &[u8]) -> Result<usize, PipeError> {
        let endpoint = *self.endpoints.get(&object_id).ok_or(PipeError::InvalidPipe)?;
        match endpoint {
            PipeEndpoint::AnonymousWrite(id) => self
                .anonymous
                .get_mut(&id)
                .ok_or(PipeError::InvalidPipe)?
                .channel
                .write(src),
            PipeEndpoint::AnonymousRead(_) => Err(PipeError::InvalidPipe),
            PipeEndpoint::NamedServer(id) => {
                let inst = self
                    .named_instances
                    .get_mut(&id)
                    .ok_or(PipeError::InvalidPipe)?;
                if inst.state == NamedPipeState::Listening {
                    return Err(PipeError::NotConnected);
                }
                inst.server_to_client.write(src)
            }
            PipeEndpoint::NamedClient(id) => self
                .named_instances
                .get_mut(&id)
                .ok_or(PipeError::InvalidPipe)?
                .client_to_server
                .write(src),
        }
    }

    /// Increments endpoint refcounts when a pipe handle is inherited or duplicated.
    pub fn add_ref(&mut self, object_id: KernelObjectId) -> Result<(), PipeError> {
        let endpoint = *self.endpoints.get(&object_id).ok_or(PipeError::InvalidPipe)?;
        match endpoint {
            PipeEndpoint::AnonymousRead(id) => {
                self.anonymous
                    .get_mut(&id)
                    .ok_or(PipeError::InvalidPipe)?
                    .channel
                    .add_reader();
            }
            PipeEndpoint::AnonymousWrite(id) => {
                self.anonymous
                    .get_mut(&id)
                    .ok_or(PipeError::InvalidPipe)?
                    .channel
                    .add_writer();
            }
            PipeEndpoint::NamedServer(id) => {
                let inst = self
                    .named_instances
                    .get_mut(&id)
                    .ok_or(PipeError::InvalidPipe)?;
                inst.server_refs = inst.server_refs.saturating_add(1);
                inst.server_to_client.add_writer();
                inst.client_to_server.add_reader();
            }
            PipeEndpoint::NamedClient(id) => {
                let inst = self
                    .named_instances
                    .get_mut(&id)
                    .ok_or(PipeError::InvalidPipe)?;
                inst.client_refs = inst.client_refs.saturating_add(1);
                inst.server_to_client.add_reader();
                inst.client_to_server.add_writer();
            }
        }
        Ok(())
    }

    /// Closes one handle reference to a pipe endpoint.
    ///
    /// Returns `Ok(true)` if the underlying pipe/instance was fully reclaimed.
    pub fn close(&mut self, object_id: KernelObjectId) -> Result<bool, PipeError> {
        let endpoint = *self.endpoints.get(&object_id).ok_or(PipeError::InvalidPipe)?;
        match endpoint {
            PipeEndpoint::AnonymousRead(id) => {
                let (readers_zero, orphaned, read_obj, write_obj) = {
                    let pipe = self.anonymous.get_mut(&id).ok_or(PipeError::InvalidPipe)?;
                    let orphaned = pipe.channel.close_read();
                    (
                        pipe.channel.readers == 0,
                        orphaned,
                        pipe.read_object,
                        pipe.write_object,
                    )
                };
                if readers_zero {
                    self.endpoints.remove(&read_obj);
                }
                if orphaned {
                    self.endpoints.remove(&write_obj);
                    self.anonymous.remove(&id);
                    return Ok(true);
                }
                Ok(false)
            }
            PipeEndpoint::AnonymousWrite(id) => {
                let (writers_zero, orphaned, read_obj, write_obj) = {
                    let pipe = self.anonymous.get_mut(&id).ok_or(PipeError::InvalidPipe)?;
                    let orphaned = pipe.channel.close_write();
                    (
                        pipe.channel.writers == 0,
                        orphaned,
                        pipe.read_object,
                        pipe.write_object,
                    )
                };
                if writers_zero {
                    self.endpoints.remove(&write_obj);
                }
                if orphaned {
                    self.endpoints.remove(&read_obj);
                    self.anonymous.remove(&id);
                    return Ok(true);
                }
                Ok(false)
            }
            PipeEndpoint::NamedServer(id) => {
                let (remove_endpoint, remove_instance, name) = {
                    let inst = self
                        .named_instances
                        .get_mut(&id)
                        .ok_or(PipeError::InvalidPipe)?;
                    inst.server_refs = inst.server_refs.saturating_sub(1);
                    let _ = inst.server_to_client.close_write();
                    let _ = inst.client_to_server.close_read();
                    if inst.server_refs == 0 {
                        inst.state = NamedPipeState::Disconnected;
                        (true, inst.client_refs == 0, Some(inst.canonical_name.clone()))
                    } else {
                        (false, false, None)
                    }
                };
                if remove_endpoint {
                    self.endpoints.remove(&object_id);
                }
                if remove_instance {
                    self.reclaim_named_instance(id, name.as_deref());
                    return Ok(true);
                }
                Ok(false)
            }
            PipeEndpoint::NamedClient(id) => {
                let (remove_endpoint, remove_instance, name) = {
                    let inst = self
                        .named_instances
                        .get_mut(&id)
                        .ok_or(PipeError::InvalidPipe)?;
                    inst.client_refs = inst.client_refs.saturating_sub(1);
                    let _ = inst.server_to_client.close_read();
                    let _ = inst.client_to_server.close_write();
                    if inst.client_refs == 0 {
                        inst.state = NamedPipeState::Disconnected;
                        (true, inst.server_refs == 0, Some(inst.canonical_name.clone()))
                    } else {
                        (false, false, None)
                    }
                };
                if remove_endpoint {
                    self.endpoints.remove(&object_id);
                }
                if remove_instance {
                    self.reclaim_named_instance(id, name.as_deref());
                    return Ok(true);
                }
                Ok(false)
            }
        }
    }

    fn reclaim_named_instance(&mut self, instance_id: u64, name: Option<&str>) {
        if let Some(inst) = self.named_instances.remove(&instance_id) {
            self.endpoints.remove(&inst.server_object);
            if let Some(client_obj) = inst.client_object {
                self.endpoints.remove(&client_obj);
            }
        }
        if let Some(name) = name {
            if let Some(group) = self.named_groups.get_mut(name) {
                group.instances.retain(|&id| id != instance_id);
                if group.instances.is_empty() {
                    self.named_groups.remove(name);
                }
            }
        }
    }

    /// Implements `GetNamedPipeServerProcessId`.
    pub fn named_pipe_server_pid(&self, object_id: KernelObjectId) -> Option<ProcessId> {
        match self.endpoints.get(&object_id)? {
            PipeEndpoint::NamedServer(id) | PipeEndpoint::NamedClient(id) => {
                self.named_instances.get(id).map(|inst| inst.server_pid)
            }
            _ => None,
        }
    }

    /// Implements `GetNamedPipeClientProcessId`.
    pub fn named_pipe_client_pid(&self, object_id: KernelObjectId) -> Option<ProcessId> {
        match self.endpoints.get(&object_id)? {
            PipeEndpoint::NamedServer(id) | PipeEndpoint::NamedClient(id) => {
                self.named_instances.get(id).and_then(|inst| inst.client_pid)
            }
            _ => None,
        }
    }

    /// Returns the state of a named pipe endpoint.
    pub fn named_pipe_state(&self, object_id: KernelObjectId) -> Option<NamedPipeState> {
        match self.endpoints.get(&object_id)? {
            PipeEndpoint::NamedServer(id) | PipeEndpoint::NamedClient(id) => {
                self.named_instances.get(id).map(|inst| inst.state)
            }
            _ => None,
        }
    }

    #[inline]
    pub fn anonymous_count(&self) -> usize {
        self.anonymous.len()
    }

    #[inline]
    pub fn named_instance_count(&self) -> usize {
        self.named_instances.len()
    }
}

// ---------------------------------------------------------------------------
// Zero-copy SASOS IPC: Shared Memory Sections
// ---------------------------------------------------------------------------

/// Normalizes a Win32 section name (`Local\Foo`, `Global\Foo`, or unprefixed
/// `Foo` -> `local\foo`) with ASCII case-insensitive matching.
pub fn normalize_section_name(raw: &str) -> Result<String, SectionError> {
    if raw.is_empty() || raw.bytes().any(|b| b == 0) {
        return Err(SectionError::InvalidName);
    }
    let trimmed = raw.trim_start_matches('\\');
    if trimmed.is_empty() {
        return Err(SectionError::InvalidName);
    }
    let lower = trimmed.to_ascii_lowercase();
    if let Some(rest) = lower.strip_prefix("global\\") {
        if rest.is_empty() {
            return Err(SectionError::InvalidName);
        }
        let mut out = String::with_capacity(7 + rest.len());
        out.push_str("global\\");
        out.push_str(rest);
        return Ok(out);
    }
    if let Some(rest) = lower.strip_prefix("local\\") {
        if rest.is_empty() {
            return Err(SectionError::InvalidName);
        }
        let mut out = String::with_capacity(6 + rest.len());
        out.push_str("local\\");
        out.push_str(rest);
        return Ok(out);
    }
    let mut out = String::with_capacity(6 + lower.len());
    out.push_str("local\\");
    out.push_str(&lower);
    Ok(out)
}

/// Parameters for creating a shared memory section (`CreateFileMappingW`).
#[derive(Debug, Clone)]
pub struct CreateSectionSpec {
    pub name: Option<String>,
    pub backing_va: u64,
    pub size: u64,
    pub file_path: Option<String>,
    pub protect: u32,
}

/// Result of `SectionTable::create`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CreateSectionResult {
    pub id: KernelObjectId,
    /// `true` when an existing named section was opened (`ERROR_ALREADY_EXISTS`).
    pub already_exists: bool,
    pub backing_va: u64,
    pub size: u64,
}

/// Refcounted backing descriptor for a shared memory section in the shared CR3.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SectionDescriptor {
    pub id: KernelObjectId,
    pub name: Option<String>,
    pub backing_va: u64,
    pub size: u64,
    pub file_path: Option<String>,
    pub protect: u32,
    pub refcount: u32,
    pub active_views: u32,
}

/// Zero-copy view into a shared section inside the shared 64-bit CR3.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MappedSectionView {
    pub section_id: KernelObjectId,
    pub view_va: u64,
    pub offset: u64,
    pub length: u64,
    pub protect: u32,
}

/// Registry of named and unnamed shared memory section objects.
pub struct SectionTable {
    next_seq: u64,
    sections: BTreeMap<KernelObjectId, SectionDescriptor>,
    by_name: BTreeMap<String, KernelObjectId>,
}

impl Default for SectionTable {
    fn default() -> Self {
        Self::new()
    }
}

impl SectionTable {
    pub const fn new() -> Self {
        Self {
            next_seq: 1,
            sections: BTreeMap::new(),
            by_name: BTreeMap::new(),
        }
    }

    fn alloc_object_id(&mut self) -> KernelObjectId {
        let seq = self.next_seq;
        self.next_seq = self.next_seq.wrapping_add(1).max(1);
        KernelObjectId::for_section(seq)
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.sections.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.sections.is_empty()
    }

    /// Creates a new section or opens an existing named section (`CreateFileMappingW`).
    pub fn create(&mut self, spec: CreateSectionSpec) -> Result<CreateSectionResult, SectionError> {
        let canonical = match spec.name.as_deref() {
            Some(raw) => Some(normalize_section_name(raw)?),
            None => None,
        };

        if let Some(ref key) = canonical {
            if let Some(&existing_id) = self.by_name.get(key) {
                let desc = self
                    .sections
                    .get_mut(&existing_id)
                    .ok_or(SectionError::InvalidSection)?;
                desc.refcount = desc
                    .refcount
                    .checked_add(1)
                    .ok_or(SectionError::LimitExceeded)?;
                return Ok(CreateSectionResult {
                    id: existing_id,
                    already_exists: true,
                    backing_va: desc.backing_va,
                    size: desc.size,
                });
            }
        }

        if spec.size == 0 {
            return Err(SectionError::InvalidSize);
        }

        let id = self.alloc_object_id();
        let desc = SectionDescriptor {
            id,
            name: canonical.clone(),
            backing_va: spec.backing_va,
            size: spec.size,
            file_path: spec.file_path,
            protect: spec.protect,
            refcount: 1,
            active_views: 0,
        };
        if let Some(key) = canonical {
            self.by_name.insert(key, id);
        }
        self.sections.insert(id, desc);

        Ok(CreateSectionResult {
            id,
            already_exists: false,
            backing_va: spec.backing_va,
            size: spec.size,
        })
    }

    /// Opens an existing named section (`OpenFileMappingW`), incrementing its refcount.
    pub fn open(&mut self, raw_name: &str) -> Result<KernelObjectId, SectionError> {
        let canonical = normalize_section_name(raw_name)?;
        let &id = self.by_name.get(&canonical).ok_or(SectionError::NotFound)?;
        let desc = self
            .sections
            .get_mut(&id)
            .ok_or(SectionError::InvalidSection)?;
        desc.refcount = desc
            .refcount
            .checked_add(1)
            .ok_or(SectionError::LimitExceeded)?;
        Ok(id)
    }

    /// Look up section metadata without changing its refcount.
    #[inline]
    pub fn get(&self, id: KernelObjectId) -> Option<&SectionDescriptor> {
        self.sections.get(&id)
    }

    /// Updates `backing_va` after the kernel commits the shared backing mapping.
    pub fn set_backing_va(
        &mut self,
        id: KernelObjectId,
        backing_va: u64,
    ) -> Result<(), SectionError> {
        let desc = self
            .sections
            .get_mut(&id)
            .ok_or(SectionError::InvalidSection)?;
        desc.backing_va = backing_va;
        Ok(())
    }

    /// Increments refcount when a section handle is duplicated or inherited.
    pub fn add_ref(&mut self, id: KernelObjectId) -> Result<u32, SectionError> {
        let desc = self
            .sections
            .get_mut(&id)
            .ok_or(SectionError::InvalidSection)?;
        desc.refcount = desc
            .refcount
            .checked_add(1)
            .ok_or(SectionError::LimitExceeded)?;
        Ok(desc.refcount)
    }

    /// Maps a zero-copy view into the shared CR3 (`MapViewOfFile`).
    ///
    /// `length == 0` maps from `offset` to the end of the section, matching Win32.
    pub fn map_view(
        &mut self,
        id: KernelObjectId,
        offset: u64,
        length: u64,
    ) -> Result<MappedSectionView, SectionError> {
        let desc = self
            .sections
            .get_mut(&id)
            .ok_or(SectionError::InvalidSection)?;
        if offset >= desc.size {
            return Err(SectionError::InvalidRange);
        }
        let actual_len = if length == 0 {
            desc.size - offset
        } else {
            let end = offset.checked_add(length).ok_or(SectionError::InvalidRange)?;
            if end > desc.size {
                return Err(SectionError::InvalidRange);
            }
            length
        };
        let view_va = desc
            .backing_va
            .checked_add(offset)
            .ok_or(SectionError::InvalidRange)?;
        desc.refcount = desc
            .refcount
            .checked_add(1)
            .ok_or(SectionError::LimitExceeded)?;
        desc.active_views = desc
            .active_views
            .checked_add(1)
            .ok_or(SectionError::LimitExceeded)?;
        Ok(MappedSectionView {
            section_id: id,
            view_va,
            offset,
            length: actual_len,
            protect: desc.protect,
        })
    }

    /// Unmaps a previously mapped view (`UnmapViewOfFile`), returning
    /// `Ok(Some(dropped))` if the last reference was dropped and the kernel
    /// should reclaim `backing_va`.
    pub fn unmap_view(
        &mut self,
        id: KernelObjectId,
    ) -> Result<Option<SectionDescriptor>, SectionError> {
        let desc = self
            .sections
            .get_mut(&id)
            .ok_or(SectionError::InvalidSection)?;
        if desc.active_views == 0 {
            return Err(SectionError::InvalidSection);
        }
        desc.active_views -= 1;
        self.release(id)
    }

    /// Releases one handle or view reference. When `refcount` hits zero, the
    /// section and its name registration are removed and the dropped descriptor
    /// is returned so the kernel can retire its backing memory.
    pub fn release(
        &mut self,
        id: KernelObjectId,
    ) -> Result<Option<SectionDescriptor>, SectionError> {
        let should_remove = {
            let desc = self
                .sections
                .get_mut(&id)
                .ok_or(SectionError::InvalidSection)?;
            desc.refcount = desc.refcount.saturating_sub(1);
            desc.refcount == 0
        };
        if !should_remove {
            return Ok(None);
        }
        let removed = self
            .sections
            .remove(&id)
            .ok_or(SectionError::InvalidSection)?;
        if let Some(ref key) = removed.name {
            if self.by_name.get(key) == Some(&id) {
                self.by_name.remove(key);
            }
        }
        Ok(Some(removed))
    }
}

// ---------------------------------------------------------------------------
// Unit tests (100% no_std + alloc, zero unsafe)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn process_spawn_exit_reap_and_stale_pid_rejection() {
        let mut table = ProcessTable::new();
        assert_eq!(table.live_count(), 0);
        assert_eq!(table.running_count(), 0);

        let mut spec = SpawnSpec::new(r"C:\Program Files\Firefox\firefox.exe", "firefox.exe");
        spec.cwd = String::from(r"C:\Program Files\Firefox");
        spec.std_handles = StdHandles::new(0x1000, 0x1001, 0x1002);

        let spawned = table.spawn(spec).expect("spawn parent");
        let pid1 = spawned.pid;
        assert_eq!(pid1.raw() % 4, 0);
        assert_eq!(pid1.slot_index(), 0);
        assert_eq!(table.live_count(), 1);
        assert_eq!(table.running_count(), 1);
        assert_eq!(table.get_exit_code(pid1), Ok(STILL_ACTIVE));
        assert_eq!(table.get(pid1).unwrap().exit_generation_snapshot(), 0);

        // Cannot reap a running process.
        assert_eq!(table.reap(pid1).unwrap_err(), ProcessError::StillRunning);

        // Exit updates state, bumps exit_generation, and closes open handles immediately.
        let pipe_w = KernelObjectId::from_raw(0x0300_0000_0000_0077);
        let _ = table
            .get_mut(pid1)
            .unwrap()
            .handles
            .insert(pipe_w, ObjectKind::PipeWrite, HandleRights::GENERIC_WRITE, HandleFlags::NONE)
            .unwrap();
        let exited = table.exit(pid1, 42).expect("exit parent");
        assert_eq!(exited.exit_generation, 1);
        assert_eq!(exited.closed_objects, vec![(pipe_w, ObjectKind::PipeWrite)]);
        assert!(table.get(pid1).unwrap().handles.is_empty());
        assert_eq!(table.get_exit_code(pid1), Ok(42));
        assert_eq!(table.running_count(), 0);
        assert_eq!(table.live_count(), 1);
        assert_eq!(table.exit(pid1, 7).unwrap_err(), ProcessError::AlreadyExited);

        // Reap releases slot and VA slice (handles were already closed on exit).
        let reaped = table.reap(pid1).expect("reap parent");
        assert_eq!(reaped.pid, pid1);
        assert_eq!(reaped.exit_code, 42);
        assert!(reaped.closed_objects.is_empty());
        assert_eq!(reaped.va_slice.base, spawned.va_slice.base);
        assert_eq!(table.live_count(), 0);
        assert!(table.get(pid1).is_none());
        assert_eq!(table.get_exit_code(pid1), Err(ProcessError::InvalidPid));

        // Fill all 64 slots, exit & reap slot 0, and verify slot reuse bumps generation
        // so the original `pid1` remains permanently rejected.
        let mut pids = Vec::new();
        for i in 0..MAX_PROCESSES {
            let s = SpawnSpec::new("worker.exe", "worker.exe");
            let out = table.spawn(s).expect("spawn slot");
            assert_eq!(out.pid.raw() % 4, 0);
            pids.push(out.pid);
            assert_eq!(table.live_count(), i + 1);
        }
        assert_eq!(
            table.spawn(SpawnSpec::new("overflow.exe", "")).unwrap_err(),
            ProcessError::ProcessTableFull
        );

        let reused_slot0 = pids.iter().copied().find(|p| p.slot_index() == 0).unwrap();
        assert_ne!(reused_slot0, pid1);
        assert!(reused_slot0.generation() > pid1.generation());
        assert!(table.get(pid1).is_none());
        assert!(table.get(reused_slot0).is_some());

        // Per-CPU current-PID binding O(1) check.
        let per_cpu = PerCpuCurrentPid::new();
        assert_eq!(per_cpu.get(0), None);
        per_cpu.set(3, Some(reused_slot0));
        assert_eq!(per_cpu.get(3), Some(reused_slot0));
        assert_eq!(per_cpu.swap(3, None), Some(reused_slot0));
        assert_eq!(per_cpu.get(3), None);
        assert_eq!(per_cpu.get(MAX_CPUS), None);
    }

    #[test]
    fn va_slice_pool_disjoint_alignment_exhaustion_and_tlb_barrier_reuse() {
        let mut pool = VaSlicePool::new();
        assert_eq!(pool.available_count(), MAX_PROCESSES);

        let mut slices = Vec::new();
        for _ in 0..MAX_PROCESSES {
            let s = pool.allocate().expect("allocate slice");
            assert!(s.is_huge_aligned());
            assert_eq!(s.base % VA_SLICE_ALIGN, 0);
            assert_eq!(s.size, DEFAULT_VA_SLICE_SIZE);
            assert!(s.base >= OWNED_WINDOW_START);
            assert!(s.end() <= OWNED_WINDOW_END);
            assert!(!s.needs_tlb_barrier);
            assert_eq!(pool.slice_for_address(s.base), Some(s.slot));
            assert_eq!(pool.slice_for_address(s.end() - 1), Some(s.slot));
            slices.push(s);
        }
        assert!(pool.allocate().is_none());
        assert_eq!(pool.in_use_count(), MAX_PROCESSES);

        // Verify strict pairwise disjointness across all 64 slices.
        slices.sort_by_key(|s| s.base);
        for pair in slices.windows(2) {
            assert!(pair[0].end() <= pair[1].base);
        }

        // Release two slices without a TLB barrier -> immediate reuse sets needs_tlb_barrier.
        let s0 = slices[0];
        let s1 = slices[1];
        pool.release(s0).expect("release s0");
        // Double-release must be rejected.
        assert_eq!(pool.release(s0), Err(ProcessError::InvalidVaSlice));

        let mut reused0 = pool.allocate().expect("reuse s0");
        assert_eq!(reused0.base, s0.base);
        assert_eq!(reused0.slot, s0.slot);
        assert_eq!(reused0.generation, s0.generation + 1);
        assert!(reused0.needs_tlb_barrier);
        VaSlicePool::acknowledge_slice_tlb_barrier(&mut reused0);
        assert!(!reused0.needs_tlb_barrier);

        // Release s1, begin global TLB barrier, release s2 mid-shootdown, then complete barrier:
        // s1 must be clean while s2 (released after begin) must still require a TLB barrier!
        let s2 = slices[2];
        pool.release(s1).expect("release s1");
        let barrier_token = pool.begin_global_tlb_barrier();
        pool.release(s2).expect("release s2 mid-shootdown");
        let epoch = pool.complete_global_tlb_barrier(barrier_token);
        assert_eq!(epoch, 1);
        let reused1 = pool.allocate().expect("clean reuse s1");
        assert_eq!(reused1.base, s1.base);
        assert!(!reused1.needs_tlb_barrier);
        let reused2 = pool.allocate().expect("dirty reuse s2");
        assert_eq!(reused2.base, s2.base);
        assert!(reused2.needs_tlb_barrier);

        // Custom range validation.
        assert!(VaSlicePool::with_range(0x1000, DEFAULT_VA_SLICE_SIZE).is_none());
        assert!(VaSlicePool::with_range(DEFAULT_VA_SLICE_BASE, 4096).is_none());
        let custom = VaSlicePool::with_range(0x0000_0400_0000_0000, 64 * 1024 * 1024 * 1024)
            .expect("valid custom pool");
        assert_eq!(custom.slice_size(), 64 * 1024 * 1024 * 1024);
    }

    #[test]
    fn per_process_cpu_mask_disjoint_across_concurrent_processes() {
        let mut table = ProcessTable::new();
        let parent = table
            .spawn(SpawnSpec::new("firefox.exe", "firefox.exe"))
            .unwrap()
            .pid;
        let content = table
            .spawn(SpawnSpec::new("firefox.exe", "-contentproc"))
            .unwrap()
            .pid;

        // Parent runs two threads on CPU 1 and one thread on CPU 2.
        {
            let p = table.get(parent).unwrap();
            assert!(p.enter_cpu(1)); // newly joined
            assert!(!p.enter_cpu(1)); // second thread on same CPU
            assert!(p.enter_cpu(2));
            assert_eq!(p.active_threads_on_cpu(1), 2);
            assert_eq!(p.active_cpu_mask(), (1u64 << 1) | (1u64 << 2));
        }

        // Content process runs on CPUs 4 and 5 — completely disjoint mask!
        {
            let c = table.get(content).unwrap();
            assert!(c.enter_cpu(4));
            assert!(c.enter_cpu(5));
            assert_eq!(c.active_cpu_mask(), (1u64 << 4) | (1u64 << 5));
        }

        let parent_mask = table.get(parent).unwrap().active_cpu_mask();
        let content_mask = table.get(content).unwrap().active_cpu_mask();
        assert_eq!(parent_mask & content_mask, 0);

        // First thread leaving CPU 1 keeps bit 1 set; second clears it.
        {
            let p = table.get(parent).unwrap();
            assert!(!p.leave_cpu(1));
            assert_eq!(p.active_cpu_mask(), (1u64 << 1) | (1u64 << 2));
            assert!(p.leave_cpu(1));
            assert_eq!(p.active_cpu_mask(), 1u64 << 2);
            // Extra leave is a safe no-op.
            assert!(!p.leave_cpu(1));
            // Shootdown mask still includes CPU 1 until local flush is noted.
            assert_eq!(p.shootdown_mask(), (1u64 << 1) | (1u64 << 2));
            p.note_cpu_tlb_flushed(1);
            assert_eq!(p.shootdown_mask(), 1u64 << 2);
            // reset_tlb_resident_to_active with partial flushed_mask preserves CPUs not flushed.
            assert!(p.enter_cpu(3));
            assert!(p.leave_cpu(3));
            assert_eq!(p.shootdown_mask(), (1u64 << 2) | (1u64 << 3));
            p.reset_tlb_resident_to_active(1u64 << 2);
            assert_eq!(p.shootdown_mask(), (1u64 << 2) | (1u64 << 3));
            p.reset_tlb_resident_to_active(1u64 << 3);
            assert_eq!(p.shootdown_mask(), 1u64 << 2);
        }
    }

    #[test]
    fn handle_inheritance_and_cross_process_duplicate_handle() {
        let mut table = ProcessTable::new();
        let parent = table
            .spawn(SpawnSpec::new("parent.exe", "parent.exe"))
            .unwrap()
            .pid;

        let obj_file = KernelObjectId::from_raw(0x0500_0000_0000_0001);
        let obj_pipe_r = KernelObjectId::from_raw(0x0300_0000_0000_0002);
        let obj_event = KernelObjectId::from_raw(0x0500_0000_0000_0003);

        let (h_file, h_pipe_r, h_event) = {
            let p = table.get_mut(parent).unwrap();
            let h1 = p
                .handles
                .insert(
                    obj_file,
                    ObjectKind::File,
                    HandleRights::GENERIC_READ,
                    HandleFlags::NONE,
                )
                .unwrap();
            let h2 = p
                .handles
                .insert(
                    obj_pipe_r,
                    ObjectKind::PipeRead,
                    HandleRights::GENERIC_READ,
                    HandleFlags::INHERIT,
                )
                .unwrap();
            let h3 = p
                .handles
                .insert(
                    obj_event,
                    ObjectKind::Event,
                    HandleRights::SYNCHRONIZE,
                    HandleFlags::INHERIT.union(HandleFlags::PROTECT_FROM_CLOSE),
                )
                .unwrap();
            (h1, h2, h3)
        };

        // Child spawns with bInheritHandles = TRUE: inherits h_pipe_r and h_event
        // at their EXACT numeric handle values, but NOT non-inheritable h_file.
        let mut child_spec = SpawnSpec::new("child.exe", "child.exe");
        child_spec.parent_pid = Some(parent);
        child_spec.inherit_handles = true;
        let child_out = table.spawn(child_spec).unwrap();
        let child = child_out.pid;
        assert_eq!(
            child_out.inherited_objects,
            vec![
                (obj_pipe_r, ObjectKind::PipeRead),
                (obj_event, ObjectKind::Event),
            ]
        );
        {
            let c = table.get(child).unwrap();
            assert!(c.handles.get(h_file).is_none());
            assert_eq!(c.handles.get(h_pipe_r).unwrap().object_id, obj_pipe_r);
            assert_eq!(c.handles.get(h_event).unwrap().object_id, obj_event);
            // Future inserts in child reuse gap at h_file (slot 0) without colliding.
        }
        let reused_gap = table
            .get_mut(child)
            .unwrap()
            .handles
            .insert(
                KernelObjectId::from_raw(0x0500_0000_0000_0099),
                ObjectKind::Mutex,
                HandleRights::SYNCHRONIZE,
                HandleFlags::NONE,
            )
            .unwrap();
        assert_eq!(reused_gap, h_file);

        // PROTECT_FROM_CLOSE blocks CloseHandle AND DUPLICATE_CLOSE_SOURCE.
        assert_eq!(
            table.get_mut(parent).unwrap().handles.close(h_event),
            Err(ProcessError::HandleProtected)
        );
        assert_eq!(
            table.duplicate_handle(
                parent,
                h_event,
                child,
                HandleRights::NONE,
                false,
                DUPLICATE_SAME_ACCESS | DUPLICATE_CLOSE_SOURCE,
            ),
            Err(ProcessError::HandleProtected)
        );

        // Cross-process DuplicateHandle with DUPLICATE_SAME_ACCESS + DUPLICATE_CLOSE_SOURCE.
        let dup = table
            .duplicate_handle(
                parent,
                h_file,
                child,
                HandleRights::NONE,
                true,
                DUPLICATE_SAME_ACCESS | DUPLICATE_CLOSE_SOURCE,
            )
            .unwrap();
        assert!(dup.closed_source);
        assert_eq!(dup.refcount_delta, 0);
        assert_eq!(dup.object_id, obj_file);
        assert_eq!(dup.rights, HandleRights::GENERIC_READ);
        assert!(dup.flags.is_inheritable());
        assert!(table.get(parent).unwrap().handles.get(h_file).is_none());
        assert_eq!(
            table.get(child).unwrap().handles.get(dup.handle).unwrap().object_id,
            obj_file
        );

        // Cross-process DuplicateHandle on GetCurrentProcess() pseudo-handle.
        let proc_dup = table
            .duplicate_handle(
                parent,
                CURRENT_PROCESS_HANDLE,
                child,
                HandleRights::SYNCHRONIZE,
                false,
                DUPLICATE_CLOSE_SOURCE, // no-op on pseudo-handle
            )
            .unwrap();
        assert!(!proc_dup.closed_source);
        assert_eq!(proc_dup.refcount_delta, 1);
        assert_eq!(proc_dup.kind, ObjectKind::Process(parent));
        assert_eq!(proc_dup.rights, HandleRights::SYNCHRONIZE);
    }

    #[test]
    fn anonymous_and_named_pipes_wraparound_eof_broken_pipe_and_peek() {
        // Direct PipeChannel ring-buffer wrap-around test (capacity 8).
        let mut ch = PipeChannel::new(8).unwrap();
        assert_eq!(ch.read(&mut [0u8; 4]), Err(PipeError::WouldBlock));
        assert_eq!(ch.write(b"abcdef"), Ok(6));
        assert_eq!(ch.available(), 6);
        assert_eq!(ch.free_space(), 2);

        let mut peek_buf = [0u8; 4];
        assert_eq!(ch.peek(&mut peek_buf), Ok(4));
        assert_eq!(&peek_buf, b"abcd");
        assert_eq!(ch.available(), 6); // peek did not consume

        let mut out = [0u8; 4];
        assert_eq!(ch.read(&mut out), Ok(4));
        assert_eq!(&out, b"abcd");

        // Write 6 more bytes -> wraps across end of 8-byte buffer.
        assert_eq!(ch.write(b"12345678"), Ok(6));
        assert_eq!(ch.write(b"x"), Err(PipeError::WouldBlock));
        let mut all = [0u8; 8];
        assert_eq!(ch.read(&mut all), Ok(8));
        assert_eq!(&all, b"ef123456");

        // Close writer -> EOF once drained.
        assert!(!ch.close_write());
        assert_eq!(ch.read(&mut all), Err(PipeError::Eof));
        assert_eq!(ch.peek(&mut all), Err(PipeError::Eof));
        assert!(ch.close_read());

        // Close reader -> BrokenPipe on write.
        let mut ch2 = PipeChannel::new(16).unwrap();
        assert!(!ch2.close_read());
        assert_eq!(ch2.write(b"hello"), Err(PipeError::BrokenPipe));
        assert!(ch2.close_write());

        // PipeTable: anonymous + case-insensitive multi-instance named pipes.
        let mut pipes = PipeTable::new();
        let anon = pipes.create_anonymous_pipe(Some(32)).unwrap();
        assert_eq!(pipes.write(anon.write_object, b"ping"), Ok(4));
        let mut buf = [0u8; 8];
        assert_eq!(pipes.read(anon.read_object, &mut buf), Ok(4));
        assert_eq!(&buf[..4], b"ping");
        assert!(!pipes.close(anon.write_object).unwrap());
        assert_eq!(pipes.read(anon.read_object, &mut buf), Err(PipeError::Eof));
        assert!(pipes.close(anon.read_object).unwrap());
        assert_eq!(pipes.anonymous_count(), 0);

        let server_pid = ProcessId::from_parts(0, 4);
        let client_pid = ProcessId::from_parts(1, 4);

        let srv1 = pipes
            .create_named_pipe(r"\\.\pipe\Firefox.IPC.1", server_pid, 2, Some(64), Some(64))
            .unwrap();
        let srv2 = pipes
            .create_named_pipe(r"\\.\PIPE\firefox.ipc.1", server_pid, 2, Some(64), Some(64))
            .unwrap();
        // Third instance exceeds max_instances = 2.
        assert_eq!(
            pipes.create_named_pipe(r"\\.\pipe\firefox.ipc.1", server_pid, 2, None, None),
            Err(PipeError::LimitExceeded)
        );
        assert_eq!(
            pipes.read(srv1.server_object, &mut buf),
            Err(PipeError::NotConnected)
        );

        // Client connects using mixed-case path.
        let cli1 = pipes
            .connect_named_pipe(r"\\.\PiPe\FIREFOX.ipc.1", client_pid)
            .unwrap();
        assert_eq!(cli1.server_pid, server_pid);
        assert_eq!(
            pipes.named_pipe_server_pid(cli1.client_object),
            Some(server_pid)
        );
        assert_eq!(
            pipes.named_pipe_client_pid(srv1.server_object),
            Some(client_pid)
        );

        // Full-duplex exchange between server and client.
        assert_eq!(pipes.write(srv1.server_object, b"hello-child"), Ok(11));
        assert_eq!(pipes.write(cli1.client_object, b"hello-parent"), Ok(12));
        let mut rbuf = [0u8; 16];
        assert_eq!(pipes.read(cli1.client_object, &mut rbuf), Ok(11));
        assert_eq!(&rbuf[..11], b"hello-child");
        assert_eq!(pipes.read(srv1.server_object, &mut rbuf), Ok(12));
        assert_eq!(&rbuf[..12], b"hello-parent");

        // Second client connects to second listening instance; third gets NoInstances.
        let cli2 = pipes
            .connect_named_pipe(r"//./pipe/firefox.ipc.1", client_pid)
            .unwrap();
        assert_eq!(
            pipes.connect_named_pipe(r"\\.\pipe\firefox.ipc.1", client_pid),
            Err(PipeError::NoInstances)
        );

        // Cleanup reclaims instances only when both ends close.
        assert!(!pipes.close(cli1.client_object).unwrap());
        assert_eq!(
            pipes.read(srv1.server_object, &mut rbuf),
            Err(PipeError::Eof)
        );
        assert!(pipes.close(srv1.server_object).unwrap());
        assert!(!pipes.close(srv2.server_object).unwrap());
        assert!(pipes.close(cli2.client_object).unwrap());
        assert_eq!(pipes.named_instance_count(), 0);
        assert_eq!(
            pipes.connect_named_pipe(r"\\.\pipe\firefox.ipc.1", client_pid),
            Err(PipeError::NotFound)
        );
    }

    #[test]
    fn named_sections_global_local_resolution_and_refcount_cleanup() {
        let mut sections = SectionTable::new();

        // Create Local\MyShm (equivalent to unprefixed MyShm, case-insensitive).
        let created = sections
            .create(CreateSectionSpec {
                name: Some(String::from(r"Local\MyShm")),
                backing_va: 0x0000_0500_0000_0000,
                size: 65536,
                file_path: None,
                protect: 0x04, // PAGE_READWRITE
            })
            .unwrap();
        assert!(!created.already_exists);
        assert_eq!(sections.len(), 1);

        // Creating again with unprefixed mixed-case name opens the same section.
        let dup_create = sections
            .create(CreateSectionSpec {
                name: Some(String::from("myshm")),
                backing_va: 0x0000_0600_0000_0000,
                size: 4096,
                file_path: None,
                protect: 0x04,
            })
            .unwrap();
        assert!(dup_create.already_exists);
        assert_eq!(dup_create.id, created.id);
        assert_eq!(dup_create.backing_va, 0x0000_0500_0000_0000);
        assert_eq!(sections.get(created.id).unwrap().refcount, 2);

        // Global\MyShm is distinct from Local\MyShm.
        assert_eq!(sections.open(r"Global\MyShm"), Err(SectionError::NotFound));
        let global = sections
            .create(CreateSectionSpec {
                name: Some(String::from(r"GLOBAL\MyShm")),
                backing_va: 0x0000_0500_1000_0000,
                size: 131_072,
                file_path: None,
                protect: 0x04,
            })
            .unwrap();
        assert!(!global.already_exists);
        assert_ne!(global.id, created.id);

        // OpenFileMapping on Global\myshm increments refcount and maps zero-copy view.
        let opened = sections.open(r"global\myshm").unwrap();
        assert_eq!(opened, global.id);
        assert_eq!(sections.get(global.id).unwrap().refcount, 2);

        let view = sections.map_view(global.id, 4096, 8192).unwrap();
        assert_eq!(view.view_va, 0x0000_0500_1000_1000);
        assert_eq!(view.length, 8192);
        assert_eq!(sections.get(global.id).unwrap().refcount, 3);
        assert_eq!(sections.get(global.id).unwrap().active_views, 1);

        // Release both handles: section stays alive until the mapped view unmaps!
        assert!(sections.release(global.id).unwrap().is_none());
        assert!(sections.release(global.id).unwrap().is_none());
        assert_eq!(sections.get(global.id).unwrap().refcount, 1);

        let dropped = sections
            .unmap_view(global.id)
            .unwrap()
            .expect("last ref dropped on unmap");
        assert_eq!(dropped.id, global.id);
        assert_eq!(dropped.backing_va, 0x0000_0500_1000_0000);
        assert_eq!(sections.open(r"Global\MyShm"), Err(SectionError::NotFound));

        // Release Local\MyShm references and confirm full cleanup.
        assert!(sections.release(created.id).unwrap().is_none());
        assert!(sections.release(created.id).unwrap().is_some());
        assert!(sections.is_empty());
    }

    #[test]
    fn handle_flags_thread_pseudo_dup_std_handles_and_env() {
        let mut table = ProcessTable::new();
        let pid = table
            .spawn(SpawnSpec::new("postgres.exe", "postgres.exe -D data"))
            .unwrap()
            .pid;

        let h_sem = {
            let p = table.get_mut(pid).unwrap();
            assert!(p.std_handles.set(STD_OUTPUT_HANDLE, 0x2004));
            assert_eq!(p.std_handles.get(STD_OUTPUT_HANDLE), Some(0x2004));
            assert_eq!(p.std_handles.get(0), None);

            p.env_set("PGDATA", r"C:\pg\data");
            assert_eq!(p.env_get("pgdata"), Some(r"C:\pg\data"));
            p.env_set("pgdata", r"D:\pg\data");
            assert_eq!(p.env_get("PGDATA"), Some(r"D:\pg\data"));
            assert!(p.env_remove("PgData"));
            assert_eq!(p.env_get("PGDATA"), None);

            let h = p
                .handles
                .insert(
                    KernelObjectId::from_raw(0x0500_0000_0000_0042),
                    ObjectKind::Semaphore,
                    HandleRights::SYNCHRONIZE,
                    HandleFlags::NONE,
                )
                .unwrap();
            p.handles
                .set_flags(h, HandleFlags::PROTECT_FROM_CLOSE, HandleFlags::PROTECT_FROM_CLOSE)
                .unwrap();
            assert_eq!(p.handles.get_flags(h), Some(HandleFlags::PROTECT_FROM_CLOSE));
            assert_eq!(p.handles.close(h), Err(ProcessError::HandleProtected));
            p.handles
                .set_flags(h, HandleFlags::PROTECT_FROM_CLOSE, HandleFlags::NONE)
                .unwrap();
            h
        };

        // Same-process DuplicateHandle on GetCurrentThread() pseudo-handle.
        let tdup = table
            .duplicate_handle_for_thread(
                pid,
                CURRENT_THREAD_HANDLE,
                pid,
                HandleRights::THREAD_ALL_ACCESS,
                false,
                0,
                Some(1042),
            )
            .unwrap();
        assert_eq!(tdup.kind, ObjectKind::Thread(1042));
        assert_eq!(tdup.refcount_delta, 1);

        // Same-process DuplicateHandle with DUPLICATE_CLOSE_SOURCE closes original.
        let moved = table
            .duplicate_handle(
                pid,
                h_sem,
                pid,
                HandleRights::NONE,
                true,
                DUPLICATE_SAME_ACCESS | DUPLICATE_CLOSE_SOURCE,
            )
            .unwrap();
        assert!(moved.closed_source);
        assert_eq!(moved.refcount_delta, 0);
        assert!(table.get(pid).unwrap().handles.get(h_sem).is_none());
        assert!(table.get(pid).unwrap().handles.get(moved.handle).is_some());
    }

    #[test]
    fn pipe_refcount_duplication_and_named_pipe_drain_after_peer_close() {
        let mut pipes = PipeTable::new();
        let anon = pipes.create_anonymous_pipe(Some(32)).unwrap();

        // Simulate handle inheritance / duplication of the read end.
        pipes.add_ref(anon.read_object).unwrap();
        assert_eq!(pipes.write(anon.write_object, b"msg1"), Ok(4));
        // Closing one reader ref must NOT break the pipe while a second reader ref exists.
        assert!(!pipes.close(anon.read_object).unwrap());
        assert_eq!(pipes.write(anon.write_object, b"msg2"), Ok(4));

        let mut buf = [0u8; 16];
        assert_eq!(pipes.read(anon.read_object, &mut buf), Ok(8));
        assert_eq!(&buf[..8], b"msg1msg2");
        assert!(!pipes.close(anon.read_object).unwrap());
        assert_eq!(
            pipes.write(anon.write_object, b"late"),
            Err(PipeError::BrokenPipe)
        );
        assert!(pipes.close(anon.write_object).unwrap());

        // Named pipe: client writes then closes; server drains buffered bytes before Eof.
        let srv_pid = ProcessId::from_parts(2, 4);
        let cli_pid = ProcessId::from_parts(3, 4);
        let srv = pipes
            .create_named_pipe(r"\\.\pipe\steam.ipc", srv_pid, 4, Some(64), Some(64))
            .unwrap();
        assert_eq!(pipes.has_listening_instance(r"\\.\pipe\STEAM.IPC"), Ok(true));
        let cli = pipes
            .connect_named_pipe(r"\\.\pipe\steam.ipc", cli_pid)
            .unwrap();
        assert_eq!(pipes.has_listening_instance(r"\\.\pipe\steam.ipc"), Ok(false));

        assert_eq!(pipes.write(cli.client_object, b"final-packet"), Ok(12));
        assert!(!pipes.close(cli.client_object).unwrap());
        assert_eq!(
            pipes.named_pipe_state(srv.server_object),
            Some(NamedPipeState::Disconnected)
        );
        assert_eq!(pipes.read(srv.server_object, &mut buf), Ok(12));
        assert_eq!(&buf[..12], b"final-packet");
        assert_eq!(pipes.read(srv.server_object, &mut buf), Err(PipeError::Eof));
        assert_eq!(
            pipes.write(srv.server_object, b"reply"),
            Err(PipeError::BrokenPipe)
        );
        assert!(pipes.close(srv.server_object).unwrap());
        assert_eq!(pipes.named_instance_count(), 0);

        // Single-instance reusable named pipe server: DisconnectNamedPipe + reconnect.
        let srv_reuse = pipes
            .create_named_pipe(r"\\.\pipe\pg.reuse", srv_pid, 1, Some(64), Some(64))
            .unwrap();
        let c1 = pipes
            .connect_named_pipe(r"\\.\pipe\pg.reuse", cli_pid)
            .unwrap();
        assert_eq!(pipes.write(c1.client_object, b"req1"), Ok(4));
        assert_eq!(pipes.read(srv_reuse.server_object, &mut buf), Ok(4));
        assert_eq!(&buf[..4], b"req1");
        pipes.disconnect_named_pipe(srv_reuse.server_object).unwrap();
        assert_eq!(
            pipes.named_pipe_state(srv_reuse.server_object),
            Some(NamedPipeState::Disconnected)
        );
        pipes.reconnect_named_pipe(srv_reuse.server_object).unwrap();
        assert_eq!(
            pipes.named_pipe_state(srv_reuse.server_object),
            Some(NamedPipeState::Listening)
        );
        let c2 = pipes
            .connect_named_pipe(r"\\.\pipe\pg.reuse", cli_pid)
            .unwrap();
        assert_eq!(pipes.write(c2.client_object, b"req2"), Ok(4));
        assert_eq!(pipes.read(srv_reuse.server_object, &mut buf), Ok(4));
        assert_eq!(&buf[..4], b"req2");
        assert!(!pipes.close(c2.client_object).unwrap());
        assert!(pipes.close(srv_reuse.server_object).unwrap());
        assert_eq!(pipes.named_instance_count(), 0);
    }
}

/// Win64 threads may execute on pooled host workers. Cancellation follows
/// the guest tid until retirement, never the reusable host worker.
#[derive(Default)]
pub struct ChildThreads {
    owners: BTreeMap<u64, u32>,
    stopping: alloc::collections::BTreeSet<u64>,
}

impl ChildThreads {
    pub fn register(&mut self, pid: u32, tid: u64) {
        self.owners.insert(tid, pid);
    }

    pub fn stop(&mut self, pid: u32) -> Vec<u64> {
        let mut wake = Vec::new();
        for (&tid, &owner) in &self.owners {
            if owner == pid && self.stopping.insert(tid) {
                wake.push(tid);
            }
        }
        wake
    }

    pub fn live_threads(&self, pid: u32) -> usize {
        self.owners.values().filter(|&&owner| owner == pid).count()
    }

    pub fn cancelled(&self, tid: u64) -> bool {
        self.stopping.contains(&tid)
    }

    pub fn has_cancellations(&self) -> bool {
        !self.stopping.is_empty()
    }

    pub fn retire(&mut self, tid: u64) -> Option<u32> {
        let pid = self.owners.remove(&tid)?;
        if self.stopping.remove(&tid) && !self.owners.values().any(|&owner| owner == pid) {
            Some(pid)
        } else {
            None
        }
    }
}

#[test]
fn closing_child_cancels_only_its_threads_and_retires_once() {
    let mut group = ChildThreads::default();
    group.register(101, 1002);
    group.register(101, 1003);
    assert_eq!(group.live_threads(101), 2);
    group.register(102, 1004);
    assert_eq!(group.stop(101), [1002, 1003]);
    assert!(group.stop(101).is_empty());
    assert!(group.cancelled(1003));
    assert!(!group.cancelled(1004));
    assert_eq!(group.retire(1002), None);
    assert!(group.has_cancellations());
    assert_eq!(group.retire(1003), Some(101));
    assert_eq!(group.retire(1003), None);
    assert!(!group.has_cancellations());
    assert_eq!(group.retire(1004), None);
}
