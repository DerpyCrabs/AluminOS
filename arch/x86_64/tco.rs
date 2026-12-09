//! Intel TCO v6 one-shot recovery lease for supervised trial boots.
use core::{arch::asm, sync::atomic::{AtomicU16, AtomicU64, Ordering}};

static ACTIVE: AtomicU16 = AtomicU16::new(0);
// Absolute monotonic nanoseconds, on the same clock as scheduler deadlines.
static DEADLINE: AtomicU64 = AtomicU64::new(0);
static INTERVAL: AtomicU64 = AtomicU64::new(0);
use super::faults::{TERMINAL_FAULT, TRIAL_RESET};

pub(crate) fn arm_early_reset(port: u16, value: u8) {
    if port != 0 {
        TRIAL_RESET.store((u32::from(port) << 8) | u32::from(value), Ordering::Release);
        #[cfg(not(test))]
        super::faults::REPORT_TICKS.store(
            super::time::counter_frequency().unwrap_or(3_000_000_000).saturating_mul(15),
            Ordering::Release,
        );
    }
}

pub(crate) fn start_lease(now: u64, seconds: u16, port: u16, value: u8) {
    TRIAL_RESET.store((u32::from(port) << 8) | u32::from(value), Ordering::Release);
    super::faults::REPORT_TICKS.store(8_000_000_000, Ordering::Release);
    INTERVAL.store(u64::from(seconds) * 1_000_000_000, Ordering::Release);
    DEADLINE.store(now.saturating_add(u64::from(seconds) * 1_000_000_000), Ordering::Release);
}

fn renew_deadline(now: u64) -> bool {
    let interval = INTERVAL.load(Ordering::Acquire);
    if interval == 0 { return false; }
    DEADLINE.try_update(Ordering::AcqRel, Ordering::Acquire, |expiry| {
        (now < expiry).then(|| expiry.max(now.saturating_add(interval)))
    }).is_ok()
}

pub(crate) fn idle_deadline(now: u64, scheduler: Option<u64>) -> Option<u64> {
    let expiry = DEADLINE.load(Ordering::Acquire);
    if expiry == 0 { return scheduler; }
    if now >= expiry {
        // A network CPU can renew after our load. Only reset if this is
        // still the deadline we actually observed expiring.
        if DEADLINE.compare_exchange(expiry, 0, Ordering::AcqRel, Ordering::Acquire).is_ok() {
            #[cfg(not(test))]
            crate::boot_journal::record_reason(format_args!(
                "trial-watchdog expired now={now} expiry={expiry}"
            ));
            reset_active_trial();
        }
        return Some(scheduler.map_or(now, |deadline| deadline.min(now)));
    }
    Some(scheduler.map_or(expiry, |d| d.min(expiry)))
}
/// Terminal boot failures cannot rely on a future scheduler or timer poll.
#[track_caller]
pub(crate) fn reset_active_trial() {
    let reset = TRIAL_RESET.load(Ordering::Acquire);
    if INTERVAL.load(Ordering::Acquire) != 0 || reset != 0 {
        DEADLINE.store(0, Ordering::Release);
        let location = core::panic::Location::caller();
        RESET_LOCATION.store(core::ptr::from_ref(location).cast_mut(), Ordering::Release);
        // A firmware reset may discard dirty cache lines. Publish this specific
        // record to RAM before triggering the reset port.
        if core::arch::x86_64::__cpuid(1).edx & (1 << 19) != 0 {
            unsafe {
                core::arch::x86_64::_mm_clflush(core::ptr::addr_of!(RESET_LOCATION).cast());
                core::arch::x86_64::_mm_mfence();
            }
        }
        let grace = super::faults::REPORT_TICKS.load(Ordering::Acquire);
        #[cfg(not(test))]
        let wait_ticks = if grace != 0 {
            grace
        } else if crate::fault_log::is_installed() {
            6_000_000_000
        } else {
            0
        };
        #[cfg(test)]
        let wait_ticks = grace;
        // Give the surviving network/ext4 worker a bounded window to persist
        // the terminal reason and journal tail into /kernel-faults before reset.
        if wait_ticks != 0 {
            let start = unsafe { core::arch::x86_64::_rdtsc() };
            while unsafe { core::arch::x86_64::_rdtsc() }.wrapping_sub(start) < wait_ticks {
                #[cfg(not(test))]
                if crate::fault_log::is_persisted() {
                    break;
                }
                core::hint::spin_loop();
            }
        }
        super::persist_for_reset();
        let reset = TRIAL_RESET.load(Ordering::Acquire);
        if reset != 0 {
            // SAFETY: start_lease or arm_early_reset published the validated FADT port.
            unsafe { super::firmware_reset((reset >> 8) as u16, reset as u8); }
        }
    }
}
static RESET_LOCATION: core::sync::atomic::AtomicPtr<core::panic::Location<'static>> =
    core::sync::atomic::AtomicPtr::new(core::ptr::null_mut());

pub(crate) fn reset_location() -> Option<&'static core::panic::Location<'static>> {
    // Location::caller points to immutable static compiler metadata.
    unsafe { RESET_LOCATION.load(Ordering::Acquire).as_ref() }
}
pub(crate) fn deadline_ns() -> u64 {
    DEADLINE.load(Ordering::Relaxed)
}
const HALT: u16 = 1 << 11;
const NMI_NOW: u16 = 1 << 8;
const NO_REBOOT: u16 = 1;

unsafe fn read(port: u16) -> u16 {
    let value;
    unsafe { asm!("in ax, dx", in("dx") port, out("ax") value, options(nostack)); }
    value
}
unsafe fn write(port: u16, value: u16) {
    unsafe { asm!("out dx, ax", in("dx") port, in("ax") value, options(nostack)); }
}

/// Caller validates the v6 SMBus PCI function and enabled chipset I/O decode.
pub(crate) unsafe fn arm(base: u16, seconds: u16) -> Result<(), ()> {
    let ticks = u32::from(seconds) * 10 / 6;
    if base == 0 || base & 31 != 0 || !(4..=1023).contains(&ticks) { return Err(()); }
    unsafe {
        let control = read(base + 8) & !NMI_NOW;
        if control & HALT == 0 { return Err(()); } // Already owned.
        let reload = read(base + 0x12) & !0x3ff | ticks as u16;
        write(base + 0x12, reload);
        if read(base + 0x12) & 0x3ff != ticks as u16 { return Err(()); }
        write(base + 4, 1 << 3);
        write(base + 6, 1 << 1);
        write(base + 8, control & !NO_REBOOT);
        if read(base + 8) & NO_REBOOT != 0 { return Err(()); }
        write(base, 1);
        write(base + 8, control & !(HALT | NO_REBOOT));
        if read(base + 8) & (HALT | NO_REBOOT) != 0 { return Err(()); }

    }
    ACTIVE.store(base, Ordering::Release);
    Ok(())
}

pub(crate) fn renew(now: u64) -> bool {
    if TERMINAL_FAULT.load(Ordering::Acquire) { return false; }
    let base = ACTIVE.load(Ordering::Acquire);
    if base == 0 { return renew_deadline(now); }
    // SAFETY: the trial owns this register for the rest of this boot.
    unsafe {
        if read(base + 8) & (HALT | NO_REBOOT) != 0 || !renew_deadline(now) { return false; }
        write(base, 1);
    }
    true
}
