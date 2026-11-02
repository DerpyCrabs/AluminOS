//! Isolated A2000 bring-up through native ownership, reset and bounded MMIO.
//! Inventory descriptors alone confer no device authority.
#![forbid(unsafe_code)]
use aluminos_pci::Function;

#[derive(Debug)]
pub struct Inventory {
    pub gpu: Function,
    pub audio: Function,
}

pub fn discover(functions: &[Function]) -> Result<Inventory, &'static str> {
    let unique = |device| {
        let mut matches = functions.iter().filter(|f| f.vendor_id == 0x10de && f.device_id == device);
        let function = matches.next().ok_or("missing A2000 function")?;
        if matches.next().is_some() { return Err("ambiguous A2000 function"); }
        Ok(*function)
    };
    let gpu = unique(0x2531)?;
    let audio = unique(0x228e)?;
    if gpu.header_type != 0 || gpu.class != 3 || gpu.subclass != 0
        || audio.header_type != 0 || audio.class != 4 || audio.subclass != 3
        || gpu.address.segment != 0 || gpu.address.bus != 1
        || gpu.address.device() != 0 || gpu.address.function() != 0
        || audio.address.segment != 0 || audio.address.bus != 1
        || audio.address.device() != 0 || audio.address.function() != 1
    { return Err("unexpected A2000 topology or class"); }
    let ports = functions.iter().filter(|f| {
        f.address.segment == 0 && f.address.bus == 0 && f.address.device() == 2
            && f.address.function() == 0 && f.header_type == 1
            && f.bridge.is_some_and(|b| b.primary == 0 && b.secondary == 1 && b.subordinate == 1)
    }).count();
    if ports != 1 { return Err("missing dedicated A2000 root port"); }
    Ok(Inventory { gpu, audio })
}

#[cfg(not(test))]
pub struct Evidence {
    pub inventory: Inventory,
    pub boot0: u32,
    pub register_bytes: u64,
    pub command: u32,
}

#[cfg(not(test))]
pub fn initialize(host: &'static crate::acpi_host::BootstrapHost,
    root: &aluminos_acpi::pci::PciRoot, inventory: &crate::pci_guest::Inventory<'static>,
    proof: &crate::boot_launch::VerifiedNvidiaHandoff,
    stage: &mut crate::pci_device::ClaimStage) -> aluminos_acpi::host::Result<Evidence> {
    use aluminos_acpi::host::{HostError, Width};
    let description = discover(inventory.functions()).map_err(|_|HostError::Denied)?;
    let device = crate::pci_device::claim_nvidia(host, root, inventory, proof, stage)?;
    let mut bar = device.bar(0)?;
    if bar.len() != 4096 { return Err(HostError::Denied); }
    device.enable_memory()?;
    // NVIDIA MIT-licensed hardware manual, manuals/ampere/ga100/dev_boot.ref.txt:
    // PMC_BOOT_0 at offset zero: architecture[28:24], implementation[23:20].
    let boot0 = bar.read32(0)?;
    if boot0 != bar.read32(0)? || (boot0 >> 20) & 0x1ff != 0x176 {
        return Err(HostError::Denied);
    }
    // Exercise denied accesses in the actual native Host, not only a mock.
    if bar.read32(4096) != Err(HostError::Invalid)
        || !matches!(device.bar(1), Err(HostError::Denied))
        || !matches!(device.bar(5), Err(HostError::Invalid)) {
        return Err(HostError::Denied);
    }
    let register_bytes=bar.len();
    if !matches!(device.bar_window(0,0x1000,4096),Err(HostError::Denied)) {
        return Err(HostError::Denied);
    }
    drop(bar);
    // Exercise relocation to the PBUS and GSP pages needed by bring-up. These
    // reads have no boot/reset side effects; no firmware has been started yet.
    let mut bus=device.bar_window(0,0x1000,4096)?;
    let _window=bus.read32(0x700)?;
    if bus.read32(4096)!=Err(HostError::Invalid) {return Err(HostError::Denied);}
    drop(bus);
    let mut gsp=device.bar_window(0,0x110000,4096)?;
    let _mailbox=gsp.read32(0x40)?;
    drop(gsp);
    if !matches!(device.bar_window(0,0x1000000,4096),Err(HostError::Invalid)) {
        return Err(HostError::Denied);
    }
    if !matches!(device.bar_window(0,0,0x1000000),Err(HostError::Unsupported)) {
        return Err(HostError::Denied);
    }
    let mut pmc=device.bar_window(0,0,4096)?;
    if pmc.read32(0)?!=boot0 {return Err(HostError::Denied);}
    let command = device.config_read(4, Width::U16)?;
    if command & 7 != 2 { return Err(HostError::Denied); }
    Ok(Evidence { inventory: description, boot0, register_bytes, command })
}
