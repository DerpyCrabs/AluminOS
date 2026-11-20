pub(crate) use crate::boot_console::try_read_since as console_try_read_since;
pub(crate) use crate::boot_console::journal_line;
pub(crate) use crate::boot_console::read_since as console_read_since;
pub(crate) use crate::boot_console::try_snapshot as console_try_snapshot;
#[cfg(not(feature = "test-memory"))]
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
    #[cfg(feature="test-network")]
    if !passed { crate::arch::tco::reset_active_trial(); }
    // QEMU test instrumentation, not hardware discovery or a native system API.
    unsafe {
        crate::arch::write_port32(0xf4, if passed { 0x10 } else { 0x11 });
    }
    crate::arch::halt()
}

#[cfg(not(feature = "test-smp"))]
#[cfg(not(feature = "test-nvidia"))]
#[cfg(not(feature = "test-network"))]
#[cfg(not(feature="test-gpu"))]
#[cfg(not(feature="test-browser-gpu"))]
#[cfg(not(feature="test-block"))]
#[cfg(not(feature="test-audio"))]
#[cfg(not(any(feature="test-browser-nvidia",feature="test-mesa-nvidia",feature="test-vkquake")))]
pub const LAUNCH_CONTRACT: &[u8] = include_bytes!("launch-contract.txt");

#[cfg(feature = "test-nvidia")]
#[cfg(not(any(feature="test-browser-nvidia",feature="test-mesa-nvidia",feature="test-vkquake")))]
pub const LAUNCH_CONTRACT: &[u8] = include_bytes!("nvidia-launch-contract.txt");

#[cfg(all(feature = "test-network",not(feature="test-smp")))]
#[cfg(not(feature="test-browser-gpu"))]
#[cfg(not(any(feature="test-browser-nvidia",feature="test-mesa-nvidia",feature="test-vkquake")))]
#[cfg(not(all(feature="test-cxx",not(feature="test-browser"),not(feature="test-mesa"))))]
#[cfg(not(feature="test-browser-google"))]
pub const LAUNCH_CONTRACT: &[u8] = include_bytes!("network-launch-contract.txt");
#[cfg(all(feature="test-browser-google",not(feature="test-browser-ext4"),not(feature="test-smp"),not(feature="test-browser-gpu")))]
#[cfg(not(any(feature="test-browser-nvidia",feature="test-mesa-nvidia",feature="test-vkquake")))]
pub const LAUNCH_CONTRACT: &[u8] = include_bytes!("google-launch-contract.txt");
#[cfg(all(feature="test-cxx",not(feature="test-browser"),not(feature="test-mesa"),not(feature="test-cxx-ext4")))]
pub const LAUNCH_CONTRACT: &[u8] = include_bytes!("cxx-launch-contract.txt");
#[cfg(feature = "test-network")]
pub mod network;

#[cfg(all(feature="test-gpu",not(feature="test-browser-gpu")))]
#[cfg(not(any(feature="test-browser-nvidia",feature="test-mesa-nvidia",feature="test-vkquake")))]
pub const LAUNCH_CONTRACT: &[u8] = include_bytes!("gpu-launch-contract.txt");

#[cfg(all(feature="test-browser-gpu",not(feature="test-browser-audio"),not(feature="native-x86-kvm-wall-clock")))]
#[cfg(not(any(feature="test-browser-nvidia",feature="test-mesa-nvidia",feature="test-vkquake")))]
pub const LAUNCH_CONTRACT: &[u8] = include_bytes!("browser-gpu-launch-contract.txt");

#[cfg(all(feature="test-smp",not(feature="test-block"),not(feature="test-network")))]
#[cfg(not(any(feature="test-browser-nvidia",feature="test-mesa-nvidia",feature="test-vkquake")))]
pub const LAUNCH_CONTRACT: &[u8] = include_bytes!("smp-launch-contract.txt");

/// Finite focused native-runtime gate budget; TCG is protocol evidence only.
pub(crate) const SMP_RUNTIME_TEST_BUDGET_NS:u64=1_800_000_000_000;

#[cfg(all(feature="test-network",feature="test-smp",not(feature="test-browser-gpu")))]
#[cfg(not(any(feature="test-browser-nvidia",feature="test-mesa-nvidia",feature="test-vkquake")))]
pub const LAUNCH_CONTRACT:&[u8]=include_bytes!("smp-network-launch-contract.txt");

#[cfg(all(feature="test-block",not(feature="test-block-ro"),not(feature="test-ext4-replay"),not(feature="test-cxx-ext4")))]
#[cfg(not(any(feature="test-browser-nvidia",feature="test-mesa-nvidia",feature="test-vkquake")))]
#[cfg(not(feature="test-browser-ext4"))]
pub const LAUNCH_CONTRACT:&[u8]=include_bytes!("block-launch-contract.txt");

#[cfg(all(feature="test-block-ro",not(feature="test-block-fault"),not(feature="test-ext4-read")))]
#[cfg(not(any(feature="test-browser-nvidia",feature="test-mesa-nvidia",feature="test-vkquake")))]
pub const LAUNCH_CONTRACT:&[u8]=include_bytes!("block-ro-launch-contract.txt");

