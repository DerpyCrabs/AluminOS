//! Isolated A2000 bring-up through native ownership, reset and bounded MMIO.
//! Inventory descriptors alone confer no device authority.
#![deny(unsafe_op_in_unsafe_fn)]
use aluminos_pci::Function;

#[derive(Debug)]
pub enum Error {
    Host(aluminos_acpi::host::HostError),
    #[cfg(not(test))]
    Firmware(crate::nvidia_firmware::Error),
    #[cfg(not(test))]
    Vbios(crate::nvidia_vbios::Error),
    FalconConfig {source:aluminos_acpi::host::HostError,fbif:u32,ctl:u32,hwcfg2:u32},
    Data { address:u64, word:usize, expected:u32, observed:u32 },
}
impl From<aluminos_acpi::host::HostError> for Error {
    fn from(e:aluminos_acpi::host::HostError)->Self {Self::Host(e)}
}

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
    pub vbios: (usize,usize,usize,u8,usize),
}

#[cfg(not(test))]
pub fn initialize(host: &'static crate::acpi_host::BootstrapHost,
    root: &aluminos_acpi::pci::PciRoot, inventory: &crate::pci_guest::Inventory<'static>,
    proof: &crate::boot_launch::VerifiedNvidiaHandoff,
    launch: &crate::boot_launch::Verified,
    interpreter: &aluminos_acpi::pci::Interpreter<'_>, frames:&crate::frame_owner::Frames,
    stage: &mut crate::pci_device::ClaimStage) -> Result<Evidence,Error> {
    use aluminos_acpi::host::{HostError, Width};
    let description = discover(inventory.functions()).map_err(|_|HostError::Denied)?;
    let device = crate::pci_device::claim_nvidia(host, root, inventory, proof, stage)?;
    let mut bar = device.bar(0)?;
    if bar.len() != 4096 { return Err(HostError::Denied.into()); }
    device.enable_memory()?;
    // NVIDIA MIT-licensed hardware manual, manuals/ampere/ga100/dev_boot.ref.txt:
    // PMC_BOOT_0 at offset zero: architecture[28:24], implementation[23:20].
    let boot0 = bar.read32(0)?;
    if boot0 != bar.read32(0)? || (boot0 >> 20) & 0x1ff != 0x176 {
        return Err(HostError::Denied.into());
    }
    // Exercise denied accesses in the actual native Host, not only a mock.
    if bar.read32(4096) != Err(HostError::Invalid)
        || !matches!(device.bar(1), Err(HostError::Denied))
        || !matches!(device.bar(5), Err(HostError::Invalid)) {
        return Err(HostError::Denied.into());
    }
    let register_bytes=bar.len();
    if !matches!(device.bar_window(0,0x1000,4096),Err(HostError::Denied)) {
        return Err(HostError::Denied.into());
    }
    drop(bar);
    // Exercise relocation to the PBUS and GSP pages needed by bring-up. These
    // reads have no boot/reset side effects; no firmware has been started yet.
    let mut bus=device.bar_window(0,0x1000,4096)?;
    let _window=bus.read32(0x700)?;
    if bus.read32(4096)!=Err(HostError::Invalid) {return Err(HostError::Denied.into());}
    drop(bus);
    let mut gsp=device.bar_window(0,0x110000,4096)?;
    let _mailbox=gsp.read32(0x40)?;
    drop(gsp);
    if !matches!(device.bar_window(0,0x1000000,4096),Err(HostError::Invalid)) {
        return Err(HostError::Denied.into());
    }
    if !matches!(device.bar_window(0,0,0x1000000),Err(HostError::Unsupported)) {
        return Err(HostError::Denied.into());
    }
    let mut pmc=device.bar_window(0,0,4096)?;
    if pmc.read32(0)?!=boot0 {return Err(HostError::Denied.into());}
    *stage=crate::pci_device::ClaimStage::DmaAdmission;
    if launch.platform(interpreter).is_ok() {return Err(HostError::Denied.into());}
    let dma_proof=launch.nvidia_dma().ok_or(HostError::Denied)?;
    let platform=crate::board::dma::Platform::from_vfio_contract(interpreter,&dma_proof).map_err(|_|HostError::Denied)?;
    let domain=crate::dma::Domain::admit(&device,platform).map_err(|_|HostError::Denied)?;
    let pages=frames.allocate(1,1).map_err(|_|HostError::NoMemory)?;
    let mut cpu=domain.map_owned(pages,crate::dma::Direction::Bidirectional,(1<<40)-1).map_err(|_|HostError::Denied)?;
    for (i,word) in cpu.as_bytes_mut().chunks_exact_mut(4).enumerate() {
        word.copy_from_slice(&pattern(i as u32).to_le_bytes());
    }
    let buffer=cpu.publish();
    let dma_address=buffer.address().get();
    domain.enable_bus_master().map_err(|_|HostError::Denied)?;
    drop(pmc);
    let mut falcon=prepare_falcon(&device,host)?;
    *stage=crate::pci_device::ClaimStage::DmaRead;
    crate::nvidia_falcon::transfer(&mut falcon,buffer.address().get(),false)?;
    for i in 0..64 {
        falcon.bar.write32(0x1c0,(i*4) as u32)?;
        let observed=falcon.bar.read32(0x1c4)?;let expected=pattern(i as u32);
        if observed!=expected {return Err(Error::Data {address:buffer.address().get(),word:i,expected,observed});}
    }
    *stage=crate::pci_device::ClaimStage::DmaWrite;
    for i in 0..64 {
        falcon.bar.write32(0x1c0,(i*4) as u32)?;
        falcon.bar.write32(0x1c4,!pattern(i as u32))?;
    }
    crate::nvidia_falcon::transfer(&mut falcon,buffer.address().get(),true)?;
    drop(falcon);
    *stage=crate::pci_device::ClaimStage::DmaReset;
    device.nvidia_reset()?;
    // SAFETY: this exact exclusively claimed requester just completed FLR and
    // DMA-off validation. No address is resubmitted after reset. On any earlier
    // error DeviceBuffer permanently quarantines the allocation instead.
    let cpu=unsafe {buffer.reclaim_quiesced()};
    *stage=crate::pci_device::ClaimStage::DmaVerify;
    for (i,word) in cpu.as_bytes().chunks_exact(4).enumerate() {
        let observed=u32::from_le_bytes(word.try_into().unwrap());
        let expected=if i<64 {!pattern(i as u32)} else {pattern(i as u32)};
        if observed!=expected {return Err(Error::Data {address:dma_address,word:i,expected,observed});}
    }
    drop(cpu);
    device.enable_memory()?;
    *stage=crate::pci_device::ClaimStage::FirmwarePrepare;
    let firmware=crate::nvidia_firmware::embedded().map_err(Error::Firmware)?;
    let mut fuses=device.bar_window(0,0x824000,4096)?;
    let fuse_bits=fuses.read32(0x140+4*(firmware.ucode_id as usize-1))?;
    drop(fuses);
    let pages=frames.allocate((firmware.image.len() as u64).div_ceil(4096),1).map_err(|_|HostError::NoMemory)?;
    let mut cpu=domain.map_owned(pages,crate::dma::Direction::ToDevice,(1<<40)-1).map_err(|_|HostError::Denied)?;
    firmware.prepare(cpu.as_bytes_mut(),fuse_bits).map_err(Error::Firmware)?;
    let patched=firmware.signature(fuse_bits).map_err(Error::Firmware)?;
    let image=cpu.publish();
    let control=device.bar_window(0,0,4096)?;
    domain.enable_bus_master().map_err(|_|HostError::Denied)?;
    drop(control);
    let mut falcon=prepare_falcon(&device,host)?;
    *stage=crate::pci_device::ClaimStage::FirmwareUpload;
    for offset in (0..firmware.code_bytes).step_by(256) {
        crate::nvidia_falcon::transfer_block(&mut falcon,image.address().get(),
            (firmware.code_offset+offset) as u32,offset as u32,crate::nvidia_falcon::Transfer::SecureInstruction)?;
    }
    for offset in (0..firmware.data_bytes).step_by(256) {
        crate::nvidia_falcon::transfer_block(&mut falcon,image.address().get(),
            (firmware.data_offset+offset) as u32,offset as u32,crate::nvidia_falcon::Transfer::ReadData)?;
    }
    *stage=crate::pci_device::ClaimStage::FirmwareVerify;
    for offset in (0..firmware.data_bytes).step_by(4) {
        falcon.bar.write32(0x1c0,offset as u32)?;
        let observed=falcon.bar.read32(0x1c4)?;
        let source=firmware.data_offset+offset;
        let bytes=if (firmware.signature_offset..firmware.signature_offset+384).contains(&source) {
            &patched[source-firmware.signature_offset..source-firmware.signature_offset+4]
        } else {&firmware.image[source..source+4]};
        let expected=u32::from_le_bytes(bytes.try_into().unwrap());
        if observed!=expected {return Err(Error::Data {address:image.address().get(),word:offset/4,expected,observed});}
    }
    drop(falcon);
    device.nvidia_reset()?;
    // SAFETY: exact requester FLR completed; firmware CPU was never started,
    // and all DMA completed before reset. No stored address is resubmitted.
    drop(unsafe {image.reclaim_quiesced()});
    device.enable_memory()?;
    let mut pmc=device.bar_window(0,0,4096)?;
    if pmc.read32(0)?!=boot0 {return Err(HostError::Denied.into());}
    drop(pmc);
    *stage=crate::pci_device::ClaimStage::VbiosRead;
    // PROM is read-only here. Keep each lease below the native mapping journal limit.
    let mut rom=alloc::vec![0u8;0x100000];
    for offset in (0..rom.len()).step_by(0x10000) {
        let mut window=device.bar_window(0,0x300000+offset as u64,0x10000)?;
        for i in (0..0x10000).step_by(4) {
            rom[offset+i..offset+i+4].copy_from_slice(&window.read32(i)?.to_le_bytes());
        }
    }
    *stage=crate::pci_device::ClaimStage::VbiosParse;
    let vbios=crate::nvidia_vbios::Vbios::parse(&rom).map_err(Error::Vbios)?;
    let fwsec=vbios.fwsec().map_err(Error::Vbios)?;
    let vbios=(vbios.prom_offset,vbios.bytes.len(),fwsec.offset,fwsec.version,fwsec.image.len());
    let command = device.config_read(4, Width::U16)?;
    if command & 7 != 2 { return Err(HostError::Denied.into()); }
    Ok(Evidence { inventory: description, boot0, register_bytes, command, vbios })
}

