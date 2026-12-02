use core::sync::atomic::{AtomicU8, Ordering};

const RUNNING: u8 = 0;
const SHUTDOWN: u8 = 1;
const REBOOT: u8 = 2;
static ACTION: AtomicU8 = AtomicU8::new(RUNNING);
static RESET: spin::Once<Option<crate::arch::FirmwareReset>> = spin::Once::new();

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
