//! ARM coherent DMA facade. Board admission, never the ISA, proves memory path.
pub use crate::dma::{CpuBuffer, DeviceBuffer, Direction, Domain, Error};
/// Compiler memory clobber and outer-shareable write ordering to coherent DMA.
pub fn publish() {
    unsafe { core::arch::asm!("dmb oshst", options(nostack, preserves_flags)) }
}
/// Observed completion before subsequent normal-memory payload reads.
pub fn acquire() {
    unsafe { core::arch::asm!("dmb oshld", options(nostack, preserves_flags)) }
}
/// Conservative system completion of queue stores before Device MMIO doorbell.
pub fn before_doorbell() {
    unsafe { core::arch::asm!("dsb sy", options(nostack, preserves_flags)) }
}
