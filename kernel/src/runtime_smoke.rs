//! Genuine post-handoff mappings and native timer delivery; no arch dispatch/asm.
//! Unsafe-keyword ceiling: 3 (entry contract, owned runtime operations, alias I/O).
use crate::{
    arch::{memory::Active, runtime::Runtime},
    frame_owner::{Frames, Pages},
};
use aluminos_memory::{Mapping, MemoryKind, Permissions, VirtAddr, VirtRange};
use core::mem::ManuallyDrop;

const POLLS: usize = 20_000_000;
const ARM_NS: u64 = 10_000_000;

#[derive(Debug)]
pub enum Error {
    Allocation(crate::frame_owner::Error),
    Runtime(crate::arch::runtime::Error),
    InvalidMapping,
    InvalidClock,
    RootsChanged,
    Readback,
    Count { expected: u64, observed: u64 },
    Timeout,
}
impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Allocation(error) => write!(f, "allocation: {error:?}"),
            Self::Runtime(error) => write!(f, "runtime: {error:?}"),
            Self::Count { expected, observed } => write!(f, "timer count expected {expected}, observed {observed}"),
            error => write!(f, "{error:?}"),
        }
    }
}
#[derive(Debug)]
pub struct Evidence {
    pub frequency_hz: u64,
    pub baseline_count: u64,
    pub masked_count: u64,
    pub first_count: u64,
    pub second_count: u64,
    pub masked_elapsed_ticks: u64,
    pub alias_pages: u64,
    pub roots: [u64; 2],
}

// Even error/unwind while IRQs are enabled must return to masked bootstrap.
// Poisoned Runtime may reject cancellation, but mask_for_handoff always masks
// locally. The caller must fail closed and retain Runtime/Active on any error.
struct Cleanup<'a>(&'a mut Runtime);
impl Drop for Cleanup<'_> {
    fn drop(&mut self) {
        self.0.mask_for_handoff();
        let _ = self.0.cancel_timer();
    }
}

fn count(runtime: &Runtime, expected: u64) -> Result<u64, Error> {
    let observed = runtime.timer_count();
    if observed != expected {
        return Err(Error::Count { expected, observed });
    }
    Ok(observed)
}
fn deadline(runtime: &Runtime) -> Result<u64, Error> {
    runtime
        .now_ns()
        .map_err(Error::Runtime)?
        .checked_add(ARM_NS)
        .ok_or(Error::InvalidClock)
}
// Counter deadlines plus iteration ceilings; no waits depending on IRQ wakeup.
fn quiet(runtime: &Runtime, expected: u64, hz: u64) -> Result<u64, Error> {
    let start = runtime.now_ticks();
    for _ in 0..POLLS {
        count(runtime, expected)?;
        let elapsed = runtime
            .now_ticks()
            .checked_sub(start)
            .ok_or(Error::InvalidClock)?;
        if elapsed >= hz.div_ceil(50) {
            count(runtime, expected)?;
            return Ok(elapsed);
        }
        core::hint::spin_loop();
    }
    Err(Error::Timeout)
}
fn delivery(runtime: &Runtime, expected: u64, hz: u64) -> Result<u64, Error> {
    let start = runtime.now_ticks();
    for _ in 0..POLLS {
        let observed = runtime.timer_count();
        if observed > expected {
            return Err(Error::Count { expected, observed });
        }
        if observed == expected {
            return Ok(observed);
        }
        let elapsed = runtime
            .now_ticks()
            .checked_sub(start)
            .ok_or(Error::InvalidClock)?;
        if elapsed >= hz {
            return Err(Error::Timeout);
        }
        core::hint::spin_loop();
    }
    Err(Error::Timeout)
}
fn mapping(va: u64, page: &Pages<'_>) -> Result<Mapping, Error> {
    Mapping::new(
        VirtRange::new(VirtAddr::new(va), 4096).map_err(|_| Error::InvalidMapping)?,
        page.range(),
        Permissions::ReadWrite,
        MemoryKind::Normal,
    )
    .map_err(|_| Error::InvalidMapping)
}
// Private: called only after the exact alias was successfully published by run.
fn verify_alias(va: usize, page: &Pages<'_>, value: u64) -> Result<(), Error> {
    // SAFETY: aligned exclusive retained page, verified RW/NX alias. No HHDM
    // slice is live while these raw accesses occur; no other CPU/ISR uses it.
    unsafe {
        let start = core::ptr::with_exposed_provenance_mut::<u64>(va);
        start.write_volatile(value);
        start.add(511).write_volatile(!value);
        if start.read_volatile() != value || start.add(511).read_volatile() != !value {
            return Err(Error::Readback);
        }
    }
    if page.as_bytes()[..8] != value.to_ne_bytes()
        || page.as_bytes()[4088..] != (!value).to_ne_bytes()
    {
        return Err(Error::Readback);
    }
    Ok(())
}

