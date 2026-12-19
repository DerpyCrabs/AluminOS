//! Isolated A2000 bring-up through native ownership, reset and bounded MMIO.
//! Inventory descriptors alone confer no device authority.
#![deny(unsafe_op_in_unsafe_fn)]
use aluminos_pci::Function;
#[cfg(not(test))]
#[path="nvidia_channel.rs"]
mod channel;
#[cfg(not(test))]
use channel::{Key,Ledger};
#[cfg(not(test))]
#[path="nvidia_retained_shutdown.rs"]
mod retained_shutdown;
#[cfg(not(test))]
#[path="nvidia_retained_render.rs"]
mod retained_render;
#[cfg(not(test))]
#[path="nvidia_direct_scanout.rs"]
mod direct_scanout;
#[cfg(not(test))]
#[path="nvidia_gr_context.rs"]
mod gr_context;
#[cfg(not(test))]
#[path="nvidia_gr_channel.rs"]
mod gr_channel;
#[cfg(not(test))]
#[path="nvidia_video_channel.rs"]
mod video_channel;
#[cfg(not(test))]
#[path="nvidia_compute_image.rs"]
mod compute_image;
#[cfg(not(test))]
#[path="nvidia_compute_memory.rs"]
mod compute_memory;

#[allow(dead_code, reason = "The derived Debug implementation reports the full native failure payload")]
#[derive(Debug)]
pub enum Error {
    #[cfg(not(test))]
    Hda(aluminos_hda::controller::Fault),
    Host(aluminos_acpi::host::HostError),
    #[cfg(not(test))]
    Firmware(crate::nvidia_firmware::Error),
    #[cfg(not(test))]
    Vbios(crate::nvidia_vbios::Error),
    #[cfg(not(test))]
    Fwsec {source:crate::nvidia_fwsec::Error,descriptor:[u32;11]},
    #[cfg(not(test))]
    Gsp(crate::nvidia_gsp::Error),
    #[cfg(not(test))]
    GspInit(crate::nvidia_gsp_init::Error),
    #[cfg(not(test))]
    GspQueue {pci:[u32;128],response:core::result::Result<u32,crate::nvidia_gsp_init::Error>,head:u32,tail:u32,header:[u32;8],first:[u32;36],logs:[[u64;65];8]},
    GfwBoot {plm:u32,progress:u32,cpu:u32},
    Booter {cpu:u32,mailbox:u32,riscv:u32},
    GspCounter {head:u32,tail:u32,hardware_tail:u32},
    RmReply {function:u32,header:[u32;24]},
    Channel {method_bytes:usize,status:u32},
    Control {command:u32,status:u32},
    #[cfg(not(test))]
    DisplayCaps(crate::nvidia_display::Error),
    #[cfg(not(test))]
    DisplayModeCheck {source:crate::nvidia_display::Error,output:[u32;36]},
    DisplayCommit {phase:u32,step:u32,observed:u32,expected:u32},
    DisplayLink {display:u32,training:[u32;7],status:[u8;6]},
    DisplayRing {bar:u64,put:usize,get:u32,wrap:bool},
    IndependentFlip {window:u32,iteration:u32,put:usize,get:u32,state:u32,status:u32},
    DirectFlip {window:u32,iteration:u32,put:usize,get:u32,state:u32,notifier:[u32;4],exception:[u32;3],surface:[u32;4]},
    DisplayEdid {display:u32,source:aluminos_display::edid::Error},
    FaultRecovery {events:u32},
    CopyIrq {count:u64,leaf:[u32;8],top:u32},
    PerformanceTimeout {tx:u32,rx:u32,elapsed_ns:u64,polls:u32},
    DisplayIrqTable {count:u32,entry:[u32;4],categories:[u64;7]},
    Irq {expected:u64,count:u64,leaf:u32,top:u32},
    CopyTimeout {fence:u32,userd:[u32;4],polls:u32,elapsed_ns:u64},
    #[cfg(not(test))]
    GrQueue {class:u32,serial:u32,draining:bool,value:u32,fences:[u32;3],get:u32,next:u32,source:crate::nvidia_ce::PollError},
    #[cfg(not(test))]
    VideoQueue {class:u32,serial:u32,draining:bool,value:u32,get:u32,next:u32,source:crate::nvidia_ce::PollError},
    RmTimeout {tx:u32,rx:u32,registers:[u32;8]},
    FinalReset {source:aluminos_acpi::host::HostError},
    PostResetWpr {low:u32,high:u32},
    FwsecResult {cpu:u32,mailbox:u32,scratch:u32,lo:u32,hi:u32,expected:u64},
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
    pub hda:crate::hda_device::Evidence,
    pub inventory: Inventory,
    pub boot0: u32,
    pub register_bytes: u64,
    pub command: u32,
    pub vbios: (usize,usize,usize,u8,usize),
    pub frts: (u64,u32,u32,u32),
    pub gsp: (usize,u32),
    pub vram: (u64,u64),
    pub channel: (u32,usize),
    pub copy_irq:u32,
    pub gr_completions:u32,
    pub gr_submissions:u32,
    pub compute_stores:u32,
    pub fault_wait:(u32,u64),
    pub displays:(u32,u32),
    pub display_engine:(u32,u8,u8),
    pub routes:alloc::vec::Vec<(u32,u32)>,
    pub presentations:alloc::vec::Vec<[u64;3]>,
    pub cadence:alloc::vec::Vec<(u32,u64,[u64;48])>,
    pub mode_check:crate::nvidia_display::ModePerformance,
    pub windows:alloc::vec::Vec<(u32,u32,crate::nvidia_display::Surface)>,
    pub rasters:alloc::vec::Vec<(u32,u32,crate::nvidia_display::Raster)>,
    pub outputs:alloc::vec::Vec<crate::nvidia_display::OutputCaps>,
    pub monitors:alloc::vec::Vec<(u32,usize,aluminos_display::edid::Edid)>,
}

