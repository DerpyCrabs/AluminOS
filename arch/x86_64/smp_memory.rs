//! Real shared-owner mapping/fault gate. CPU0 is the only reporter, never an
//! alternate mapper. All homes mutate the same production HostMappings owner.
use super::{
    Boot, CAPACITY, CPUS,
    probe::{self, Access},
    ticks,
};
use crate::arch::memory::owned::{Access as Permission, Layout};
use core::{
    fmt::Write,
    mem::ManuallyDrop,
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
};
const ROUNDS: u64 = 256;
static STARTED: AtomicBool = AtomicBool::new(false);
static FAILED: AtomicBool = AtomicBool::new(false);
static PHASE: [AtomicU64; CAPACITY] = [const { AtomicU64::new(0) }; CAPACITY];
static ADDRESSES: [AtomicU64; CAPACITY] = [const { AtomicU64::new(0) }; CAPACITY];
static BASELINE: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
static COUNTS: [[AtomicU64; 8]; CAPACITY] = [const { [const { AtomicU64::new(0) }; 8] }; CAPACITY];
static FIRST_OWNER: AtomicU64 = AtomicU64::new(u64::MAX);
static FIRST_WAITER: AtomicBool = AtomicBool::new(false);
pub(super) fn lock_event(cpu: usize, acquired: bool) {
    if !acquired {
        // A waiter may arrive before the successful owner's observer publishes
        // FIRST_OWNER (simultaneous hardware). Its real CAS failure must still
        // satisfy the rendezvous; otherwise that interleaving would be lost.
        FIRST_WAITER.store(true, Ordering::Release);
    } else if FIRST_OWNER
        .compare_exchange(u64::MAX, cpu as u64, Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
    {
        let start = ticks();
        // Deliberately hold the first real owner until another vCPU is inside
        // its actual masked lock wait. This forces a known-point interleaving.
        while !FIRST_WAITER.load(Ordering::Acquire) {
            if ticks().wrapping_sub(start) > 5_000_000_000 {
                super::park_after_failure();
            }
            core::hint::spin_loop();
        }
    }
}
fn fail() -> Result<(), &'static str> {
    FAILED.store(true, Ordering::Release);
    Err("owned-memory gate failed")
}
fn barrier(cpu: usize, phase: u64, boot: &Boot) -> Result<(), &'static str> {
    PHASE[cpu].store(phase, Ordering::Release);
    let start = ticks();
    while PHASE[..boot.count]
        .iter()
        .any(|p| p.load(Ordering::Acquire) < phase)
    {
        if FAILED.load(Ordering::Acquire) {
            return Err("peer memory failure");
        }
        if ticks().wrapping_sub(start) > boot.hz * 30 {
            return fail();
        }
        core::hint::spin_loop();
    }
    if FAILED.load(Ordering::Acquire) {
        return Err("peer memory failure");
    }
    Ok(())
}
pub(super) fn initialize(boot: &Boot) {
    assert!(!STARTED.swap(true, Ordering::AcqRel));
    // One simultaneously live mapped lease per CPU, with up to two extent splits.
    boot.frames.reserve_extent_slots(2 * boot.count).expect("frame metadata capacity");
    let heap=crate::acpi_host::native::HostHeap::new(&crate::HEAP);
    assert!(heap.allocate(usize::MAX).is_err());
    assert_eq!(heap.live_allocations(),0);
    let (a, b, c) = boot.frames.availability();
    for (slot, value) in BASELINE.iter().zip([a as u64, b, c]) {
        slot.store(value, Ordering::Release);
    }
}
pub(super) fn run(cpu: usize, boot: &Boot) {
    let result = stress(cpu, boot);
    if result.is_err() {
        FAILED.store(true, Ordering::Release);
        CPUS[cpu].failed.store(200, Ordering::Release);
    }
}
fn observed(address: u64, write: bool) -> Result<Access, &'static str> {
    // SAFETY: only this fixture publishes authentic owned/retired VAs. All
    // readers finish their phase before protection/removal; backing is retained
    // until every CPU finishes the final fault phase, including failure paths.
    unsafe { probe::access(address, write) }
}
fn stress(cpu: usize, boot: &Boot) -> Result<(), &'static str> {
    let counts = &COUNTS[cpu];
    for round in 0..ROUNDS {
        let value = 0x40 ^ (cpu as u8) ^ (round as u8);
        let mut pages = boot.frames.allocate(1, 1).map_err(|_| "stress frames")?;
        pages.as_bytes_mut()[0] = value;
        counts[0].fetch_add(1, Ordering::Relaxed);
        let mut owner = boot
            .memory_maps()
            .map(pages, Layout::Guarded)
            .map_err(|_| "stress map")?;
        counts[1].fetch_add(1, Ordering::Relaxed);
        ADDRESSES[cpu].store(owner.address(), Ordering::Relaxed);
        let phase = round * 8;
        barrier(cpu, phase + 1, boot)?;
        let addresses: [u64; CAPACITY] =
            core::array::from_fn(|i| ADDRESSES[i].load(Ordering::Acquire));
        for (home, address) in addresses[..boot.count].iter().copied().enumerate() {
            let expected = Access::Value(0x40 ^ (home as u8) ^ (round as u8));
            if observed(address, false)? != expected || observed(address, true)? != expected {
                return fail();
            }
            counts[4].fetch_add(1, Ordering::Relaxed);
        }
        barrier(cpu, phase + 2, boot)?;
        boot.memory_maps()
            .protect(&mut owner, Permission::ReadOnly)
            .map_err(|_| "stress RO")?;
        counts[2].fetch_add(1, Ordering::Relaxed);
        barrier(cpu, phase + 3, boot)?;
        for address in addresses[..boot.count].iter().copied() {
            if observed(address, true)? != Access::ProtectionFault {
                return fail();
            }
            counts[5].fetch_add(1, Ordering::Relaxed);
        }
        barrier(cpu, phase + 4, boot)?;
        boot.memory_maps()
            .protect(&mut owner, Permission::ReadWrite)
            .map_err(|_| "stress RW")?;
        counts[2].fetch_add(1, Ordering::Relaxed);
        barrier(cpu, phase + 5, boot)?;
        for (home, address) in addresses[..boot.count].iter().copied().enumerate() {
            if observed(address, true)? != Access::Value(0x40 ^ (home as u8) ^ (round as u8)) {
                return fail();
            }
            counts[6].fetch_add(1, Ordering::Relaxed);
        }
        barrier(cpu, phase + 6, boot)?;
        let retired = ManuallyDrop::new(boot.memory_maps().unmap(owner).map_err(|_| "stress unmap")?);
        counts[3].fetch_add(1, Ordering::Relaxed);
        barrier(cpu, phase + 7, boot)?;
        for address in addresses[..boot.count].iter().copied() {
            if observed(address, false)? != Access::TranslationFault {
                return fail();
            }
            counts[7].fetch_add(1, Ordering::Relaxed);
        }
        barrier(cpu, phase + 8, boot)?;
        // No raw access can follow the final phase. Only now may these genuine
        // Pages return to Frames; on every earlier failure ManuallyDrop retains.
        drop(ManuallyDrop::into_inner(retired));
    }
    Ok(())
}
pub(super) fn report(boot: &Boot, out: &mut impl Write) -> Result<(), &'static str> {
    if FAILED.load(Ordering::Acquire) {
        return Err("concurrent owned-memory/fault gate failed");
    }
    for cpu in 0..boot.count {
        let c = COUNTS[cpu].each_ref().map(|v| v.load(Ordering::Acquire));
        if c != [
            ROUNDS,
            ROUNDS,
            ROUNDS * 2,
            ROUNDS,
            ROUNDS * boot.count as u64,
            ROUNDS * boot.count as u64,
            ROUNDS * boot.count as u64,
            ROUNDS * boot.count as u64,
        ] {
            return Err("memory count mismatch");
        }
        writeln!(out,"AluminOS: X86-MEM CPU id={cpu} allocations={} maps={} protects={} unmaps={} primed={} ro-faults={} rw-restored={} unmap-faults={}",c[0],c[1],c[2],c[3],c[4],c[5],c[6],c[7]).map_err(|_|"console")?;
    }
    let (a, b, c) = boot.frames.availability();
    if [a as u64, b, c] != BASELINE.each_ref().map(|v| v.load(Ordering::Acquire)) {
        return Err("physical backing not restored");
    }
    let waits: u64 = CPUS[..boot.count]
        .iter()
        .map(|cpu| cpu.nmi_wait.load(Ordering::Acquire))
        .sum();
    if waits == 0 {
        return Err("no NMI completed during actual mapping-lock wait");
    }
    writeln!(
        out,
        "AluminOS: X86-MEM WAIT nmi-while-locked={waits} forced-interleaving=true"
    )
    .map_err(|_| "console")?;
    let metrics = boot.memory_maps().metrics();
    writeln!(out,"AluminOS: X86-MEM PASS cpus={} rounds={ROUNDS} backing=restored owner=shared transactions={} contended={}",boot.count,metrics[0],metrics[1]).map_err(|_|"console")?;
    Ok(())
}
