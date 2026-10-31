//! Typed idle firmware-to-native input/network handoff via VIRTIO 1.2 §4.1.4.9 PCI_CFG.
//! No BAR mapping or guessed resource size exists before reset completion.
use crate::pci_device::Configuration;
use aluminos_acpi::host::{HostError, Result};
use aluminos_pci::{CapabilityKind, Function};
use aluminos_virtio::pci::DeviceKind;

fn device_id(kind: DeviceKind) -> u16 {
    match kind {
        DeviceKind::Input => 0x1052,
        DeviceKind::Network => 0x1041,
        DeviceKind::Gpu => 0x1050,
        DeviceKind::Sound => 0x1059,
        DeviceKind::Block => 0x1042,
    }
}
/// Borrowed, distinct authentication: no numeric ID or input proof grants net.
#[cfg(not(test))]
#[derive(Clone, Copy)]
pub(crate) enum FirmwareHandoff<'a> {
    Input(&'a crate::boot_launch::VerifiedInputHandoff),
    #[cfg(feature="test-block")]
    Block(&'a crate::boot_launch::VerifiedBlockHandoff),
    #[cfg(feature="test-audio")]
    Sound(&'a crate::boot_launch::VerifiedSoundHandoff),
    #[cfg(feature="test-gpu")]
    Gpu(&'a crate::boot_launch::VerifiedGpuHandoff),
    Network(&'a crate::boot_launch::VerifiedNetworkHandoff),
}
#[cfg(not(test))]
impl FirmwareHandoff<'_> {
    fn kind(self) -> DeviceKind {
        match self {
            Self::Input(_) => DeviceKind::Input,
            #[cfg(feature="test-block")]
            Self::Block(_) => DeviceKind::Block,
            #[cfg(feature="test-audio")]
            Self::Sound(_) => DeviceKind::Sound,
            #[cfg(feature="test-gpu")]
            Self::Gpu(_) => DeviceKind::Gpu,
            Self::Network(_) => DeviceKind::Network,
        }
    }
    pub(crate) fn authenticate(self, f: &Function) -> Result<()> {
        if f.vendor_id != 0x1af4 || f.device_id != device_id(self.kind()) {
            return Err(HostError::Denied);
        }
        Ok(())
    }
    pub(crate) fn stage(self) -> crate::pci_device::ClaimStage {
        match self {
            Self::Input(_) => crate::pci_device::ClaimStage::InputReset,
            #[cfg(feature="test-block")]
            Self::Block(_) => crate::pci_device::ClaimStage::BlockReset,
            #[cfg(feature="test-audio")]
            Self::Sound(_) => crate::pci_device::ClaimStage::SoundReset,
            #[cfg(feature="test-gpu")]
            Self::Gpu(_) => crate::pci_device::ClaimStage::GpuReset,
            Self::Network(_) => crate::pci_device::ClaimStage::NetworkReset,
        }
    }
}

/// Authenticate the complete live conventional chain against genuine inventory.
/// Only the selected common/status byte will be accessed through PCI_CFG.
fn window(c: &mut impl Configuration, f: &Function, kind: DeviceKind) -> Result<(usize, u8, u32)> {
    if f.vendor_id != 0x1af4
        || f.device_id != device_id(kind)
        || f.revision == 0
        || f.header_type != 0
        || f.bar_count != 6
        || f.command & 2 == 0
        || c.read(0, false)? != (u32::from(device_id(kind)) << 16 | 0x1af4)
        || c.read(4, true)? != f.command as u32
        || c.read(6, true)? & 0x10 == 0
    {
        return Err(HostError::Denied);
    }
    let mut next = (c.read(0x34, false)? & 255) as usize;
    let mut occupied = [false; 256];
    let mut common = None;
    let mut cfg = None;
    for cap in f.capabilities() {
        let p = cap.offset as usize;
        if next != p || !(0x40..=0xfc).contains(&p) || p % 4 != 0 {
            return Err(HostError::Invalid);
        }
        let header = c.read(p, false)?;
        if header as u8 != cap.id || (header >> 8) as u8 != cap.next {
            return Err(HostError::Denied);
        }
        let len = if cap.id == 9 {
            ((header >> 16) & 255) as usize
        } else if cap.id == 0x11 {
            12
        } else {
            4
        };
        if len < 4 || p + len > 256 || occupied[p..p + len].iter().any(|v| *v) {
            return Err(HostError::Invalid);
        }
        occupied[p..p + len].fill(true);
        if let CapabilityKind::Virtio(v) = cap.kind {
            if len < 16 || (header >> 24) as u8 != v.cfg_type {
                return Err(HostError::Denied);
            }
            let location = c.read(p + 4, false)?;
            if location as u8 != v.bar
                || (location >> 8) as u8 != v.id
                || c.read(p + 8, false)? as u64 != v.offset
                || c.read(p + 12, false)? as u64 != v.length
            {
                return Err(HostError::Denied);
            }
            match v.cfg_type {
                1 => {
                    if common.replace(v).is_some() {
                        return Err(HostError::Invalid);
                    }
                }
                5 => {
                    if len < 20 || cfg.replace(p).is_some() {
                        return Err(HostError::Invalid);
                    }
                }
                _ => {}
            }
        }
        next = cap.next as usize;
    }
    if next != 0 {
        return Err(HostError::Invalid);
    }
    let v = common.ok_or(HostError::Unsupported)?;
    let cfg = cfg.ok_or(HostError::Unsupported)?;
    if v.length < 56
        || v.offset % 4 != 0
        || v.offset
            .checked_add(v.length)
            .is_none_or(|end| end > u32::MAX as u64)
        || v.bar >= 6
    {
        return Err(HostError::Invalid);
    }
    // BAR encoding/identity only: the capability length is never a BAR extent.
    let mut i = 0;
    let mut selected = false;
    while i < 6 {
        let low = f.bars[i];
        if c.read(16 + i * 4, false)? != low {
            return Err(HostError::Denied);
        }
        if low & 1 != 0 || matches!(low & 6, 2 | 6) {
            return Err(HostError::Unsupported);
        }
        let wide = low & 6 == 4;
        if wide && i == 5 {
            return Err(HostError::Invalid);
        }
        let high = if wide {
            if c.read(20 + i * 4, false)? != f.bars[i + 1] {
                return Err(HostError::Denied);
            }
            f.bars[i + 1] as u64
        } else {
            0
        };
        if i == v.bar as usize {
            if ((low & !15) as u64 | high << 32) == 0 {
                return Err(HostError::Denied);
            }
            selected = true;
        }
        i += if wide { 2 } else { 1 };
    }
    if !selected {
        return Err(HostError::Invalid);
    }
    Ok((cfg, v.bar, (v.offset + 20) as u32))
}

/// Driver reset logic; caller already holds the exclusive unsized Host claim.
/// Initial zero is mandatory; it checks, but does not establish, boot history.
#[cfg(test)]
pub(crate) fn reset(c: &mut impl Configuration, f: &Function) -> Result<()> {
    reset_for(c, f, DeviceKind::Input)
}
pub(crate) fn reset_for(c: &mut impl Configuration, f: &Function, kind: DeviceKind) -> Result<()> {
    let (cfg, bar, status) = window(c, f, kind)?;
    c.write8(cfg + 4, bar)?;
    c.write(cfg + 8, false, status)?;
    c.write(cfg + 12, false, 1)?;
    if c.read8(cfg + 4)? != bar
        || c.read(cfg + 8, false)? != status
        || c.read(cfg + 12, false)? != 1
    {
        return Err(HostError::Mapping);
    }
    let initial_status=c.read8(cfg+16)?;
    if initial_status != 0 {
        return Err(HostError::Denied);
    }
    c.write8(cfg + 16, 0)?;
    for _ in 0..1024 {
        let readback=c.read8(cfg+16)?;
        if readback == 0 {
            #[cfg(all(feature="test-block",not(test)))]
            if kind==DeviceKind::Block { BLOCK_RESET_STATUS.store(0x10000 | (u32::from(initial_status)<<8) | u32::from(readback),core::sync::atomic::Ordering::Release); }
            return Ok(());
        }
        core::hint::spin_loop();
    }
    Err(HostError::Denied)
}

/// A capability describes register layout, never the owning BAR's size.
pub(crate) fn validate_sized(
    f: &Function,
    bars: &[Option<crate::pci_device::SizedBar>; 6],
) -> Result<()> {
    for cap in f.capabilities() {
        if let CapabilityKind::Virtio(v) = cap.kind {
            if v.cfg_type == 1 {
                let b = bars
                    .get(v.bar as usize)
                    .and_then(|b| *b)
                    .ok_or(HostError::Invalid)?;
                if v.offset
                    .checked_add(v.length)
                    .is_none_or(|end| end > b.bytes)
                {
                    return Err(HostError::Invalid);
                }
                return Ok(());
            }
        }
    }
    Err(HostError::Invalid)
}

#[cfg(not(test))]
pub(crate) struct ResetComplete<'a>(&'a crate::acpi_host::FunctionToken);
#[cfg(not(test))]
impl ResetComplete<'_> {
    pub(crate) fn belongs_to(self, token: &crate::acpi_host::FunctionToken) -> bool {
        core::ptr::eq(self.0, token)
    }
}
#[cfg(not(test))]
pub(crate) fn reset_claim<'a>(
    c: &mut impl Configuration,
    f: &Function,
    token: &'a crate::acpi_host::FunctionToken,
    proof: FirmwareHandoff<'_>,
) -> Result<ResetComplete<'a>> {
    proof.authenticate(f)?;
    reset_for(c, f, proof.kind())?;
    Ok(ResetComplete(token))
}