#[cfg(not(test))]
pub fn initialize(host: &'static crate::acpi_host::BootstrapHost,
    root: &aluminos_acpi::pci::PciRoot, inventory: &crate::pci_guest::Inventory<'static>,
    proof: &crate::boot_launch::VerifiedNvidiaHandoff,
    launch: &crate::boot_launch::Verified,
    interpreter: &'static aluminos_acpi::pci::Interpreter<'static>, frames:&'static crate::frame_owner::Frames,
    stage: &mut crate::pci_device::ClaimStage) -> Result<Evidence,Error> {
    match start(host,root,inventory,proof,launch,interpreter,frames,stage,false)? {
        Started::Probe(evidence)=>Ok(evidence),
        Started::Display(_)=>Err(aluminos_acpi::host::HostError::Invalid.into()),
    }
}
#[cfg(not(test))]
pub fn prepare(host: &'static crate::acpi_host::BootstrapHost,
    root: &aluminos_acpi::pci::PciRoot, inventory: &crate::pci_guest::Inventory<'static>,
    proof: &crate::boot_launch::VerifiedNvidiaHandoff,
    launch: &crate::boot_launch::Verified,
    interpreter: &'static aluminos_acpi::pci::Interpreter<'static>, frames:&'static crate::frame_owner::Frames,
    stage: &mut crate::pci_device::ClaimStage) -> Result<RetainedDisplay,Error> {
    match start(host,root,inventory,proof,launch,interpreter,frames,stage,true)? {
        Started::Display(display)=>Ok(display),
        Started::Probe(_)=>Err(aluminos_acpi::host::HostError::Invalid.into()),
    }
}
#[cfg(not(test))]
enum Started {Probe(Evidence),Display(RetainedDisplay)}
#[cfg(not(test))]
fn start(host: &'static crate::acpi_host::BootstrapHost,
    root: &aluminos_acpi::pci::PciRoot, inventory: &crate::pci_guest::Inventory<'static>,
    proof: &crate::boot_launch::VerifiedNvidiaHandoff,
    launch: &crate::boot_launch::Verified,
    interpreter: &'static aluminos_acpi::pci::Interpreter<'static>, frames:&'static crate::frame_owner::Frames,
    stage: &mut crate::pci_device::ClaimStage,retain:bool) -> Result<Started,Error> {
    use aluminos_acpi::host::{HostError, Width};
    let description = discover(inventory.functions()).map_err(|_|HostError::Denied)?;
    let device = crate::pci_device::claim_nvidia(host, root, inventory, proof, stage)?;
    // Like the virtio backend, these authentic service owners outlive every
    // DMA buffer. No stack reference is lifetime-cast into a retained driver.
    let device:&'static crate::pci_device::Device<'static>=alloc::boxed::Box::leak(alloc::boxed::Box::new(device));
    let mut bar = device.bar(0)?;
    if bar.len() != 4096 { return Err(HostError::Denied.into()); }
    device.enable_memory()?;
    // NVIDIA MIT-licensed hardware manual, manuals/ampere/ga100/dev_boot.ref.txt:
    // PMC_BOOT_0 at offset zero: architecture[28:24], implementation[23:20].
    let boot0 = bar.read32(0)?;
    if boot0 != bar.read32(0)? || (boot0 >> 20) & 0x1ff != 0x176 {
        return Err(HostError::Denied.into());
    }
    let register_bytes=bar.len();
    if !retain {
        // Exercise denied accesses in the actual native Host, not only a mock.
        if bar.read32(4096) != Err(HostError::Invalid)
            || !matches!(device.bar(1), Err(HostError::Denied))
            || !matches!(device.bar(5), Err(HostError::Invalid)) {
            return Err(HostError::Denied.into());
        }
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
    } else {drop(bar);}
    let mut pmc=device.bar_window(0,0,4096)?;
    if pmc.read32(0)?!=boot0 {return Err(HostError::Denied.into());}
    *stage=crate::pci_device::ClaimStage::DmaAdmission;
    let dma_proof=launch.nvidia_dma().ok_or(HostError::Denied)?;
    let platform=crate::board::dma::Platform::from_vfio_contract(interpreter,&dma_proof).map_err(|_|HostError::Denied)?;
    let domain=crate::dma::Domain::admit(&device,platform).map_err(|_|HostError::Denied)?;
    let domain:&'static crate::dma::Domain<'static,'static>=alloc::boxed::Box::leak(alloc::boxed::Box::new(domain));
    drop(pmc);
    let audio=crate::pci_device::claim_nvidia_audio(device,inventory,stage)?;
    let audio_platform=crate::board::dma::Platform::from_vfio_contract(interpreter,&dma_proof)
        .map_err(|_|HostError::Denied)?;
    let mut hda_device=Some(crate::hda_device::start(audio,host,frames,crate::hda_device::DmaSetup::Platform(audio_platform)).map_err(Error::Hda)?);
    let pages=frames.allocate(1,1).map_err(|_|HostError::NoMemory)?;
    let mut cpu=domain.map_owned(pages,crate::dma::Direction::Bidirectional,(1<<40)-1).map_err(|_|HostError::Denied)?;
    cpu.as_bytes_mut().fill(0);
    let flush_page=cpu.publish();
    program_sysmem_flush(&device,host,flush_page.address().get())?;
    // Destructive DMA and upload qualification belongs to the explicit probe.
    // Device admission already completed FLR for retained production startup.
    if !retain {
        let pmc=device.bar_window(0,0,4096)?;
        let pages=frames.allocate(1,1).map_err(|_|HostError::NoMemory)?;
        let mut cpu=domain.map_owned(pages,crate::dma::Direction::Bidirectional,(1<<40)-1).map_err(|_|HostError::Denied)?;
        for (i,word) in cpu.as_bytes_mut().chunks_exact_mut(4).enumerate() {
            word.copy_from_slice(&pattern(i as u32).to_le_bytes());
        }
        let buffer=cpu.publish();
        let dma_address=buffer.address().get();
        domain.enable_bus_master().map_err(|_|HostError::Denied)?;
        drop(pmc);
        let mut falcon=prepare_falcon(&device,host,0x840000)?;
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
        program_sysmem_flush(&device,host,flush_page.address().get())?;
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
        let mut falcon=prepare_falcon(&device,host,0x840000)?;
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
        program_sysmem_flush(&device,host,flush_page.address().get())?;
    }
    let mut pmc=device.bar_window(0,0,4096)?;
    if pmc.read32(0)?!=boot0 {return Err(HostError::Denied.into());}
    drop(pmc);
    *stage=crate::pci_device::ClaimStage::VbiosRead;
    let startup_prom=aluminos_acpi::host::Host::now_ns(host);
    // PROM is read-only here. Keep each lease below the native mapping journal limit.
    let mut rom=alloc::vec![0u8;0x100000];
    for offset in (0..rom.len()).step_by(0x10000) {
        let mut window=device.bar_window(0,0x300000+offset as u64,0x10000)?;
        for i in (0..0x10000).step_by(4) {
            rom[offset+i..offset+i+4].copy_from_slice(&window.read32(i)?.to_le_bytes());
        }
    }
    let startup_firmware=aluminos_acpi::host::Host::now_ns(host);
    *stage=crate::pci_device::ClaimStage::VbiosParse;
    let vbios=crate::nvidia_vbios::Vbios::parse(&rom).map_err(Error::Vbios)?;
    let fwsec=vbios.fwsec().map_err(Error::Vbios)?;
    *stage=crate::pci_device::ClaimStage::FwsecPrepare;
    // A requester FLR starts autonomous GFW/devinit. Do not reset its GSP
    // Falcon for FWSEC until boot has lowered PLM and declared completion.
    let mut gc6=Falcon {bar:device.bar_window(0,0x118000,4096)?,host};
    let ready=crate::nvidia_falcon::wait_gfw_boot(&mut gc6);
    let plm=gc6.bar.read32(0x128)?;let progress=if plm&1!=0 {gc6.bar.read32(0x234)?} else {0};drop(gc6);
    let mut gsp_core=Falcon {bar:device.bar_window(0,0x110000,4096)?,host};
    let halted=crate::nvidia_falcon::wait_bounded(&mut gsp_core,0x100,0x10,0x10,2_050_000_000,10_000_000);
    let cpu=gsp_core.bar.read32(0x100)?;drop(gsp_core);
    if ready.is_err() || halted.is_err() {return Err(Error::GfwBoot {plm,progress,cpu});}
    let mut descriptor=[0u32;11];
    for (slot,b) in descriptor.iter_mut().zip(fwsec.descriptor.chunks_exact(4)) {*slot=u32::from_le_bytes(b.try_into().unwrap());}
    let failure=|source|Error::Fwsec {source,descriptor};
    let program=crate::nvidia_fwsec::Program::parse(fwsec.descriptor,fwsec.image).map_err(failure)?;
    let mut gc6=device.bar_window(0,0x118000,4096)?;
    let fb_mb=gc6.read32(0x3a4)?;drop(gc6);
    let mut display=device.bar_window(0,0x625000,4096)?;let vga=display.read32(0xf04)?;drop(display);
    let frts=crate::nvidia_fwsec::frts_offset(fb_mb,vga).map_err(failure)?;
    let mut fuses=device.bar_window(0,0x824000,4096)?;
    let fuse_bits=fuses.read32(0x1c0+4*(program.ucode as usize-1))?;drop(fuses);
    let pages=frames.allocate((program.size() as u64).div_ceil(4096),1).map_err(|_|HostError::NoMemory)?;
    let mut cpu=domain.map_owned(pages,crate::dma::Direction::ToDevice,(1<<40)-1).map_err(|_|HostError::Denied)?;
    program.prepare(cpu.as_bytes_mut(),fuse_bits,frts).map_err(failure)?;
    let expected=cpu.as_bytes_mut()[program.code_bytes..program.code_bytes+program.data_bytes].to_vec();
    let image=cpu.publish();
    let control=device.bar_window(0,0,4096)?;domain.enable_bus_master().map_err(|_|HostError::Denied)?;drop(control);
    *stage=crate::pci_device::ClaimStage::FwsecUpload;
    let (cpu,mailbox)=run_fwsec(&device,host,&program,image.address().get(),&expected,boot0)?;
    let mut bus=device.bar_window(0,0x1000,4096)?;let scratch=bus.read32(0x438)?;drop(bus);
    let mut mmu=device.bar_window(0,0x1fa000,4096)?;let lo=mmu.read32(0x824)?;let hi=mmu.read32(0x828)?;drop(mmu);
    if scratch>>16!=0 || u64::from(lo>>4)<<12!=frts || (u64::from(hi>>4)<<12)<frts || (u64::from(hi>>4)<<12)>=frts+0x100000 {
        return Err(Error::FwsecResult {cpu,mailbox,scratch,lo,hi,expected:frts});
    }
    *stage=crate::pci_device::ClaimStage::GspPrepare;
    let (gsp,loader)=crate::nvidia_gsp::embedded().map_err(Error::Gsp)?;
    let layout=crate::nvidia_gsp::Layout::ga106(fb_mb,frts,loader.image.len(),gsp.image.len()).map_err(Error::Gsp)?;
    let radix=crate::nvidia_gsp::Radix::new(gsp.image.len()).map_err(Error::Gsp)?;
    let pages=frames.allocate((radix.total_bytes/4096) as u64,1).map_err(|_|HostError::NoMemory)?;
    let mut cpu=domain.map_owned(pages,crate::dma::Direction::ToDevice,(1<<40)-1).map_err(|_|HostError::Denied)?;
    let address=cpu.address().get();radix.encode(cpu.as_bytes_mut(),address,gsp.image).map_err(Error::Gsp)?;
    let gsp_image=cpu.publish();
    let pages=frames.allocate((loader.image.len() as u64).div_ceil(4096),1).map_err(|_|HostError::NoMemory)?;
    let mut cpu=domain.map_owned(pages,crate::dma::Direction::ToDevice,(1<<40)-1).map_err(|_|HostError::Denied)?;
    cpu.as_bytes_mut().fill(0);cpu.as_bytes_mut()[..loader.image.len()].copy_from_slice(loader.image);let loader_image=cpu.publish();
    let pages=frames.allocate(1,1).map_err(|_|HostError::NoMemory)?;
    let mut cpu=domain.map_owned(pages,crate::dma::Direction::ToDevice,(1<<40)-1).map_err(|_|HostError::Denied)?;
    cpu.as_bytes_mut().copy_from_slice(gsp.signature);let signature_image=cpu.publish();
    let metadata=layout.metadata(gsp_image.address().get(),gsp.image.len(),loader_image.address().get(),&loader,signature_image.address().get()).map_err(Error::Gsp)?;
    let pages=frames.allocate(1,1).map_err(|_|HostError::NoMemory)?;
    let mut cpu=domain.map_owned(pages,crate::dma::Direction::ToDevice,(1<<40)-1).map_err(|_|HostError::Denied)?;
    cpu.as_bytes_mut().fill(0);cpu.as_bytes_mut()[..256].copy_from_slice(&metadata);let metadata_image=cpu.publish();
    let ucodes=crate::nvidia_gsp::embedded_ucodes();
    let ucodes_radix=crate::nvidia_gsp::Radix::new(ucodes.len()).map_err(Error::Gsp)?;
    let pages=frames.allocate((ucodes_radix.total_bytes/4096) as u64,1).map_err(|_|HostError::NoMemory)?;
    let mut cpu=domain.map_owned(pages,crate::dma::Direction::ToDevice,(1<<40)-1).map_err(|_|HostError::Denied)?;
    let address=cpu.address().get();ucodes_radix.encode(cpu.as_bytes_mut(),address,ucodes).map_err(Error::Gsp)?;
    let ucodes_image=cpu.publish();
    let pages=frames.allocate((crate::nvidia_gsp_init::SHARED_BYTES/4096) as u64,1).map_err(|_|HostError::NoMemory)?;
    let mut cpu=domain.map_owned(pages,crate::dma::Direction::Bidirectional,(1<<40)-1).map_err(|_|HostError::Denied)?;
    let address=cpu.address().get();crate::nvidia_gsp_init::initialize_shared(cpu.as_bytes_mut(),address).map_err(Error::GspInit)?;
    let request=crate::nvidia_gsp_init::init_request(device.config_read(0,Width::U32)?,
        device.config_read(0x2c,Width::U32)?,u32::from(description.gpu.revision),0x100);
    cpu.as_bytes_mut()[crate::nvidia_gsp_init::COMMAND+4096..crate::nvidia_gsp_init::COMMAND+8192].copy_from_slice(&request);
    let mut queues=cpu.publish();
    let pages=frames.allocate(1,1).map_err(|_|HostError::NoMemory)?;
    let mut cpu=domain.map_owned(pages,crate::dma::Direction::Bidirectional,(1<<40)-1).map_err(|_|HostError::Denied)?;
    cpu.as_bytes_mut().fill(0);let monitor=cpu.publish();
    let rm_args=crate::nvidia_gsp_init::rm_arguments(queues.address().get(),monitor.address().get(),ucodes_image.address().get(),ucodes.len()).map_err(Error::GspInit)?;
    let pages=frames.allocate(1,1).map_err(|_|HostError::NoMemory)?;
    let mut cpu=domain.map_owned(pages,crate::dma::Direction::ToDevice,(1<<40)-1).map_err(|_|HostError::Denied)?;
    cpu.as_bytes_mut().fill(0);cpu.as_bytes_mut()[..rm_args.len()].copy_from_slice(&rm_args);let rm_image=cpu.publish();
    let mut logs=alloc::vec::Vec::new();let mut log_addresses=[0;crate::nvidia_gsp_init::LOG_COUNT];
    for address in &mut log_addresses {
        let pages=frames.allocate((crate::nvidia_gsp_init::LOG_BYTES/4096) as u64,1).map_err(|_|HostError::NoMemory)?;
        let mut cpu=domain.map_owned(pages,crate::dma::Direction::Bidirectional,(1<<40)-1).map_err(|_|HostError::Denied)?;
        *address=cpu.address().get();crate::nvidia_gsp_init::initialize_log(cpu.as_bytes_mut(),*address).map_err(Error::GspInit)?;
        logs.push(cpu.publish());
    }
    let args=crate::nvidia_gsp_init::libos_arguments(rm_image.address().get(),log_addresses).map_err(Error::GspInit)?;
    let pages=frames.allocate(1,1).map_err(|_|HostError::NoMemory)?;
    let mut cpu=domain.map_owned(pages,crate::dma::Direction::ToDevice,(1<<40)-1).map_err(|_|HostError::Denied)?;
    cpu.as_bytes_mut().copy_from_slice(&args);let args_image=cpu.publish();
    let load=crate::nvidia_firmware::embedded().map_err(Error::Firmware)?;
    let mut fuses=device.bar_window(0,0x824000,4096)?;let load_fuses=fuses.read32(0x140+4*(load.ucode_id as usize-1))?;drop(fuses);
    let pages=frames.allocate((load.image.len() as u64).div_ceil(4096),1).map_err(|_|HostError::NoMemory)?;
    let mut cpu=domain.map_owned(pages,crate::dma::Direction::ToDevice,(1<<40)-1).map_err(|_|HostError::Denied)?;
    load.prepare(cpu.as_bytes_mut(),load_fuses).map_err(Error::Firmware)?;let load_image=cpu.publish();
    let mut pci_snapshot=[0u32;128];
    for (i,value) in pci_snapshot[..64].iter_mut().enumerate() {*value=device.config_read(i*4,Width::U32)?;}
    let mut mirror=device.bar_window(0,0x88000,4096)?;
    for (i,value) in pci_snapshot[64..].iter_mut().enumerate() {*value=mirror.read32(i*4)?;}
    drop(mirror);
    *stage=crate::pci_device::ClaimStage::GspBoot;
    let mut gsp_core=Falcon {bar:device.bar_window(0,0x110000,4096)?,host};crate::nvidia_falcon::reset(&mut gsp_core)?;
    gsp_core.bar.write32(0xc00,0)?;gsp_core.bar.write32(0xc84,0)?;
    gsp_core.bar.write32(0x40,args_image.address().get() as u32)?;gsp_core.bar.write32(0x44,(args_image.address().get()>>32) as u32)?;drop(gsp_core);
    let mut riscv=device.bar_window(0,0x111000,4096)?;riscv.write32(0x668,0x111)?;drop(riscv);
    let (cpu,mailbox)=run_booter(&device,host,&load,load_image.address().get(),boot0,metadata_image.address().get())?;
    // Firmware publishes its boot version through FALCON_OS after BooterLoad.
    let mut gsp_core=device.bar_window(0,0x110000,4096)?;
    gsp_core.write32(0x80,loader.app_version)?;drop(gsp_core);
    let mut riscv=device.bar_window(0,0x111000,4096)?;let riscv_state=riscv.read32(0x388)?;drop(riscv);
    if mailbox!=0 || riscv_state&0x80==0 {return Err(Error::Booter {cpu,mailbox,riscv:riscv_state});}
    let mut gsp_core=Falcon {bar:device.bar_window(0,0x110000,4096)?,host};
    // Link the firmware-owned status queue before publishing the first command.
    crate::nvidia_gsp_init::wait_status_header(|| {
        let mut bytes=[0u8;32];
        for (i,word) in bytes.chunks_exact_mut(2).enumerate() {
            // SAFETY: firmware permits observation of this shared header; no
            // ownership is inferred until its complete geometry validates.
            let value=unsafe {queues.read_u16(crate::nvidia_gsp_init::STATUS+i*2)}
                .map_err(|_|crate::nvidia_gsp_init::Error::Bounds)?;
            word.copy_from_slice(&value.to_le_bytes());
        }
        Ok(bytes)
    },||aluminos_acpi::host::Host::now_ns(host),4_000_000_000,10_000_000)
        .map_err(Error::GspInit)?;
    queues.before_doorbell();gsp_core.bar.write32(0xc00,1)?;
    drop(gsp_core);
    let mut head=0;let mut tail=0;let mut resuming=false;
    let mut header=[0u32;8];let mut first=[0u32;36];
    let mut response=Err(crate::nvidia_gsp_init::Error::Timeout);
    let mut static_bytes=0;let mut hs_count=0;let mut bar1_root=None;
    for _ in 0..16 {
        let mut core=Falcon {bar:device.bar_window(0,0x110000,4096)?,host};
        let start=aluminos_acpi::host::Host::now_ns(host);let mut previous=start;
        let mut available=false;
        for _ in 0..10_000_000 {
            let observed=core.bar.read32(0xc80)?;
            head=crate::nvidia_gsp_init::resumed_producer(observed,head,tail,resuming)
                .map_err(|_|Error::GspCounter {head:observed,tail,hardware_tail:core.bar.read32(0xc84).unwrap_or(u32::MAX)})?;
            if observed!=0 {resuming=false;}
            if crate::nvidia_gsp_init::occupied(head,tail).map_err(Error::GspInit)?!=0 {
                available=true;break;
            }
            let now=aluminos_acpi::host::Host::now_ns(host);
            if now<previous {return Err(HostError::Internal.into());}previous=now;
            if now-start>=5_000_000_000 {break;}
            core::hint::spin_loop();
        }
        drop(core);
        if !available {break;}
        let mut packet=[0u8;4096];
        let offset=crate::nvidia_gsp_init::STATUS+4096+(tail%crate::nvidia_gsp_init::SLOTS) as usize*4096;
        for (i,word) in packet.chunks_exact_mut(2).enumerate() {
            // SAFETY: published occupied slot remains firmware-immutable until
            // our consumer index advances. Copy it before returning ownership.
            word.copy_from_slice(&unsafe {queues.read_u16(offset+i*2)}.map_err(|_|HostError::Denied)?.to_le_bytes());
        }
        for (i,word) in first.iter_mut().enumerate() {*word=u32::from_le_bytes(packet[i*4..i*4+4].try_into().unwrap());}
        for (i,word) in header.iter_mut().enumerate() {
            // SAFETY: immutable geometry already validated above.
            let offset=crate::nvidia_gsp_init::STATUS+i*4;
            *word=u32::from(unsafe {queues.read_u16(offset)}.map_err(|_|HostError::Denied)?)
                |u32::from(unsafe {queues.read_u16(offset+2)}.map_err(|_|HostError::Denied)?)<<16;
        }
        if first[6]==0x10003 {
            let hs=crate::nvidia_gsp_init::hs_binary(&packet,layout.non_wpr).map_err(Error::GspInit)?;
            tail=tail.wrapping_add(1);
            queues.before_doorbell();
            let mut core=device.bar_window(0,0x110000,4096)?;core.write32(0xc84,tail)?;drop(core);
            run_hs_binary(&device,host,&hs,args_image.address().get(),loader.app_version)?;
            resuming=true;hs_count+=1;
            continue;
        }
        response=crate::nvidia_gsp_init::response(&packet,0x10001,1).and_then(|reply|{
            static_bytes=reply.payload.len();
            if reply.status==0 {bar1_root=crate::nvidia_gsp_init::bar1_root(reply.payload,layout.fb)?;}
            Ok(reply.status)
        });
        break;
    }
    // Failed initialization quarantines every firmware-visible allocation.
    if response!=Ok(0) || static_bytes==0 {
    let mut log_snapshot=[[0u64;65];8];
    for (log,snapshot) in logs.iter().zip(&mut log_snapshot) {
        // SAFETY: diagnostic observation of firmware's log publication counter
        // and ring. These snapshots confer no ownership or executable authority.
        let read=|offset|->Result<u64,Error> {
            let mut value=0u64;
            for i in 0..4 {value|=u64::from(unsafe {log.read_u16(offset+i*2)}.map_err(|_|HostError::Denied)?)<<(i*16);}
            Ok(value)
        };
        let put=read(0)?;snapshot[0]=put;
        let start=put.saturating_sub(64);
        for i in start..put {snapshot[1+(i-start) as usize]=read(8+(i%8191) as usize*8)?;}
    }
    return Err(Error::GspQueue {pci:pci_snapshot,response,head,tail,header,first,logs:log_snapshot});
    }
    // Consume the matched init response before entering the RM object lifecycle.
    tail=tail.wrapping_add(1);
    let mut tx_head=1;
    let startup_display=aluminos_acpi::host::Host::now_ns(host);
    let client=0xc1000001u32;
    let mut parameters=[0u8;120];
    parameters[..4].copy_from_slice(&client.to_le_bytes());
    parameters[4..8].copy_from_slice(&1u32.to_le_bytes());
    parameters[8..16].copy_from_slice(b"AluminOS");
    let request=crate::nvidia_gsp_init::rm_alloc(2,client,0,client,0,&parameters).map_err(Error::GspInit)?;
    let reply=queue_exchange(&device,host,&mut queues,&mut tx_head,&mut tail,&request)?;
    check_rm_reply(&reply,&request)?;
    let mut sequence=3;
    let device_handle=0xc1000080;
    let subdevice_handle=0xc1002080;
    let vaspace_handle=0xc10090f1u32;
    let memory_handle=0xc1000040;
    let mut device_params=[0u8;56];device_params[48..52].copy_from_slice(&2u32.to_le_bytes());
    let mut va_params=[0u8;56];va_params[4..8].copy_from_slice(&8u32.to_le_bytes());
    va_params[8..16].copy_from_slice(&crate::nvidia_gpu_vm::VA_LIMIT.to_le_bytes());
    va_params[32..36].copy_from_slice(&65536u32.to_le_bytes());
    let mut memory_params=[0u8;128];
    memory_params[..4].copy_from_slice(&0x414c554du32.to_le_bytes());
    memory_params[8..12].copy_from_slice(&0x100u32.to_le_bytes());
    memory_params[24..28].copy_from_slice(&0x10000000u32.to_le_bytes());
    memory_params[28..32].copy_from_slice(&4u32.to_le_bytes());
    memory_params[64..72].copy_from_slice(&131072u64.to_le_bytes());
    memory_params[72..80].copy_from_slice(&65536u64.to_le_bytes());
    let mut memory_extent=(0,0);
    for (parent,object,class,params) in [(client,device_handle,0x80,&device_params[..]),
        (device_handle,subdevice_handle,0x2080,&[0u8;4][..]),
        (device_handle,vaspace_handle,0x90f1,&va_params[..]),
        (device_handle,memory_handle,0x40,&memory_params[..])] {
        let request=crate::nvidia_gsp_init::rm_alloc(sequence,client,parent,object,class,params).map_err(Error::GspInit)?;
        let reply=queue_exchange(&device,host,&mut queues,&mut tx_head,&mut tail,&request)?;
        check_rm_reply(&reply,&request)?;
        if class==0x40 {
            let p=crate::nvidia_gsp_init::rm_response(&reply,103,sequence).map_err(Error::GspInit)?.payload;
            if p.len()!=160 {return Err(Error::GspInit(crate::nvidia_gsp_init::Error::Bounds));}
            memory_extent=crate::nvidia_gsp_init::vram_extent(&p[32..],layout.non_wpr,131072).map_err(Error::GspInit)?;
            if !retain {verify_vram(&device,memory_extent.0,memory_extent.1)?;}
        }
        sequence+=1;
    }
    let display_handle=0xc1000073;
    let request=crate::nvidia_gsp_init::rm_alloc(sequence,client,device_handle,display_handle,0x73,&[]).map_err(Error::GspInit)?;
    let reply=queue_exchange(&device,host,&mut queues,&mut tx_head,&mut tail,&request)?;
    check_rm_reply(&reply,&request)?;sequence+=1;
    // Only instantiate the display class whose method interface we implement.
    let request=crate::nvidia_gsp_init::rm_control(sequence,client,subdevice_handle,0x20801320,&[0;904]).map_err(Error::GspInit)?;
    let reply=queue_exchange(&device,host,&mut queues,&mut tx_head,&mut tail,&request)?;check_rm_reply(&reply,&request)?;
    let payload=crate::nvidia_gsp_init::rm_response(&reply,76,sequence).map_err(Error::GspInit)?.payload;
    let mut scanout_pool=crate::nvidia_display::VramPool::from_regions(&payload[40..],layout.non_wpr).map_err(Error::DisplayCaps)?;
    sequence+=1;
    let request=crate::nvidia_gsp_init::rm_control(sequence,client,device_handle,0x800292,&[0;804]).map_err(Error::GspInit)?;
    let reply=queue_exchange(&device,host,&mut queues,&mut tx_head,&mut tail,&request)?;
    check_rm_reply(&reply,&request)?;sequence+=1;
    for class in [0xc670,0xc67d,0xc67e,0xc372] {
        if !crate::nvidia_gsp_init::class_supported(&reply[96..900],class).map_err(Error::GspInit)? {return Err(HostError::Invalid.into());}
    }
    let request=crate::nvidia_gsp_init::rm_control(sequence,client,display_handle,0x730101,&[0;2]).map_err(Error::GspInit)?;
    let reply=queue_exchange(&device,host,&mut queues,&mut tx_head,&mut tail,&request)?;
    check_rm_reply(&reply,&request)?;sequence+=1;
    let common_caps=reply[97];
    let engine_handle=0xc100c670;
    let request=crate::nvidia_gsp_init::rm_alloc(sequence,client,device_handle,engine_handle,0xc670,&[]).map_err(Error::GspInit)?;
    let reply=queue_exchange(&device,host,&mut queues,&mut tx_head,&mut tail,&request)?;
    check_rm_reply(&reply,&request)?;sequence+=1;
    let request=crate::nvidia_gsp_init::rm_control(sequence,client,display_handle,0x730102,&[0;12]).map_err(Error::GspInit)?;
    let reply=queue_exchange(&device,host,&mut queues,&mut tx_head,&mut tail,&request)?;
    check_rm_reply(&reply,&request)?;sequence+=1;
    let engine_counts=crate::nvidia_display::head_count(&reply[96..108]).map_err(Error::DisplayCaps)?;
    let request=crate::nvidia_gsp_init::rm_control(sequence,client,engine_handle,0x50700709,&[0;8]).map_err(Error::GspInit)?;
    let reply=queue_exchange(&device,host,&mut queues,&mut tx_head,&mut tail,&request)?;
    check_rm_reply(&reply,&request)?;sequence+=1;
    if reply[96..100]!=[0;4] {return Err(HostError::Invalid.into());}
    let display_engine=(engine_counts,common_caps,reply[100]);
    let request=crate::nvidia_gsp_init::rm_control(sequence,client,display_handle,0x730107,&[0;12]).map_err(Error::GspInit)?;
    let reply=queue_exchange(&device,host,&mut queues,&mut tx_head,&mut tail,&request)?;
    check_rm_reply(&reply,&request)?;sequence+=1;
    let supported=u32::from_le_bytes(reply[100..104].try_into().unwrap());
    let mut params=[0;16];params[8..12].copy_from_slice(&supported.to_le_bytes());
    let request=crate::nvidia_gsp_init::rm_control(sequence,client,display_handle,0x730108,&params).map_err(Error::GspInit)?;
    let reply=queue_exchange(&device,host,&mut queues,&mut tx_head,&mut tail,&request)?;
    check_rm_reply(&reply,&request)?;sequence+=1;
    let connected=u32::from_le_bytes(reply[104..108].try_into().unwrap());
    if supported==0 || connected&!supported!=0 {return Err(HostError::Invalid.into());}
    let displays=(supported,connected);
    let mut monitors=alloc::vec::Vec::new();
    let mut outputs=alloc::vec::Vec::new();
    for bit in 0..32 {
        let id=1u32<<bit;if connected&id==0 {continue;}
        let mut params=[0u8;2064];params[4..8].copy_from_slice(&id.to_le_bytes());
        params[8..12].copy_from_slice(&2048u32.to_le_bytes());
        // Read the monitor's raw EDID, not a host override or cooked timing set.
        params[12..16].copy_from_slice(&2u32.to_le_bytes());
        let request=crate::nvidia_gsp_init::rm_control(sequence,client,display_handle,0x730245,&params).map_err(Error::GspInit)?;
        let reply=queue_exchange(&device,host,&mut queues,&mut tx_head,&mut tail,&request)?;
        check_rm_reply(&reply,&request)?;sequence+=1;
        let bytes=u32::from_le_bytes(reply[104..108].try_into().unwrap()) as usize;
        if bytes>2048 || reply[96..100]!=[0;4] || reply[100..104]!=id.to_le_bytes() {return Err(HostError::Invalid.into());}
        let edid=aluminos_display::edid::Edid::parse(&reply[112..112+bytes])
            .map_err(|source|Error::DisplayEdid {display:id,source})?;
        let mut params=[0u8;16];params[4..8].copy_from_slice(&id.to_le_bytes());
        let request=crate::nvidia_gsp_init::rm_control(sequence,client,display_handle,0x731140,&params).map_err(Error::GspInit)?;
        let reply=queue_exchange(&device,host,&mut queues,&mut tx_head,&mut tail,&request)?;
        check_rm_reply(&reply,&request)?;sequence+=1;
        let dfp:[u8;16]=reply[96..112].try_into().unwrap();
        let mut dongle=None;
        if u32::from_le_bytes(dfp[8..12].try_into().unwrap())&7==0 {
            let request=crate::nvidia_gsp_init::rm_control(sequence,client,display_handle,0x731142,&params).map_err(Error::GspInit)?;
            let reply=queue_exchange(&device,host,&mut queues,&mut tx_head,&mut tail,&request)?;
            check_rm_reply(&reply,&request)?;sequence+=1;
            dongle=Some(<[u8;16]>::try_from(&reply[96..112]).unwrap());
        }
        let mut params=[0u8;20];params[4..8].copy_from_slice(&id.to_le_bytes());
        let request=crate::nvidia_gsp_init::rm_control(sequence,client,display_handle,0x73028a,&params).map_err(Error::GspInit)?;
        let reply=queue_exchange(&device,host,&mut queues,&mut tx_head,&mut tail,&request)?;
        check_rm_reply(&reply,&request)?;sequence+=1;
        let clocks:[u8;20]=reply[96..116].try_into().unwrap();
        let mut params=[0u8;56];params[4..8].copy_from_slice(&id.to_le_bytes());
        let request=crate::nvidia_gsp_init::rm_control(sequence,client,display_handle,0x73028b,&params).map_err(Error::GspInit)?;
        let reply=queue_exchange(&device,host,&mut queues,&mut tx_head,&mut tail,&request)?;
        check_rm_reply(&reply,&request)?;sequence+=1;
        let caps=crate::nvidia_display::OutputCaps::decode(id,&dfp,&clocks,&reply[96..152],dongle.as_ref().map(|d|&d[..]))
            .map_err(Error::DisplayCaps)?;
        outputs.push(caps);
        monitors.push((id,bytes,edid));
    }

    let mut routes=alloc::vec::Vec::new();
    let mut excluded=0u8;
    for output in &outputs {
        if output.resource_type!=2 {return Err(HostError::Unsupported.into());}
        let sor=if common_caps&8!=0 {
            let params=crate::nvidia_display::assign_sor(output.display,excluded).map_err(Error::DisplayCaps)?;
            let request=crate::nvidia_gsp_init::rm_control(sequence,client,display_handle,0x731152,&params).map_err(Error::GspInit)?;
            let reply=queue_exchange(&device,host,&mut queues,&mut tx_head,&mut tail,&request)?;
            check_rm_reply(&reply,&request)?;sequence+=1;
            crate::nvidia_display::assigned_sor(&reply[96..176],output.display,excluded).map_err(Error::DisplayCaps)?
        } else {
            if output.resource_index>=4 || excluded&(1<<output.resource_index)!=0 {return Err(HostError::Unsupported.into());}
            output.resource_index
        };
        // Read back the independent resource query after assigning the crossbar.
        let mut params=[0u8;56];params[4..8].copy_from_slice(&output.display.to_le_bytes());
        let request=crate::nvidia_gsp_init::rm_control(sequence,client,display_handle,0x73028b,&params).map_err(Error::GspInit)?;
        let reply=queue_exchange(&device,host,&mut queues,&mut tx_head,&mut tail,&request)?;
        check_rm_reply(&reply,&request)?;sequence+=1;
        if reply[96..100]!=[0;4] || reply[100..104]!=output.display.to_le_bytes()
            || reply[104..108]!=sor.to_le_bytes() || reply[108..112]!=2u32.to_le_bytes() {
            return Err(HostError::Invalid.into());
        }
        excluded|=1<<sor;routes.push((output.display,sor));
    }
    let mode_requests=crate::nvidia_display::mode_requests(option_env!("ALUMINOS_DISPLAY_MODES").unwrap_or("")).map_err(Error::DisplayCaps)?;
    if mode_requests.iter().any(|r|!outputs.iter().any(|o|o.display==r.display)) {return Err(HostError::Invalid.into());}
    let mut dp_links=alloc::vec::Vec::new();
    {
        let mut rpc=|command:u32,params:&[u8]|->Result<[u8;4096],Error> {
            let request=crate::nvidia_gsp_init::rm_control(sequence,client,display_handle,command,params).map_err(Error::GspInit)?;
            let reply=queue_exchange(&device,host,&mut queues,&mut tx_head,&mut tail,&request)?;
            check_rm_reply(&reply,&request)?;sequence+=1;Ok(reply)
        };
        if outputs.iter().any(|o|o.signal==crate::nvidia_display::Signal::DisplayPort) {rpc(0x731365,&[0;4])?;}
        for output in &outputs {
            if output.signal!=crate::nvidia_display::Signal::DisplayPort {continue;}
            let sor=routes.iter().find(|r|r.0==output.display).ok_or(HostError::Invalid)?.1;
            let mut caps=[0u8;64];caps[4..8].copy_from_slice(&sor.to_le_bytes());
            let reply=rpc(0x731369,&caps)?;
            let source=match u32::from_le_bytes(reply[104..108].try_into().unwrap()) {1=>6,2=>10,3=>20,4=>30,_=>return Err(HostError::Unsupported.into())};
            let increased=reply[118]!=0;
            let mut receiver=[0u8;16];
            for address in [0u32,0x2200] {
                if address!=0 && receiver[14]&128==0 {break;}
                receiver=dp_aux_read(host,output.display,address,&mut rpc)?;
            }
            let link=crate::nvidia_display::DpLink::receiver(&receiver,source).map_err(Error::DisplayCaps)?;
            dp_links.push((output.display,link,increased));
        }
    }

    let pages=frames.allocate(1,1).map_err(|_|HostError::NoMemory)?;
    let mut cpu=domain.map_owned(pages,crate::dma::Direction::Bidirectional,(1<<40)-1).map_err(|_|HostError::Denied)?;
    cpu.as_bytes_mut().fill(0);
    for (i,word) in crate::nvidia_display::CORE_PROBE.iter().enumerate() {cpu.as_bytes_mut()[i*4..i*4+4].copy_from_slice(&word.to_le_bytes());}
    let mut display_push=cpu.publish();
    let push_memory=0xc100003e;let push_context=0xc1000002;let core_channel=0xc100c67d;
    let request=crate::nvidia_gsp_init::rm_display_memory(sequence,client,device_handle,push_memory,display_push.address().get(),4096).map_err(Error::GspInit)?;
    let reply=queue_exchange(&device,host,&mut queues,&mut tx_head,&mut tail,&request)?;
    check_rm_reply(&reply,&request)?;sequence+=1;
    let pages=frames.allocate(1,1).map_err(|_|HostError::NoMemory)?;
    let mut cpu=domain.map_owned(pages,crate::dma::Direction::Bidirectional,(1<<40)-1).map_err(|_|HostError::Denied)?;
    cpu.as_bytes_mut().fill(0);let mut display_notifier=cpu.publish();
    let notify_context=0xc1001002;
    let pages=frames.allocate(16,16).map_err(|_|HostError::NoMemory)?;
    let mut cpu=domain.map_owned(pages,crate::dma::Direction::Bidirectional,(1<<40)-1).map_err(|_|HostError::Denied)?;
    crate::nvidia_display::instance_table(cpu.as_bytes_mut(),&[crate::nvidia_display::Binding {
        client,handle:notify_context,channel:0,address:display_notifier.address().get(),bytes:4096,memory:crate::nvidia_display::Memory::CoherentRam,layout:crate::nvidia_display::Layout::Pitch,
    }]).map_err(Error::DisplayCaps)?;
    let mut display_instance=cpu.publish();
    let params=crate::nvidia_display::instance_memory(display_instance.address().get()).map_err(Error::DisplayCaps)?;
    let request=crate::nvidia_gsp_init::rm_control(sequence,client,subdevice_handle,0x20800a49,&params).map_err(Error::GspInit)?;
    let reply=queue_exchange(&device,host,&mut queues,&mut tx_head,&mut tail,&request)?;
    check_rm_reply(&reply,&request)?;sequence+=1;
    let params=crate::nvidia_display::push_context(push_memory).map_err(Error::DisplayCaps)?;
    let request=crate::nvidia_gsp_init::rm_alloc(sequence,client,device_handle,push_context,2,&params).map_err(Error::GspInit)?;
    let reply=queue_exchange(&device,host,&mut queues,&mut tx_head,&mut tail,&request)?;
    check_rm_reply(&reply,&request)?;sequence+=1;
    let params=crate::nvidia_display::core_pushbuffer(display_push.address().get()).map_err(Error::DisplayCaps)?;
    let request=crate::nvidia_gsp_init::rm_control(sequence,client,subdevice_handle,0x20800a58,&params).map_err(Error::GspInit)?;
    let reply=queue_exchange(&device,host,&mut queues,&mut tx_head,&mut tail,&request)?;
    check_rm_reply(&reply,&request)?;sequence+=1;
    let params=crate::nvidia_display::core_channel(push_context).map_err(Error::DisplayCaps)?;
    let request=crate::nvidia_gsp_init::rm_alloc(sequence,client,engine_handle,core_channel,0xc67d,&params).map_err(Error::GspInit)?;
    let reply=queue_exchange(&device,host,&mut queues,&mut tx_head,&mut tail,&request)?;
    check_rm_reply(&reply,&request)?;sequence+=1;
    // C67D core user area, defined by the display hardware interface.
    let mut control=device.bar_window(0,0x680000,4096)?;
    if control.read32(4)?!=0 {return Err(HostError::Invalid.into());}
    core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
    control.write32(0,12)?;
    crate::nvidia_display::drain(||control.read32(4),||aluminos_acpi::host::Host::now_ns(host),12,1_000_000_000,10_000_000)
        .map_err(|_|Error::DisplayCaps(crate::nvidia_display::Error::Resources))?;
    drop(control);
    let mut put=12usize;
    for slot in 0..2 {
        if read_display_notifier(&display_notifier,slot*16)?!=0 {return Err(HostError::Invalid.into());}
        let words=crate::nvidia_display::core_update(notify_context,(slot*16) as u32).map_err(Error::DisplayCaps)?;
        for word in words {
            unsafe {display_push.write_u16(put,word as u16)}.map_err(|_|HostError::Denied)?;
            unsafe {display_push.write_u16(put+2,(word>>16) as u16)}.map_err(|_|HostError::Denied)?;
            put+=4;
        }
        core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
        let mut control=device.bar_window(0,0x680000,4096)?;control.write32(0,put as u32)?;
        crate::nvidia_display::drain(||control.read32(4),||aluminos_acpi::host::Host::now_ns(host),put as u32,1_000_000_000,10_000_000)
            .map_err(|_|Error::DisplayCaps(crate::nvidia_display::Error::Resources))?;
        drop(control);
        crate::nvidia_display::drain(||crate::nvidia_display::completion_progress(read_display_notifier(&display_notifier,slot*16)?).map_err(|_|HostError::Invalid),
            ||aluminos_acpi::host::Host::now_ns(host),4,1_000_000_000,10_000_000)
            .map_err(|_|Error::DisplayCaps(crate::nvidia_display::Error::Resources))?;
    }
    for offset in (32..4096).step_by(4) {if read_display_notifier(&display_notifier,offset)?!=0 {return Err(HostError::Invalid.into());}}
    let mut caps=device.bar_window(0,0x640000,4096)?;
    let head_mask=caps.read32(0)?&255;let window_mask=caps.read32(4)?;
    if head_mask.count_ones()!=display_engine.0 || window_mask==0 {return Err(HostError::Invalid.into());}
    drop(caps);
    let mut retired_pushes=alloc::vec::Vec::new();let mut scanout_vram=alloc::vec::Vec::new();
    let mut windows=alloc::vec::Vec::new();let mut window_channels=alloc::vec::Vec::new();let mut used_windows=0u32;
    let mut bindings=alloc::vec![crate::nvidia_display::Binding {client,handle:notify_context,channel:0,address:display_notifier.address().get(),bytes:4096,memory:crate::nvidia_display::Memory::CoherentRam,layout:crate::nvidia_display::Layout::Pitch}];
    // Select only inactive heads from the hardware's currently armed SOR owners.
    let mut armed=device.bar_window(0,0x688000,4096)?;let mut used_heads=0u32;
    for sor in 0..4 {used_heads|=armed.read32(0x300+sor*0x20)?&255;}drop(armed);
    let mut rasters=alloc::vec::Vec::new();
    for output in &outputs {
        let edid=&monitors.iter().find(|m|m.0==output.display).ok_or(HostError::Invalid)?.2;
        let dp=dp_links.iter().find(|l|l.0==output.display);
        let explicit=mode_requests.iter().find(|r|r.display==output.display);
        let raster=if let Some(request)=explicit {
            if let Some(vic)=request.cta {crate::nvidia_display::Raster::explicit_cta(edid,output,dp.map(|l|l.1),vic)}
            else {crate::nvidia_display::Raster::requested(edid,output,dp.map(|l|l.1),request.width,request.height,request.refresh)}
        } else if let Some((_,link,_))=dp {
            let preferred=edid.preferred.ok_or(HostError::Unsupported)?;
            crate::nvidia_display::Raster::requested(edid,output,Some(*link),preferred.width,preferred.height,preferred.refresh_millihz().ok_or(HostError::Invalid)?)
        } else {crate::nvidia_display::Raster::select(edid,output)}.map_err(Error::DisplayCaps)?;
        if let Some((_,link,increased))=dp {crate::nvidia_display::dp::Stream::calculate(*link,raster,*increased).map_err(Error::DisplayCaps)?;}

        let head=(0..8).find(|h|head_mask&(1<<h)!=0 && used_heads&(1<<h)==0).ok_or(HostError::Unsupported)?;
        used_heads|=1<<head;
        for (method,value) in raster.methods(head).map_err(Error::DisplayCaps)?.into_iter()
            .chain(raster.primary_head(head,output.display).map_err(Error::DisplayCaps)?) {
            for word in [(1u32<<18)|method,value] {
                unsafe {display_push.write_u16(put,word as u16)}.map_err(|_|HostError::Denied)?;
                unsafe {display_push.write_u16(put+2,(word>>16) as u16)}.map_err(|_|HostError::Denied)?;put+=4;
            }
        }
        core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
        let mut control=device.bar_window(0,0x680000,4096)?;control.write32(0,put as u32)?;
        crate::nvidia_display::drain(||control.read32(4),||aluminos_acpi::host::Host::now_ns(host),put as u32,1_000_000_000,10_000_000)
            .map_err(|_|Error::DisplayCaps(crate::nvidia_display::Error::Resources))?;drop(control);
        let page=(0x2000+head*0x400)&!4095;
        let mut assembly=device.bar_window(0,0x680000+u64::from(page),4096)?;
        for (method,value) in raster.methods(head).map_err(Error::DisplayCaps)?.into_iter()
            .chain(raster.primary_head(head,output.display).map_err(Error::DisplayCaps)?) {
            let observed=assembly.read32((method-page) as usize)?;if observed!=value {return Err(Error::DisplayCommit {phase:u32::MAX,step:method,observed,expected:value});}
        }
        drop(assembly);rasters.push((output.display,head,raster));
        let window=(0..32).find(|w|window_mask&(1<<w)!=0 && used_windows&(1<<w)==0).ok_or(HostError::Unsupported)?;
        used_windows|=1<<window;
        for (method,value) in raster.primary_usage(window).map_err(Error::DisplayCaps)? {
            for word in [(1u32<<18)|method,value] {
                unsafe {display_push.write_u16(put,word as u16)}.map_err(|_|HostError::Denied)?;
                unsafe {display_push.write_u16(put+2,(word>>16) as u16)}.map_err(|_|HostError::Denied)?;put+=4;
            }
        }
        core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
        let mut control=device.bar_window(0,0x680000,4096)?;control.write32(0,put as u32)?;
        crate::nvidia_display::drain(||control.read32(4),||aluminos_acpi::host::Host::now_ns(host),put as u32,1_000_000_000,10_000_000)
            .map_err(|_|Error::DisplayCaps(crate::nvidia_display::Error::Resources))?;drop(control);
        let mut assembly=device.bar_window(0,0x681000,4096)?;
        for (method,value) in raster.primary_usage(window).map_err(Error::DisplayCaps)? {
            if assembly.read32((method-0x1000) as usize)?!=value {return Err(HostError::Invalid.into());}
        }
        drop(assembly);
        let surface=crate::nvidia_display::Surface::new(raster.timing.width,raster.timing.height).map_err(Error::DisplayCaps)?;
        let mut diagnostic_staging=if retain {None} else {
            let pages=frames.allocate((surface.bytes/4096) as u64,1).map_err(|_|HostError::NoMemory)?;
            Some(domain.map_owned(pages,crate::dma::Direction::Bidirectional,(1<<40)-1).map_err(|_|HostError::Denied)?)
        };
        let frame_context=0xc2000000+window;
        for frame in 0..2u32 {
            if let Some(cpu)=diagnostic_staging.as_mut() {surface.paint_frame(cpu.as_bytes_mut(),frame!=0).map_err(Error::DisplayCaps)?;}
            let vram_handle=0xc6000000+window+frame*256;
            let extent=scanout_pool.allocate(surface.bytes as u64).map_err(Error::DisplayCaps)?;
            let request=crate::nvidia_gsp_init::rm_scanout_memory(sequence,client,device_handle,vram_handle,extent.0,extent.1).map_err(Error::GspInit)?;
            let reply=queue_exchange(&device,host,&mut queues,&mut tx_head,&mut tail,&request)?;check_rm_reply(&reply,&request)?;sequence+=1;
            if let Some(cpu)=diagnostic_staging.as_mut() {upload_scanout_vram(&device,extent,cpu.as_bytes_mut())?;}
            scanout_vram.push(vram_handle);
            bindings.push(crate::nvidia_display::Binding {client,handle:frame_context+frame*256,channel:(window+1) as u8,
                address:extent.0,bytes:surface.bytes,memory:crate::nvidia_display::Memory::VideoRam,layout:crate::nvidia_display::Layout::Pitch});
        }
        drop(diagnostic_staging); // CPU staging was never published to the GPU.
        bindings.push(crate::nvidia_display::Binding {client,handle:notify_context,channel:(window+1) as u8,address:display_notifier.address().get(),bytes:4096,memory:crate::nvidia_display::Memory::CoherentRam,layout:crate::nvidia_display::Layout::Pitch});
        let mut table=alloc::vec![0u8;crate::nvidia_display::INSTANCE_BYTES];
        crate::nvidia_display::instance_table(&mut table,&bindings).map_err(Error::DisplayCaps)?;
        // All existing channels are drained; no UPDATE is in flight. Publish
        // the new binding before submitting any methods that reference it.
        for (i,b) in table.chunks_exact(2).enumerate() {
            unsafe {display_instance.write_u16(i*2,u16::from_le_bytes([b[0],b[1]]))}.map_err(|_|HostError::Denied)?;
        }
        let pages=frames.allocate(1,1).map_err(|_|HostError::NoMemory)?;
        let mut cpu=domain.map_owned(pages,crate::dma::Direction::Bidirectional,(1<<40)-1).map_err(|_|HostError::Denied)?;
        cpu.as_bytes_mut().fill(0);let mut stream=alloc::vec![0x60000001u32];
        for (method,value) in surface.methods(frame_context).map_err(Error::DisplayCaps)?.into_iter()
            .chain(surface.primary_window().map_err(Error::DisplayCaps)?) {stream.extend_from_slice(&[(1<<18)|method,value]);}
        for (i,word) in stream.iter().enumerate() {cpu.as_bytes_mut()[i*4..i*4+4].copy_from_slice(&word.to_le_bytes());}
        let push=cpu.publish();let memory=0xc3000000+window;let context=0xc4000000+window;let channel=0xc5000000+window;
        let request=crate::nvidia_gsp_init::rm_display_memory(sequence,client,device_handle,memory,push.address().get(),4096).map_err(Error::GspInit)?;
        let reply=queue_exchange(&device,host,&mut queues,&mut tx_head,&mut tail,&request)?;check_rm_reply(&reply,&request)?;sequence+=1;
        let params=crate::nvidia_display::push_context(memory).map_err(Error::DisplayCaps)?;
        let request=crate::nvidia_gsp_init::rm_alloc(sequence,client,device_handle,context,2,&params).map_err(Error::GspInit)?;
        let reply=queue_exchange(&device,host,&mut queues,&mut tx_head,&mut tail,&request)?;check_rm_reply(&reply,&request)?;sequence+=1;
        let params=crate::nvidia_display::window_pushbuffer(push.address().get(),window).map_err(Error::DisplayCaps)?;
        let request=crate::nvidia_gsp_init::rm_control(sequence,client,subdevice_handle,0x20800a58,&params).map_err(Error::GspInit)?;
        let reply=queue_exchange(&device,host,&mut queues,&mut tx_head,&mut tail,&request)?;check_rm_reply(&reply,&request)?;sequence+=1;
        let params=crate::nvidia_display::window_channel(context,window).map_err(Error::DisplayCaps)?;
        let request=crate::nvidia_gsp_init::rm_alloc(sequence,client,engine_handle,channel,0xc67e,&params).map_err(Error::GspInit)?;
        let reply=queue_exchange(&device,host,&mut queues,&mut tx_head,&mut tail,&request)?;check_rm_reply(&reply,&request)?;sequence+=1;
        let mut control=device.bar_window(0,0x690000+u64::from(window)*4096,4096)?;
        if control.read32(4)?!=0 {return Err(HostError::Invalid.into());}
        core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
        let target=(stream.len()*4) as u32;control.write32(0,target)?;
        crate::nvidia_display::drain(||control.read32(4),||aluminos_acpi::host::Host::now_ns(host),target,1_000_000_000,10_000_000)
            .map_err(|_|Error::DisplayCaps(crate::nvidia_display::Error::Resources))?;
        for (method,value) in surface.methods(frame_context).map_err(Error::DisplayCaps)?.into_iter()
            .chain(surface.primary_window().map_err(Error::DisplayCaps)?) {
            if control.read32(method as usize)?!=value {return Err(HostError::Invalid.into());}
        }
        drop(control);
        window_channels.push((window,channel,context,memory,DisplayCommands {
            device:&device,host,push,put:target as usize,bar:0x690000+u64::from(window)*4096,
        }));
        windows.push((output.display,window,surface));

    }

    let mut uses=alloc::vec::Vec::new();
    for (id,head,raster) in &rasters {
        let window=windows.iter().find(|w|w.0==*id).ok_or(HostError::Invalid)?.1;
        uses.push(crate::nvidia_display::ModeUse {head:*head,window,raster:*raster});
    }
    let sw_handle=0xc100c372;
    let request=crate::nvidia_gsp_init::rm_alloc(sequence,client,device_handle,sw_handle,0xc372,&[]).map_err(Error::GspInit)?;
    let reply=queue_exchange(&device,host,&mut queues,&mut tx_head,&mut tail,&request)?;check_rm_reply(&reply,&request)?;sequence+=1;
    let params=crate::nvidia_display::mode_possible(&uses).map_err(Error::DisplayCaps)?;
    let request=crate::nvidia_gsp_init::rm_control(sequence,client,sw_handle,0xc3720101,&params).map_err(Error::GspInit)?;
    let reply=queue_exchange(&device,host,&mut queues,&mut tx_head,&mut tail,&request)?;check_rm_reply(&reply,&request)?;sequence+=1;
    let mode_check=crate::nvidia_display::mode_possible_result(&reply[96..2144],&params).map_err(|source| {
        let mut output=[0;36];for (word,b) in output.iter_mut().zip(reply[2000..2144].chunks_exact(4)) {*word=u32::from_le_bytes(b.try_into().unwrap());}
        Error::DisplayModeCheck {source,output}
    })?;
    let request=crate::nvidia_gsp_init::rm_free(sequence,client,device_handle,sw_handle).map_err(Error::GspInit)?;
    let reply=queue_exchange(&device,host,&mut queues,&mut tx_head,&mut tail,&request)?;check_rm_reply(&reply,&request)?;sequence+=1;
    let mut display_commands=DisplayCommands {device:&device,host,push:display_push,put,bar:0x680000};
    // Exercise wrap/reuse before modesetting; only NOPs enter these batches.
    // The subsequent real UPDATEs must still complete on the same channels.
    for _ in 0..if retain {0}else{80} {
        display_commands.submit(&[0;32])?;
        for (_,_,_,_,commands) in &mut window_channels {
            commands.submit(&[0;32])?;
        }
    }
    // Initialize every retained scanout through the same admitted CE channel
    // used for later uploads. Both buffers must retire before any head UPDATE
    // can expose them; PRAMIN per-pixel reads remain a diagnostic operation.
    let mut retained_copy=if retain {
        let mut targets=alloc::vec::Vec::new();
        for (_,window,surface) in &windows {
            let mut extents=[(0,0);2];
            for (frame,extent) in extents.iter_mut().enumerate() {
                let binding=bindings.iter().find(|b|b.handle==0xc2000000+*window+frame as u32*256).ok_or(HostError::Invalid)?;
                *extent=(binding.address,binding.bytes as u64);
            }
            targets.push((*surface,extents));
        }
        let mut copy=RetainedCopy::prepare(device,host,domain,frames,&mut queues,&mut tx_head,&mut tail,&mut sequence,
            client,device_handle,subdevice_handle,vaspace_handle,memory_extent.0+65536,&targets)?;
        copy.verify_every_upload = launch.diagnostic == crate::browser_diagnostics::Diagnostic::NvidiaRetained;
        copy.initialize_scanouts()?;
        // Reserve the first pitch surfaces before the interlocked modeset.
        for ((_,window,_),(_,extents)) in windows.iter().zip(&targets) {
            copy.ledger.pin(*window,Key::Pitch(extents[0].0))?;
        }
        Some(copy)
    } else {None};
    // Establish window ownership while the armed windows are still disabled,
    // then enable the heads, present two frames, blank their windows, and
    // only after blanking completes disable the physical outputs.
    let mut presentations=alloc::vec![[0u64;3];windows.len()];
    let mut cadence=alloc::vec::Vec::new();
    for phase in 0..6u32 {
        if phase==1 {
            for (id,link,increased) in &dp_links {
                let (_,head,raster)=rasters.iter().find(|r|r.0==*id).ok_or(HostError::Invalid)?;
                let sor=routes.iter().find(|r|r.0==*id).ok_or(HostError::Invalid)?.1;
                let output=outputs.iter().find(|o|o.display==*id).ok_or(HostError::Invalid)?;
                let mut rpc=|command:u32,params:&[u8]|->Result<[u8;4096],Error> {
                    let request=crate::nvidia_gsp_init::rm_control(sequence,client,display_handle,command,params).map_err(Error::GspInit)?;
                    let reply=queue_exchange(&device,host,&mut queues,&mut tx_head,&mut tail,&request)?;
                    check_rm_reply(&reply,&request)?;sequence+=1;Ok(reply)
                };
                let params=link.training(*id,true).map_err(Error::DisplayCaps)?;
                let reply=rpc(0x731343,&params)?;
                let status=dp_aux_read::<6>(host,*id,0x202,&mut rpc)?;
                if !crate::nvidia_display::DpLink::training_status(u32::from_le_bytes(reply[112..116].try_into().unwrap())) || reply[108..112]!=params[12..16] || !link.trained(&status).map_err(Error::DisplayCaps)? {
                    let mut training=[0u32;7];for (v,b) in training.iter_mut().zip(reply[96..124].chunks_exact(4)) {*v=u32::from_le_bytes(b.try_into().unwrap());}
                    return Err(Error::DisplayLink {display:*id,training,status});
                }
                let stream=crate::nvidia_display::dp::Stream::calculate(*link,*raster,*increased).map_err(Error::DisplayCaps)?;
                rpc(0x731362,&stream.parameters(*head,sor,output.protocol).map_err(Error::DisplayCaps)?)?;
            }
            for (id,_,edid) in &monitors {if edid.hdmi {
                let params=crate::nvidia_display::hdmi_enable(*id,true).map_err(Error::DisplayCaps)?;
                let request=crate::nvidia_gsp_init::rm_control(sequence,client,display_handle,0x730273,&params).map_err(Error::GspInit)?;
                let reply=queue_exchange(&device,host,&mut queues,&mut tx_head,&mut tail,&request)?;check_rm_reply(&reply,&request)?;sequence+=1;
            }}
        }
        let mut words=alloc::vec::Vec::new();
        for (id,head,raster) in &rasters {
            let window=windows.iter().find(|w|w.0==*id).ok_or(HostError::Invalid)?.1;
            let (method,value)=if phase==0 {(0x1000+window*128,*head)} else {
                let sor=routes.iter().find(|r|r.0==*id).ok_or(HostError::Invalid)?.1;
                let protocol=outputs.iter().find(|o|o.display==*id).ok_or(HostError::Invalid)?.protocol;
                crate::nvidia_display::routed_output(sor,*head,protocol,phase<5).map_err(Error::DisplayCaps)?
            };
            words.extend_from_slice(&[(1<<18)|method,value]);
            if phase==2 {for (method,value) in raster.primary_usage(window).map_err(Error::DisplayCaps)? {
                words.extend_from_slice(&[(1<<18)|method,value]);
            }}
        }
        let slot=32+phase*16;
        words.extend_from_slice(&crate::nvidia_display::interlocked_update(notify_context,slot,if (2..=4).contains(&phase) {used_windows} else {0}).map_err(Error::DisplayCaps)?);
        display_commands.submit(&words)?;
        if (2..=4).contains(&phase) {
            for (window,_,_,_,commands) in &mut window_channels {
                let mut words=alloc::vec![0x60000001u32];
                if phase==2 || phase==3 {
                    let surface=windows.iter().find(|w|w.1==*window).ok_or(HostError::Invalid)?.2;
                    for (method,value) in surface.methods(0xc2000000+*window+(phase-2)*256).map_err(Error::DisplayCaps)?.into_iter()
                        .chain(surface.primary_window().map_err(Error::DisplayCaps)?) {
                        words.extend_from_slice(&[(1<<18)|method,value]);
                    }
                }
                if phase==4 {for plane in 0..6 {words.extend_from_slice(&[(1<<18)|0x240+plane*4,0]);}}
                let notify_slot=256+*window*64+(phase-2)*16;
                arm_window_notifier(&mut display_notifier,notify_slot as usize)?;
                words.extend_from_slice(&[(1<<18)|0x21c,notify_context,(1<<18)|0x220,notify_slot]);
                words.extend_from_slice(&crate::nvidia_display::window_update(used_windows));
                commands.submit(&words)?;
            }
        }
        let mut control=device.bar_window(0,0x680000,4096)?;
        let drained=crate::nvidia_display::drain_ring(||control.read32(4),||aluminos_acpi::host::Host::now_ns(host),display_commands.put as u32,2_000_000_000,20_000_000);
        if drained.is_err() {return Err(Error::DisplayCommit {phase,step:0,observed:control.read32(4)?,expected:display_commands.put as u32});}drop(control);
        let completed=crate::nvidia_display::drain(||crate::nvidia_display::completion_progress(read_display_notifier(&display_notifier,slot as usize)?).map_err(|_|HostError::Invalid),
            ||aluminos_acpi::host::Host::now_ns(host),4,2_000_000_000,20_000_000);
        if completed.is_err() {
            return Err(Error::DisplayCommit {phase,step:1,observed:read_display_notifier(&display_notifier,slot as usize)?,expected:0x80000000});
        }
        if phase!=0 {
            for (window,_,_,_,commands) in &window_channels {
                let mut control=device.bar_window(0,0x690000+u64::from(*window)*4096,4096)?;
                let drained=crate::nvidia_display::drain_ring(||control.read32(4),||aluminos_acpi::host::Host::now_ns(host),commands.put as u32,2_000_000_000,20_000_000);
                if drained.is_err() {return Err(Error::DisplayCommit {phase,step:2,observed:control.read32(4)?,expected:commands.put as u32});}
            }
            if (2..=4).contains(&phase) {for (i,(window,_,_,_,_)) in window_channels.iter().enumerate() {
                let offset=(256+*window*64+(phase-2)*16) as usize;
                crate::nvidia_display::drain(||crate::nvidia_display::presentation_progress(read_display_notifier(&display_notifier,offset)?).map_err(|_|HostError::Invalid),
                    ||aluminos_acpi::host::Host::now_ns(host),4,2_000_000_000,20_000_000)
                    .map_err(|_|Error::DisplayCommit {phase,step:4,observed:read_display_notifier(&display_notifier,offset).unwrap_or(u32::MAX),expected:0x40000000})?;
                let previous=if phase>2 {presentations[i][(phase-3) as usize]} else {0};
                let stamp=wait_window_stamp(&display_notifier,host,offset,previous)?;
                presentations[i][(phase-2) as usize]=stamp;
            }}
            let mut armed=device.bar_window(0,0x688000,4096)?;
            for (id,head,_) in &rasters {
                let sor=routes.iter().find(|r|r.0==*id).ok_or(HostError::Invalid)?.1;
                let observed=armed.read32((0x300+sor*32) as usize)?&255;
                let expected=if phase<5 {1<<head} else {0};
                if observed!=expected {return Err(Error::DisplayCommit {phase,step:3,observed,expected});}
            }
            drop(armed);
            if phase==2 {if let Some(audio)=hda_device.as_mut() {
                for (id,_,edid) in &monitors {
                    let output=outputs.iter().find(|o|o.display==*id).ok_or(HostError::Invalid)?;
                    let connection=match output.signal {crate::nvidia_display::Signal::Tmds=>aluminos_display::edid_audio::Connection::Hdmi,
                        crate::nvidia_display::Signal::DisplayPort=>aluminos_display::edid_audio::Connection::DisplayPort};
                    let eld=match edid.audio.eld(connection,u64::from(*id).to_le_bytes()) {
                        Ok(eld)=>eld,Err(aluminos_display::edid_audio::EldError::NoAudio)=>continue,
                        Err(_)=>return Err(HostError::Unsupported.into()),
                    };
                    let params=crate::nvidia_display::eld_audio(*id,Some(eld.bytes()),edid.audio.maximum_rate_code(),0).map_err(Error::DisplayCaps)?;
                    let request=crate::nvidia_gsp_init::rm_control(sequence,client,display_handle,0x731144,&params).map_err(Error::GspInit)?;
                    let reply=queue_exchange(&device,host,&mut queues,&mut tx_head,&mut tail,&request)?;check_rm_reply(&reply,&request)?;sequence+=1;
                    audio.match_eld(*id,eld.bytes()).map_err(Error::Hda)?;
                    if matches!(connection,aluminos_display::edid_audio::Connection::Hdmi) && edid.audio.supports_pcm(2,48_000,16) {
                        let params=crate::nvidia_display::hdmi_clear_avmute(*id).map_err(Error::DisplayCaps)?;
                        let request=crate::nvidia_gsp_init::rm_control(sequence,client,display_handle,0x730288,&params).map_err(Error::GspInit)?;
                        let reply=queue_exchange(&device,host,&mut queues,&mut tx_head,&mut tail,&request)?;check_rm_reply(&reply,&request)?;sequence+=1;
                        let params=crate::nvidia_display::hdmi_audio_mute(*id,false).map_err(Error::DisplayCaps)?;
                        let request=crate::nvidia_gsp_init::rm_control(sequence,client,display_handle,0x730275,&params).map_err(Error::GspInit)?;
                        let reply=queue_exchange(&device,host,&mut queues,&mut tx_head,&mut tail,&request)?;check_rm_reply(&reply,&request)?;sequence+=1;
                        audio.add_pcm_output(*id);
                        if !retain {audio.probe_pcm(*id).map_err(Error::Hda)?;}
                    }
                }
            }}
            if retain && phase==2 {
                if windows.is_empty() {return Err(HostError::Unsupported.into());}
                let mut retained_outputs=alloc::vec::Vec::new();
                for (window,channel,context,memory,commands) in window_channels {
                    let i=windows.iter().position(|w|w.1==window).ok_or(HostError::Invalid)?;
                    let surface=windows[i].2;
                    let mut extents=[(0,0);2];
                    for (frame,extent) in extents.iter_mut().enumerate() {
                        let binding=bindings.iter().find(|b|b.handle==0xc2000000+window+frame as u32*256).ok_or(HostError::Invalid)?;
                        *extent=(binding.address,binding.bytes as u64);
                    }
                    let staging=alloc::vec::Vec::new();
                    retained_outputs.push(RetainedOutput {commands,surface,extents,
                        contexts:[0xc2000000+window,0xc2000000+window+256],memory_handles:[0xc6000000+window,0xc6000000+window+256],window,
                        current:0,serial:0,stamp:presentations[i][0],failed:false,pending:None,direct_current:None,direct_pending:None,staging,
                        _handles:(channel,context,memory)});
                }
                let mut copy=retained_copy.take().ok_or(HostError::Invalid)?;
                for output in &retained_outputs {copy.ledger.acknowledge(output.window)?;}
                let mut backing=alloc::vec![image,flush_page,gsp_image,loader_image,signature_image,
                    metadata_image,args_image,load_image,ucodes_image,monitor,rm_image];
                let mut display_table=alloc::vec![0;crate::nvidia_display::INSTANCE_BYTES];
                crate::nvidia_display::instance_table(&mut display_table,&bindings).map_err(Error::DisplayCaps)?;
                backing.extend(logs);
                let shutdown=retained_shutdown::Metadata {
                    domain,frames,boot0,non_wpr:layout.non_wpr,descriptor:fwsec.descriptor.to_vec(),image:fwsec.image.to_vec(),
                    core_handles:[core_channel,push_context,push_memory],memory:memory_handle,
                    dp_links:dp_links.iter().map(|(id,link,_)|(*id,*link)).collect(),
                    routes:rasters.iter().map(|(id,head,_)| {
                        let sor=routes.iter().find(|r|r.0==*id).ok_or(HostError::Invalid)?.1;
                        let protocol=outputs.iter().find(|o|o.display==*id).ok_or(HostError::Invalid)?.protocol;
                        let hdmi=monitors.iter().find(|m|m.0==*id).ok_or(HostError::Invalid)?.2.hdmi;
                        Ok((*id,*head,sor,protocol,hdmi))
                    }).collect::<Result<alloc::vec::Vec<_>,Error>>()?,
                };
                return Ok(Started::Display(RetainedDisplay {startup:([startup_firmware-startup_prom,startup_display-startup_firmware,aluminos_acpi::host::Host::now_ns(host)-startup_display],vbios.bytes.len()),audio:hda_device.take(),
                    completion_event:None,
                    audio_retirement:None,
                    shutdown,display_instance,display_table,direct_images:alloc::vec::Vec::new(),next_direct_context:0xc9000000,bar1_root,cpu_vram:None,framebuffer_bytes:layout.fb,render:None,render_bootstrap:None,copy,outputs:retained_outputs,presentation:None,
                    notifier:display_notifier,notify_context,_core:display_commands,
                    control:RetainedControl {queues,client,subdevice:subdevice_handle,sequence,tx:tx_head,rx:tail,demand:Default::default(),pending:None,failed:false},
                    _backing:backing,_rm_state:(device_handle,engine_handle,display_handle,vaspace_handle),
                    _vram:scanout_pool,_aliases:scanout_vram,_rasters:rasters,_routes:routes}));
            }
            if !windows.is_empty() && (phase==2 || phase==3) {
                // Keep both diagnostic frames visible; no mutation of an active surface.
                let start=aluminos_acpi::host::Host::now_ns(host);
                while aluminos_acpi::host::Host::now_ns(host).saturating_sub(start)<8_000_000_000 {core::hint::spin_loop();}
            }
            if phase==3 {
                // Re-present the same immutable frame, avoiding flashing while
                // checking independent window flips and notifier reuse.
                for (window,_,_,_,commands) in &mut window_channels {
                    let surface=windows.iter().find(|w|w.1==*window).ok_or(HostError::Invalid)?.2;
                    let mut previous=presentations[windows.iter().position(|w|w.1==*window).ok_or(HostError::Invalid)?][1];
                    {
                        use aluminos_display::Display;
                        let mut extents=[(0,0);2];
                        for frame in 0..2 {
                            let binding=bindings.iter().find(|b|b.handle==0xc2000000+*window+frame as u32*256)
                                .ok_or(HostError::Invalid)?;
                            extents[frame]=(binding.address,binding.bytes as u64);
                        }
                        let mut output=ScanoutDisplay {
                            commands,notifier:&mut display_notifier,surface,extents,
                            contexts:[0xc2000000+*window,0xc2000000+*window+256],
                            notify_context,window:*window,current:1,serial:0,stamp:previous,failed:false,pending:None,copy:None,render:None,direct_images:&[],
                            staging:alloc::vec![0;surface.bytes],
                        };
                        let mut frame=aluminos_scene::Frame::new_with_format(surface.width,surface.height,
                            surface.pitch as usize,aluminos_scene::PixelFormat::Bgra8Premultiplied).map_err(|_|HostError::Invalid)?;
                        surface.paint_frame(&mut output.staging,true).map_err(Error::DisplayCaps)?;
                        let frame_bytes=frame.bytes().len();
                        frame.bytes_mut().copy_from_slice(&output.staging[..frame_bytes]);
                        let image=frame.freeze().map_err(|_|HostError::Invalid)?;
                        let damage=[aluminos_display::DamageRect {x:0,y:0,width:surface.width,height:surface.height}];
                        let invalid=[aluminos_display::DamageRect {x:surface.width,y:0,width:1,height:1}];
                        if !matches!(output.present_image(image.clone(),&invalid),Err(aluminos_display::Error::InvalidFrame)) {
                            return Err(HostError::Invalid.into());
                        }
                        let empty=output.present_image(image.clone(),&[]).map_err(|_|HostError::Invalid)?;
                        if empty.copied_bytes!=0 || output.serial!=0 {return Err(HostError::Invalid.into());}
                        let result=output.present_image(image.clone(),&damage).map_err(|_|HostError::Invalid)?;
                        if result.copied_bytes!=u64::from(surface.width)*u64::from(surface.height)*4+surface.bytes as u64 {return Err(HostError::Invalid.into());}
                        // The Display contract requires all source reads complete;
                        // the backend must release the Image before returning.
                        image.try_into_frame().map_err(|_|HostError::Invalid)?;
                        previous=output.stamp;
                    }
                    let mut intervals=[0u64;48];
                    let sampling_start=aluminos_acpi::host::Host::now_ns(host);
                    for iteration in 0..48 {
                        // The Display frontend above completed slot zero.
                        let offset=1024+*window*32+((iteration+1)%2)*16;
                        // Previous BEGUN and timestamp publication have completed;
                        // no new update references this slot until submit below.
                        arm_window_notifier(&mut display_notifier,offset as usize)?;
                        commands.submit(&crate::nvidia_display::present_window(surface,
                            0xc2000000+*window+256,notify_context,offset,*window).map_err(Error::DisplayCaps)?)?;
                        crate::nvidia_display::drain(||crate::nvidia_display::presentation_progress(
                            read_display_notifier(&display_notifier,offset as usize)?).map_err(|_|HostError::Invalid),
                            ||aluminos_acpi::host::Host::now_ns(host),4,2_000_000_000,20_000_000)
                            .map_err(|_| {
                                let get=device.bar_window(0,commands.bar,4096).and_then(|mut b|b.read32(4)).unwrap_or(u32::MAX);
                                let state=device.bar_window(0,0x610000,4096).and_then(|mut b|b.read32(0x664+*window as usize*4)).unwrap_or(u32::MAX);
                                Error::IndependentFlip {window:*window,iteration,put:commands.put,get,state,
                                    status:read_display_notifier(&display_notifier,offset as usize).unwrap_or(u32::MAX)}
                            })?;
                        let stamp=wait_window_stamp(&display_notifier,host,offset as usize,previous)?;
                        intervals[iteration as usize]=stamp-previous;previous=stamp;
                    }
                    let display=windows.iter().find(|w|w.1==*window).ok_or(HostError::Invalid)?.0;
                    cadence.push((display,aluminos_acpi::host::Host::now_ns(host)-sampling_start,intervals));
                }
            }
        }
    }
    let hda=if let Some(audio)=hda_device.take(){
        let evidence=audio.stop().map_err(Error::Hda)?;
        for &(id,_,_,_) in &evidence.outputs {
            let params=crate::nvidia_display::eld_audio(id,None,0,7).map_err(Error::DisplayCaps)?;
            let request=crate::nvidia_gsp_init::rm_control(sequence,client,display_handle,0x731144,&params).map_err(Error::GspInit)?;
            let reply=queue_exchange(&device,host,&mut queues,&mut tx_head,&mut tail,&request)?;check_rm_reply(&reply,&request)?;sequence+=1;
        }
        evidence
    } else {crate::hda_device::Evidence::default()};
    for (id,link,_) in &dp_links {
        let params=link.training(*id,false).map_err(Error::DisplayCaps)?;
        let request=crate::nvidia_gsp_init::rm_control(sequence,client,display_handle,0x731343,&params).map_err(Error::GspInit)?;
        let reply=queue_exchange(&device,host,&mut queues,&mut tx_head,&mut tail,&request)?;check_rm_reply(&reply,&request)?;sequence+=1;
        if !crate::nvidia_display::DpLink::training_status(u32::from_le_bytes(reply[112..116].try_into().unwrap())) {return Err(Error::Control {command:0x731343,status:u32::from_le_bytes(reply[112..116].try_into().unwrap())});}
    }
    for (id,_,edid) in &monitors {if edid.hdmi {
        let params=crate::nvidia_display::hdmi_enable(*id,false).map_err(Error::DisplayCaps)?;
        let request=crate::nvidia_gsp_init::rm_control(sequence,client,display_handle,0x730273,&params).map_err(Error::GspInit)?;
        let reply=queue_exchange(&device,host,&mut queues,&mut tx_head,&mut tail,&request)?;check_rm_reply(&reply,&request)?;sequence+=1;
    }}
    for (_,channel,context,memory,commands) in window_channels {
        retired_pushes.push(commands.push);
        for (parent,object) in [(engine_handle,channel),(device_handle,context),(device_handle,memory)] {
            let request=crate::nvidia_gsp_init::rm_free(sequence,client,parent,object).map_err(Error::GspInit)?;
            let reply=queue_exchange(&device,host,&mut queues,&mut tx_head,&mut tail,&request)?;check_rm_reply(&reply,&request)?;sequence+=1;
        }
    }
    for memory in scanout_vram {
        let request=crate::nvidia_gsp_init::rm_free(sequence,client,device_handle,memory).map_err(Error::GspInit)?;
        let reply=queue_exchange(&device,host,&mut queues,&mut tx_head,&mut tail,&request)?;check_rm_reply(&reply,&request)?;sequence+=1;
    }
    for (parent,object) in [(engine_handle,core_channel),(device_handle,push_context),(device_handle,push_memory)] {
        let request=crate::nvidia_gsp_init::rm_free(sequence,client,parent,object).map_err(Error::GspInit)?;
        let reply=queue_exchange(&device,host,&mut queues,&mut tx_head,&mut tail,&request)?;
        check_rm_reply(&reply,&request)?;sequence+=1;
    }
    let request=crate::nvidia_gsp_init::rm_free(sequence,client,device_handle,engine_handle).map_err(Error::GspInit)?;
    let reply=queue_exchange(&device,host,&mut queues,&mut tx_head,&mut tail,&request)?;
    check_rm_reply(&reply,&request)?;sequence+=1;
    let request=crate::nvidia_gsp_init::rm_free(sequence,client,device_handle,display_handle).map_err(Error::GspInit)?;
    let reply=queue_exchange(&device,host,&mut queues,&mut tx_head,&mut tail,&request)?;
    check_rm_reply(&reply,&request)?;sequence+=1;
    let request=crate::nvidia_gsp_init::rm_control(sequence,client,subdevice_handle,0x20802a08,&[0;4]).map_err(Error::GspInit)?;
    let reply=queue_exchange(&device,host,&mut queues,&mut tx_head,&mut tail,&request)?;
    check_rm_reply(&reply,&request)?;sequence+=1;
    let method_bytes=u32::from_le_bytes(reply[96..100].try_into().unwrap()) as usize;
    if method_bytes==0 || method_bytes>1<<20 {return Err(HostError::Invalid.into());}
    let method_pages=method_bytes.div_ceil(4096);
    let pages=frames.allocate(method_pages as u64,1).map_err(|_|HostError::NoMemory)?;
    let mut cpu=domain.map_owned(pages,crate::dma::Direction::Bidirectional,(1<<40)-1).map_err(|_|HostError::Denied)?;
    cpu.as_bytes_mut().fill(0);let mut method_buffer=cpu.publish();
    let pages=frames.allocate(2,1).map_err(|_|HostError::NoMemory)?;
    let mut cpu=domain.map_owned(pages,crate::dma::Direction::Bidirectional,(1<<40)-1).map_err(|_|HostError::Denied)?;
    cpu.as_bytes_mut().fill(0);let mut channel_buffer=cpu.publish();
    let pages=frames.allocate(33,1).map_err(|_|HostError::NoMemory)?;
    let mut cpu=domain.map_owned(pages,crate::dma::Direction::Bidirectional,(1<<40)-1).map_err(|_|HostError::Denied)?;
    cpu.as_bytes_mut().fill(0);
    for (i,word) in cpu.as_bytes_mut()[..65536].chunks_exact_mut(4).enumerate() {
        word.copy_from_slice(&pattern(i as u32).to_le_bytes());
    }
    cpu.as_bytes_mut()[65536..131072].fill(0xa5);
    let mut transfer_buffer=cpu.publish();
    let mappings=[crate::nvidia_gpu_vm::Mapping {
        va:crate::nvidia_gpu_vm::VA_BASE,physical:memory_extent.0,bytes:65536,
        aperture:crate::nvidia_gpu_vm::Aperture::Vram,
    },crate::nvidia_gpu_vm::Mapping {va:0x220000,physical:channel_buffer.address().get()+4096,
        bytes:4096,aperture:crate::nvidia_gpu_vm::Aperture::CoherentRam,
    },crate::nvidia_gpu_vm::Mapping {va:crate::nvidia_ce::PUSH,physical:channel_buffer.address().get(),
        bytes:4096,aperture:crate::nvidia_gpu_vm::Aperture::CoherentRam,
    },crate::nvidia_gpu_vm::Mapping {va:0x222000,physical:transfer_buffer.address().get()+131072,
        bytes:4096,aperture:crate::nvidia_gpu_vm::Aperture::CoherentRam,
    },crate::nvidia_gpu_vm::Mapping {va:crate::nvidia_ce::INPUT,physical:transfer_buffer.address().get(),
        bytes:33*4096,aperture:crate::nvidia_gpu_vm::Aperture::CoherentRam,
    }];
    let table_bytes=crate::nvidia_gpu_vm::table_bytes(&mappings).map_err(|_|HostError::Invalid)?;
    let pages=frames.allocate((table_bytes/4096) as u64,1).map_err(|_|HostError::NoMemory)?;
    let mut cpu=domain.map_owned(pages,crate::dma::Direction::Bidirectional,(1<<40)-1).map_err(|_|HostError::Denied)?;
    let root=cpu.address().get();
    crate::nvidia_gpu_vm::build(cpu.as_bytes_mut(),root,&mappings).map_err(|_|HostError::Invalid)?;
    let vm_tables=cpu.publish();
    let mut gr_channels=alloc::vec::Vec::new();
    bind_external_root(&device,host,&mut queues,&mut tx_head,&mut tail,&mut sequence,
        client,device_handle,vaspace_handle,root)?;
    let mut work_token=0;let mut copy_irq=0;let mut fault_events=0;let mut fault_wait=(0,0);let mut gr_completions=0;let mut gr_submissions=0;
    let mut compute_stores=0;
    for (fault,gr) in [(true,None),(false,None),
        (false,Some(crate::nvidia_gr::Class::Graphics)),(false,Some(crate::nvidia_gr::Class::Compute))] {
        let engine=if gr.is_some() {crate::nvidia_gsp_init::ChannelEngine::Graphics}
            else {crate::nvidia_gsp_init::ChannelEngine::Copy2};
        let object_class=gr.map_or(0xc7b5,|class|class.id());
        // Previous channel was freed before reusing backing and completion.
        // SAFETY: no live channel can write this semaphore between iterations.
        unsafe {transfer_buffer.write_u16(131072,0).map_err(|_|HostError::Denied)?;
            transfer_buffer.write_u16(131074,0).map_err(|_|HostError::Denied)?;}

        clear_instance_backing(&device,memory_extent.0+65536)?;
        if !fault {
            for i in 0..method_bytes/2 {
                // SAFETY: the previous channel has been freed by GSP; no live
                // object can access this backing until the new allocation below.
                unsafe {method_buffer.write_u16(i*2,0)}.map_err(|_|HostError::Denied)?;
            }
        }
        let group=0xc100a06cu32;let context=0xc1009067;let channel=0xc100c56fu32;
        let mut gr_promote=None;let mut gr_channel=None;
        if gr.is_some() {
            // Physical RM describes required storage; AluminOS owns it. The
            // public GET_CTX_BUFFER_INFO command targets host KernelChannel
            // resources and is not the firmware allocation interface.
            let mut info=queue_control(&device,host,&mut queues,&mut tx_head,&mut tail,&mut sequence,
                client,subdevice_handle,0x20800a33,&[0;1664])?;
            let pdb=queue_control(&device,host,&mut queues,&mut tx_head,&mut tail,&mut sequence,
                client,subdevice_handle,0x20800a47,&[0;8])?;
            let mut gr_request=[0u8;528];gr_request[..4].copy_from_slice(&1u32.to_le_bytes());
            gr_request[4..8].copy_from_slice(&0x2cu32.to_le_bytes());
            let gr_info=queue_control(&device,host,&mut queues,&mut tx_head,&mut tail,&mut sequence,
                client,subdevice_handle,0x20801228,&gr_request)?;
            if gr_info[..8]!=gr_request[..8] {return Err(HostError::Invalid.into());}
            let subcontexts=u32::from_le_bytes(gr_info[8..12].try_into().unwrap());
            crate::nvidia_gr::include_subcontext_headers(&mut info,&pdb,subcontexts,0).map_err(|_|HostError::Invalid)?;
            let context=gr_channel::Channel::prepare(device,host,domain,frames,&info,method_bytes,
                memory_extent.0+65536,gr.unwrap(),launch.diagnostic == crate::browser_diagnostics::Diagnostic::NvidiaCompute)?;
            let context_root=context.root();
            let promote=context.promotion(client,channel)?;
            // Keep the whole owner even after the channel is freed: firmware
            // references are revoked only by the existing final unload/FLR.
            gr_channel=Some(context);
            unset_external_root(&device,host,&mut queues,&mut tx_head,&mut tail,&mut sequence,
                client,device_handle,vaspace_handle)?;
            bind_external_root(&device,host,&mut queues,&mut tx_head,&mut tail,&mut sequence,
                client,device_handle,vaspace_handle,context_root)?;
            // External-root registration does not invalidate prior translations.
            // Channels/instance storage are reused only after the new VM is visible.
            let mut invalidate=[0u8;8];invalidate[..4].copy_from_slice(&vaspace_handle.to_le_bytes());
            queue_control(&device,host,&mut queues,&mut tx_head,&mut tail,&mut sequence,
                client,device_handle,0x80180c,&invalidate)?;
            gr_promote=Some(promote);
        }
        let mut params=[0u8;28];params[8..12].copy_from_slice(&vaspace_handle.to_le_bytes());
        params[12..16].copy_from_slice(&engine.rm_type().to_le_bytes());
        let request=crate::nvidia_gsp_init::rm_alloc(sequence,client,device_handle,group,0xa06c,&params).map_err(Error::GspInit)?;
        let reply=queue_exchange(&device,host,&mut queues,&mut tx_head,&mut tail,&request)?;
        check_rm_reply(&reply,&request)?;sequence+=1;
        let mut params=[0u8;12];params[..4].copy_from_slice(&vaspace_handle.to_le_bytes());
        let request=crate::nvidia_gsp_init::rm_alloc(sequence,client,group,context,0x9067,&params).map_err(Error::GspInit)?;
        let reply=queue_exchange(&device,host,&mut queues,&mut tx_head,&mut tail,&request)?;
        check_rm_reply(&reply,&request)?;sequence+=1;
        let request=crate::nvidia_gsp_init::rm_engine_channel(sequence,client,group,channel,context,engine,
            memory_extent.0+65536,memory_extent.0+65536+4096,gr_channel.as_ref().map_or(method_buffer.address().get(),|c|c.methods()),method_bytes).map_err(Error::GspInit)?;
        let reply=queue_exchange(&device,host,&mut queues,&mut tx_head,&mut tail,&request)?;
        let result=crate::nvidia_gsp_init::rm_object_response(&reply,&request).map_err(Error::GspInit)?;
        if result.status!=0 {return Err(Error::Channel {method_bytes,status:result.status});}
        sequence+=1;
        let request=crate::nvidia_gsp_init::rm_control(sequence,client,device_handle,0x800292,&[0;804]).map_err(Error::GspInit)?;
        let reply=queue_exchange(&device,host,&mut queues,&mut tx_head,&mut tail,&request)?;
        check_rm_reply(&reply,&request)?;sequence+=1;
        if !crate::nvidia_gsp_init::class_supported(&reply[96..900],object_class).map_err(Error::GspInit)? {
            return Err(HostError::Invalid.into());
        }
        // Supply owned context backing before creating the engine object:
        // first GR object allocation may trigger golden-context initialization.
        if let Some(promote)=gr_promote {
            queue_control(&device,host,&mut queues,&mut tx_head,&mut tail,&mut sequence,
                client,subdevice_handle,0x2080012b,&promote)?;
        }
        let copy=0xc1000000|object_class;
        let mut params=[0u8;16];
        let params=if gr.is_some() {
            params[..4].copy_from_slice(&2u32.to_le_bytes());
            params[8..12].copy_from_slice(&16u32.to_le_bytes());&params[..]
        } else {
            params[..4].copy_from_slice(&1u32.to_le_bytes());
            params[4..8].copy_from_slice(&engine.rm_type().to_le_bytes());&params[..8]
        };
        let request=crate::nvidia_gsp_init::rm_alloc(sequence,client,channel,copy,object_class,params).map_err(Error::GspInit)?;
        let reply=queue_exchange(&device,host,&mut queues,&mut tx_head,&mut tail,&request)?;
        check_rm_reply(&reply,&request)?;sequence+=1;
        let request=crate::nvidia_gsp_init::rm_control(sequence,client,channel,0xc36f0108,&[0;4]).map_err(Error::GspInit)?;
        let reply=queue_exchange(&device,host,&mut queues,&mut tx_head,&mut tail,&request)?;
        check_rm_reply(&reply,&request)?;sequence+=1;
        let token=u32::from_le_bytes(reply[96..100].try_into().unwrap());
        if gr.is_none() {work_token=token;}
        let mut params=[0u8;16];params[..4].copy_from_slice(&copy.to_le_bytes());
        let request=crate::nvidia_gsp_init::rm_control(sequence,client,channel,0x906f0101,&params).map_err(Error::GspInit)?;
        let reply=queue_exchange(&device,host,&mut queues,&mut tx_head,&mut tail,&request)?;
        check_rm_reply(&reply,&request)?;sequence+=1;
        let class_engine=u32::from_le_bytes(reply[100..104].try_into().unwrap());
        if u32::from_le_bytes(reply[104..108].try_into().unwrap())!=object_class {return Err(HostError::Invalid.into());}
        let request=crate::nvidia_gsp_init::rm_control(sequence,client,subdevice_handle,0x20800a5c,&[0;2112]).map_err(Error::GspInit)?;
        let reply=queue_exchange(&device,host,&mut queues,&mut tx_head,&mut tail,&request)?;
        check_rm_reply(&reply,&request)?;sequence+=1;
        // MC_ENGINE_IDX_CE2 is 17, distinct from RM's COPY2 engine type (11).
        copy_irq=crate::nvidia_gsp_init::notification_vector(&reply[96..2208],17).map_err(Error::GspInit)?;
        if gr.is_none() {
            let push=if fault {crate::nvidia_ce::unmapped_read(class_engine)}
                else {crate::nvidia_ce::round_trip(class_engine)}.map_err(|_|HostError::Invalid)?;
            let entry=crate::nvidia_ce::entry(crate::nvidia_ce::PUSH,push.len()).map_err(|_|HostError::Invalid)?;
            for (offset,words) in [(0,&push[..]),(4096,&entry[..])] {
                for (i,word) in words.iter().enumerate() {
                    // SAFETY: GPPut is still zero; no descriptor is published.
                    unsafe {
                        channel_buffer.write_u16(offset+i*4,*word as u16).map_err(|_|HostError::Denied)?;
                        channel_buffer.write_u16(offset+i*4+2,(*word>>16) as u16).map_err(|_|HostError::Denied)?;
                    }
                }
            }
        }
        for enabled in [1u8,0] {
            let request=crate::nvidia_gsp_init::rm_control(sequence,client,group,0xa06c0101,&[enabled,0,0]).map_err(Error::GspInit)?;
            let reply=queue_exchange_events(&device,host,&mut queues,&mut tx_head,&mut tail,&request,
                if fault && enabled==0 {Some(&mut fault_events)}else{None})?;
            check_rm_reply(&reply,&request)?;sequence+=1;
            if enabled==1 {
                channel_buffer.before_doorbell();
                let result=if gr.is_some() {
                    (|| {
                        let channel=gr_channel.as_mut().ok_or(HostError::Invalid)?;
                        channel.activate(class_engine,token)?;
                        // Cross the 512-entry GPFIFO wrap without recreating the
                        // channel. Admission rejects reuse while a batch is live.
                        for _ in 0..514 {
                            channel.begin_completion(None)?;
                            if channel.begin_completion(None).is_ok() {return Err(HostError::Invalid.into());}
                            while !channel.poll()? {core::hint::spin_loop();}
                        }
                        if channel.completed()!=514 || channel.poll().is_ok() {return Err(HostError::Invalid.into());}
                        gr_submissions+=channel.completed();

                        if launch.diagnostic == crate::browser_diagnostics::Diagnostic::NvidiaCompute && gr==Some(crate::nvidia_gr::Class::Compute) {
                            channel.verify_probe(0)?;
                            for i in 0..compute_image::COUNT {
                                channel.begin_probe(i)?;
                                while !channel.poll()? {core::hint::spin_loop();}
                                channel.verify_probe(i+1)?;if i>0 {compute_stores+=1;}
                            }
                            channel.rebind_probe()?;
                            channel.verify_probe(0)?;
                            for i in 0..compute_image::COUNT {
                                channel.begin_probe(i)?;
                                while !channel.poll()? {core::hint::spin_loop();}
                                channel.verify_probe(i+1)?;
                            }
                            channel.recycle_probe_alias()?;
                            channel.verify_probe(0)?;
                            for i in 0..compute_image::COUNT {
                                channel.begin_probe(i)?;
                                while !channel.poll()? {core::hint::spin_loop();}
                                channel.verify_probe(i+1)?;
                            }
                        }
                        verify_copy_data(&transfer_buffer)
                    })()
                } else {copy_with_irq(&device,host,&domain,memory_extent.0+65536,token,&transfer_buffer,copy_irq)};
                if fault {
                    match result {
                        Err(Error::CopyTimeout {fence:0,polls,elapsed_ns,..})=>{fault_wait=(polls,elapsed_ns);},
                        Err(e)=>return Err(e),
                        Ok(())=>return Err(HostError::Invalid.into()),
                    }
                } else {result?;verify_copy_vram(&device,memory_extent.0,false)?;}

            }
        }
        for (parent,object) in [(channel,copy),(group,channel),(group,context),(device_handle,group)] {
            let request=crate::nvidia_gsp_init::rm_free(sequence,client,parent,object).map_err(Error::GspInit)?;
            let reply=queue_exchange_events(&device,host,&mut queues,&mut tx_head,&mut tail,&request,
                if fault {Some(&mut fault_events)}else{None})?;
            check_rm_reply(&reply,&request)?;sequence+=1;
        }
        if gr.is_some() {
            // All channels have been freed. Revoke the previous external root
            // before registering another; retain all backing through FLR.
            unset_external_root(&device,host,&mut queues,&mut tx_head,&mut tail,&mut sequence,
                client,device_handle,vaspace_handle)?;
            bind_external_root(&device,host,&mut queues,&mut tx_head,&mut tail,&mut sequence,
                client,device_handle,vaspace_handle,root)?;
        }
        if let Some(mut channel)=gr_channel {channel.finish_probe()?;gr_completions+=1;gr_channels.push(channel);}
        if fault {
            if fault_events!=1 {return Err(Error::FaultRecovery {events:fault_events});}
            verify_fault_data(&transfer_buffer)?;
            verify_copy_vram(&device,memory_extent.0,true)?;
        }
    }
    verify_msi(&device,host,&domain)?;
    unset_external_root(&device,host,&mut queues,&mut tx_head,&mut tail,&mut sequence,
        client,device_handle,vaspace_handle)?;
    // An invalid class must fail as a matched RPC response while leaving the
    // established client and its valid objects usable for orderly teardown.
    let request=crate::nvidia_gsp_init::rm_alloc(sequence,client,device_handle,0xc1bad001,u32::MAX,&[]).map_err(Error::GspInit)?;
    let reply=queue_exchange(&device,host,&mut queues,&mut tx_head,&mut tail,&request)?;
    let rejected=crate::nvidia_gsp_init::rm_object_response(&reply,&request).map_err(Error::GspInit)?;
    if rejected.status!=0x22 {return Err(Error::GspInit(crate::nvidia_gsp_init::Error::Packet));}
    sequence+=1;
    for (parent,object) in [(device_handle,memory_handle),(device_handle,vaspace_handle),
        (device_handle,subdevice_handle),(client,device_handle),(0,client)] {
        let request=crate::nvidia_gsp_init::rm_free(sequence,client,parent,object).map_err(Error::GspInit)?;
        let reply=queue_exchange(&device,host,&mut queues,&mut tx_head,&mut tail,&request)?;
        check_rm_reply(&reply,&request)?;sequence+=1;
    }
    let suspend=crate::nvidia_gsp_init::suspend_request(u64::from(sequence)).map_err(Error::GspInit)?;
    for (i,word) in suspend.chunks_exact(2).enumerate() {
        // SAFETY: this next slot has not been published; this driver is its sole producer.
        unsafe {queues.write_u16(crate::nvidia_gsp_init::COMMAND+4096+(tx_head%crate::nvidia_gsp_init::SLOTS) as usize*4096+i*2,u16::from_le_bytes(word.try_into().unwrap()))}
            .map_err(|_|HostError::Denied)?;
    }
    queues.before_doorbell();
    let mut core=Falcon {bar:device.bar_window(0,0x110000,4096)?,host};
    core.bar.write32(0xc84,tail)?;core.bar.write32(0xc00,tx_head+1)?;
    crate::nvidia_falcon::wait_bounded(&mut core,0x40,1<<31,1<<31,5_000_000_000,10_000_000)?;
    drop(core);
    *stage=crate::pci_device::ClaimStage::FwsecRestore;
    let pages=frames.allocate((program.size() as u64).div_ceil(4096),1).map_err(|_|HostError::NoMemory)?;
    let mut cpu=domain.map_owned(pages,crate::dma::Direction::ToDevice,(1<<40)-1).map_err(|_|HostError::Denied)?;
    program.prepare_command(cpu.as_bytes_mut(),fuse_bits,crate::nvidia_fwsec::Command::RestoreBoot).map_err(failure)?;
    let expected=cpu.as_bytes_mut()[program.code_bytes..program.code_bytes+program.data_bytes].to_vec();
    let restore_image=cpu.publish();
    let (cpu,mailbox)=run_fwsec(&device,host,&program,restore_image.address().get(),&expected,boot0)?;
    let mut bus=device.bar_window(0,0x1000,4096)?;let restore_scratch=bus.read32(0x454)?;drop(bus);
    let mut gc6=Falcon {bar:device.bar_window(0,0x118000,4096)?,host};
    let restore_ready=crate::nvidia_falcon::wait_bounded(&mut gc6,0x234,0xff,0xff,5_000_000_000,10_000_000);
    let restore_plm=gc6.bar.read32(0x128)?;let restore_progress=gc6.bar.read32(0x234)?;drop(gc6);
    if restore_ready.is_err() || restore_scratch&0xffff!=0 || restore_plm&1==0 || restore_progress&0xff!=0xff {
        return Err(Error::FwsecResult {cpu,mailbox,scratch:restore_scratch,lo:restore_plm,hi:restore_progress,expected:0});
    }
    *stage=crate::pci_device::ClaimStage::FwsecUnload;
    let unload=crate::nvidia_firmware::embedded_unload().map_err(Error::Firmware)?;
    let mut fuses=device.bar_window(0,0x824000,4096)?;
    let fuse_bits=fuses.read32(0x140+4*(unload.ucode_id as usize-1))?;drop(fuses);
    let pages=frames.allocate((unload.image.len() as u64).div_ceil(4096),1).map_err(|_|HostError::NoMemory)?;
    let mut cpu=domain.map_owned(pages,crate::dma::Direction::ToDevice,(1<<40)-1).map_err(|_|HostError::Denied)?;
    unload.prepare(cpu.as_bytes_mut(),fuse_bits).map_err(Error::Firmware)?;
    let unload_image=cpu.publish();
    // Normal unload has no SR metadata; Booter represents that with 0xff in
    // each mailbox (the host API's zero argument is translated before launch).
    let (cpu,mailbox)=run_booter(&device,host,&unload,unload_image.address().get(),boot0,0x000000ff000000ff)?;
    let mut mmu=device.bar_window(0,0x1fa000,4096)?;let after_lo=mmu.read32(0x824)?;let after_hi=mmu.read32(0x828)?;drop(mmu);
    if mailbox!=0 || after_hi>>4!=0 {
        return Err(Error::FwsecResult {cpu,mailbox,scratch,lo:after_lo,hi:after_hi,expected:0});
    }
    *stage=crate::pci_device::ClaimStage::FwsecReset;
    device.nvidia_reset().map_err(|source|Error::FinalReset {source})?;
    // SAFETY: requester FLR completed after firmware halted; no buffer address
    // is retained for later submission. Failure paths retain/quarantine backing.
    drop(unsafe {image.reclaim_quiesced()});
    // SAFETY: same completed requester FLR also revoked the unload image.
    drop(unsafe {unload_image.reclaim_quiesced()});
    // SAFETY: same completed requester FLR revoked the FWSEC-SB image.
    drop(unsafe {restore_image.reclaim_quiesced()});
    // SAFETY: same completed requester FLR revoked every GSP bootstrap buffer;
    // no address is used again after firmware teardown and reset.
    unsafe {
        drop(gsp_image.reclaim_quiesced());drop(loader_image.reclaim_quiesced());
        drop(signature_image.reclaim_quiesced());drop(metadata_image.reclaim_quiesced());
        drop(args_image.reclaim_quiesced());drop(load_image.reclaim_quiesced());
        drop(ucodes_image.reclaim_quiesced());drop(queues.reclaim_quiesced());
        drop(vm_tables.reclaim_quiesced());
        for channel in gr_channels {channel.reclaim_quiesced();}
        drop(channel_buffer.reclaim_quiesced());drop(method_buffer.reclaim_quiesced());
        drop(transfer_buffer.reclaim_quiesced());drop(display_commands.push.reclaim_quiesced());drop(display_notifier.reclaim_quiesced());drop(display_instance.reclaim_quiesced());
        drop(monitor.reclaim_quiesced());drop(rm_image.reclaim_quiesced());
        for log in logs {drop(log.reclaim_quiesced());}
        for buffer in retired_pushes {drop(buffer.reclaim_quiesced());}
    }
    device.enable_memory()?;
    // FLR starts autonomous GFW again. Its temporary WPR must not be mistaken
    // for an RM allocation until devinit and its Falcon have finished.
    let mut gc6=Falcon {bar:device.bar_window(0,0x118000,4096)?,host};
    crate::nvidia_falcon::wait_gfw_boot(&mut gc6)?;drop(gc6);
    let mut core=Falcon {bar:device.bar_window(0,0x110000,4096)?,host};
    crate::nvidia_falcon::wait_bounded(&mut core,0x100,0x10,0x10,2_050_000_000,10_000_000)?;drop(core);
    let mut mmu=device.bar_window(0,0x1fa000,4096)?;
    let low=mmu.read32(0x824)?;let high=mmu.read32(0x828)?;
    if high>>4!=0 {return Err(Error::PostResetWpr {low,high});}drop(mmu);
    let mut niso=device.bar_window(0,0x100000,4096)?;
    let high=niso.read32(0xc40)?&0xff000000;niso.write32(0xc40,high)?;niso.write32(0xc10,0)?;
    if niso.read32(0xc10)?!=0 || niso.read32(0xc40)?!=high {return Err(HostError::Mapping.into());}drop(niso);
    // SAFETY: successful firmware teardown and FLR stopped DMA; its flush
    // pointer has also been explicitly removed before freeing the page.
    drop(unsafe {flush_page.reclaim_quiesced()});
    let frts=(frts,lo,hi,fb_mb);
    let vbios=(vbios.prom_offset,vbios.bytes.len(),fwsec.offset,fwsec.version,fwsec.image.len());
    let command = device.config_read(4, Width::U16)?;
    if command & 7 != 2 { return Err(HostError::Denied.into()); }
    Ok(Started::Probe(Evidence { hda, inventory: description, boot0, register_bytes, command, vbios, frts, gsp:(static_bytes,hs_count), vram:memory_extent, channel:(work_token,method_bytes), copy_irq, gr_completions,gr_submissions, compute_stores, fault_wait, displays, monitors, outputs, display_engine, routes, rasters, windows, mode_check, presentations, cadence }))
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
fn prepare_falcon<'a>(device:&'a crate::pci_device::Device<'_>,host:&'a crate::acpi_host::BootstrapHost,base:u64)->Result<Falcon<'a>,Error> {
    use aluminos_acpi::host::HostError;
    let mut falcon=Falcon {bar:device.bar_window(0,base,4096)?,host};
    crate::nvidia_falcon::reset(&mut falcon)?;
    drop(falcon);
    let mut riscv=Falcon {bar:device.bar_window(0,base+0x1000,4096)?,host};
    let bcr=riscv.bar.read32(0x668)?;
    if bcr==u32::MAX || bcr&0xffff0000==0xbadf0000 {return Err(HostError::Denied.into());}
    if bcr&0x10!=0 {
        riscv.bar.write32(0x668,0)?;
        crate::nvidia_falcon::wait(&mut riscv,0x668,0x11,1)?;
    }
    drop(riscv);
    let mut falcon=Falcon {bar:device.bar_window(0,base,4096)?,host};
    if let Err(source)=crate::nvidia_falcon::configure(&mut falcon) {
        return Err(Error::FalconConfig {source,fbif:falcon.bar.read32(0x600)?,ctl:falcon.bar.read32(0x624)?,hwcfg2:falcon.bar.read32(0xf4)?});
    }
    Ok(falcon)
}

