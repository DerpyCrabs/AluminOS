//! Native service boundary. See INTERFACE.md and ADR0021 for permanent ownership.
use core::{
    ptr::NonNull,
    sync::atomic::{AtomicU8, Ordering},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostError {
    Unavailable,
    Unsupported,
    NoMemory,
    Mapping,
    NotFound,
    Invalid,
    Timeout,
    Denied,
    Internal,
}
impl HostError {
    pub(crate) fn status(self) -> i32 {
        match self {
            Self::Unavailable => 14,
            Self::Unsupported => 8,
            Self::NoMemory => 2,
            Self::Mapping => 1,
            Self::NotFound => 6,
            Self::Invalid => 7,
            Self::Timeout => 18,
            Self::Denied => 20,
            Self::Internal => 10,
        }
    }
}
pub type Result<T> = core::result::Result<T, HostError>;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Width {
    U8,
    U16,
    U32,
}
impl Width {
    pub const fn bytes(self) -> usize {
        match self {
            Self::U8 => 1,
            Self::U16 => 2,
            Self::U32 => 4,
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PciAddress {
    pub segment: u16,
    pub bus: u8,
    device: u8,
    function: u8,
}
impl PciAddress {
    pub fn new(segment: u16, bus: u8, device: u8, function: u8) -> Result<Self> {
        if device > 31 || function > 7 {
            return Err(HostError::Invalid);
        }
        Ok(Self {
            segment,
            bus,
            device,
            function,
        })
    }
    pub fn device(self) -> u8 {
        self.device
    }
    pub fn function(self) -> u8 {
        self.function
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wait {
    Poll,
    Milliseconds(u16),
    Forever,
}
impl Wait {
    pub const fn from_millis(ms: u16) -> Self {
        match ms {
            0 => Self::Poll,
            65535 => Self::Forever,
            n => Self::Milliseconds(n),
        }
    }
}
macro_rules! id {
    ($($name:ident),*) => {$ (
        /// Host-owned identity, nonzero and unique among live objects of this kind.
        #[derive(Debug, PartialEq, Eq)]
        pub struct $name(pub core::num::NonZeroUsize);
    )*};
}
id!(PciDevice, IoRange, Semaphore, Spinlock, Interrupt, WorkItem);
#[derive(Debug, Clone, Copy)]
pub struct InterruptState(pub usize);
#[derive(Debug, Clone, Copy)]
pub enum WorkKind {
    GpeOnBootCpu,
    Notification,
}

/// A private firmware closure. Kernel implementations see no C handle or ABI.
#[derive(Clone, Copy)]
pub struct InterruptHandler {
    pub(crate) call: unsafe extern "C" fn(*mut core::ffi::c_void) -> u32,
    pub(crate) context: usize,
}
impl InterruptHandler {
    /// # Safety
    /// Invoke only while its registration is live, in the registered IRQ context.
    pub unsafe fn invoke(self) -> bool {
        unsafe { (self.call)(self.context as *mut _) != 0 }
    }
}
#[derive(Clone, Copy)]
pub struct Work {
    pub(crate) call: unsafe extern "C" fn(*mut core::ffi::c_void),
    pub(crate) context: usize,
}
impl Work {
    /// # Safety
    /// Invoke exactly once per accepted schedule, after dequeuing all item state.
    /// The invocation may free or reschedule its own item. Never touch it afterward.
    pub unsafe fn run(self) {
        unsafe { (self.call)(self.context as *mut _) }
    }
}

/// All methods are required: unsupported *fallible* services return Unsupported.
/// Infallible services must really work before installation; there are no defaults.
/// # Safety
/// Implementations uphold resource ownership, synchronization, hardware ordering,
/// IRQ/work quiescence and permanent lifetime requirements in INTERFACE.md.
/// Methods must not unwind across firmware. Concurrent calls are permitted.
pub unsafe trait Host: Sync {
    /// Return exclusive 16-byte-aligned storage; retain the allocation until free.
    fn allocate(&self, bytes: usize) -> Result<NonNull<u8>>;
    /// # Safety
    /// Pointer is a live allocation from this Host; bytes is its original size.
    unsafe fn free(&self, pointer: NonNull<u8>, bytes: usize);
    /// Authorize/map the exact physical span, preserving byte offset. Track leases
    /// including duplicate maps; reject conflicting cache aliases and retained RAM.
    fn map(&self, physical: u64, bytes: usize) -> Result<NonNull<u8>>;
    /// # Safety
    /// Releases one exact mapping returned by map, after its last use.
    unsafe fn unmap(&self, pointer: NonNull<u8>, bytes: usize);
    /// # Safety
    /// Pointer is within a live mapping. Apply architecture device ordering and
    /// exactly the requested width, never split accesses.
    unsafe fn memory_read(&self, pointer: NonNull<u8>, width: MemoryWidth) -> Result<u64>;
    /// # Safety
    /// Same mapping, alignment and ordering requirements as memory_read.
    unsafe fn memory_write(&self, pointer: NonNull<u8>, width: MemoryWidth, value: u64) -> Result<()>;
    fn pci_open(&self, address: PciAddress) -> Result<PciDevice>;
    fn pci_close(&self, device: PciDevice);
    fn pci_read(&self, device: &PciDevice, offset: usize, width: Width) -> Result<u32>;
    fn pci_write(&self, device: &PciDevice, offset: usize, width: Width, value: u32) -> Result<()>;
    fn io_map(&self, base: u64, bytes: usize) -> Result<IoRange>;
    fn io_unmap(&self, range: IoRange);
    fn io_read(&self, range: &IoRange, offset: usize, width: Width) -> Result<u32>;
    fn io_write(&self, range: &IoRange, offset: usize, width: Width, value: u32) -> Result<()>;
    fn now_ns(&self) -> u64;
    fn stall_us(&self, microseconds: u8);
    fn sleep_ms(&self, milliseconds: u64);
    fn thread_id(&self) -> core::num::NonZeroUsize;
    fn disable_interrupts(&self) -> InterruptState;
    fn restore_interrupts(&self, state: InterruptState);
    fn semaphore_create(&self, units: u32) -> Result<Semaphore>;
    fn semaphore_free(&self, semaphore: Semaphore);
    fn semaphore_wait(&self, semaphore: &Semaphore, timeout: Wait) -> Result<()>;
    fn semaphore_signal(&self, semaphore: &Semaphore);
    fn spinlock_create(&self) -> Result<Spinlock>;
    fn spinlock_free(&self, lock: Spinlock);
    fn spinlock_lock(&self, lock: &Spinlock) -> InterruptState;
    fn spinlock_unlock(&self, lock: &Spinlock, state: InterruptState);
    fn interrupt_install(&self, gsi: u32, handler: InterruptHandler) -> Result<Interrupt>;
    /// Mask/unregister and join all in-flight callbacks before returning success.
    fn interrupt_uninstall(&self, interrupt: &Interrupt) -> Result<()>;
    fn work_create(&self) -> Result<WorkItem>;
    fn work_free(&self, item: WorkItem);
    /// IRQ-safe, allocation-free and infallible: reserve capacity in work_create.
    fn work_schedule(&self, kind: WorkKind, item: &WorkItem, work: Work);
    /// Join IRQ callbacks first, then transitively all work they scheduled.
    fn work_completion(&self) -> Result<()>;
}

static STATE: AtomicU8 = AtomicU8::new(0);
static mut HOST: Option<&'static dyn Host> = None;
/// Install once before interpreter transition. No reset or replacement, even on
/// failure. This does not initialize uACPI or authorize firmware hardware access.
/// # Safety
/// Platform prerequisites have passed; Host and every backend remain live forever.
/// Serialize installation with early ACPI initialization and transition.
pub unsafe fn install(host: &'static dyn Host) -> Result<()> {
    STATE
        .compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire)
        .map_err(|_| HostError::Denied)?;
    unsafe {
        HOST = Some(host);
    }
    STATE.store(2, Ordering::Release);
    Ok(())
}
pub(crate) fn get() -> Result<&'static dyn Host> {
    if STATE.load(Ordering::Acquire) != 2 {
        return Err(HostError::Unavailable);
    }
    unsafe { HOST.ok_or(HostError::Unavailable) }
}
pub fn require_host() -> Result<()> {
    get().map(|_| ())
}
pub(crate) fn required() -> &'static dyn Host {
    get().expect("uACPI infallible callback without installed Host")
}

#[derive(Debug, Clone, Copy)]
pub enum MemoryWidth {
    U8,
    U16,
    U32,
    U64,
}
