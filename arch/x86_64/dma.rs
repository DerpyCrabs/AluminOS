//! x86 coherent DMA facade. Active proves WB through PAT/MTRR and alias checks.
use crate::dma::Error;
/// Called only while CpuBuffer exclusively owns initialized Normal WB pages.
/// CPUID controls both instruction admission and the cache-line stride.
pub(crate) fn clean_owned_pages(bytes:&mut [u8])->Result<(),Error> {
    let features=core::arch::x86_64::__cpuid(1);
    if features.edx&(1<<19)==0 {return Err(Error::Platform);}
    let line=((features.ebx>>8)&0xff) as usize*8;
    let range=crate::dma::clean_range(bytes.as_mut_ptr() as usize,bytes.len(),line)?;
    publish();
    // Independent cache lines can be flushed in parallel. The final MFENCE
    // completes the entire batch before the device can observe publication.
    if core::arch::x86_64::__cpuid(0).eax >= 7 &&
        core::arch::x86_64::__cpuid_count(7, 0).ebx & (1 << 23) != 0 {
        for address in range.step_by(line) {
            unsafe { core::arch::asm!("clflushopt [{}]", in(reg) address, options(nostack, preserves_flags)); }
        }
    } else {
        for address in range.step_by(line) {
            unsafe { core::arch::asm!("clflush [{}]", in(reg) address, options(nostack, preserves_flags)); }
        }
    }
    publish();
    Ok(())
}
/// Completion returned the whole allocation; no CPU dirty lines or device
/// accesses remain. CLFLUSH invalidates stale clean lines as well as writing back.
pub(crate) fn invalidate_owned_pages(bytes:&mut[u8])->Result<(),Error>{clean_owned_pages(bytes)}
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

pub(crate) fn write_scanout(surface: &mut [u8], input: &[u8]) -> Result<(), Error> {
    if surface.len() != input.len() { return Err(Error::Bounds); }
    if !surface.as_ptr().addr().is_multiple_of(64) || !surface.len().is_multiple_of(64) {
        return Err(Error::Bounds);
    }
    for (dst, src) in surface.chunks_exact_mut(16).zip(input.chunks_exact(16)) {
        // SAFETY: two complete words fit each chunk. MOVNTI accepts these
        // aligned destination words. The slices guarantee disjoint ownership.
        unsafe {
            core::arch::asm!(
                "mov {a:r}, [{src}]", "mov {b:r}, [{src}+8]",
                "movnti [{dst}], {a:r}", "movnti [{dst}+8], {b:r}",
                src=in(reg) src.as_ptr(), dst=in(reg) dst.as_mut_ptr(),
                a=out(reg) _, b=out(reg) _, options(nostack,preserves_flags)
            );
        }
    }
    publish();
    Ok(())
}

/// # Safety
/// Entry points into the retained cacheable VT-d context table. Before this
/// table is admitted, Translation::for_buffer calls clean_owned_pages on the
/// bootstrap CPU and requires its CLFSH capability check to succeed.
pub(crate) unsafe fn clean_context_entry(entry: *const u64) {
    unsafe { core::arch::x86_64::_mm_clflush(entry.cast()); }
}