#[cfg(not(test))]
fn run_fwsec(device:&crate::pci_device::Device<'_>,host:&crate::acpi_host::BootstrapHost,
    program:&crate::nvidia_fwsec::Program<'_>,dma:u64,expected:&[u8],boot0:u32)->Result<(u32,u32),Error> {
    use aluminos_acpi::host::HostError;
    let mut falcon=prepare_falcon(device,host,0x110000)?;
    falcon.bar.write32(0x84,boot0)?;
    let code_base=dma.checked_sub(u64::from(program.code_va)).ok_or(HostError::Invalid)?;
    for offset in (0..program.code_bytes).step_by(256) {
        crate::nvidia_falcon::transfer_block(&mut falcon,code_base,program.code_va+offset as u32,
            program.code_pa+offset as u32,crate::nvidia_falcon::Transfer::SecureInstruction)?;
    }
    for offset in (0..program.data_bytes).step_by(256) {
        crate::nvidia_falcon::transfer_block(&mut falcon,dma+program.code_bytes as u64,offset as u32,
            program.data_pa+offset as u32,crate::nvidia_falcon::Transfer::ReadData)?;
    }
    for (i,bytes) in expected.chunks_exact(4).enumerate() {
        falcon.bar.write32(0x1c0,(i*4) as u32)?;let observed=falcon.bar.read32(0x1c4)?;
        let expected=u32::from_le_bytes(bytes.try_into().unwrap());
        if observed!=expected {return Err(Error::Data {address:dma,word:i,expected,observed});}
    }
    drop(falcon);
    let mut brom=device.bar_window(0,0x111000,4096)?;
    brom.write32(0x210,program.signature_offset as u32)?;brom.write32(0x19c,program.engine)?;
    brom.write32(0x198,program.ucode)?;brom.write32(0x180,1)?;drop(brom);
    let mut falcon=Falcon {bar:device.bar_window(0,0x110000,4096)?,host};
    let completion=crate::nvidia_falcon::execute(&mut falcon,program.code_va);
    let cpu=falcon.bar.read32(0x100)?;let mailbox=falcon.bar.read32(0x40)?;drop(falcon);
    completion?;
    Ok((cpu,mailbox))
}

