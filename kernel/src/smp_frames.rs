//! Focused heap, physical and mapped-owner stress; no Host admission (ADR0116).
#![forbid(unsafe_code)]
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use crate::frame_owner::{Frames, Pages};
use crate::arch::memory::host::HostMappings;
const CPUS: usize = 4;
pub const ROUNDS: u64 = 256;
static ALLOCATIONS: spin::Mutex<Option<crate::acpi_host::AllocationLedger>> = spin::Mutex::new(None);
pub fn initialize_ledger() { *ALLOCATIONS.lock() = Some(crate::acpi_host::AllocationLedger::new()); }
pub fn finish_ledger() -> bool {
    let ledger = ALLOCATIONS.lock().take();
    ledger.is_some_and(|ledger| ledger.len() == 0)
}
static CLOCK: spin::Mutex<Option<crate::arch::time::CounterReader>> = spin::Mutex::new(None);
static CLOCK_SAMPLES: [AtomicU64; CPUS] = [const { AtomicU64::new(0) }; CPUS];
pub fn initialize_clock() -> Result<(), &'static str> {
    fn shared<T: Send + Sync>() {}
    shared::<crate::arch::time::CounterReader>();
    *CLOCK.lock() = Some(crate::arch::time::CounterReader::for_current().map_err(|_| "clock admission")?);
    Ok(())
}
static START: AtomicBool = AtomicBool::new(false);
static FAILED: AtomicBool = AtomicBool::new(false);
static FAILURE: spin::Mutex<Option<(usize, &'static str)>> = spin::Mutex::new(None);
pub fn failure() -> Option<(usize, &'static str)> { *FAILURE.lock() }
static PHASE: [AtomicU64; CPUS] = [const { AtomicU64::new(0) }; CPUS];
static HEAP_ROUNDS: [AtomicU64; CPUS] = [const { AtomicU64::new(0) }; CPUS];
static DONE: [AtomicBool; CPUS] = [const { AtomicBool::new(false) }; CPUS];

pub fn heap_rounds(id: usize) -> u64 { HEAP_ROUNDS[id].load(Ordering::Acquire) }

#[repr(align(256))]
#[derive(Clone)]
struct Aligned([u8; 256]);

pub fn start() { START.store(true, Ordering::Release); }
pub fn finished() -> bool { DONE.iter().all(|done| done.load(Ordering::Acquire)) }
pub fn passed() -> bool { finished() && !FAILED.load(Ordering::Acquire) }

fn wait(mut ready: impl FnMut() -> bool, ticks: fn() -> u64, frequency: u64) -> Result<(), &'static str> {
    let begin = ticks();
    while !ready() {
        if FAILED.load(Ordering::Acquire) { return Err("frame peer failed"); }
        if ticks().wrapping_sub(begin) > frequency * 5 { return Err("frame phase timeout"); }
        core::hint::spin_loop();
    }
    Ok(())
}
pub(crate) fn barrier(id: usize, phase: u64, ticks: fn() -> u64, frequency: u64) -> Result<(), &'static str> {
    PHASE[id].store(phase, Ordering::Release);
    wait(|| PHASE.iter().all(|p| p.load(Ordering::Acquire) >= phase), ticks, frequency)
}
pub fn run(id: usize, frames: &'static Frames, local: &HostMappings, ticks: fn() -> u64, frequency: u64) {
    let result = exercise(id, frames, local, ticks, frequency);
    if let Err(reason) = result {
        FAILURE.lock().get_or_insert((id, reason));
        FAILED.store(true, Ordering::Release);
    }
    DONE[id].store(true, Ordering::Release);
}
fn exercise(id: usize, frames: &'static Frames, local: &HostMappings, ticks: fn() -> u64, frequency: u64) -> Result<(), &'static str> {
    wait(|| START.load(Ordering::Acquire), ticks, frequency)?;
    let clock = CLOCK.lock().ok_or("shared counter absent")?;
    if clock.frequency() != frequency { return Err("shared counter frequency"); }
    for round in 0..ROUNDS {
        let value = pattern(id, round, 0);
        let size = 1 + (round as usize * 257 + id * 503) % 16384;
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(size).map_err(|_| "heap byte allocation")?;
        bytes.resize(size, value);
        let mut aligned = Vec::new();
        aligned.try_reserve_exact(2).map_err(|_| "heap aligned allocation")?;
        aligned.resize(2, Aligned([value; 256]));
        if aligned.as_ptr() as usize % 256 != 0 { return Err("heap alignment"); }
        {
            let mut guard = ALLOCATIONS.lock();
            let ledger = guard.as_mut().ok_or("allocation ledger absent")?;
            ledger.reserve(2).map_err(|_| "allocation ledger reserve")?;
            ledger.record(bytes.as_ptr() as usize, size);
            ledger.record(aligned.as_ptr() as usize, 512);
        }
        let mut owners: [Option<Pages<'_>>; 16] = core::array::from_fn(|_| None);
        for (item, slot) in owners.iter_mut().enumerate() {
            let mut pages = frames.allocate(1 + (id as u64 + round + item as u64) % 8,
                1 << ((id + item) % 4)).map_err(|_| "frame allocation")?;
            if pages.as_bytes().iter().any(|&b| b != 0) { return Err("frame zeroing"); }
            pages.as_bytes_mut().fill(pattern(id, round, item));
            *slot = Some(pages);
        }
        CLOCK_SAMPLES[id].store(clock.now_ns().map_err(|_| "shared counter read")?, Ordering::Release);
        barrier(id, 3 * round + 1, ticks, frequency)?;
        let now = clock.now_ns().map_err(|_| "shared counter read")?;
        if CLOCK_SAMPLES.iter().any(|sample| sample.load(Ordering::Acquire) > now) {
            return Err("shared counter precedes published peer timestamp");
        }
        if bytes.iter().any(|&b| b != value)
            || aligned.iter().any(|entry| entry.0.iter().any(|&b| b != value)) {
            return Err("heap contents changed");
        }
        for (item, owner) in owners.iter().enumerate() {
            let owner = owner.as_ref().ok_or("frame owner absent")?;
            if owner.as_bytes().iter().any(|&b| b != pattern(id, round, item)) {
                return Err("frame contents changed");
            }
        }
        // All CPUs finish their reads before any of these leases may be reused.
        barrier(id, 3 * round + 2, ticks, frequency)?;
        {
            let mut guard = ALLOCATIONS.lock();
            let ledger = guard.as_mut().ok_or("allocation ledger absent")?;
            if ledger.remove(bytes.as_ptr() as usize, size + 1).is_ok() {
                return Err("allocation ledger wrong size accepted");
            }
            ledger.remove(bytes.as_ptr() as usize, size).map_err(|_| "allocation ledger byte removal")?;
            ledger.remove(aligned.as_ptr() as usize, 512).map_err(|_| "allocation ledger aligned removal")?;
            if ledger.remove(bytes.as_ptr() as usize, size).is_ok() {
                return Err("allocation ledger duplicate removal accepted");
            }
        }
        drop(owners);
        drop(bytes);
        drop(aligned);
        HEAP_ROUNDS[id].fetch_add(1, Ordering::Release);
        barrier(id, 3 * round + 3, ticks, frequency)?;
    }
    crate::arch::smp_memory::exercise(id, frames, local, ticks, frequency)?;
    crate::arch::smp_surfaces::exercise(id, ticks, frequency)?;
    crate::arch::smp_masks::exercise(id, ticks, frequency)?;
    admission_exercise(id, ticks, frequency)?;
    crate::arch::smp_heap::exercise(id, ticks, frequency)?;
    crate::arch::smp_files::exercise(id, ticks, frequency)?;
    crate::arch::smp_threads::exercise(id, ticks, frequency)?;
    crate::arch::smp_executor::exercise(id, ticks, frequency)?;
    crate::arch::smp_waits::exercise(id, ticks, frequency)?;
    crate::arch::smp_admission::exercise(id, ticks, frequency)?;
    crate::arch::smp_personality::exercise(id, ticks, frequency)
}
fn pattern(id: usize, round: u64, item: usize) -> u8 {
    (1 + ((id * 16 + item + round as usize) % 255)) as u8
}

static ADMISSION: crate::acpi_host::HostAdmission = crate::acpi_host::HostAdmission::new();
static ADMISSION_ROUNDS: [AtomicU64; CPUS] = [const { AtomicU64::new(0) }; CPUS];
pub fn admission_rounds(id: usize) -> u64 { ADMISSION_ROUNDS[id].load(Ordering::Acquire) }
fn admission_exercise(id: usize, ticks: fn() -> u64, frequency: u64) -> Result<(), &'static str> {
    let cpu = crate::arch::runtime::current_cpu_index().ok_or("shared Host CPU admission")?;
    if cpu != id { return Err("shared Host CPU identity"); }
    for round in 0..ROUNDS {
        let phase = 16 * ROUNDS + 4 * round;
        let device = if id == 0 { Some(ADMISSION.enter().ok_or("device admission")?) } else { None };
        barrier(id, phase + 1, ticks, frequency)?;
        if ADMISSION.shared_read_allowed(cpu) != (id != 0)
            || ADMISSION.shared_mapping_allowed(cpu) != (id != 0) {
            return Err("device State blocks independent CPU or permits reentry");
        }
        barrier(id, phase + 2, ticks, frequency)?;
        if let Some(device) = device { device.publish_foreground(false); }
        barrier(id, phase + 3, ticks, frequency)?;
        if !ADMISSION.shared_read_allowed(cpu)
            || ADMISSION.shared_mapping_allowed(cpu) != (id != 0) {
            return Err("callback shared-service admission");
        }
        barrier(id, phase + 4, ticks, frequency)?;
        ADMISSION_ROUNDS[id].fetch_add(1, Ordering::Release);
    }
    if id == 0 { ADMISSION.poison(); }
    barrier(id, 20 * ROUNDS + 1, ticks, frequency)?;
    if ADMISSION.shared_read_allowed(cpu) || ADMISSION.shared_mapping_allowed(cpu) {
        return Err("shared Host poison ignored");
    }
    Ok(())
}