#[cfg(not(test))]
pub fn claim<'h>(
    host: &'h crate::acpi_host::BootstrapHost,
    root: &aluminos_acpi::pci::PciRoot,
    inventory: &crate::pci_guest::Inventory<'h>,
    index: usize,
    proof: &crate::boot_launch::VerifiedInputHandoff,
    stage: &mut crate::pci_device::ClaimStage,
) -> Result<crate::pci_device::Device<'h>> {
    crate::pci_device::claim_handoff(
        host,
        root,
        inventory,
        index,
        FirmwareHandoff::Input(proof),
        stage,
    )
}

/// Network requires its separately authenticated firmware/ROM premise. The
/// current v2 launch never mints this proof; input proof is not interchangeable.
#[cfg(not(test))]
pub fn claim_network<'h>(
    host: &'h crate::acpi_host::BootstrapHost,
    root: &aluminos_acpi::pci::PciRoot,
    inventory: &crate::pci_guest::Inventory<'h>,
    index: usize,
    proof: &crate::boot_launch::VerifiedNetworkHandoff,
    stage: &mut crate::pci_device::ClaimStage,
) -> Result<crate::pci_device::Device<'h>> {
    crate::pci_device::claim_handoff(
        host,
        root,
        inventory,
        index,
        FirmwareHandoff::Network(proof),
        stage,
    )
}

// Diagnostic observations only; never used to mint a handoff or DMA authority.
// Exact block profile admits one modern1042 requester, before runtime service.
#[cfg(all(feature="test-block",not(test)))]
static BLOCK_RESET_STATUS:core::sync::atomic::AtomicU32=core::sync::atomic::AtomicU32::new(0);
#[cfg(all(feature="test-block",not(test)))]
pub(crate) fn block_status_observation()->Option<(u8,u8)>{
    let value=BLOCK_RESET_STATUS.load(core::sync::atomic::Ordering::Acquire);
    (value&0x10000!=0).then_some(((value>>8) as u8,value as u8))
}