#[cfg(not(test))]
fn run_booter(device:&crate::pci_device::Device<'_>,host:&crate::acpi_host::BootstrapHost,
    firmware:&crate::nvidia_firmware::Booter<'_>,dma:u64,boot0:u32,args:u64)->Result<(u32,u32),Error> {
    let mut falcon=prepare_falcon(device,host,0x840000)?;
    falcon.bar.write32(0x84,boot0)?;
    for offset in (0..firmware.code_bytes).step_by(256) {
        crate::nvidia_falcon::transfer_block(&mut falcon,dma,(firmware.code_offset+offset) as u32,
            offset as u32,crate::nvidia_falcon::Transfer::SecureInstruction)?;
    }
    for offset in (0..firmware.data_bytes).step_by(256) {
        crate::nvidia_falcon::transfer_block(&mut falcon,dma,(firmware.data_offset+offset) as u32,
            offset as u32,crate::nvidia_falcon::Transfer::ReadData)?;
    }
    drop(falcon);
    let mut brom=device.bar_window(0,0x841000,4096)?;
    brom.write32(0x210,(firmware.signature_offset-firmware.data_offset) as u32)?;brom.write32(0x19c,firmware.engine_mask)?;
    brom.write32(0x198,firmware.ucode_id)?;brom.write32(0x180,1)?;drop(brom);
    let mut falcon=Falcon {bar:device.bar_window(0,0x840000,4096)?,host};
    falcon.bar.write32(0x40,args as u32)?;falcon.bar.write32(0x44,(args>>32) as u32)?;
    let completion=crate::nvidia_falcon::execute(&mut falcon,firmware.code_offset as u32);
    let cpu=falcon.bar.read32(0x100)?;let mailbox=falcon.bar.read32(0x40)?;drop(falcon);
    completion?;
    Ok((cpu,mailbox))
}