/// Verify both controlled vector transitions once, immediately after initialize.
/// # Safety
/// Sole bootstrap CPU, incoming local mask is the fully masked initialize state,
/// no outstanding mask tokens/critical sections or other unmasked sources. Runtime
/// and Active are the same permanent owners; Frames belongs to that Active.
/// Reserve VAs 0x40002000 and 0x40003000 exclusively; no live display borrow.
/// All Runtime enable/restore/extend ownership and non-reentrancy contracts hold.
/// Retain Runtime, Active and all original/IRQ vector resources forever. On any
/// error stop this boot without retries; this function retains page leases even
/// on allocation/mapping/readback failure or unwind. Never reclaim these aliases.
/// Returns with local IRQs masked and timer cancelled/masked on the success path.
pub unsafe fn run(
    frames: &Frames,
    active: &mut Active,
    runtime: &mut Runtime,
) -> Result<Evidence, Error> {
    let cleanup = Cleanup(runtime);
    let runtime = &mut *cleanup.0;
    let incoming = runtime.disable_interrupts();
    let roots = active.roots();
    let hz = runtime.frequency_hz();
    if hz == 0 {
        return Err(Error::InvalidClock);
    }
    let baseline = count(runtime, 2)?;
    // Retain immediately, before any subsequent fallible operation/publication.
    let first = ManuallyDrop::new(frames.allocate(1, 1).map_err(Error::Allocation)?);
    let second = ManuallyDrop::new(frames.allocate(1, 1).map_err(Error::Allocation)?);
    let masked_map = mapping(0x4000_2000, &first)?;
    let enabled_map = mapping(0x4000_3000, &second)?;
    // SAFETY: genuine permanent leases, no slices/aliases lent, same active owner.
    // The sole CPU changes only its own mask; initial token is restored before
    // explicitly enabling, and IRQ handlers touch only permanent counter state.
    unsafe {
        runtime
            .extend_mapping(active, masked_map)
            .map_err(Error::Runtime)?;
        verify_alias(0x4000_2000, &first, 0x39a5_10fe_7824_cbd6)?;
        if active.roots() != roots {
            return Err(Error::RootsChanged);
        }
        runtime
            .arm_timer(deadline(runtime)?)
            .map_err(Error::Runtime)?;
        // This exceeds the fresh 10 ms compare deadline without delivery, proving
        // the mapping guard preserved the masked incoming state.
        let masked_ticks = quiet(runtime, baseline, hz)?;
        let masked = count(runtime, baseline)?;
        runtime
            .restore_interrupts(incoming)
            .map_err(Error::Runtime)?;
        runtime.enable_interrupts().map_err(Error::Runtime)?;
        let first_count = delivery(runtime, 3, hz)?;
        runtime.cancel_timer().map_err(Error::Runtime)?;

        // Enter the second mapping with IRQs enabled. Arm AFTER the guard: an
        // IRQ delivered before it could not prove that the guard restored IF/I.
        runtime
            .extend_mapping(active, enabled_map)
            .map_err(Error::Runtime)?;
        verify_alias(0x4000_3000, &second, 0xb460_7de2_195a_83cf)?;
        // The second extension must also preserve the earlier owned alias.
        verify_alias(0x4000_2000, &first, 0x39a5_10fe_7824_cbd6)?;
        if active.roots() != roots {
            return Err(Error::RootsChanged);
        }
        count(runtime, first_count)?;
        runtime
            .arm_timer(deadline(runtime)?)
            .map_err(Error::Runtime)?;
        let second_count = delivery(runtime, 4, hz)?;
        runtime.cancel_timer().map_err(Error::Runtime)?;
        // Also reject a duplicate delivery before handing back success evidence.
        quiet(runtime, second_count, hz)?;
        Ok(Evidence {
            frequency_hz: hz,
            baseline_count: baseline,
            masked_count: masked,
            first_count,
            second_count,
            masked_elapsed_ticks: masked_ticks,
            alias_pages: 2,
            roots,
        })
    }
}
