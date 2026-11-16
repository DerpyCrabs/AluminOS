#[cfg(not(feature = "test-memory"))]
pub mod dma;
use aluminos_acpi::{AddressSpace, Psci, SerialKind, SerialPort};
pub type Console = aluminos_serial::Serial<crate::arch::Mmio>;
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
    Some(Console::new(
        unsafe { crate::arch::Mmio::new(base) },
        aluminos_serial::Kind::Pl011,
    ))
}
pub fn exit(_passed: bool, psci: Psci) -> ! {
    if !psci.compliant {
        crate::arch::halt();
    }
    unsafe { crate::arch::power_off(psci.use_hvc) }
}

#[cfg(all(not(feature="test-network"), not(feature="test-smp")))]
#[cfg(not(feature="test-gpu"))]
#[cfg(not(feature="test-audio"))]
#[cfg(not(feature="test-block"))]
#[cfg(not(feature="test-browser-gpu"))]
#[cfg(not(feature="system"))]
pub const LAUNCH_CONTRACT: &[u8] = include_bytes!("launch-contract.txt");
#[cfg(all(feature="test-network", not(feature="test-browser-google"), not(feature="test-smp")))]
#[cfg(not(feature="test-browser-gpu"))]
#[cfg(not(feature="system"))]
pub const LAUNCH_CONTRACT: &[u8] = include_bytes!("network-launch-contract.txt");
#[cfg(all(feature="test-browser-google",not(feature="test-smp")))]
#[cfg(not(feature="test-browser-gpu"))]
#[cfg(not(feature="system"))]
pub const LAUNCH_CONTRACT: &[u8] = include_bytes!("google-launch-contract.txt");
#[cfg(feature="test-network")]
pub mod network;

#[cfg(all(feature="test-smp",not(feature="test-block"),not(feature="test-network"),not(feature="test-smp-topology")))]
#[cfg(not(feature="test-browser-gpu"))]
#[cfg(not(feature="system"))]
pub const LAUNCH_CONTRACT: &[u8] = include_bytes!("smp-launch-contract.txt");

#[cfg(any(feature="test-smp-foreign",feature="test-browser-smp"))]
#[cfg(not(feature="test-browser-gpu"))]
#[cfg(not(feature="system"))]
pub const LAUNCH_CONTRACT: &[u8] = include_bytes!("smp-network-launch-contract.txt");

#[cfg(feature="test-smp-topology")]
#[cfg(not(feature="test-browser-gpu"))]
#[cfg(not(feature="system"))]
pub const LAUNCH_CONTRACT: &[u8] = include_bytes!("smp-topology-launch-contract.txt");


#[cfg(all(feature="test-gpu",not(feature="test-browser-gpu")))]
#[cfg(not(feature="system"))]
pub const LAUNCH_CONTRACT: &[u8] = include_bytes!("gpu-launch-contract.txt");

#[cfg(all(feature="test-browser-gpu",not(feature="test-browser-gpu-smp"),not(feature="test-browser-audio")))]
#[cfg(not(feature="system"))]
pub const LAUNCH_CONTRACT: &[u8] = include_bytes!("browser-gpu-launch-contract.txt");

#[cfg(all(feature="test-browser-gpu-smp",not(feature="test-browser-desktop-media")))]
#[cfg(not(feature="system"))]
pub const LAUNCH_CONTRACT: &[u8] = include_bytes!("browser-gpu-smp-launch-contract.txt");

/// Finite focused native-runtime gate budget; TCG is protocol evidence only.
pub(crate) const SMP_RUNTIME_TEST_BUDGET_NS:u64=15_000_000_000;

#[cfg(all(feature="test-audio",not(feature="test-browser-audio")))]
#[cfg(not(feature="system"))]
pub const LAUNCH_CONTRACT: &[u8] = include_bytes!("audio-launch-contract.txt");

#[cfg(all(feature="test-browser-audio",not(feature="test-browser-audio-large")))]
#[cfg(not(feature="system"))]
pub const LAUNCH_CONTRACT:&[u8]=include_bytes!("browser-audio-launch-contract.txt");

#[cfg(all(feature="test-browser-audio-large",not(feature="test-browser-desktop-media")))]
#[cfg(not(feature="system"))]
pub const LAUNCH_CONTRACT:&[u8]=include_bytes!("browser-audio-large-launch-contract.txt");

#[cfg(feature="test-browser-desktop-media")]
#[cfg(not(feature="system"))]
pub const LAUNCH_CONTRACT:&[u8]=include_bytes!("browser-desktop-media-launch-contract.txt");

#[cfg(all(feature="test-block",not(feature="test-block-ro"),not(feature="test-ext4-replay")))]
#[cfg(not(feature="system"))]
pub const LAUNCH_CONTRACT:&[u8]=include_bytes!("block-launch-contract.txt");
#[cfg(all(feature="test-block-ro",not(feature="test-block-fault"),not(feature="test-ext4-read")))]
#[cfg(not(feature="system"))]
pub const LAUNCH_CONTRACT:&[u8]=include_bytes!("block-ro-launch-contract.txt");

#[cfg(feature="test-block-short-used")]
#[cfg(not(feature="system"))]
pub const LAUNCH_CONTRACT:&[u8]=include_bytes!("block-short-used-launch-contract.txt");
#[cfg(feature="test-block-bad-used-id")]
#[cfg(not(feature="system"))]
pub const LAUNCH_CONTRACT:&[u8]=include_bytes!("block-bad-used-id-launch-contract.txt");
#[cfg(feature="test-block-timeout")]
#[cfg(not(feature="system"))]
pub const LAUNCH_CONTRACT:&[u8]=include_bytes!("block-timeout-launch-contract.txt");

#[cfg(feature="test-ext4-read")]
#[cfg(not(feature="system"))]
pub const LAUNCH_CONTRACT:&[u8]=include_bytes!("ext4-read-launch-contract.txt");

#[cfg(feature="test-ext4-replay")]
#[cfg(not(feature="system"))]
pub const LAUNCH_CONTRACT:&[u8]=include_bytes!("ext4-replay-launch-contract.txt");

// Match this board's standalone CXX RAM launch contract.
pub const CXX_LARGE_BOOT_ARENA: bool = false;

#[cfg(feature="test-mesa")]
compile_error!("Mesa compiler qualification requires the x86 CXX board");

#[cfg(feature="system")]
pub const LAUNCH_CONTRACT: &[u8] = include_bytes!("system-launch-contract.txt");