#[cfg(not(test))]
fn program_sysmem_flush(device:&crate::pci_device::Device<'_>,host:&crate::acpi_host::BootstrapHost,address:u64)->Result<(),Error> {
    let mut registers=Falcon {bar:device.bar_window(0,0x100000,4096)?,host};
    crate::nvidia_falcon::configure_sysmem_flush(&mut registers,address)?;
    Ok(())
}

#[cfg(not(test))]
fn run_hs_binary(device:&crate::pci_device::Device<'_>,host:&crate::acpi_host::BootstrapHost,
    hs:&crate::nvidia_gsp_init::HsBinary,args:u64,version:u32)->Result<(),Error> {
    use aluminos_acpi::host::HostError;
    let mut core=Falcon {bar:device.bar_window(0,0x110000,4096)?,host};
    crate::nvidia_falcon::wait_bounded(&mut core,0x40,1<<31,1<<31,5_000_000_000,10_000_000)?;
    drop(core);
    let mut core=prepare_falcon(device,host,0x110000)?;
    let trans=(core.bar.read32(0x600)?&!(7|1<<16))|4;
    core.bar.write32(0x600,trans)?;
    if core.bar.read32(0x600)?!=trans {return Err(HostError::Mapping.into());}
    for offset in (0..hs.code_bytes).step_by(256) {
        crate::nvidia_falcon::transfer_block(&mut core,hs.imem,hs.code_va+offset,
            hs.code_pa+offset,crate::nvidia_falcon::Transfer::SecureInstruction)?;
    }
    for offset in (0..hs.data_bytes).step_by(256) {
        crate::nvidia_falcon::transfer_block(&mut core,hs.dmem,offset,
            hs.data_pa+offset,crate::nvidia_falcon::Transfer::ReadData)?;
    }
    drop(core);
    let mut brom=device.bar_window(0,0x111000,4096)?;
    brom.write32(0x210,hs.signature)?;brom.write32(0x19c,0x400)?;
    brom.write32(0x198,hs.ucode)?;brom.write32(0x180,1)?;drop(brom);
    let mut core=Falcon {bar:device.bar_window(0,0x110000,4096)?,host};
    core.bar.write32(0x40,0xfe)?;
    crate::nvidia_falcon::execute(&mut core,hs.code_va)?;
    crate::nvidia_falcon::reset(&mut core)?;
    drop(core);
    let mut riscv=device.bar_window(0,0x111000,4096)?;riscv.write32(0x668,0x111)?;drop(riscv);
    let mut core=device.bar_window(0,0x110000,4096)?;
    core.write32(0x40,args as u32)?;core.write32(0x44,(args>>32) as u32)?;drop(core);
    let mut sec2=Falcon {bar:device.bar_window(0,0x840000,4096)?,host};
    crate::nvidia_falcon::start(&mut sec2)?;drop(sec2);
    let mut gc6=Falcon {bar:device.bar_window(0,0x118000,4096)?,host};
    crate::nvidia_falcon::wait_bounded(&mut gc6,0xf8,1<<26,1<<26,5_000_000_000,10_000_000)?;drop(gc6);
    let mut sec2=device.bar_window(0,0x840000,4096)?;
    let cpu=sec2.read32(0x100)?;let mailbox=sec2.read32(0x40)?;drop(sec2);
    let mut core=device.bar_window(0,0x110000,4096)?;core.write32(0x80,version)?;drop(core);
    let mut riscv=device.bar_window(0,0x111000,4096)?;let state=riscv.read32(0x388)?;drop(riscv);
    if mailbox!=0 || state&0x80==0 {return Err(Error::Booter {cpu,mailbox,riscv:state});}
    Ok(())
}

/// One bounded logical control exchange. Submit every continuation before
/// waiting: firmware cannot execute a partially received control request.
#[cfg(not(test))]
fn queue_control(device:&crate::pci_device::Device<'_>,host:&crate::acpi_host::BootstrapHost,
    queues:&mut crate::dma::DeviceBuffer<'_, '_, '_, '_>,tx:&mut u32,rx:&mut u32,sequence:&mut u32,
    client:u32,object:u32,command:u32,parameters:&[u8])->Result<alloc::vec::Vec<u8>,Error> {
    use crate::nvidia_gsp_init as wire;
    let count=wire::control_records(parameters.len()).map_err(Error::GspInit)?;
    let mut response=wire::ControlReply::new(*sequence,client,object,command,parameters.len()).map_err(Error::GspInit)?;
    for index in 0..count {
        let request=wire::control_record(*sequence,client,object,command,parameters,index).map_err(Error::GspInit)?;
        queue_submit(device,host,queues,tx,*rx,&request)?;
    }
    *sequence+=count as u32;
    let mut output=alloc::vec![0;parameters.len()];
    let start=aluminos_acpi::host::Host::now_ns(host);
    for _ in 0..count {
        let reply=queue_receive(device,host,queues,*tx,rx,start,None)?;
        match response.accept(&reply,&mut output).map_err(Error::GspInit)? {
            wire::ControlProgress::Complete=>return Ok(output),
            wire::ControlProgress::More=>{},
            wire::ControlProgress::Rejected(status)=>return Err(Error::Control {command,status}),
        }
    }
    Err(Error::GspInit(wire::Error::Bounds))
}

#[cfg(not(test))]
fn queue_exchange(device:&crate::pci_device::Device<'_>,host:&crate::acpi_host::BootstrapHost,
    queues:&mut crate::dma::DeviceBuffer<'_, '_, '_, '_>,tx:&mut u32,rx:&mut u32,
    request:&[u8;4096])->Result<[u8;4096],Error> {
    queue_exchange_events(device,host,queues,tx,rx,request,None)
}
#[cfg(not(test))]
fn queue_exchange_events(device:&crate::pci_device::Device<'_>,host:&crate::acpi_host::BootstrapHost,
    queues:&mut crate::dma::DeviceBuffer<'_, '_, '_, '_>,tx:&mut u32,rx:&mut u32,
    request:&[u8;4096],faults:Option<&mut u32>)->Result<[u8;4096],Error> {
    queue_submit(device,host,queues,tx,*rx,request)?;
    queue_receive(device,host,queues,*tx,rx,aluminos_acpi::host::Host::now_ns(host),faults)
}
#[cfg(not(test))]
fn queue_submit(device:&crate::pci_device::Device<'_>,host:&crate::acpi_host::BootstrapHost,
    queues:&mut crate::dma::DeviceBuffer<'_, '_, '_, '_>,tx:&mut u32,rx:u32,
    request:&[u8;4096])->Result<(),Error> {
    use aluminos_acpi::host::HostError;
    use crate::nvidia_gsp_init as wire;
    let mut core=Falcon {bar:device.bar_window(0,0x110000,4096)?,host};
    let consumer=core.bar.read32(0xc04)?;
    if wire::occupied(*tx,consumer).map_err(Error::GspInit)?==wire::SLOTS {
        return Err(HostError::Denied.into());
    }
    let offset=wire::COMMAND+4096+(*tx%wire::SLOTS) as usize*4096;
    // SAFETY: the occupied-distance check grants this command slot to the
    // sole producer until HEAD publication; the encoded length bounds payload.
    wire::write_packet(request,|at,word|unsafe {queues.write_u16(offset+at,word)})
        .map_err(|e|match e {wire::TransferError::Wire(e)=>Error::GspInit(e),
            wire::TransferError::Access(_)=>HostError::Denied.into()})?;
    queues.before_doorbell();core.bar.write32(0xc84,rx)?;
    *tx=tx.wrapping_add(1);core.bar.write32(0xc00,*tx)?;
    Ok(())
}
#[cfg(not(test))]
fn queue_try_receive(core:&mut Falcon<'_>,queues:&mut crate::dma::DeviceBuffer<'_, '_, '_, '_>,
    rx:&mut u32)->Result<Option<[u8;4096]>,Error> {
    use aluminos_acpi::host::HostError;
    use crate::nvidia_gsp_init as wire;
    let head=core.bar.read32(0xc80)?;
    if wire::occupied(head,*rx).map_err(Error::GspInit)?==0 {return Ok(None);}
    let offset=wire::STATUS+4096+(*rx%wire::SLOTS) as usize*4096;
    // SAFETY: a published occupied slot is immutable until TAIL
    // advances. Read and bound its length before the remaining payload.
    let reply=wire::read_packet(|at|unsafe {queues.read_u16(offset+at)})
        .map_err(|e|match e {wire::TransferError::Wire(e)=>Error::GspInit(e),
            wire::TransferError::Access(_)=>HostError::Denied.into()})?;
    *rx=rx.wrapping_add(1);queues.before_doorbell();core.bar.write32(0xc84,*rx)?;
    Ok(Some(reply))
}

#[cfg(not(test))]
fn queue_receive(device:&crate::pci_device::Device<'_>,host:&crate::acpi_host::BootstrapHost,
    queues:&mut crate::dma::DeviceBuffer<'_, '_, '_, '_>,tx:u32,rx:&mut u32,
    start:u64,mut faults:Option<&mut u32>)->Result<[u8;4096],Error> {
    use aluminos_acpi::host::HostError;
    use crate::nvidia_gsp_init as wire;
    let mut core=Falcon {bar:device.bar_window(0,0x110000,4096)?,host};
    let mut previous=start;
    for _ in 0..10_000_000 {
        let now=aluminos_acpi::host::Host::now_ns(host);
        if now<previous {return Err(HostError::Internal.into());}previous=now;
        if now-start>=5_000_000_000 {break;}
        if let Some(reply)=queue_try_receive(&mut core,queues,rx)? {
            if wire::mmu_fault_queued(&reply).map_err(Error::GspInit)? {
                let events=faults.as_deref_mut().ok_or(HostError::Denied)?;
                if *events!=0 {return Err(HostError::Invalid.into());}
                *events+=1;
            } else {return Ok(reply);}
        }
        core::hint::spin_loop();
    }
    let mut registers=[0;8];
    for (value,offset) in registers.iter_mut().zip([0xc00,0xc04,0xc80,0xc84,0x40,0x44,0x100,0x80]) {
        *value=core.bar.read32(offset)?;
    }
    Err(Error::RmTimeout {tx,rx:*rx,registers})
}

#[cfg(not(test))]
fn dp_aux_read<const N:usize>(host:&crate::acpi_host::BootstrapHost,display:u32,address:u32,rpc:&mut impl FnMut(u32,&[u8])->Result<[u8;4096],Error>)->Result<[u8;N],Error> {
    use crate::nvidia_display::{AuxRead,AuxReply};
    if N==0 || N>16 {return Err(aluminos_acpi::host::HostError::Invalid.into());}
    let mut data=[0u8;N];let mut used=0;
    // Partial ACKs advance the address; DEFER retries the outstanding suffix.
    // Bound attempts even if a receiver never becomes ready.
    for _ in 0..32 {
        let read=AuxRead::new(display,address.checked_add(used as u32).ok_or(aluminos_acpi::host::HostError::Invalid)?,(N-used) as u32).map_err(Error::DisplayCaps)?;
        let reply=rpc(0x731341,&read.parameters())?;
        match read.reply(&reply[96..144]).map_err(Error::DisplayCaps)? {
            AuxReply::Data(bytes)=>{data[used..used+bytes.len()].copy_from_slice(bytes);used+=bytes.len();if used==N {return Ok(data);}},
            AuxReply::Defer {retry_ms}=>{
                let wait=u64::from(retry_ms.max(1)).checked_mul(1_000_000).filter(|v|*v<=100_000_000).ok_or(aluminos_acpi::host::HostError::Timeout)?;
                let start=aluminos_acpi::host::Host::now_ns(host);
                crate::nvidia_display::drain(||Ok::<u32,aluminos_acpi::host::HostError>(if aluminos_acpi::host::Host::now_ns(host).saturating_sub(start)>=wait {4} else {0}),
                    ||aluminos_acpi::host::Host::now_ns(host),4,wait+1_000_000,10_000_000).map_err(|_|aluminos_acpi::host::HostError::Timeout)?;
            },
            _=>return Err(aluminos_acpi::host::HostError::Invalid.into()),
        }
    }
    Err(aluminos_acpi::host::HostError::Timeout.into())
}

