pub mod dma;
use aluminos_acpi::{AddressSpace, Psci, SerialKind, SerialPort};
type Serial = aluminos_serial::Serial<crate::arch::PortIo>;
pub struct Console(Option<Serial>);
impl Console {
    pub fn framebuffer() -> Self { Self(None) }
    pub fn put(&mut self, byte: u8) -> Result<(), aluminos_serial::TimedOut> {
        crate::boot_console::put(byte);
        if let Some(serial) = &mut self.0 { serial.put(byte)?; }
        Ok(())
    }
    pub fn drain(&mut self) -> Result<(), aluminos_serial::TimedOut> {
        self.0.as_mut().map_or(Ok(()), Serial::drain)
    }
}
impl core::fmt::Write for Console {
    fn write_str(&mut self, text: &str) -> core::fmt::Result {
        for byte in text.bytes() {
            if byte == b'\n' { self.put(b'\r').map_err(|_|core::fmt::Error)?; }
            self.put(byte).map_err(|_|core::fmt::Error)?;
        }
        Ok(())
    }
}
/// Safety: called once before SMP, firmware descriptors validated by uACPI.
pub unsafe fn console(
    port: SerialPort,
    _: u64,
    _: u64,
    _: impl Iterator<Item = aluminos_acpi::AcpiMemoryRegion>,
) -> Option<Console> {
    if !matches!(port.kind, SerialKind::Ns16550 | SerialKind::Ns16550Subset)
        || port.address_space != AddressSpace::SystemIo
        || port.base > 65528
        || port.register_bit_width != 8
        || port.register_bit_offset != 0
        || !matches!(port.access_size, 0 | 1)
    {
        return None;
    }
    Some(Console(Some(Serial::new(
        unsafe { crate::arch::PortIo::new(port.base as u16) },
        aluminos_serial::Kind::Uart16550,
    ))))
}
#[track_caller]
pub fn exit(passed: bool, _: Psci) -> ! {
    if !passed { crate::boot_journal::record_reason(format_args!("unsuccessful system exit")); }
    // On a supervised physical boot the debug-exit port has no consumer.
    // End the lease before halting, even when other CPUs still serve the LAN.
    if !passed { crate::arch::tco::reset_active_trial(); }
    // QEMU test instrumentation, not hardware discovery or a native system API.
    unsafe {
        crate::arch::write_port32(0xf4, if passed { 0x10 } else { 0x11 });
    }
    crate::arch::halt()
}

pub mod network;
pub const LAUNCH_CONTRACT: &[u8] = include_bytes!("system-launch-contract.txt");

/// Finite deadline for the explicit SMP qualification workload.
pub(crate) const SMP_RUNTIME_TEST_BUDGET_NS:u64=1_800_000_000_000;

/// Early RAM setup precedes the general PCI inventory. On q35, configuration
/// mechanism 1 exposes the root slots before the new HHDM exists. Only read
/// identification here; normal PCI discovery owns device validation and BARs.
pub(crate) fn intel_media_present() -> bool {
    // SAFETY: the sole bootstrap CPU owns the PCI configuration selector.
    unsafe {
        let saved: u32;
        core::arch::asm!("in eax, dx", in("dx") 0xcf8u16, out("eax") saved, options(nomem, nostack, preserves_flags));
        let found = (0..32u32).any(|slot| {
            let id: u32;
            core::arch::asm!("out dx, eax", in("dx") 0xcf8u16, in("eax") 0x80000000u32 | (slot << 11), options(nomem, nostack, preserves_flags));
            core::arch::asm!("in eax, dx", in("dx") 0xcfcu16, out("eax") id, options(nomem, nostack, preserves_flags));
            matches!(id, 0x7d518086 | 0xb0808086)
        });
        core::arch::asm!("out dx, eax", in("dx") 0xcf8u16, in("eax") saved, options(nomem, nostack, preserves_flags));
        found
    }
}

pub(crate) fn virtual_intel_hdmi_port() -> Option<u8> {
    (core::arch::x86_64::__cpuid(1).ecx & (1 << 31) != 0).then_some(2)
}

pub(crate) fn start_trial_watchdog(host: &crate::acpi_host::BootstrapHost, fadt: &[u8],
    functions: &[aluminos_pci::Function], seconds: u16, console: &mut Console) -> Result<(), crate::acpi_guest::Error> {
    use crate::acpi_guest::Error;
    use aluminos_acpi::host::{Host, PciAddress, Width};
    use core::fmt::Write;
    let (reset_port, reset_value) = crate::arch::reset_port(fadt).map_err(|_| Error::Resources)?;
    crate::arch::faults::REPORT_TICKS.store(crate::arch::time::counter_frequency().unwrap_or(0).saturating_mul(6),core::sync::atomic::Ordering::Release);
    crate::arch::tco::start_lease(host.now_ns(), seconds, reset_port, reset_value);
    let arm = || -> Result<(), Error> {
        // Arrow Lake-H (0x7722) and Panther Lake (0xe422) expose the v6 TCO on the SMBus PCI function.
        let f = functions.iter().find(|f| matches!((f.vendor_id, f.device_id), (0x8086, 0x7722) | (0x8086, 0xe422)))
            .ok_or(Error::MissingDevice)?;
        let a = f.address;
        let device = host.pci_open(PciAddress::new(a.segment,a.bus,a.device(),a.function()).map_err(Error::Native)?)
            .map_err(Error::Native)?;
        let base = host.pci_read(&device, 0x50, Width::U32);
        let ctl = host.pci_read(&device, 0x54, Width::U32);
        host.pci_close(device);
        let base = u16::try_from(base.map_err(Error::Native)? & !31).map_err(|_| Error::Resources)?;
        if ctl.map_err(Error::Native)? & (1 << 8) == 0 { return Err(Error::Resources); }
        // SAFETY: the discovered Arrow Lake-H SMBus function enabled its TCO
        // I/O window. The sole bootstrap thread owns the timer at this stage.
        unsafe { crate::arch::tco::arm(base, seconds) }.map_err(|_| Error::Resources)
    };
    if let Err(error) = arm() {
        if !matches!(error, Error::MissingDevice) {
            writeln!(console,"AluminOS: trial hardware watchdog failed {error:?}; returning to firmware").ok();
            crate::arch::tco::reset_active_trial();
            return Err(error);
        }
        writeln!(console,"AluminOS: no supported TCO device; trial CPU timer interval_s={seconds}").ok();
    } else {
        writeln!(console,"AluminOS: trial hardware watchdog armed interval_s={seconds}").ok();
    }
    Ok(())
}

pub(crate) fn early_display(discover: impl FnOnce() -> Option<aluminos_display::ValidatedBootDisplay>) -> Option<aluminos_display::ValidatedBootDisplay> {
    use core::fmt::Write;
    let display = discover()?;
    crate::boot_console::set_screen(Some(display));
    writeln!(Console::framebuffer(), "AluminOS: entering ACPI discovery").ok();
    Some(display)
}
pub(crate) fn select_console(serial: Option<Console>) -> Console {
    if serial.is_some() { crate::boot_console::release_screen(); }
    serial.unwrap_or_else(Console::framebuffer)
}
