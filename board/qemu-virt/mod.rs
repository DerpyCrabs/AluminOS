pub mod dma;
use aluminos_acpi::{AddressSpace, Psci, SerialKind, SerialPort};
type Serial = aluminos_serial::Serial<crate::arch::Mmio>;
pub struct Console(Serial);
impl Console {
    pub fn put(&mut self, byte: u8) -> Result<(), aluminos_serial::TimedOut> {
        crate::boot_console::put(byte);
        self.0.put(byte)
    }
    pub fn drain(&mut self) -> Result<(), aluminos_serial::TimedOut> { self.0.drain() }
}
impl core::fmt::Write for Console {
    fn write_str(&mut self, text: &str) -> core::fmt::Result {
        crate::boot_console::write_bytes(text.as_bytes());
        self.0.write_str(text)
    }
}
/// Safety: called once before SMP, firmware descriptors validated by uACPI.
pub unsafe fn console(
    port: SerialPort,
    image_physical: u64,
    image_virtual: u64,
    protected: impl Iterator<Item = aluminos_acpi::AcpiMemoryRegion>,
) -> Option<Console> {
    if port.kind != SerialKind::Pl011
        || port.address_space != AddressSpace::SystemMemory
        || port.register_bit_width != 32
        || port.register_bit_offset != 0
        || !matches!(port.access_size, 0 | 3)
        || port.base & 4095 != 0
    {
        return None;
    }
    let page = port.validate_mmio_page(protected).ok()?;
    let base = unsafe { crate::arch::map_device_page(page, image_physical, image_virtual)? };
    Some(Console(Serial::new(
        unsafe { crate::arch::Mmio::new(base) },
        aluminos_serial::Kind::Pl011,
    )))
}
#[track_caller]
pub fn exit(passed: bool, psci: Psci) -> ! {
    if !passed { crate::boot_journal::record_reason(format_args!("unsuccessful system exit")); }
    if !psci.compliant {
        crate::arch::halt();
    }
    unsafe { crate::arch::power_off(psci.use_hvc) }
}

pub mod network;
pub const LAUNCH_CONTRACT: &[u8] = include_bytes!("system-launch-contract.txt");

/// Finite deadline for the explicit SMP qualification workload.
pub(crate) const SMP_RUNTIME_TEST_BUDGET_NS:u64=15_000_000_000;



pub(crate) fn virtual_intel_hdmi_port() -> Option<u8> { None }
pub(crate) fn intel_media_present() -> bool { false }

pub(crate) fn start_trial_watchdog(_: &crate::acpi_host::BootstrapHost, _: &[u8],
    _: &[aluminos_pci::Function], _: u16, _: &mut Console) -> Result<(), crate::acpi_guest::Error> {
    Err(crate::acpi_guest::Error::MissingDevice)
}

pub(crate) fn early_display(_: impl FnOnce() -> Option<aluminos_display::ValidatedBootDisplay>) -> Option<aluminos_display::ValidatedBootDisplay> { None }
pub(crate) fn select_console(serial: Option<Console>) -> Console {
    serial.expect("unsupported serial console")
}