#[cfg(not(test))]
fn check_rm_reply(packet:&[u8],request:&[u8;4096])->Result<(),Error> {
    let response=crate::nvidia_gsp_init::rm_object_response(packet,request);
    if response.is_ok_and(|reply|reply.status==0) {return Ok(());}
    let mut header=[0;24];
    for (word,bytes) in header.iter_mut().zip(packet.chunks_exact(4)) {*word=u32::from_le_bytes(bytes.try_into().unwrap());}
    Err(Error::RmReply {function:u32::from_le_bytes(request[36..40].try_into().unwrap()),header})
}

#[cfg(not(test))]
fn verify_vram(device:&crate::pci_device::Device<'_>,address:u64,bytes:u64)->Result<(),Error> {
    use aluminos_acpi::host::HostError;
    // This bounded bring-up operation owns an RM allocation and the exclusive
    // BAR0 claim. PRAMIN is used only for independent data verification, not
    // as a substitute for the copy-engine submission test.
    if bytes<65536 || address&65535!=0 || address>=1<<40 {return Err(HostError::Invalid.into());}
    let mut bus=device.bar_window(0,0x1000,4096)?;
    let saved=bus.read32(0x700)?;
    let window=(saved&0xfc000000)|((address>>16) as u32);
    bus.write32(0x700,window)?;
    if bus.read32(0x700)?!=window {return Err(HostError::Mapping.into());}drop(bus);
    let result=(|| {
        let mut aperture=device.bar_window(0,0x700000,65536)?;
        for pass in [0u32,0xffffffff] {
            for i in 0..16384 {aperture.write32(i*4,pattern(i as u32)^pass)?;}
            for i in 0..16384 {
                let expected=pattern(i as u32)^pass;let observed=aperture.read32(i*4)?;
                if observed!=expected {return Err(Error::Data {address,word:i,expected,observed});}
            }
        }
        Ok(())
    })();
    let mut bus=device.bar_window(0,0x1000,4096)?;bus.write32(0x700,saved)?;
    if bus.read32(0x700)?!=saved {return Err(HostError::Mapping.into());}
    result
}

#[cfg(not(test))]
fn bind_external_root(device:&crate::pci_device::Device<'_>,host:&crate::acpi_host::BootstrapHost,
    queues:&mut crate::dma::DeviceBuffer<'_, '_, '_, '_>,tx:&mut u32,rx:&mut u32,sequence:&mut u32,
    client:u32,rm_device:u32,vaspace:u32,root:u64)->Result<(),Error> {
    use crate::nvidia_gsp_init as wire;
    let mut params=[0;32];params[..8].copy_from_slice(&root.to_le_bytes());
    params[8..12].copy_from_slice(&4u32.to_le_bytes());
    params[12..16].copy_from_slice(&9u32.to_le_bytes()); // coherent RAM, all idle channels
    params[16..20].copy_from_slice(&vaspace.to_le_bytes());
    let request=wire::rm_control(*sequence,client,rm_device,0x801813,&params).map_err(Error::GspInit)?;
    let reply=queue_exchange(device,host,queues,tx,rx,&request)?;
    check_rm_reply(&reply,&request)?;*sequence+=1;
    Ok(())
}

#[cfg(not(test))]
fn unset_external_root(device:&crate::pci_device::Device<'_>,host:&crate::acpi_host::BootstrapHost,
    queues:&mut crate::dma::DeviceBuffer<'_, '_, '_, '_>,tx:&mut u32,rx:&mut u32,sequence:&mut u32,
    client:u32,rm_device:u32,vaspace:u32)->Result<(),Error> {
    use crate::nvidia_gsp_init as wire;
    // Channels have been destroyed; retain table backing through final FLR.
    let mut unset=[0;8];unset[..4].copy_from_slice(&vaspace.to_le_bytes());
    let request=wire::rm_control(*sequence,client,rm_device,0x801814,&unset).map_err(Error::GspInit)?;
    let reply=queue_exchange(device,host,queues,tx,rx,&request)?;
    check_rm_reply(&reply,&request)?;*sequence+=1;
    Ok(())
}

#[cfg(not(test))]
fn clear_instance_backing(device:&crate::pci_device::Device<'_>,address:u64)->Result<(),Error> {
    clear_owned_vram_backing(device,address,8192)
}

/// Initialization-only snapshot of GSP-provided VRAM table storage; serialized
/// with other PRAMIN operations before publishing the render channel.
#[cfg(not(test))]
fn read_vram_words(device:&crate::pci_device::Device<'_>,address:u64,out:&mut [u32])->Result<(),Error> {
    struct Io<'a,'p>(&'a crate::pci_device::Device<'p>);
    impl crate::nvidia_gr::VramReadIo for Io<'_, '_> {
        type Error=Error;
        fn invalid()->Error {aluminos_acpi::host::HostError::Invalid.into()}
        fn read_window(&mut self)->Result<u32,Error> {
            Ok(self.0.bar_window(0,0x1000,4096)?.read32(0x700)?)
        }
        fn write_window(&mut self,value:u32)->Result<(),Error> {
            Ok(self.0.bar_window(0,0x1000,4096)?.write32(0x700,value)?)
        }
        fn read_words(&mut self,offset:usize,out:&mut [u32])->Result<(),Error> {
            let mut aperture=self.0.bar_window(0,0x700000,65536)?;
            for (i,word) in out.iter_mut().enumerate() {*word=aperture.read32(offset+i*4)?;}
            Ok(())
        }
    }
    crate::nvidia_gr::read_vram_words(&mut Io(device),address,out)
}

/// The caller owns and retains the entire extent. Initialization only: no live
/// channel may reference it, and the firmware PRAMIN window is serialized.
#[cfg(not(test))]
fn clear_owned_vram_backing(device:&crate::pci_device::Device<'_>,address:u64,bytes:u64)->Result<(),Error> {
    struct Io<'a,'p>(&'a crate::pci_device::Device<'p>);
    impl crate::nvidia_gr::VramClearIo for Io<'_, '_> {
        type Error=Error;
        fn invalid()->Error {aluminos_acpi::host::HostError::Invalid.into()}
        fn read_window(&mut self)->Result<u32,Error> {
            Ok(self.0.bar_window(0,0x1000,4096)?.read32(0x700)?)
        }
        fn write_window(&mut self,value:u32)->Result<(),Error> {
            Ok(self.0.bar_window(0,0x1000,4096)?.write32(0x700,value)?)
        }
        fn clear_window(&mut self,bytes:usize)->Result<(),Error> {
            // PRAMIN is one 64 KiB hardware aperture. Map that complete window
            // even when clearing a smaller owned extent: later table reads must
            // reuse this mapping, not request an overlapping larger Host lease.
            // Only the caller-validated owned byte range is written below.
            let mut aperture=self.0.bar_window(0,0x700000,65536)?;
            for i in (0..bytes).step_by(4) {aperture.write32(i,0)?;}
            for i in (0..bytes).step_by(4) {
                if aperture.read32(i)?!=0 {return Err(aluminos_acpi::host::HostError::Mapping.into());}
            }
            Ok(())
        }
    }
    crate::nvidia_gr::clear_vram_range(&mut Io(device),address,bytes)
}

#[cfg(not(test))]
fn submit_copy(device:&crate::pci_device::Device<'_>,host:&crate::acpi_host::BootstrapHost,
    instance:u64,token:u32,data:&crate::dma::DeviceBuffer<'_, '_, '_, '_>)->Result<(),Error> {
    use aluminos_acpi::host::{Host,HostError};
    let mut bus=device.bar_window(0,0x1000,4096)?;let saved=bus.read32(0x700)?;
    bus.write32(0x700,(saved&0xfc000000)|((instance>>16) as u32))?;drop(bus);
    let mut aperture=device.bar_window(0,0x701000,4096)?;
    if aperture.read32(0x8c)?!=0 {return Err(HostError::Invalid.into());}
    aperture.write32(0x8c,1)?;
    if aperture.read32(0x8c)?!=1 {return Err(HostError::Mapping.into());}
    drop(aperture);
    let mut bus=device.bar_window(0,0x1000,4096)?;bus.write32(0x700,saved)?;drop(bus);
    data.before_doorbell();
    // Physical-function view: NV_VIRTUAL_FUNCTION_FULL_PHYS_OFFSET + 0x30000.
    let mut doorbell=device.bar_window(0,0xbb0000,4096)?;
    doorbell.write32(0x90,token)?;drop(doorbell);
    let read_word=|offset|->Result<u32,Error> {
        // SAFETY: coherent allocation remains device-owned. The only writer of
        // fence/output is this one submission; no CPU references alias it.
        let lo=unsafe {data.read_u16(offset)}.map_err(|_|HostError::Denied)?;
        let hi=unsafe {data.read_u16(offset+2)}.map_err(|_|HostError::Denied)?;
        Ok(u32::from(lo)|(u32::from(hi)<<16))
    };
    let (fence,polls,elapsed_ns)=match crate::nvidia_ce::wait_fence(
        ||read_word(131072),||host.now_ns(),5_000_000_000,10_000_000) {
        Ok(())=>{
            verify_copy_data(data)?;
            return Ok(());
        },
        Err(crate::nvidia_ce::CompletionError::Read(error))=>return Err(error),
        Err(crate::nvidia_ce::CompletionError::Clock)=>return Err(HostError::Internal.into()),
        Err(crate::nvidia_ce::CompletionError::Timeout {fence,polls,elapsed_ns})=>(fence,polls,elapsed_ns),
    };
    let mut bus=device.bar_window(0,0x1000,4096)?;
    bus.write32(0x700,(saved&0xfc000000)|((instance>>16) as u32))?;drop(bus);
    let mut aperture=device.bar_window(0,0x701000,4096)?;
    let userd=[aperture.read32(0x88)?,aperture.read32(0x8c)?,aperture.read32(0x44)?,aperture.read32(0x60)?];
    drop(aperture);
    let mut bus=device.bar_window(0,0x1000,4096)?;bus.write32(0x700,saved)?;
    Err(Error::CopyTimeout {fence,userd,polls,elapsed_ns})
}


#[cfg(not(test))]
fn verify_copy_data(data:&crate::dma::DeviceBuffer<'_, '_, '_, '_>)->Result<(),Error> {
    use aluminos_acpi::host::HostError;
    let read_word=|offset|->Result<u32,Error> {
        // SAFETY: caller has completed the transfer; buffers remain retained.
        let lo=unsafe {data.read_u16(offset)}.map_err(|_|HostError::Denied)?;
        let hi=unsafe {data.read_u16(offset+2)}.map_err(|_|HostError::Denied)?;
        Ok(u32::from(lo)|(u32::from(hi)<<16))
    };
            for i in 0..16384 {
                let expected=pattern(i as u32);let observed=read_word(65536+i*4)?;
                if observed!=expected {return Err(Error::Data {address:crate::nvidia_ce::OUTPUT,word:i,expected,observed});}
            }
            for i in 0..16384 {
                let expected=pattern(i as u32);let observed=read_word(i*4)?;
                if observed!=expected {return Err(Error::Data {address:crate::nvidia_ce::INPUT,word:i,expected,observed});}
            }
            for i in 1..1024 {
                let observed=read_word(131072+i*4)?;
                if observed!=0 {return Err(Error::Data {address:crate::nvidia_ce::FENCE,word:i,expected:0,observed});}
            }
    Ok(())
}

#[cfg(not(test))]
fn verify_copy_vram(device:&crate::pci_device::Device<'_>,address:u64,inverse:bool)->Result<(),Error> {
    use aluminos_acpi::host::HostError;
    if address==0 || address&65535!=0 || address>=1<<37 {return Err(HostError::Invalid.into());}
    let mut bus=device.bar_window(0,0x1000,4096)?;let saved=bus.read32(0x700)?;
    let window=(saved&0xfc000000)|((address>>16) as u32);
    bus.write32(0x700,window)?;
    if bus.read32(0x700)?!=window {return Err(HostError::Mapping.into());}drop(bus);
    let result=(|| {
        let mut aperture=device.bar_window(0,0x700000,65536)?;
        // The earlier CPU PRAMIN test left the inverse pattern here. Only the
        // copy engine may replace it; a fault must leave the inverse intact.
        for i in 0..16384 {
            let expected=if inverse {!pattern(i as u32)}else{pattern(i as u32)};let observed=aperture.read32(i*4)?;
            if observed!=expected {return Err(Error::Data {address,word:i,expected,observed});}
        }
        Ok(())
    })();
    let mut bus=device.bar_window(0,0x1000,4096)?;bus.write32(0x700,saved)?;
    if bus.read32(0x700)?!=saved {return Err(HostError::Mapping.into());}
    result
}

/// Exercise the GPU's CPU interrupt tree and the real PCI/VFIO/LAPIC path.
/// NVIDIA MIT dev_vm.h specifies the leaf trigger and W1C acknowledgement.
/// This deliberately does not claim a CE completion interrupt.
#[cfg(not(test))]
fn verify_msi(device:&crate::pci_device::Device<'_>,host:&crate::acpi_host::BootstrapHost,
    domain:&crate::dma::Domain<'_, '_>)->Result<(),Error> {
    use aluminos_acpi::host::{Host,HostError};
    let mut regs=device.bar_window(0,0xb81000,4096)?;
    let top=regs.read32(0x608)?;let leaf=regs.read32(0x200)?;
    regs.write32(0x610,u32::MAX)?;
    regs.write32(0x400,1)?;regs.write32(0,1)?;
    let route=device.enable_msi(domain)?;
    let initial=route.binding.count();
    let result=(|| {
        regs.write32(0x640,0)?;
        if regs.read32(0)?&1==0 {return Err(HostError::Mapping.into());}
        let start=host.now_ns();
        for _ in 0..1_000_000 {
            if host.now_ns().checked_sub(start).ok_or(HostError::Internal)?>=100_000 {break;}
            core::hint::spin_loop();
        }
        if host.now_ns().checked_sub(start).ok_or(HostError::Internal)?<100_000 {return Err(HostError::Internal.into());}
        if route.binding.count()!=initial {return Err(HostError::Denied.into());}
        for expected in [1,2] {
            regs.write32(0x200,1)?;regs.write32(0x608,1)?;
            if expected==2 {regs.write32(0x640,0)?;}
            let start=host.now_ns();
            for _ in 0..1_000_000 {
                if route.binding.count().checked_sub(initial).ok_or(HostError::Internal)?>=expected {break;}
                if host.now_ns().checked_sub(start).ok_or(HostError::Internal)?>=100_000_000 {break;}
                core::hint::spin_loop();
            }
            regs.write32(0x610,1)?;
            let count=route.binding.count().checked_sub(initial).ok_or(HostError::Internal)?;
            if count!=expected {return Err(Error::Irq {expected,count,leaf:regs.read32(0)?,top:regs.read32(0x600)?});}
            regs.write32(0,1)?;
            if regs.read32(0)?&1!=0 {return Err(HostError::Mapping.into());}
        }
        Ok(())
    })();
    // Stop the source before disabling PCI MSI, even after a failed assertion.
    regs.write32(0x610,u32::MAX)?;regs.write32(0x400,1)?;regs.write32(0,1)?;
    device.disable_msi(route)?;
    if leaf&1!=0 {regs.write32(0x200,1)?;}
    regs.write32(0x608,top)?;
    result
}

#[cfg(not(test))]
fn copy_with_irq(device:&crate::pci_device::Device<'_>,host:&crate::acpi_host::BootstrapHost,
    domain:&crate::dma::Domain<'_, '_>,instance:u64,token:u32,
    data:&crate::dma::DeviceBuffer<'_, '_, '_, '_>,vector:u32)->Result<(),Error> {
    use aluminos_acpi::host::{Host,HostError};
    if vector>=256 {return Err(HostError::Invalid.into());}
    let bank=vector as usize/32;let pair=bank&!1;let bit=1u32<<(vector%32);let subtree=1u32<<(vector/64);
    let mut regs=device.bar_window(0,0xb81000,4096)?;
    let top=regs.read32(0x608)?;
    let saved=[regs.read32(0x200+pair*4)?,regs.read32(0x204+pair*4)?];
    regs.write32(0x610,u32::MAX)?;
    for i in pair..pair+2 {regs.write32(0x400+i*4,u32::MAX)?;}
    regs.write32(bank*4,bit)?;regs.write32(0x200+bank*4,bit)?;
    let route=device.enable_msi(domain)?;
    let initial=route.binding.count();
    regs.write32(0x608,subtree)?;
    drop(regs);
    let copy_result=submit_copy(device,host,instance,token,data);
    let mut regs=device.bar_window(0,0xb81000,4096)?;
    let result=(|| {
        if copy_result.is_err() && route.binding.count()!=initial {
            let mut pending=[0;8];for (i,v) in pending.iter_mut().enumerate() {*v=regs.read32(i*4)?;}
            return Err(Error::CopyIrq {count:route.binding.count()-initial,leaf:pending,top:regs.read32(0x600)?});
        }
        copy_result?;
        let start=host.now_ns();
        for _ in 0..1_000_000 {
            if route.binding.count()!=initial {break;}
            if host.now_ns().checked_sub(start).ok_or(HostError::Internal)?>=100_000_000 {break;}
            core::hint::spin_loop();
        }
        regs.write32(0x610,u32::MAX)?;
        let mut pending=[0;8];for (i,v) in pending.iter_mut().enumerate() {*v=regs.read32(i*4)?;}
        let count=route.binding.count().checked_sub(initial).ok_or(HostError::Internal)?;
        if count!=1 || pending[bank]&bit==0 {
            return Err(Error::CopyIrq {count,leaf:pending,top:regs.read32(0x600)?});
        }
        Ok(())
    })();
    regs.write32(0x610,u32::MAX)?;
    for i in pair..pair+2 {regs.write32(0x400+i*4,u32::MAX)?;}
    regs.write32(bank*4,bit)?;
    if regs.read32(bank*4)?&bit!=0 {return Err(HostError::Mapping.into());}
    device.disable_msi(route)?;
    for (i,v) in saved.iter().enumerate() {regs.write32(0x200+(pair+i)*4,*v)?;}
    regs.write32(0x608,top)?;
    result
}

#[cfg(not(test))]
fn verify_fault_data(data:&crate::dma::DeviceBuffer<'_, '_, '_, '_>)->Result<(),Error> {
    use aluminos_acpi::host::HostError;
    for i in 0..33792 {
        let expected=if i<16384 {pattern(i as u32)}else if i<32768 {0xa5a5a5a5}else{0};
        // SAFETY: the faulty channel/group were freed by GSP. The backing is
        // retained and not published to the replacement channel yet.
        let lo=unsafe {data.read_u16(i*4)}.map_err(|_|HostError::Denied)?;
        let hi=unsafe {data.read_u16(i*4+2)}.map_err(|_|HostError::Denied)?;
        let observed=u32::from(lo)|(u32::from(hi)<<16);
        if observed!=expected {return Err(Error::Data {address:crate::nvidia_ce::INPUT,word:i,expected,observed});}
    }
    Ok(())
}

/// Upload through the physical framebuffer aperture while exclusively owning
/// the BAR claim and a host-owned VRAM extent. Restore the aperture on all exits.
#[cfg(not(test))]
fn upload_scanout_vram(device:&crate::pci_device::Device<'_>,extent:(u64,u64),bytes:&[u8])->Result<(),Error> {
    use aluminos_acpi::host::HostError;
    if extent.0&65535!=0 || bytes.len()%4!=0 || bytes.len() as u64>extent.1
        || extent.0.checked_add(extent.1).is_none_or(|end|end>1<<40) {return Err(HostError::Invalid.into());}
    let mut bus=device.bar_window(0,0x1000,4096)?;let saved=bus.read32(0x700)?;drop(bus);
    let result=(|| {
        for (page,chunk) in bytes.chunks(65536).enumerate() {
            let address=extent.0+page as u64*65536;
            let window=(saved&0xfc000000)|((address>>16) as u32);
            let mut bus=device.bar_window(0,0x1000,4096)?;bus.write32(0x700,window)?;
            if bus.read32(0x700)?!=window {return Err(HostError::Mapping.into());}drop(bus);
            let mut aperture=device.bar_window(0,0x700000,65536)?;
            for (i,b) in chunk.chunks_exact(4).enumerate() {aperture.write32(i*4,u32::from_le_bytes(b.try_into().unwrap()))?;}
            for (i,b) in chunk.chunks_exact(4).enumerate() {
                let expected=u32::from_le_bytes(b.try_into().unwrap());let observed=aperture.read32(i*4)?;
                if observed!=expected {return Err(Error::Data {address,word:i,expected,observed});}
            }
        }
        Ok(())
    })();
    let mut bus=device.bar_window(0,0x1000,4096)?;bus.write32(0x700,saved)?;
    if bus.read32(0x700)?!=saved {return Err(HostError::Mapping.into());}
    result
}


/// Write only a GET-proven free span. Do not wait for an empty channel or a
/// frame completion on the common path; bound backpressure when the ring fills.
#[cfg(not(test))]
struct DisplayCommands<'b,'d,'h,'p> {
    device:&'d crate::pci_device::Device<'h>,
    host:&'h crate::acpi_host::BootstrapHost,
    push:crate::dma::DeviceBuffer<'b,'d,'h,'p>,
    put:usize,
    bar:u64,
}
#[cfg(not(test))]
impl DisplayCommands<'_,'_,'_,'_> {
fn submit(&mut self,words:&[u32])->Result<(),Error> {
    use aluminos_acpi::host::{Host,HostError};
    let Self {device,host,push,put,bar}=self;
    let bar=*bar;
    let mut control=device.bar_window(0,bar,4096)?;
    let mut reservation=None;
    crate::nvidia_display::drain(|| {
        reservation=crate::nvidia_display::reserve_push(*put,control.read32(4)? as usize,words.len(),4096)
            .map_err(|_|HostError::Invalid)?;
        Ok::<u32,HostError>(if reservation.is_some() {4} else {0})
    },||host.now_ns(),4,1_000_000_000,10_000_000).map_err(|_|Error::DisplayRing {bar,put:*put,get:control.read32(4).unwrap_or(u32::MAX),wrap:false})?;
    let plan=reservation.ok_or(HostError::Invalid)?;
    for (i,&word) in words.iter().enumerate() {
        let offset=plan.start+i*4;
        // SAFETY: only the reserved span is written; it excludes all unread
        // GPU commands. The caller exclusively owns this channel and buffer.
        unsafe {push.write_u16(offset,word as u16)}.map_err(|_|HostError::Denied)?;
        unsafe {push.write_u16(offset+2,(word>>16) as u16)}.map_err(|_|HostError::Denied)?;
    }
    if let Some(offset)=plan.jump {
        unsafe {push.write_u16(offset,0)}.map_err(|_|HostError::Denied)?;
        unsafe {push.write_u16(offset+2,0x2000)}.map_err(|_|HostError::Denied)?;
    }
    push.before_doorbell();
    if plan.jump.is_some() {
        // Publish the wrap before the head batch. The next reservation still
        // observes GET; no per-batch empty-channel or frame wait is necessary.
        control.write32(0,0)?;
    }
    control.write32(0,plan.put as u32)?;
    *put=plan.put;
    Ok(())
}

}

#[cfg(not(test))]
fn arm_window_notifier(buffer:&mut crate::dma::DeviceBuffer<'_, '_, '_, '_>,slot:usize)->Result<(),Error> {
    use aluminos_acpi::host::HostError;
    for (i,word) in crate::nvidia_display::WINDOW_NOTIFIER_PENDING.into_iter().enumerate() {
        // SAFETY: the exclusively owned slot is new or its preceding timestamp
        // and display completion retired before this rearm; publish before PUT.
        unsafe {buffer.write_u16(slot+i*4,word as u16).map_err(|_|HostError::Denied)?;
            buffer.write_u16(slot+i*4+2,(word>>16) as u16).map_err(|_|HostError::Denied)?;}
    }
    buffer.before_doorbell();Ok(())
}
#[cfg(not(test))]
fn read_window_stamp(buffer:&crate::dma::DeviceBuffer<'_, '_, '_, '_>,slot:usize,previous:u64)
    ->Result<Option<u64>,Error> {
    Ok(crate::nvidia_display::next_window_timestamp(previous,|offset|read_display_notifier(buffer,slot+offset))?)
}
#[cfg(not(test))]
fn wait_window_stamp(buffer:&crate::dma::DeviceBuffer<'_, '_, '_, '_>,host:&crate::acpi_host::BootstrapHost,slot:usize,previous:u64)
    ->Result<u64,Error> {
    use aluminos_acpi::host::{Host,HostError};
    let mut stamp=None;
    crate::nvidia_display::drain(|| {
        stamp=read_window_stamp(buffer,slot,previous)?;
        Ok::<u32,Error>(if stamp.is_some() {4}else{0})
    },||host.now_ns(),4,1_000_000_000,10_000_000).map_err(|_|HostError::Internal)?;
    stamp.ok_or_else(||HostError::Internal.into())
}
#[cfg(not(test))]
fn read_display_notifier(buffer:&crate::dma::DeviceBuffer<'_, '_, '_, '_>,offset:usize)
    ->Result<u32,aluminos_acpi::host::HostError> {
    use aluminos_acpi::host::HostError;
    // Each notifier limb is a naturally aligned hardware-published word.
    unsafe {buffer.read_u32(offset)}.map_err(|_|HostError::Denied)
}