#[cfg(not(test))]
struct Falcon<'a> {bar:crate::pci_device::Bar<'a>,host:&'a crate::acpi_host::BootstrapHost}
#[cfg(not(test))]
impl crate::nvidia_falcon::Registers for Falcon<'_> {
    fn read(&mut self,o:usize)->aluminos_acpi::host::Result<u32>{self.bar.read32(o)}
    fn write(&mut self,o:usize,v:u32)->aluminos_acpi::host::Result<()>{self.bar.write32(o,v)}
    fn now_ns(&self)->u64 {aluminos_acpi::host::Host::now_ns(self.host)}
}
pub(crate) fn pattern(index:u32)->u32 {index.wrapping_mul(0x9e3779b9)^0xa2005a5a}

#[cfg(not(test))]
fn prepare_falcon<'a>(device:&'a crate::pci_device::Device<'_>,host:&'a crate::acpi_host::BootstrapHost)->Result<Falcon<'a>,Error> {
    use aluminos_acpi::host::HostError;
    let mut falcon=Falcon {bar:device.bar_window(0,0x840000,4096)?,host};
    crate::nvidia_falcon::reset(&mut falcon)?;
    drop(falcon);
    let mut riscv=Falcon {bar:device.bar_window(0,0x841000,4096)?,host};
    let bcr=riscv.bar.read32(0x668)?;
    if bcr==u32::MAX || bcr&0xffff0000==0xbadf0000 {return Err(HostError::Denied.into());}
    if bcr&0x10!=0 {
        riscv.bar.write32(0x668,0)?;
        crate::nvidia_falcon::wait(&mut riscv,0x668,0x11,1)?;
    }
    drop(riscv);
    let mut falcon=Falcon {bar:device.bar_window(0,0x840000,4096)?,host};
    if let Err(source)=crate::nvidia_falcon::configure(&mut falcon) {
        return Err(Error::FalconConfig {source,fbif:falcon.bar.read32(0x600)?,ctl:falcon.bar.read32(0x624)?,hwcfg2:falcon.bar.read32(0xf4)?});
    }
    Ok(falcon)
}
