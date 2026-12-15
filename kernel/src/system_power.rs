use core::sync::atomic::{AtomicBool, AtomicU8, Ordering};

const RUNNING: u8 = 0;
const SHUTDOWN: u8 = 1;
const REBOOT: u8 = 2;
static ACTION: AtomicU8 = AtomicU8::new(RUNNING);
static RESET: spin::Once<Option<crate::arch::FirmwareReset>> = spin::Once::new();
// 0 = power-saver, 1 = balanced (default), 2 = performance.
static POWER_PROFILE: AtomicU8 = AtomicU8::new(PROFILE_BALANCED);
static WIFI_POWER_DIRTY: AtomicBool = AtomicBool::new(true);
static PLATFORM_PROFILE_DIRTY: AtomicBool = AtomicBool::new(true);

pub(crate) const PROFILE_POWER_SAVER: u8 = 0;
pub(crate) const PROFILE_BALANCED: u8 = 1;
pub(crate) const PROFILE_PERFORMANCE: u8 = 2;

pub(crate) fn power_profile() -> u8 {
    POWER_PROFILE.load(Ordering::Acquire)
}

pub(crate) fn power_profile_name(profile: u8) -> &'static str {
    match profile {
        PROFILE_POWER_SAVER => "power-saver",
        PROFILE_PERFORMANCE => "performance",
        PROFILE_BALANCED | _ => "balanced",
    }
}

pub(crate) fn set_power_profile(profile: u8) -> bool {
    if profile > PROFILE_PERFORMANCE {
        return false;
    }
    let prev = POWER_PROFILE.swap(profile, Ordering::AcqRel);
    let _ = crate::arch::set_power_profile(profile);
    PLATFORM_PROFILE_DIRTY.store(true, Ordering::Release);
    if prev != profile {
        WIFI_POWER_DIRTY.store(true, Ordering::Release);
    }
    crate::browser_guest::wake_foreground();
    true
}

pub(crate) fn take_wifi_power_dirty() -> bool {
    WIFI_POWER_DIRTY.swap(false, Ordering::AcqRel)
}

pub(crate) fn take_platform_profile_dirty() -> bool {
    PLATFORM_PROFILE_DIRTY.swap(false, Ordering::AcqRel)
}

pub(crate) fn mark_platform_profile_dirty() {
    PLATFORM_PROFILE_DIRTY.store(true, Ordering::Release);
}

pub(crate) fn configure(fadt: &[u8]) {
    RESET.call_once(|| crate::arch::FirmwareReset::discover(fadt));
}

pub(crate) fn can_reboot() -> bool { RESET.get().copied().flatten().is_some() }

fn request(action: u8) -> bool {
    match ACTION.compare_exchange(RUNNING, action, Ordering::AcqRel, Ordering::Acquire) {
        Ok(_) => {
            crate::browser_guest::wake_foreground();
            true
        }
        Err(pending) => pending == action,
    }
}

pub(crate) fn request_shutdown() { request(SHUTDOWN); }
pub(crate) fn request_reboot() -> bool { can_reboot() && request(REBOOT) }
pub(crate) fn shutdown_requested() -> bool { ACTION.load(Ordering::Acquire) != RUNNING }
pub(crate) fn reboot_requested() -> bool { ACTION.load(Ordering::Acquire) == REBOOT }

pub(crate) fn reset_machine() {
    if let Some(reset) = RESET.get().copied().flatten() {
        // SAFETY: the boot firmware supplied the validated register or PSCI conduit.
        unsafe { reset.trigger() };
    }
}

pub(crate) fn finish_shutdown() {
    if reboot_requested() {
        crate::boot_console::persist_for_reset();
        reset_machine();
    }
}