/// Scoped owner used by the native regression and the Display frontend. Its
/// borrows must become genuinely retained owners before handing it to the UI.
#[cfg(not(test))]
struct ScanoutDisplay<'a,'b,'d,'h,'p> {
    commands:&'a mut DisplayCommands<'b,'d,'h,'p>,
    notifier:&'a mut crate::dma::DeviceBuffer<'b,'d,'h,'p>,
    surface:crate::nvidia_display::Surface,
    extents:[(u64,u64);2],
    contexts:[u32;2],
    notify_context:u32,
    window:u32,
    current:usize,
    serial:u64,
    stamp:u64,
    failed:bool,
    pending:Option<PendingScanout>,
    staging:alloc::vec::Vec<u8>,
    copy:Option<&'a mut RetainedCopy>,
    render:Option<&'a mut retained_render::Render>,
    direct_images:&'a [direct_scanout::Image],
}
#[cfg(not(test))]
enum PendingScanout {
    Copy {next:usize},
    Producer {gr:Option<u32>,video:Option<u32>,next:usize,tiled:Option<(crate::nvidia_display::BlockLinearSurface,u32)>,mode:crate::nvidia_display::PresentMode},
    Flip {next:usize,offset:u32,begun:bool,mode:crate::nvidia_display::PresentMode,completion:crate::nvidia_ce::ValueCompletion},
}
#[cfg(not(test))]
impl ScanoutDisplay<'_,'_,'_,'_,'_> {
    fn observe(&self,kind:u64,detail:u64) {
        {
            use aluminos_acpi::host::Host;
            crate::ux_trace::record(self.commands.host.now_ns(),kind,u64::from(self.window),self.serial+1,detail);
        }
    }
    fn describe_source(&self) {
        if self.serial!=0 {return;}
        if let Some(copy)=self.copy.as_deref() {
            if let Some(data)=copy.data.as_ref() {
                self.observe(35,data.address().get());
                self.observe(36,(u64::from(self.surface.width)<<32)|u64::from(self.surface.height));
                self.observe(37,(u64::from(self.surface.pitch)<<32)|self.surface.bytes as u64);
            }
        }
    }
    fn begin_commit(&mut self)->Result<(),Error> {
        use aluminos_acpi::host::HostError;
        if self.failed || self.pending.is_some() {return Err(HostError::Denied.into());}
        self.failed=true;
        let next=self.current^1;
        if let Some(copy)=self.copy.as_deref_mut() {
            copy.begin_upload(self.extents[next])?;
            self.pending=Some(PendingScanout::Copy {next});
            self.failed=false;Ok(())
        } else {
            upload_scanout_vram(self.commands.device,self.extents[next],&self.staging)?;
            aluminos_display::record_copy(self.surface.bytes as u64);
            self.submit_flip(next)
        }
    }
    fn submit_flip(&mut self,next:usize)->Result<(),Error> {
        self.submit_flip_mode(next,crate::nvidia_display::PresentMode::Fifo)
    }
    fn submit_flip_mode(&mut self,next:usize,mode:crate::nvidia_display::PresentMode)->Result<(),Error> {
        self.submit_surface_mode(next,None,mode)
    }
    fn submit_surface_mode(&mut self,next:usize,tiled:Option<(crate::nvidia_display::BlockLinearSurface,u32)>,mode:crate::nvidia_display::PresentMode)->Result<(),Error> {
        use aluminos_acpi::host::Host;
        self.failed=true;
        if let Some(copy)=self.copy.as_deref_mut() {
            let key=match tiled {
                Some((_,context))=>Key::Bo(self.direct_images.iter().find(|i|i.context==context)
                    .ok_or(aluminos_acpi::host::HostError::Invalid)?.memory),
                None=>Key::Pitch(self.extents[next].0),
            };
            // A later stream can conservatively hold this backing even after
            // the SDK reports engine readiness. Never spin in a masked callback.
            if let Err(error)=copy.ledger.pin(self.window,key) {
                let Some(render)=self.render.as_ref() else {return Err(error);};
                let gr=render.channel.pending_serial();
                let video=render.video.as_ref().and_then(video_channel::VideoQueue::pending_serial);
                if gr.is_none() && video.is_none() {return Err(error);}
                copy.ledger.defer(self.window,key)?;
                self.pending=Some(PendingScanout::Producer {gr,video,next,tiled,mode});
                self.failed=false;
                return Ok(());
            }
        }
        if let Some(copy)=self.copy.as_deref() {
            for (i,ns) in copy.timings.iter().enumerate() {self.observe(30+i as u64,*ns);}
        }
        self.observe(27,self.surface.bytes as u64);
        let offset=1024+self.window*32+(self.serial%2) as u32*16;
        arm_window_notifier(self.notifier,offset as usize)?;
        let mut words=match tiled {
            Some((surface,context))=>crate::nvidia_display::present_blocklinear_mode(surface,context,self.notify_context,offset,self.window,mode),
            None=>crate::nvidia_display::present_window_mode(self.surface,self.contexts[next],self.notify_context,offset,self.window,mode),
        }.map_err(Error::DisplayCaps)?;
        if self.copy.is_some() {words[18]|=1;}
        self.commands.submit(&words)?;
        self.observe(28,0);
        self.pending=Some(PendingScanout::Flip {next,offset,begun:false,mode,
            completion:crate::nvidia_ce::ValueCompletion::new(4,self.commands.host.now_ns(),2_000_000_000,20_000_000)});
        self.failed=false;Ok(())
    }
    /// Advance one bounded observation; no device-completion spin loop here.
    /// Pending owns both the inactive VRAM surface and any CE staging reads.
    fn poll_commit(&mut self)->Result<bool,Error> {
        use aluminos_acpi::host::{Host,HostError};
        if self.failed {return Err(HostError::Denied.into());}
        let pending=self.pending.take().ok_or(HostError::Invalid)?;
        self.failed=true;
        match pending {
            PendingScanout::Copy {next}=>{
                if self.copy.as_deref_mut().ok_or(HostError::Invalid)?.poll_upload()? {
                    self.submit_flip(next)?;
                } else {self.pending=Some(PendingScanout::Copy {next});self.failed=false;}
                Ok(false)
            },
            PendingScanout::Producer {gr,video,next,tiled,mode}=>{
                let render=self.render.as_deref_mut().ok_or(HostError::Invalid)?;
                let copy=self.copy.as_deref_mut().ok_or(HostError::Invalid)?;
                let ready=if let Some(serial)=gr {
                    render.channel.poll_serial(serial)?
                }else if render.video.as_ref().and_then(video_channel::VideoQueue::pending_serial)==video {
                    RetainedDisplay::observe_video(copy,render)?
                }else{true};
                if ready {self.submit_surface_mode(next,tiled,mode)?;}
                else {self.pending=Some(PendingScanout::Producer {gr,video,next,tiled,mode});self.failed=false;}
                Ok(false)
            },
            PendingScanout::Flip {next,offset,mut begun,mode,mut completion}=>{
                if !begun {
                    let value=crate::nvidia_display::presentation_progress_mode(
                        read_display_notifier(self.notifier,offset as usize)?,mode).map_err(Error::DisplayCaps)?;
                    if !completion.poll(value,self.commands.host.now_ns()).map_err(|_|HostError::Internal)? {
                        self.pending=Some(PendingScanout::Flip {next,offset,begun,mode,completion});self.failed=false;return Ok(false);
                    }
                    begun=true;
                    completion=crate::nvidia_ce::ValueCompletion::new(1,self.commands.host.now_ns(),1_000_000_000,10_000_000);
                }
                let stamp=read_window_stamp(self.notifier,offset as usize,self.stamp)?;
                if !completion.poll(u32::from(stamp.is_some()),self.commands.host.now_ns()).map_err(|_|HostError::Internal)? {
                    self.pending=Some(PendingScanout::Flip {next,offset,begun,mode,completion});self.failed=false;return Ok(false);
                }
                let stamp=stamp.ok_or(HostError::Internal)?;
                if let Some(copy)=self.copy.as_deref_mut() {
                    copy.irq.acknowledge_display(self.commands.device,self.window)?;
                    copy.ledger.acknowledge(self.window)?;
                }
                self.observe(29,stamp);
                self.stamp=stamp;self.current=next;self.serial+=1;self.failed=false;
                Ok(true)
            },
        }
    }
    fn begin_image(&mut self,image:aluminos_scene::Image,damage:&[aluminos_display::DamageRect])
        ->Result<aluminos_display::Presentation,aluminos_display::Error> {
        let info=aluminos_display::Display::info(self);
        if image.width()<info.width() || image.height()<info.height()
            || damage.iter().any(|r|!r.valid(info.width(),info.height())) {return Err(aluminos_display::Error::InvalidFrame);}
        if self.failed || self.pending.is_some() {return Err(aluminos_display::Error::Device);}
        if damage.is_empty() {return Ok(aluminos_display::Presentation {copied_bytes:0});}
        // Full inactive surface for now. The retained path stages directly in
        // owned DMA memory; the finite probe preserves its PRAMIN oracle.
        self.observe(25,crate::ux_trace::frame_revision());
        let mut result=if let Some(copy)=self.copy.as_deref_mut() {
            let surface=self.surface;copy.stage(surface,|bytes|surface.stage_image(bytes,&image))?
        } else {self.surface.stage_image(&mut self.staging,&image)?};
        self.observe(26,0);
        self.describe_source();
        self.begin_commit().map_err(|_|aluminos_display::Error::Device)?;
        if self.copy.is_none() {result.copied_bytes+=self.surface.bytes as u64;}
        Ok(result)
    }
    fn commit(&mut self)->Result<(),Error> {
        self.begin_commit()?;
        while !self.poll_commit()? {core::hint::spin_loop();}
        Ok(())
    }

}
#[cfg(not(test))]
impl aluminos_display::Display for ScanoutDisplay<'_,'_,'_,'_,'_> {
    fn info(&self)->aluminos_display::DisplayInfo {
        aluminos_display::DisplayInfo::packed_rgba(self.surface.width,self.surface.height).expect("validated surface")
    }
    fn cache_policy(&self)->aluminos_display::CachePolicy {aluminos_display::CachePolicy::WriteBack}
    fn present(&mut self,frame:&aluminos_scene::Frame)->Result<(),aluminos_display::Error> {
        if self.failed || self.pending.is_some() {return Err(aluminos_display::Error::Device);}
        self.observe(25,crate::ux_trace::frame_revision());
        if let Some(copy)=self.copy.as_deref_mut() {let surface=self.surface;copy.stage(surface,|bytes|surface.stage_frame(bytes,frame))?;}
        else {self.surface.stage_frame(&mut self.staging,frame)?;}
        self.observe(26,0);
        self.describe_source();
        self.commit().map_err(|_|aluminos_display::Error::Device)
    }
    fn present_image(&mut self,image:aluminos_scene::Image,damage:&[aluminos_display::DamageRect])
        ->Result<aluminos_display::Presentation,aluminos_display::Error> {
        let result=self.begin_image(image,damage)?;
        if !damage.is_empty() {
            while !self.poll_commit().map_err(|_|aluminos_display::Error::Device)? {core::hint::spin_loop();}
        }
        Ok(result)
    }
}

#[cfg(not(test))]
type RetainedBuffer=crate::dma::DeviceBuffer<'static,'static,'static,'static>;
#[cfg(not(test))]
struct RetainedOutput {
    commands:DisplayCommands<'static,'static,'static,'static>,
    surface:crate::nvidia_display::Surface,
    extents:[(u64,u64);2],contexts:[u32;2],memory_handles:[u32;2],window:u32,
    current:usize,serial:u64,stamp:u64,failed:bool,pending:Option<PendingScanout>,
    direct_current:Option<u32>,direct_pending:Option<u32>,staging:alloc::vec::Vec<u8>,
    _handles:(u32,u32,u32),
}
/// Shared MSI route for owned copy and display completion sources.
/// Hardware completion remains independently validated before reuse.
#[cfg(not(test))]
struct RetainedOutputIrq {
    route:crate::pci_device::MsiRoute,vector:u32,display_vector:u32,render_vector:Option<u32>,video_vector:Option<u32>,render_logged:bool,logged:bool,display_logged:bool,
    _saved_top:u32,_saved_leaf:[u32;8],
}
#[cfg(not(test))]
impl RetainedOutputIrq {
    fn prepare(device:&crate::pci_device::Device<'_>,domain:&crate::dma::Domain<'_, '_>,vector:u32,display_vector:u32)->Result<Self,Error> {
        use aluminos_acpi::host::HostError;
        if vector>=256 || display_vector>=256 || vector==display_vector {return Err(HostError::Invalid.into());}
        let mut regs=device.bar_window(0,0xb81000,4096)?;
        let top=regs.read32(0x608)?;
        let mut saved=[0;8];for (i,value) in saved.iter_mut().enumerate() {*value=regs.read32(0x200+i*4)?;}
        // This retained bootstrap owns the device interrupt tree. Other GPU
        // engines remain masked until their own service owners are installed.
        regs.write32(0x610,u32::MAX)?;
        for i in 0..8 {regs.write32(0x400+i*4,u32::MAX)?;}
        for source in [vector,display_vector] {
            let bank=source as usize/32;let bit=1u32<<(source%32);
            regs.write32(bank*4,bit)?;regs.write32(0x200+bank*4,bit)?;
        }
        let route=device.enable_msi(domain)?;
        regs.write32(0x608,(1u32<<(vector/64))|(1u32<<(display_vector/64)))?;
        Ok(Self {route,vector,display_vector,render_vector:None,video_vector:None,render_logged:false,logged:false,display_logged:false,_saved_top:top,_saved_leaf:saved})
    }
    fn enable_render(&mut self,device:&crate::pci_device::Device<'_>,vector:u32)->Result<(),Error> {
        use aluminos_acpi::host::HostError;
        if vector>=256 || vector==self.vector || vector==self.display_vector || self.render_vector.is_some() {return Err(HostError::Invalid.into());}
        let bank=vector as usize/32;let bit=1u32<<(vector%32);
        let mut regs=device.bar_window(0,0xb81000,4096)?;
        let top=regs.read32(0x608)?;
        regs.write32(bank*4,bit)?;regs.write32(0x200+bank*4,bit)?;
        regs.write32(0x608,top|(1u32<<(vector/64)))?;
        self.render_vector=Some(vector);Ok(())
    }
    fn enable_video(&mut self,device:&crate::pci_device::Device<'_>,vector:u32)->Result<(),Error> {
        use aluminos_acpi::host::HostError;
        if vector>=256 || vector==self.vector || vector==self.display_vector || self.render_vector==Some(vector) || self.video_vector.is_some() {return Err(HostError::Invalid.into());}
        let bank=vector as usize/32;let bit=1u32<<(vector%32);
        let mut regs=device.bar_window(0,0xb81000,4096)?;
        let top=regs.read32(0x608)?;
        regs.write32(bank*4,bit)?;regs.write32(0x200+bank*4,bit)?;
        regs.write32(0x608,top|(1u32<<(vector/64)))?;
        self.video_vector=Some(vector);Ok(())
    }
    fn acknowledge_video(&self,device:&crate::pci_device::Device<'_>)->Result<(),Error> {
        let Some(vector)=self.video_vector else{return Ok(());};
        let bank=vector as usize/32;let bit=1u32<<(vector%32);
        let mut regs=device.bar_window(0,0xb81000,4096)?;
        if regs.read32(bank*4)?&bit!=0 {regs.write32(bank*4,bit)?;let _=regs.read32(bank*4)?;}
        Ok(())
    }
    fn acknowledge_render(&mut self,device:&crate::pci_device::Device<'_>)->Result<(),Error> {
        let Some(vector)=self.render_vector else {return Ok(());};
        let bank=vector as usize/32;let bit=1u32<<(vector%32);
        let mut regs=device.bar_window(0,0xb81000,4096)?;
        if regs.read32(bank*4)?&bit!=0 {
            regs.write32(bank*4,bit)?;let _=regs.read32(bank*4)?;
            if !self.render_logged {
                crate::browser_guest::native_failure(format_args!("render-irq-delivered vector={vector} count={}",self.route.binding.count()));
                self.render_logged=true;
            }
        }
        Ok(())
    }
    fn acknowledge_display(&mut self,device:&crate::pci_device::Device<'_>,window:u32)->Result<(),Error> {
        use aluminos_acpi::host::HostError;
        if window>=32 {return Err(HostError::Invalid.into());}
        let bit=1u32<<window;
        let mut display=device.bar_window(0,0x611000,4096)?;
        let pending=display.read32(0x858)?;
        if pending&bit==0 {return Ok(());}
        display.write32(0x858,bit)?;
        let _=display.read32(0x858)?;drop(display);
        let bank=self.display_vector as usize/32;let bit=1u32<<(self.display_vector%32);
        let mut regs=device.bar_window(0,0xb81000,4096)?;
        regs.write32(bank*4,bit)?;let _=regs.read32(bank*4)?;
        if !self.display_logged {
            crate::browser_guest::native_failure(format_args!("scanout-irq-pending vector={} window={window} count={}",self.display_vector,self.route.binding.count()));
            self.display_logged=true;
        }
        Ok(())
    }
    fn acknowledge(&mut self,device:&crate::pci_device::Device<'_>)->Result<(),Error> {
        let bank=self.vector as usize/32;let bit=1u32<<(self.vector%32);
        let mut regs=device.bar_window(0,0xb81000,4096)?;
        regs.write32(bank*4,bit)?;
        // W1C only this CE's pending source. The CPU binding is permanently
        // retained and the next transfer may issue a fresh progress interrupt.
        let _=regs.read32(bank*4)?;
        let count=self.route.binding.count();
        if !self.logged && count!=0 {
            crate::browser_guest::native_failure(format_args!("copy-irq-delivered vector={} count={count}",self.vector));
            self.logged=true;
        }
        Ok(())
    }
}
#[cfg(not(test))]
struct RetainedCopy {
    ledger:Ledger,
    verify_every_upload: bool,
    device:&'static crate::pci_device::Device<'static>,
    host:&'static crate::acpi_host::BootstrapHost,
    commands:RetainedBuffer, data:Option<RetainedBuffer>, readback:Option<RetainedBuffer>,
    _methods:RetainedBuffer,_tables:RetainedBuffer,irq:RetainedOutputIrq,
    rm_handles:[u32;4],
    instance:u64,token:u32,class_engine:u32,put:u32,serial:u32,failed:bool,verified:u32,timings:[u64;4],pending:Option<PendingCopy>,
    surface:crate::nvidia_display::Surface,
    scanouts:alloc::vec::Vec<(crate::nvidia_display::Surface,(u64,u64),u64)>,
}
#[cfg(not(test))]
struct PendingCopy {
    start:u64,submitted:u64,fenced:Option<u64>,next:u32,serial:u32,verify:bool,bytes:usize,
    completion:crate::nvidia_ce::ValueCompletion,
}
#[cfg(not(test))]
impl RetainedCopy {
    const INPUT:u64=0x400000;
    const READBACK:u64=0x8000000;
    const DEST:[u64;2]=[0x10000000,0x18000000];
    const FENCE:u64=0x222000;
    fn scanout_targets(targets:&[(crate::nvidia_display::Surface,[(u64,u64);2])])
        ->Result<alloc::vec::Vec<(crate::nvidia_display::Surface,(u64,u64),u64)>,Error> {
        use aluminos_acpi::host::HostError;
        if targets.is_empty() || targets.len()>32 {return Err(HostError::Invalid.into());}
        let mut scanouts:alloc::vec::Vec<(crate::nvidia_display::Surface,(u64,u64),u64)>=alloc::vec::Vec::new();
        for (surface,extents) in targets {
            for &extent in extents {
                if extent.0==0 || (extent.0|extent.1)&4095!=0 || extent.1<surface.bytes as u64
                    || extent.1>Self::DEST[1]-Self::DEST[0]
                    || extent.0.checked_add(extent.1).is_none_or(|end|end>1<<37)
                    || scanouts.iter().any(|&(_,other,_)| {
                        extent.0<other.0+other.1 && other.0<extent.0+extent.1
                    }) {return Err(HostError::Invalid.into());}
                let va=Self::DEST[0]+scanouts.len() as u64*(Self::DEST[1]-Self::DEST[0]);
                scanouts.push((*surface,extent,va));
            }
        }
        Ok(scanouts)
    }
    fn prepare(device:&'static crate::pci_device::Device<'static>,host:&'static crate::acpi_host::BootstrapHost,
        domain:&'static crate::dma::Domain<'static,'static>,frames:&'static crate::frame_owner::Frames,
        queues:&mut RetainedBuffer,tx:&mut u32,rx:&mut u32,sequence:&mut u32,
        client:u32,rm_device:u32,subdevice:u32,vaspace:u32,instance:u64,
        targets:&[(crate::nvidia_display::Surface,[(u64,u64);2])])->Result<Self,Error> {
        use aluminos_acpi::host::HostError;
        use crate::{nvidia_gsp_init as wire,nvidia_gpu_vm as vm};
        macro_rules! call {($request:expr)=>{{
            let request=$request.map_err(Error::GspInit)?;
            let reply=queue_exchange(device,host,queues,tx,rx,&request)?;
            check_rm_reply(&reply,&request)?;*sequence+=1;reply
        }}}
        let &(surface,_)=targets.first().ok_or(HostError::Invalid)?;
        let staging_bytes=targets.iter().map(|(s,_)|s.bytes).max().ok_or(HostError::Invalid)?;
        let reply=call!(wire::rm_control(*sequence,client,subdevice,0x20802a08,&[0;4]));
        let method_bytes=u32::from_le_bytes(reply[96..100].try_into().unwrap()) as usize;
        if method_bytes==0 || method_bytes>1<<20 || staging_bytes as u64>Self::READBACK-Self::INPUT {
            return Err(HostError::Invalid.into());
        }
        let allocate=|bytes:usize|->Result<RetainedBuffer,Error> {
            let pages=frames.allocate(bytes.div_ceil(4096) as u64,1).map_err(|_|HostError::NoMemory)?;
            let mut cpu=domain.map_owned(pages,crate::dma::Direction::Bidirectional,(1<<40)-1).map_err(|_|HostError::Denied)?;
            cpu.as_bytes_mut().fill(0);Ok(cpu.publish())
        };
        let methods=allocate(method_bytes)?;let commands=allocate(3*4096)?;
        let data=allocate(staging_bytes)?;let readback=allocate(staging_bytes)?;
        let mut mappings=alloc::vec![
            vm::Mapping {va:crate::nvidia_ce::FIFO,physical:commands.address().get()+4096,bytes:4096,aperture:vm::Aperture::CoherentRam},
            vm::Mapping {va:crate::nvidia_ce::PUSH,physical:commands.address().get(),bytes:4096,aperture:vm::Aperture::CoherentRam},
            vm::Mapping {va:Self::FENCE,physical:commands.address().get()+8192,bytes:4096,aperture:vm::Aperture::CoherentRam},
            vm::Mapping {va:Self::INPUT,physical:data.address().get(),bytes:data.len() as u64,aperture:vm::Aperture::CoherentRam},
            vm::Mapping {va:Self::READBACK,physical:readback.address().get(),bytes:readback.len() as u64,aperture:vm::Aperture::CoherentRam},
        ];
        let scanouts=Self::scanout_targets(targets)?;
        for &(_,extent,va) in &scanouts {
            mappings.push(vm::Mapping {va,physical:extent.0,bytes:extent.1,aperture:vm::Aperture::Vram});
        }
        let bytes=vm::table_bytes(&mappings).map_err(|_|HostError::Invalid)?;
        let pages=frames.allocate((bytes/4096) as u64,1).map_err(|_|HostError::NoMemory)?;
        let mut cpu=domain.map_owned(pages,crate::dma::Direction::Bidirectional,(1<<40)-1).map_err(|_|HostError::Denied)?;
        let root=cpu.address().get();vm::build(cpu.as_bytes_mut(),root,&mappings).map_err(|_|HostError::Invalid)?;
        let tables=cpu.publish();
        bind_external_root(device,host,queues,tx,rx,sequence,client,rm_device,vaspace,root)?;
        clear_instance_backing(device,instance)?;
        let group=0xc100a06c;let context=0xc1009067;let channel=0xc100c56fu32;let copy=0xc100c7b5;
        let mut params=[0;28];params[8..12].copy_from_slice(&vaspace.to_le_bytes());params[12..16].copy_from_slice(&11u32.to_le_bytes());
        call!(wire::rm_alloc(*sequence,client,rm_device,group,0xa06c,&params));
        let mut params=[0;12];params[..4].copy_from_slice(&vaspace.to_le_bytes());
        call!(wire::rm_alloc(*sequence,client,group,context,0x9067,&params));
        call!(wire::rm_owned_copy_channel(*sequence,client,group,channel,context,instance,instance+4096,methods.address().get(),method_bytes));
        let mut params=[0;8];params[..4].copy_from_slice(&1u32.to_le_bytes());params[4..].copy_from_slice(&11u32.to_le_bytes());
        call!(wire::rm_alloc(*sequence,client,channel,copy,0xc7b5,&params));
        let reply=call!(wire::rm_control(*sequence,client,channel,0xc36f0108,&[0;4]));
        let token=u32::from_le_bytes(reply[96..100].try_into().unwrap());
        let mut params=[0;16];params[..4].copy_from_slice(&copy.to_le_bytes());
        let reply=call!(wire::rm_control(*sequence,client,channel,0x906f0101,&params));
        let class_engine=u32::from_le_bytes(reply[100..104].try_into().unwrap());
        if u32::from_le_bytes(reply[104..108].try_into().unwrap())!=0xc7b5 {return Err(HostError::Invalid.into());}
        call!(wire::rm_control(*sequence,client,group,0xa06c0101,&[1,0,0]));
        let reply=call!(wire::rm_control(*sequence,client,subdevice,0x20800a5c,&[0;2112]));
        let vector=wire::notification_vector(&reply[96..2208],17).map_err(Error::GspInit)?;
        let display_vector=wire::display_interrupt_vector(&reply[96..2208]).map_err(|_| {
            let p=&reply[96..2208];let count=u32::from_le_bytes(p[..4].try_into().unwrap());
            let mut entry=[u32::MAX;4];
            for bytes in p[4..2052].chunks_exact(16).take((count as usize).min(128)) {
                if u16::from_le_bytes(bytes[..2].try_into().unwrap())==2 {
                    entry=core::array::from_fn(|i|u32::from_le_bytes(bytes[i*4..i*4+4].try_into().unwrap()));
                }
            }
            let categories=core::array::from_fn(|i|u64::from_le_bytes(p[2056+i*8..2064+i*8].try_into().unwrap()));
            Error::DisplayIrqTable {count,entry,categories}
        })?;
        let irq=RetainedOutputIrq::prepare(device,domain,vector,display_vector)?;
        let mut ledger=Ledger::open()?;
        ledger.import(Key::Input)?;
        ledger.import(Key::Readback)?;
        for &(_,extent,_) in &scanouts {ledger.import(Key::Pitch(extent.0))?;}
        Ok(Self {ledger,verify_every_upload:false,device,host,commands,data:Some(data),readback:Some(readback),_methods:methods,_tables:tables,irq,rm_handles:[group,context,channel,copy],
            instance,token,class_engine,put:0,serial:0,failed:false,verified:0,timings:[0;4],pending:None,surface,scanouts})
    }
    fn userd(&self,offset:usize,write:Option<u32>)->Result<u32,Error> {
        let mut bus=self.device.bar_window(0,0x1000,4096)?;let saved=bus.read32(0x700)?;
        bus.write32(0x700,(saved&0xfc000000)|((self.instance>>16) as u32))?;drop(bus);
        let result=(|| {
            let mut bar=self.device.bar_window(0,0x701000,4096)?;
            if let Some(value)=write {bar.write32(offset,value)?;}
            Ok(bar.read32(offset)?)
        })();
        let mut bus=self.device.bar_window(0,0x1000,4096)?;bus.write32(0x700,saved)?;
        result
    }
    fn stage<T>(&mut self,surface:crate::nvidia_display::Surface,fill:impl FnOnce(&mut [u8])->Result<T,aluminos_display::Error>)->Result<T,aluminos_display::Error> {
        if self.failed || self.pending.is_some() || !self.scanouts.iter().any(|(s,_,_)|*s==surface) {return Err(aluminos_display::Error::Device);}
        self.surface=surface;
        // SAFETY: initial empty channel or previous fence + empty GPFIFO.
        // Staging publishes no commands; this allocation cannot be read again
        // until upload rings the doorbell after this CPU borrow has ended.
        let mut cpu=unsafe {self.data.take().ok_or(aluminos_display::Error::Device)?.reclaim_quiesced()};
        let result=fill(&mut cpu.as_bytes_mut()[..self.surface.bytes]);
        self.data=Some(cpu.publish());result
    }
    fn initialize_scanouts(&mut self)->Result<(),Error> {
        // prepare() published zeroed staging; no CPU borrow or new allocation
        // is needed between destinations. Fence plus empty GPFIFO proves each
        // initialization has retired before display ownership is enabled.
        for index in 0..self.scanouts.len() {
            let (surface,extent,_)=self.scanouts[index];
            self.begin_upload_surface(surface,extent,false)?;
            while !self.poll_upload()? {core::hint::spin_loop();}
        }
        Ok(())
    }
    /// The retained registration is established by prepare_render before this
    /// private call. No GR channel has been constructed from the lease yet.
    fn clear_owned_physical(&mut self,lease:&crate::nvidia_gpu_va::Lease,limit:u64)->Result<(),Error> {
        use aluminos_acpi::host::{Host,HostError};
        use crate::nvidia_ce as ce;
        let physical=lease.address();let bytes=lease.bytes();
        if self.failed || self.pending.is_some() || physical==0 || (physical|bytes)&65535!=0
            || bytes==0 || limit>1<<37 || physical.checked_add(bytes).is_none_or(|end|end>limit) {
            return Err(HostError::Invalid.into());
        }
        let key=Key::Scratch(physical);
        self.ledger.import(key)?;
        let mut offset=0;
        while offset<bytes {
            let start=self.host.now_ns();
            self.failed=true;
            let serial=self.serial.checked_add(1).ok_or(HostError::Invalid)?;
            let chunk=(bytes-offset).min(ce::SCRUB_MAX_BYTES);
            let mut words=[0u32;19];
            words[..13].copy_from_slice(&ce::scrub_physical(self.class_engine,0,physical+offset,chunk).map_err(|_|HostError::Invalid)?);
            words[13..].copy_from_slice(&ce::release(self.class_engine,0,Self::FENCE,serial).map_err(|_|HostError::Invalid)?[2..]);
            self.submit_words(&words,start,serial,false,0,key)?;
            while !self.poll_upload()? {core::hint::spin_loop();}
            offset+=chunk;
        }
        Ok(())
    }
    fn begin_upload(&mut self,extent:(u64,u64))->Result<(),Error> {
        self.begin_upload_surface(self.surface,extent,self.verified==0 || self.verify_every_upload)
    }
    fn begin_upload_surface(&mut self,surface:crate::nvidia_display::Surface,extent:(u64,u64),verify:bool)->Result<(),Error> {
        use aluminos_acpi::host::{Host,HostError};
        use crate::nvidia_ce as ce;
        let start=self.host.now_ns();
        if self.failed || self.pending.is_some() {return Err(HostError::Invalid.into());}
        let destination=self.scanouts.iter().find(|(s,e,_)|*e==extent && *s==surface).ok_or(HostError::Invalid)?.2;
        self.failed=true;
        let serial=self.serial.checked_add(1).ok_or(HostError::Invalid)?;
        let fence=ce::Fence {address:Self::FENCE,value:serial,interrupt:true};
        let rect=ce::CopyRect {source:Self::INPUT,destination,source_pitch:surface.pitch,
            destination_pitch:surface.pitch,row_bytes:surface.pitch,rows:surface.height};
        let mut words=[0u32;32];
        words[..17].copy_from_slice(&ce::copy_rect(self.class_engine,rect,if verify {None}else{Some(fence)}).map_err(|_|HostError::Invalid)?);
        if verify {
            let copy=ce::copy_rect(self.class_engine,ce::CopyRect {source:rect.destination,destination:Self::READBACK,..rect},Some(fence)).map_err(|_|HostError::Invalid)?;
            words[17..].copy_from_slice(&copy[2..]);
        }
        let words=&words[..if verify {32}else{17}];
        self.submit_words(words,start,serial,verify,surface.pitch as usize*surface.height as usize,Key::Pitch(extent.0))
    }
    // Sole command publication path for virtual uploads and physical scratch
    // initialization. Errors retain backing in the poisoned owner; completion
    // requires both the matching SYS fence and an empty GPFIFO.
    fn submit_words(&mut self,words:&[u32],start:u64,serial:u32,verify:bool,bytes:usize,target:Key)->Result<(),Error> {
        let result=self.publish_words(words,start,serial,verify,bytes,target);
        if result.is_err() {channel::fault(self.ledger.epoch,channel::COPY);}
        result
    }
    fn publish_words(&mut self,words:&[u32],start:u64,serial:u32,verify:bool,bytes:usize,target:Key)->Result<(),Error> {
        use aluminos_acpi::host::{Host,HostError};
        use crate::nvidia_ce as ce;
        if self.pending.is_some() || words.is_empty() || words.len()>1024 {return Err(HostError::Invalid.into());}
        if self.userd(0x88,None)?!=self.put {return Err(HostError::Denied.into());}
        let entry=ce::entry(ce::PUSH,words.len()).map_err(|_|HostError::Invalid)?;
        let mut batch=self.ledger.reserve(channel::COPY,self.put,1,serial,0,words.len()*4)?;
        self.ledger.attach(&batch,target)?;
        if matches!(target,Key::Pitch(_)) {self.ledger.attach(&batch,Key::Input)?;}
        if verify {self.ledger.attach(&batch,Key::Readback)?;}
        for (base,values) in [(0,words),(4096+self.put as usize*8,&entry[..]),(8192,&[0u32][..])] {
            for (i,&word) in values.iter().enumerate() {
                // SAFETY: previous transfer completed; the ring is empty and
                // neither new push words nor this slot are published yet.
                unsafe {self.commands.write_u16(base+i*4,word as u16).map_err(|_|HostError::Denied)?;self.commands.write_u16(base+i*4+2,(word>>16) as u16).map_err(|_|HostError::Denied)?;}
            }
        }
        self.commands.before_doorbell();let next=batch.next;
        batch.commit()?;
        if self.userd(0x8c,Some(next))?!=next {return Err(HostError::Mapping.into());}
        let mut doorbell=self.device.bar_window(0,0xbb0000,4096)?;doorbell.write32(0x90,self.token)?;drop(doorbell);
        let submitted=self.host.now_ns();
        self.pending=Some(PendingCopy {start,submitted,fenced:None,next,serial,verify,bytes,
            completion:ce::ValueCompletion::new(serial,submitted,2_000_000_000,10_000_000)});
        batch.published();
        self.failed=false;Ok(())
    }
    fn poll_upload(&mut self)->Result<bool,Error> {
        let result=self.observe_upload();
        if result.is_err() && self.failed {channel::fault(self.ledger.epoch,channel::COPY);}
        result
    }
    fn observe_upload(&mut self)->Result<bool,Error> {
        use aluminos_acpi::host::{Host,HostError};
        if self.failed {return Err(HostError::Denied.into());}
        let Some(mut pending)=self.pending.take() else {return Err(HostError::Invalid.into());};
        // Every error poisons the channel. Its backing remains retained, and
        // neither a new submission nor a CPU staging borrow can reuse it.
        self.failed=true;
        if pending.fenced.is_none() {
            let value=read_display_notifier(&self.commands,8192)?;
            let now=self.host.now_ns();
            if !pending.completion.poll(value,now).map_err(|_|HostError::Internal)? {
                self.pending=Some(pending);self.failed=false;return Ok(false);
            }
            pending.fenced=Some(now);
            pending.completion=crate::nvidia_ce::ValueCompletion::new(pending.next,now,2_000_000_000,10_000_000);
        }
        let get=self.userd(0x88,None)?;
        let drained=self.host.now_ns();
        if !pending.completion.poll(get,drained).map_err(|_|HostError::Internal)? {
            self.pending=Some(pending);self.failed=false;return Ok(false);
        }
        self.irq.acknowledge(self.device)?;
        let PendingCopy {start,submitted,fenced,next,serial,verify,bytes:count,..}=pending;
        let fenced=fenced.ok_or(HostError::Internal)?;
        if verify {
            // SAFETY: matching completion follows VRAM->RAM and system flush;
            // no further operation can access readback until next submission.
            let readback=unsafe {self.readback.take().ok_or(HostError::Denied)?.reclaim_quiesced()};
            let input=unsafe {self.data.take().ok_or(HostError::Denied)?.reclaim_quiesced()};
            let valid=readback.as_bytes()[..count]==input.as_bytes()[..count];
            self.data=Some(input.publish());
            self.readback=Some(readback.publish());
            if !valid {return Err(HostError::Invalid.into());}
            self.verified+=1;
        }
        let end=self.host.now_ns();
        let elapsed=|later:u64,earlier:u64|later.checked_sub(earlier).ok_or(HostError::Internal);
        self.timings=[elapsed(submitted,start)?,elapsed(fenced,submitted)?,elapsed(drained,fenced)?,elapsed(end,drained)?];
        channel::complete(self.ledger.epoch,channel::COPY,serial,get)?;
        self.put=next;self.serial=serial;self.failed=false;Ok(true)
    }


}