#[cfg(feature="test-block-short-used")]
#[cfg(not(any(feature="test-browser-nvidia",feature="test-mesa-nvidia",feature="test-vkquake")))]
pub const LAUNCH_CONTRACT:&[u8]=include_bytes!("block-short-used-launch-contract.txt");

#[cfg(feature="test-block-bad-used-id")]
#[cfg(not(any(feature="test-browser-nvidia",feature="test-mesa-nvidia",feature="test-vkquake")))]
pub const LAUNCH_CONTRACT:&[u8]=include_bytes!("block-bad-used-id-launch-contract.txt");

#[cfg(feature="test-block-timeout")]
#[cfg(not(any(feature="test-browser-nvidia",feature="test-mesa-nvidia",feature="test-vkquake")))]
pub const LAUNCH_CONTRACT:&[u8]=include_bytes!("block-timeout-launch-contract.txt");

#[cfg(all(feature="test-audio",not(feature="test-browser-audio")))]
#[cfg(not(any(feature="test-browser-nvidia",feature="test-mesa-nvidia",feature="test-vkquake")))]
pub const LAUNCH_CONTRACT:&[u8]=include_bytes!("audio-launch-contract.txt");

#[cfg(all(feature="test-browser-audio",not(feature="test-browser-audio-large")))]
#[cfg(not(any(feature="test-browser-nvidia",feature="test-mesa-nvidia",feature="test-vkquake")))]
pub const LAUNCH_CONTRACT:&[u8]=include_bytes!("browser-audio-launch-contract.txt");

#[cfg(all(feature="test-browser-audio-large",not(feature="test-browser-desktop-media")))]
#[cfg(not(any(feature="test-browser-nvidia",feature="test-mesa-nvidia",feature="test-vkquake")))]
pub const LAUNCH_CONTRACT:&[u8]=include_bytes!("browser-audio-large-launch-contract.txt");

#[cfg(feature="test-browser-desktop-media")]
#[cfg(not(any(feature="test-browser-nvidia",feature="test-mesa-nvidia",feature="test-vkquake")))]
pub const LAUNCH_CONTRACT:&[u8]=if cfg!(feature="test-browser-local-desktop") {
    include_bytes!("local-desktop-launch-contract.txt")
} else {include_bytes!("browser-desktop-media-launch-contract.txt")};

#[cfg(feature="native-x86-kvm-wall-clock")]
#[cfg(not(any(feature="test-browser-nvidia",feature="test-mesa-nvidia",feature="test-vkquake")))]
pub const LAUNCH_CONTRACT:&[u8]=include_bytes!("browser-kvm-clock-launch-contract.txt");

#[cfg(any(feature="test-browser-nvidia",feature="test-mesa-nvidia",feature="test-vkquake"))]
pub const LAUNCH_CONTRACT:&[u8]=include_bytes!("system-launch-contract.txt");

#[cfg(feature="test-ext4-read")]
pub const LAUNCH_CONTRACT:&[u8]=include_bytes!("ext4-read-launch-contract.txt");

#[cfg(feature="test-ext4-replay")]
pub const LAUNCH_CONTRACT:&[u8]=if cfg!(feature="test-ext4-namespace") {include_bytes!("ext4-smp-launch-contract.txt")} else {include_bytes!("ext4-replay-launch-contract.txt")};

#[cfg(all(feature="test-cxx-ext4",not(feature="test-vkquake")))]
pub const LAUNCH_CONTRACT:&[u8]=include_bytes!("cxx-ext4-launch-contract.txt");

#[cfg(feature="test-browser-ext4")]
pub const LAUNCH_CONTRACT:&[u8]=include_bytes!("browser-ext4-launch-contract.txt");

// Match this board's standalone CXX RAM launch contract.
pub const CXX_LARGE_BOOT_ARENA: bool = true;

/// Early RAM setup precedes the general PCI inventory. On q35, configuration
/// mechanism 1 exposes the root slots before the new HHDM exists. Only read
/// identification here; normal PCI discovery owns device validation and BARs.
#[cfg(not(feature="test-memory"))]
pub(crate) fn intel_media_present() -> bool {
    // SAFETY: the sole bootstrap CPU owns the PCI configuration selector.
    unsafe {
        let saved: u32;
        core::arch::asm!("in eax, dx", in("dx") 0xcf8u16, out("eax") saved, options(nomem, nostack, preserves_flags));
        let found = (0..32u32).any(|slot| {
            let id: u32;
            core::arch::asm!("out dx, eax", in("dx") 0xcf8u16, in("eax") 0x80000000u32 | (slot << 11), options(nomem, nostack, preserves_flags));
            core::arch::asm!("in eax, dx", in("dx") 0xcfcu16, out("eax") id, options(nomem, nostack, preserves_flags));
            id == 0x7d518086
        });
        core::arch::asm!("out dx, eax", in("dx") 0xcf8u16, in("eax") saved, options(nomem, nostack, preserves_flags));
        found
    }
}
