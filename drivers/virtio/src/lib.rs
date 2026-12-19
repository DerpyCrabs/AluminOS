#![cfg_attr(not(test), no_std)]
//! Architecture-independent modern virtio PCI transport and split queues.
pub mod gpu;
pub mod sound;
pub mod block;
pub mod input;
pub mod net;
pub mod pci;
pub mod queue;
mod vq_ffi;

#[cfg(test)]
extern crate self as aluminos_virtio;
#[cfg(test)]
#[path = "../tests/support/mod.rs"]
mod model;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Backend,
    Bounds,
    Capability,
    Unsupported,
    ResetTimeout,
    Features,
    Status,
    Queue,
    Config,
    Busy,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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

/// Exclusive owner of an initialized, published coherent DMA allocation.
///
/// # Safety
/// Retain the authentic DeviceBuffer, backing pages and immutable admitted domain
/// for this requester. `address` must come from DeviceBuffer::address AFTER
/// CpuBuffer::publish, never a pointer cast, physical number or fabricated mapping.
/// No aliases or references into device-visible bytes may escape. Payload copies
/// require exclusive protocol ownership and retain publication/acquisition ordering. Scalar accesses
/// are volatile, bounded and aligned, converting little endian to/from host values.
/// Each returned allocation is disjoint. Ordering hooks perform the platform's DMA
/// publication/acquisition/MMIO barriers, not merely compiler fences. Drop must
/// quarantine live allocations. An error must not release published storage.
pub unsafe trait QueueMemory {
    fn len(&self) -> usize;
    fn address(&self) -> u64;
    fn read(&mut self, offset: usize, width: Width) -> Result<u64, Error>;
    fn write(&mut self, offset: usize, width: Width, value: u64) -> Result<(), Error>;
    /// Copy protocol-owned payload, never ring fields or live descriptors.
    /// Whole ranges must be validated before access; no DMA reference escapes.
    /// Word alignment keeps all adapters on the same bounded access contract.
    fn read_payload(&mut self, offset:usize, output:&mut [u8])->Result<(),Error> {
        payload_bounds(offset,output.len(),self.len())?;
        for (i,word) in output.chunks_exact_mut(4).enumerate(){word.copy_from_slice(&(self.read(offset+i*4,Width::U32)? as u32).to_le_bytes());}Ok(())
    }
    fn write_payload(&mut self, offset:usize, input:&[u8])->Result<(),Error> {
        payload_bounds(offset,input.len(),self.len())?;
        for (i,word) in input.chunks_exact(4).enumerate(){self.write(offset+i*4,Width::U32,u32::from_le_bytes(word.try_into().unwrap()) as u64)?;}Ok(())
    }
    fn fill_payload(&mut self,offset:usize,length:usize,value:u32)->Result<(),Error>{
        payload_bounds(offset,length,self.len())?;
        for at in (offset..offset+length).step_by(4){self.write(at,Width::U32,value as u64)?;}Ok(())
    }
    fn publish(&mut self);
    fn acquire(&mut self);
    fn before_doorbell(&mut self);
    /// Order notification-control stores before subsequent used-ring loads
    /// across the coherent DMA domain. Requires a full store-to-load barrier;
    /// publish (store-only) followed by acquire (load-only) is insufficient.
    fn notification_barrier(&mut self);
}

/// PCI/DMA adapter boundary. Values are host integers; register wire order is LE.
///
/// # Safety
/// Retain exclusive actual PCI Device, its bounded Bars and admitted DMA Domain;
/// borrowed backing owners must outlive the driver, including its quarantine.
/// Backing borrows must refer to permanently retained owners; merely forgetting
/// a borrowed adapter does not extend its owners' lifetimes. Memory decode must
/// already be enabled using Device::enable_memory, MSI/MSI-X disabled at
/// construction. Only an authenticated InterruptSetup transaction may enable
/// MSI-X later, before runtime ownership transfer.
/// No other actor may reset, reconfigure, submit or access these queues. Config
/// and BAR methods must use the genuine bounded handles (no reconstructed MMIO).
/// `allocate` returns zeroed, published storage for this same requester and retains
/// all allocations even if publication or subsequent allocation fails. `enable_dma`
/// must enable real admitted bus mastering or return an error, never claim success.
/// Backend errors must preserve owners. No IRQ success is implied by this trait.
pub unsafe trait Transport {
    type Memory: QueueMemory;
    /// Queue addresses are issued by a translating DMA domain.
    fn requires_access_platform(&self) -> bool { false }
    /// Optional bounded observation; must not change device or queue state.
    fn observe_block_read(&self, _phase:block::ReadPhase, _sector:u64, _bytes:usize) {}
    fn config_read(&mut self, offset: usize, width: Width) -> Result<u64, Error>;
    fn bar_len(&self, bar: u8) -> Option<u64>;
    fn bar_read(&mut self, bar: u8, offset: u64, width: Width) -> Result<u64, Error>;
    fn bar_write(&mut self, bar: u8, offset: u64, width: Width, value: u64) -> Result<(), Error>;
    fn allocate(&mut self, layout: queue::Layout) -> Result<Self::Memory, Error>;
    fn enable_dma(&mut self) -> Result<(), Error>;
}
/// Optional bootstrap interrupt setup. The associated route is supplied by the
/// platform's authentic controller admission, not a generic numeric message.
/// Each method must reject runtime/peer access and retain all owners on failure.
/// prepare leaves the PCI function masked and programs/readbacks its table;
/// activate removes that mask only after the core confirms event assignments.
pub trait InterruptSetup: Transport {
    type Route;
    fn prepare_interrupts(&mut self, route: &Self::Route) -> Result<u16, Error>;
    fn activate_interrupts(&mut self) -> Result<(), Error>;
}

pub(crate) fn payload_bounds(offset:usize,length:usize,capacity:usize)->Result<(),Error>{
    if offset%4!=0||length%4!=0||offset.checked_add(length).is_none_or(|end|end>capacity){Err(Error::Bounds)}else{Ok(())}
}