/// Retained firmware queue ownership also covers bounded performance requests.
#[cfg(not(test))]
struct RetainedControl {
    queues:RetainedBuffer,client:u32,subdevice:u32,sequence:u32,tx:u32,rx:u32,
    demand:crate::nvidia_display::PerformanceDemand,pending:Option<PendingPerformance>,failed:bool,
}
#[cfg(not(test))]
struct PendingPerformance {request:[u8;4096],started:u64,previous:u64,polls:u32,poll_ns:u64}
#[cfg(not(test))]
impl RetainedControl {
    fn active(&mut self,device:&crate::pci_device::Device<'_>,host:&crate::acpi_host::BootstrapHost)->Result<(),Error> {
        if !self.begin_active(device,host)? {self.finish(device,host)?;}
        Ok(())
    }
    /// Submit demand without waiting. False means upload admission must await
    /// poll_finish; a live lease permits renewal and upload to overlap.
    fn begin_active(&mut self,device:&crate::pci_device::Device<'_>,host:&crate::acpi_host::BootstrapHost)->Result<bool,Error> {
        use aluminos_acpi::host::{Host,HostError};
        if self.failed {return Err(HostError::Denied.into());}
        let now=host.now_ns();
        let due=self.demand.due(now).map_err(Error::DisplayCaps)?;
        // A device-wide renewal serves every output. Reuse the in-flight
        // request while the acknowledged lease is live; after expiry callers
        // must observe that same request before publishing another flip.
        if self.pending.is_some() {return Ok(self.demand.can_overlap(now));}
        if !due {return Ok(true);}
        let overlap=self.demand.can_overlap(now);
        self.failed=true;
        let request=crate::nvidia_gsp_init::rm_control(self.sequence,self.client,self.subdevice,
            crate::nvidia_display::PerformanceDemand::COMMAND,&crate::nvidia_display::PerformanceDemand::REQUEST).map_err(Error::GspInit)?;
        self.pending=Some(PendingPerformance{request,started:now,previous:now,polls:0,poll_ns:0});
        queue_submit(device,host,&mut self.queues,&mut self.tx,self.rx,&self.pending.as_ref().unwrap().request)?;
        self.failed=false;
        Ok(overlap)
    }
    fn finish(&mut self,device:&crate::pci_device::Device<'_>,host:&crate::acpi_host::BootstrapHost)->Result<(),Error> {
        while !self.poll_finish(device,host)? {core::hint::spin_loop();}
        Ok(())
    }
    /// One response-slot observation per call. A scheduler return never
    /// releases queue ownership or admits another firmware request.
    fn poll_finish(&mut self,device:&crate::pci_device::Device<'_>,host:&crate::acpi_host::BootstrapHost)->Result<bool,Error> {
        use aluminos_acpi::host::{Host,HostError};
        if self.failed {return Err(HostError::Denied.into());}
        let Some(pending)=self.pending.as_mut() else {return Ok(true);};
        self.failed=true;
        let now=host.now_ns();
        if now<pending.previous {return Err(HostError::Internal.into());}
        pending.previous=now;
        if now-pending.started>=5_000_000_000 || pending.polls>=10_000_000 {
            return Err(Error::PerformanceTimeout {tx:self.tx,rx:self.rx,elapsed_ns:now-pending.started,polls:pending.polls});
        }
        pending.polls+=1;
        let mut core=Falcon {bar:device.bar_window(0,0x110000,4096)?,host};
        let reply=queue_try_receive(&mut core,&mut self.queues,&mut self.rx)?;
        let end=host.now_ns();
        if end<now {return Err(HostError::Internal.into());}
        pending.previous=end;
        pending.poll_ns=pending.poll_ns.checked_add(end-now).ok_or(HostError::Invalid)?;
        let Some(reply)=reply else {self.failed=false;return Ok(false);};
        check_rm_reply(&reply,&pending.request)?;
        let sequence=self.sequence.checked_add(1).ok_or(HostError::Invalid)?;
        self.demand.acknowledged(pending.started).map_err(Error::DisplayCaps)?;
        {
            crate::ux_trace::record(end,34,0,0,end-pending.started);
            crate::ux_trace::record(end,39,0,0,pending.poll_ns);
        }
        self.sequence=sequence;self.pending=None;self.failed=false;
        Ok(true)
    }
}

#[cfg(not(test))]
enum PendingPresentation {
    Admission {image:aluminos_scene::Image,damage:alloc::vec::Vec<aluminos_display::DamageRect>},
    Scanout {result:aluminos_display::Presentation,done:bool},
    Failed,
}
/// Owns live scanout and all GSP-visible backing after preparation returns.
/// Dropping published DMA buffers quarantines them. Consuming shutdown drains
/// presentation and revokes hardware access before reclaiming DMA backing.
#[cfg(not(test))]
pub struct RetainedDisplay {
    startup:([u64;3],usize),
    audio:Option<crate::hda_device::Device>,
    completion_event:Option<crate::completion_event::Registration>,
    audio_retirement:Option<crate::native_hda::Retirement>,
    bar1_root:Option<u64>,
    cpu_vram:Option<retained_render::CpuVram>,
    framebuffer_bytes:u64,
    display_instance:RetainedBuffer,display_table:alloc::vec::Vec<u8>,
    direct_images:alloc::vec::Vec<direct_scanout::Image>,next_direct_context:u32,
    render:Option<retained_render::Render>,
    // Retained before registration; failed startup cannot recycle GPU backing.
    render_bootstrap:Option<retained_render::RenderBacking>,
    shutdown:retained_shutdown::Metadata,
    presentation:Option<PendingPresentation>,
    copy:RetainedCopy,outputs:alloc::vec::Vec<RetainedOutput>,notifier:RetainedBuffer,notify_context:u32,
    _core:DisplayCommands<'static,'static,'static,'static>,
    control:RetainedControl,_backing:alloc::vec::Vec<RetainedBuffer>,
    _rm_state:(u32,u32,u32,u32),
    _vram:crate::nvidia_display::VramPool,_aliases:alloc::vec::Vec<u32>,
    _rasters:alloc::vec::Vec<(u32,u32,crate::nvidia_display::Raster)>,
    _routes:alloc::vec::Vec<(u32,u32)>,
}
#[cfg(not(test))]
impl RetainedDisplay {
    pub(crate) fn completion_event(&mut self)->Option<alloc::sync::Arc<crate::completion_event::Event>> {
        if self.completion_event.is_none() {
            self.completion_event=Some(crate::completion_event::Registration::new(0,self.copy.irq.route.binding.source())?);
        }
        Some(self.completion_event.as_ref()?.event())
    }
    pub(crate) fn interrupt_event(&mut self)->Option<alloc::sync::Arc<crate::completion_event::Event>> {
        self.completion_event()?;
        Some(self.completion_event.as_ref()?.interrupt_event())
    }
    /// Drain owned interrupt latches independently of receipt polling. A late
    /// IRQ must not remain asserted after its request has already retired.
    pub(crate) fn service_completion_interrupts(&mut self)->Result<u32,Error> {
        let result=(|| {
            let mut windows=0u32;
            for output in &self.outputs {
                if output.window>=32 {return Err(aluminos_acpi::host::HostError::Invalid.into());}
                windows|=1<<output.window;
            }
            let irq=&self.copy.irq;
            let mut flags=0;
            let mut display=self.copy.device.bar_window(0,0x611000,4096)?;
            let awakened=display.read32(0x858)?&windows;
            if awakened!=0 {display.write32(0x858,awakened)?;let _=display.read32(0x858)?;flags|=4;}
            drop(display);
            let mut regs=self.copy.device.bar_window(0,0xb81000,4096)?;
            for (vector,flag) in [(Some(irq.vector),2),(irq.render_vector,1),
                (Some(irq.display_vector),4),(irq.video_vector,8)] {
                let Some(vector)=vector else{continue;};
                let bank=vector as usize/32;let bit=1u32<<(vector%32);
                if regs.read32(bank*4)?&bit!=0 {
                    regs.write32(bank*4,bit)?;let _=regs.read32(bank*4)?;flags|=flag;
                }
            }
            Ok(flags)
        })();
        if result.is_err(){self.control.failed=true;}
        result
    }
    pub(crate) fn install_audio(&mut self,admission:crate::native_hda::Admission,report:crate::native_hda::Report)->Result<(),Error>{
        if crate::native_hda::installed() {return Ok(());}
        let audio=self.audio.take().ok_or(aluminos_acpi::host::HostError::Invalid)?;
        self.audio_retirement=Some(crate::native_hda::install(audio,admission,report).map_err(Error::Hda)?);
        Ok(())
    }
    pub(crate) fn qualify_audio(&mut self)->Result<(),Error>{
        let audio=self.audio.as_mut().ok_or(aluminos_acpi::host::HostError::Invalid)?;
        let display=audio.default_output().ok_or(aluminos_acpi::host::HostError::Unsupported)?;
        for _ in 0..2 {audio.probe_pcm(display).map_err(Error::Hda)?;}
        Ok(())
    }
    pub fn startup_timing(&self)->([u64;3],usize) {self.startup}
    pub fn copy_evidence(&self)->(u32,u32,u64) {
        (self.copy.serial,self.copy.verified,self.copy.timings.iter().sum())
    }
    fn primary<T>(&mut self,run:impl FnOnce(&mut ScanoutDisplay<'_,'static,'static,'static,'static>)->T)->T {self.with_output(0,run)}
    // Internal callers obtain index from a validated output or its owned lease.
    fn with_output<T>(&mut self,index:usize,run:impl FnOnce(&mut ScanoutDisplay<'_,'static,'static,'static,'static>)->T)->T {
        let output=&mut self.outputs[index];
        let mut view=ScanoutDisplay {commands:&mut output.commands,notifier:&mut self.notifier,
            surface:output.surface,extents:output.extents,contexts:output.contexts,
            notify_context:self.notify_context,window:output.window,current:output.current,
            serial:output.serial,stamp:output.stamp,failed:output.failed,pending:output.pending.take(),copy:Some(&mut self.copy),
            render:self.render.as_mut(),direct_images:&self.direct_images,staging:core::mem::take(&mut output.staging)};
        output.failed=true;
        let result=run(&mut view);
        output.current=view.current;output.serial=view.serial;output.stamp=view.stamp;
        output.failed=view.failed;output.pending=view.pending;output.staging=view.staging;
        if output.failed {let _=self.copy.ledger.stop();}
        result
    }
}
#[cfg(not(test))]
impl aluminos_display::Display for RetainedDisplay {
    fn wake_source(&self)->Option<(usize,aluminos_platform::IrqSource)> {
        // enable_msi authenticates the primary destination; the route and all
        // source registers stay owned by the retained transfer driver.
        Some((0,self.copy.irq.route.binding.source()))
    }
    fn info(&self)->aluminos_display::DisplayInfo {
        let s=self.outputs[0].surface;
        aluminos_display::DisplayInfo::packed_rgba(s.width,s.height).expect("validated retained output")
    }
    fn cache_policy(&self)->aluminos_display::CachePolicy {aluminos_display::CachePolicy::WriteBack}
    fn present(&mut self,frame:&aluminos_scene::Frame)->Result<(),aluminos_display::Error> {
        if self.presentation.is_some() || self.render_scanout_acquired() {return Err(aluminos_display::Error::Device);}
        self.control.active(self.copy.device,self.copy.host).map_err(|_|aluminos_display::Error::Device)?;
        self.primary(|view|aluminos_display::Display::present(view,frame))?;
        self.control.finish(self.copy.device,self.copy.host).map_err(|_|aluminos_display::Error::Device)
    }
    fn present_image(&mut self,image:aluminos_scene::Image,damage:&[aluminos_display::DamageRect])
        ->Result<aluminos_display::Presentation,aluminos_display::Error> {
        use aluminos_display::PresentProgress;
        let mut progress=self.begin_present(image,damage)?;
        loop {
            match progress {
                PresentProgress::Complete(result)=>return Ok(result),
                PresentProgress::Pending=>{core::hint::spin_loop();progress=self.poll_present()?;},
            }
        }
    }
    fn begin_present(&mut self,image:aluminos_scene::Image,damage:&[aluminos_display::DamageRect])
        ->Result<aluminos_display::PresentProgress,aluminos_display::Error> {
        use aluminos_display::{Error,PresentProgress};
        if self.presentation.is_some() || self.render_scanout_acquired() {return Err(Error::Device);}
        if damage.is_empty() {
            return self.primary(|view|view.begin_image(image,damage)).map(PresentProgress::Complete);
        }
        // Poison before any external submission; every error remains terminal.
        self.presentation=Some(PendingPresentation::Failed);
        if !self.control.begin_active(self.copy.device,self.copy.host).map_err(|_|Error::Device)? {
            self.presentation=Some(PendingPresentation::Admission {image,damage:damage.to_vec()});
            return Ok(PresentProgress::Pending);
        }
        let result=self.primary(|view|view.begin_image(image,damage))?;
        self.presentation=Some(PendingPresentation::Scanout {result,done:false});
        Ok(PresentProgress::Pending)
    }
    fn poll_present(&mut self)->Result<aluminos_display::PresentProgress,aluminos_display::Error> {
        use aluminos_display::{Error,PresentProgress};
        match self.presentation.as_ref().ok_or(Error::Device)? {
            PendingPresentation::Failed=>return Err(Error::Device),
            PendingPresentation::Admission {..}=>{
                if !self.control.poll_finish(self.copy.device,self.copy.host).map_err(|_|Error::Device)? {
                    return Ok(PresentProgress::Pending);
                }
                let Some(PendingPresentation::Admission {image,damage})=self.presentation.replace(PendingPresentation::Failed) else {return Err(Error::Device);};
                let result=self.primary(|view|view.begin_image(image,&damage))?;
                self.presentation=Some(PendingPresentation::Scanout {result,done:false});
                return Ok(PresentProgress::Pending);
            },
            PendingPresentation::Scanout {done:false,..}=>{
                if !self.primary(|view|view.poll_commit()).map_err(|_|Error::Device)? {return Ok(PresentProgress::Pending);}
                let Some(PendingPresentation::Scanout {done,..})=self.presentation.as_mut() else {return Err(Error::Device);};
                *done=true;
            },
            PendingPresentation::Scanout {done:true,..}=>{},
        }
        // Retain the completed flip while a firmware renewal is outstanding.
        if !self.control.poll_finish(self.copy.device,self.copy.host).map_err(|_|Error::Device)? {
            return Ok(PresentProgress::Pending);
        }
        let Some(PendingPresentation::Scanout {result,..})=self.presentation.take() else {return Err(Error::Device);};
        Ok(PresentProgress::Complete(result))
    }
}
