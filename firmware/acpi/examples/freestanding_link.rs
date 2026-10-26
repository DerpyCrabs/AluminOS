#![no_std]
#![no_main]
//! Link-only evidence. Never execute: there is intentionally no platform Host.
use aluminos_acpi::Acpi;
#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    loop {
        core::hint::spin_loop();
    }
}
unsafe fn interpreter(acpi: &mut Acpi) {
    if let Ok(mut session) = unsafe { acpi.start_interpreter() } {
        let _ = core::hint::black_box(session.pci_roots());
        let _ = core::hint::black_box(session.dma_tables());
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    core::hint::black_box(interpreter as unsafe fn(&mut Acpi));
    loop {
        core::hint::spin_loop();
    }
}
