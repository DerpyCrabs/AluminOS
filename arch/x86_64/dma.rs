//! x86 coherent DMA facade. Active proves WB through PAT/MTRR and alias checks.
pub use crate::dma::{CpuBuffer, DeviceBuffer, Direction, Domain, Error};
/// Conservative hardware + compiler ordering; no WC/non-temporal assumption.
pub fn publish() {
    unsafe { core::arch::asm!("mfence", options(nostack, preserves_flags)) }
}
pub fn acquire() {
    unsafe { core::arch::asm!("mfence", options(nostack, preserves_flags)) }
}
pub fn before_doorbell() {
    unsafe { core::arch::asm!("mfence", options(nostack, preserves_flags)) }
}
