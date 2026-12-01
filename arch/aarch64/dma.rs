//! ARM coherent DMA facade. Board admission, never the ISA, proves memory path.
use crate::dma::Error;
/// Called only while CpuBuffer exclusively owns initialized Normal WB pages.
pub(crate) fn clean_owned_pages(bytes:&mut [u8])->Result<(),Error> {
    let ctr:u64;
    // SAFETY: kernel takeover establishes nontrapping CTR/DC access, as for
    // the existing owned framebuffer clean path.
    unsafe {core::arch::asm!("mrs {}, ctr_el0",out(reg) ctr,options(nostack,preserves_flags));}
    let line=4usize<<((ctr>>16)&15);
    let range=crate::dma::clean_range(bytes.as_mut_ptr() as usize,bytes.len(),line)?;
    publish();
    for address in range.step_by(line) {
        // SAFETY: each line lies wholly in the exclusively owned RAM pages.
        unsafe {core::arch::asm!("dc cvac, {}",in(reg) address,options(nostack,preserves_flags));}
    }
    before_doorbell(); // Complete all cleans to PoC before transferring ownership.
    Ok(())
}
pub(crate) fn invalidate_owned_pages(bytes:&mut[u8])->Result<(),Error>{
    let ctr:u64;
    // SAFETY: same admitted EL1 cache-maintenance contract as clean_owned_pages.
    unsafe{core::arch::asm!("mrs {}, ctr_el0",out(reg) ctr,options(nostack,preserves_flags));}
    let line=4usize<<((ctr>>16)&15);
    let range=crate::dma::clean_range(bytes.as_mut_ptr() as usize,bytes.len(),line)?;
    before_doorbell();
    for address in range.step_by(line){
        // SAFETY: full allocation has returned to CPU ownership; cache lines
        // cannot contain another owner's data or concurrent device writes.
        unsafe{core::arch::asm!("dc civac, {}",in(reg) address,options(nostack,preserves_flags));}
    }
    before_doorbell();Ok(())
}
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

pub(crate) fn write_scanout(surface: &mut [u8], input: &[u8]) -> Result<(), Error> {
    if surface.len() != input.len() { return Err(Error::Bounds); }
    surface.copy_from_slice(input);
    clean_owned_pages(surface)
}

/// # Safety
/// Entry points into the retained cacheable VT-d context table.
pub(crate) unsafe fn clean_context_entry(entry: *const u64) {
    unsafe { core::arch::asm!("dc cvac, {}", "dsb osh", in(reg) entry, options(nostack)); }
}
