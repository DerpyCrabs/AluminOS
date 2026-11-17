//! Permanent native firmware service installation and first real PCI-root use.
use alloc::{boxed::Box, vec::Vec};
use core::fmt::Write;
use aluminos_acpi::{Acpi, AddressSpace, SharedFirmware, host::{Host, HostError, PciAddress, Width}, pci::ResourceKind};
use aluminos_memory::{VirtAddr,VirtRange};
use crate::{acpi_host::{BootstrapHost,Config,Span}, acpi_resources::{fixed_resources,Space},
    arch::{memory::Active,runtime::Runtime}, boot_memory::Image,heap::BootstrapHeap};
#[derive(Debug)]
pub enum Error { Resources, Host(crate::acpi_host::InitError), Native(HostError), Firmware(aluminos_acpi::Error), Start(aluminos_acpi::Error, Option<crate::acpi_host::AllocationFailure>), Roots(aluminos_acpi::Error, Option<crate::acpi_host::AllocationFailure>), EmptyRoot, MissingDevice, Inventory(crate::pci_guest::Error), Device(crate::device_smoke::Error), Input(aluminos_virtio::Error), Usb(aluminos_usb::Error), Nvme(aluminos_nvme::Error), #[cfg(feature="test-nvidia")] Nvidia(crate::nvidia_probe::Error, crate::pci_device::ClaimStage) }
pub struct Evidence {pub nvme:Vec<crate::nvme_device::NativeNvme>,#[cfg(feature="native-ext4")] pub block_source:Option<crate::arch::irq_boot::ServiceSource>,#[cfg(feature="test-nvidia-retained")] pub nvidia_display:Option<crate::nvidia_probe::RetainedDisplay>,#[cfg(feature="test-nvidia")] pub nvidia:Option<crate::nvidia_probe::Evidence>,#[cfg(feature="test-block")] pub block:Option<aluminos_virtio::block::Driver<crate::virtio_device::Backend>>,#[cfg(feature="test-audio")] pub audio:Option<aluminos_virtio::sound::Driver<crate::virtio_device::Backend>>,#[cfg(feature="test-gpu")] pub gpu:Option<aluminos_virtio::gpu::RetainedDisplay<crate::virtio_device::Backend>>,#[cfg(feature="test-network")] pub network:Option<crate::net_device::NativeNet>,pub roots:usize,pub memory_windows:usize,pub bus_windows:usize,pub pci_reads:usize,pub inventory:aluminos_pci::Summary,pub input_functions:usize,pub dma_nodes:u32,pub dma_definitions:u32,pub dma_coherent:usize,pub devices:usize, #[cfg(feature="test-input")] pub inputs:Option<alloc::vec::Vec<crate::input_device::NativeInput>>}
fn span(start:u64,bytes:u64)->Result<Span,Error> {Span::new(start,bytes).map_err(Error::Native)}
fn stage(console:&mut crate::board::Console,host:&BootstrapHost,previous:&mut u64,name:&str) {
    let ns=host.now_ns();
    let elapsed_ns=ns.saturating_sub(*previous);
    writeln!(console,"AluminOS: boot-startup stage={name} ns={ns} elapsed_ns={elapsed_ns}").ok();
    *previous=ns;
}
/// # Safety
/// Permanent unique owners, authentic complete boot entries and firmware/image
/// reservations. Sole CPU, no callbacks/concurrent users. Runtime smoke finished
/// with IRQs masked; no live display borrow. All existing device claims are the
/// runtime controller/PIC, serial and optional boot framebuffer. Reserve the
/// unused [0x60000000,0x70000000) VA interval permanently for this Host. Stop and
/// retain all resources on error; never retry installation or reclaim backing.
#[inline(never)]
unsafe fn install_host(
    heap:&'static BootstrapHeap,active:&'static mut Active,runtime:&'static mut Runtime,
    acpi:&mut Acpi,shared:Option<SharedFirmware>,image:Image,
    entries:&'static [&'static limine::memmap::Entry],
    display:Option<aluminos_display::ValidatedBootDisplay>,
)->Result<&'static BootstrapHost,Error> {
    let mut mmio=Vec::new(); let mut ports=Vec::new();
    for request in fixed_resources(acpi.fadt()).map_err(|_|Error::Resources)?.into_iter().flatten() {
        let value=span(request.start,request.bytes)?;
        match request.space {
            Space::Port=>ports.push(value),
            Space::Memory=>mmio.push(value.pages().map_err(Error::Native)?),
        }
    }
    let mut excluded_devices=Vec::new(); let mut excluded_ports=Vec::new();
    for r in runtime.reserved_mmio() {excluded_devices.push(span(r.start,r.len)?);}
    for r in runtime.reserved_ports() {excluded_ports.push(span(r.start,r.len)?);}
    if let Some(serial)=acpi.summary().spcr {
        match serial.address_space {
            AddressSpace::SystemIo=>excluded_ports.push(span(serial.base,8)?),
            AddressSpace::SystemMemory=>excluded_devices.push(span(serial.base,4096)?.pages().map_err(Error::Native)?),
        }
    }
    if let Some(display)=display {
        let p=display.page_mapping().physical_range();
        excluded_devices.push(span(p.start().get(),p.end().get()-p.start().get())?);
    }
    let config=Config {entries,image,
        aperture:VirtRange::new(VirtAddr::new(0x60000000),0x10000000).map_err(|_|Error::Resources)?,
        mmio:Box::leak(mmio.into_boxed_slice()),ports:Box::leak(ports.into_boxed_slice()),
        excluded_devices:Box::leak(excluded_devices.into_boxed_slice()),
        excluded_ports:Box::leak(excluded_ports.into_boxed_slice()),shared_firmware:shared};
    // SAFETY: the caller transfers these permanent same-CPU owners. Config is
    // derived exclusively from validated ACPI and actual retained device claims;
    // Host checks complete RAM/cache/exclusion and actual FACS mapping coverage.
    // No borrowed service state or lock survives the interpreter callback boundary.
    unsafe {
        let host=Box::leak(Box::new(BootstrapHost::new(heap,active,runtime,acpi,config).map_err(Error::Host)?));
        aluminos_acpi::host::install(host).map_err(Error::Native)?;
        host.enable_interrupts().map_err(Error::Native)?;
        Ok(host)
    }
}

/// # Safety
/// Same permanent ownership, sole-CPU and reserved-aperture contract as
/// install_host above. Stop and retain all resources on any error.
#[inline(never)]
pub unsafe fn start(
    heap:&'static BootstrapHeap,active:&'static mut Active,runtime:&'static mut Runtime,
    acpi:&'static mut Acpi,shared:Option<SharedFirmware>,image:Image,
    entries:&'static [&'static limine::memmap::Entry],
    display:Option<aluminos_display::ValidatedBootDisplay>,
    frames:&'static crate::frame_owner::Frames,launch:&crate::boot_launch::Verified,probe_devices:bool,
    handoff:Option<&crate::boot_launch::VerifiedInputHandoff>,
    console:&mut crate::board::Console,
)->Result<(&'static BootstrapHost,Evidence),Error> {
    let mut previous=runtime.now_ns().expect("boot stage clock");
    // SAFETY: same permanent boot ownership contract as this entry. Keep the
    // large construction frame out of the interpreter/mapping call chain.
    let host=unsafe {install_host(heap,active,runtime,acpi,shared,image,entries,display)?};
    stage(console,host,&mut previous,"host-installed");
    unsafe {
        let mut interpreter=acpi.start_interpreter().map_err(|error| Error::Start(error, host.allocation_failure()))?;
        stage(console,host,&mut previous,"interpreter-ready");
        let roots=interpreter.pci_roots().map_err(|error| Error::Roots(error, host.allocation_failure()))?;
        stage(console,host,&mut previous,"roots-ready");
        // The interpreter is a permanent system service; Domain borrows must
        // retain actual firmware storage, never lifetime-cast a stack view.
        let irq=host.disable_interrupts();
        let interpreter:&'static aluminos_acpi::pci::Interpreter<'static>=Box::leak(Box::new(interpreter));
        host.restore_interrupts(irq);
        let mut evidence=Evidence {nvme:Vec::new(),#[cfg(feature="native-ext4")] block_source:None,#[cfg(feature="test-nvidia-retained")] nvidia_display:None,#[cfg(feature="test-nvidia")] nvidia:None,#[cfg(feature="test-block")] block:None,#[cfg(feature="test-audio")] audio:None,#[cfg(feature="test-gpu")] gpu:None,#[cfg(feature="test-network")] network:None,roots:0,memory_windows:0,bus_windows:0,pci_reads:0,inventory:aluminos_pci::Summary::default(),input_functions:0,dma_nodes:0,dma_definitions:0,dma_coherent:0,devices:0, #[cfg(feature="test-input")] inputs:None};
        for root in roots.iter() {
            let dma=root.namespace_dma();
            evidence.dma_nodes+=dma.examined_nodes();
            evidence.dma_definitions+=dma.dma_definitions();
            evidence.dma_coherent+=usize::from(dma.coherent()==Some(true));
            let mut memory=0; let mut buses=0;
            for window in root.windows() {match window.kind {ResourceKind::Memory=>memory+=1,ResourceKind::Bus=>buses+=1,ResourceKind::Io=>{}}}
            if memory==0 || buses==0 {return Err(Error::EmptyRoot);}
            evidence.roots+=1;evidence.memory_windows+=memory;evidence.bus_windows+=buses;
            let address=PciAddress::new(root.segment(),root.base_bus(),0,0).map_err(Error::Native)?;
            root.configuration_address(interpreter.acpi().mcfg(),address,0,Width::U32).map_err(Error::Firmware)?;
            let device=host.pci_open(address).map_err(Error::Native)?;
            let id=host.pci_read(&device,0,Width::U32);
            host.pci_close(device);
            let id=id.map_err(Error::Native)?;
            if id&0xffff==0xffff || id&0xffff==0 {return Err(Error::MissingDevice);}
            evidence.pci_reads+=1;
        }
        if evidence.roots==0 {return Err(Error::EmptyRoot);}
        let inventory=crate::pci_guest::run(host,interpreter.acpi(),&roots).map_err(Error::Inventory)?;
        evidence.inventory=inventory.summary();
        stage(console,host,&mut previous,"pci-inventory-ready");
        if probe_devices {
            for (index,function) in inventory.functions().iter().enumerate() {
                if function.class!=1 || function.subclass!=8 || function.programming_interface!=2 {continue;}
                let root=roots.iter().find(|r|r.segment()==function.address.segment && r.base_bus()==function.address.bus)
                    .ok_or(Error::EmptyRoot)?;
                let mut claim_stage=crate::pci_device::ClaimStage::Inventory;
                let device=crate::pci_device::claim_nvme(host,root,&inventory,index,&mut claim_stage)
                    .map_err(|source|Error::Device(crate::device_smoke::Error::Claim{stage:claim_stage,source}))?;
                let backend=crate::virtio_device::prepare(host,device,frames,interpreter,launch).map_err(Error::Input)?;
                let nvme=crate::nvme_device::initialize(host,backend).map_err(Error::Nvme)?;
                writeln!(console,"AluminOS: NVMe ready controller={} namespaces={}",evidence.nvme.len(),nvme.namespaces.len()).ok();
                for ns in &nvme.namespaces {
                    writeln!(console,"AluminOS: NVMe namespace id={} sectors={} block-bytes={} read-only={}",
                        ns.id(),ns.sectors(),ns.block_bytes(),ns.read_only()).ok();
                }
                evidence.nvme.push(nvme);
            }
        }

        #[cfg(feature="test-nvidia")]
        {
            let proof=launch.nvidia_handoff().ok_or(Error::Native(HostError::Denied))?;
            let root=roots.iter().find(|r|r.segment()==0 && r.base_bus()==0).ok_or(Error::MissingDevice)?;
            let mut stage=crate::pci_device::ClaimStage::Inventory;
            #[cfg(not(feature="test-nvidia-retained"))]
            { evidence.nvidia=Some(crate::nvidia_probe::initialize(host,root,&inventory,&proof,launch,interpreter,frames,&mut stage)
                .map_err(|e|Error::Nvidia(e,stage))?); }
            #[cfg(feature="test-nvidia-retained")]
            { let display=crate::nvidia_probe::prepare(host,root,&inventory,&proof,launch,interpreter,frames,&mut stage)
                .map_err(|e|Error::Nvidia(e,stage))?;
                let ([prom_ns,firmware_ns,display_ns],rom_bytes)=display.startup_timing();
                evidence.nvidia_display=Some(display);
                let total_ns=aluminos_acpi::host::Host::now_ns(host).saturating_sub(previous);
                writeln!(console,"AluminOS: NVIDIA startup total_ns={total_ns} prom_ns={prom_ns} firmware_ns={firmware_ns} display_ns={display_ns} rom_bytes={rom_bytes}").ok();
            }
        }
        #[cfg(feature="test-nvidia")]
        stage(console,host,&mut previous,"nvidia-ready");
        if inventory.functions().is_empty() {return Err(Error::MissingDevice);}
        evidence.input_functions=inventory.functions().iter().filter(|f| {
            if f.vendor_id!=0x1af4 || f.device_id!=0x1052 {return false;}
            let mut regions=0u8;
            for capability in f.capabilities() {
                if let aluminos_pci::CapabilityKind::Virtio(v)=capability.kind {
                    if (1..=4).contains(&v.cfg_type) && v.length>0 {regions |= 1 << (v.cfg_type-1);}
                }
            }
            regions==15
        }).count();
        if probe_devices && !cfg!(feature="test-input") {
            evidence.devices=crate::device_smoke::run(host,interpreter,&roots,&inventory,frames,launch,handoff).map_err(Error::Device)?;
        }
        #[cfg(feature="test-input")]
        {
            let proof=handoff.ok_or(Error::Native(HostError::Denied))?;
            let mut devices=Vec::new(); let mut count=0;
            for (index,function) in inventory.functions().iter().enumerate() {
                if function.vendor_id!=0x1af4 || function.device_id!=0x1052 {continue;}
                if count==2 {return Err(Error::MissingDevice);}
                let root=roots.iter().find(|r|r.segment()==function.address.segment && r.base_bus()==function.address.bus).ok_or(Error::EmptyRoot)?;
                let mut stage=crate::pci_device::ClaimStage::Inventory;
                let device=crate::input_handoff::claim(host,root,&inventory,index,proof,&mut stage)
                    .map_err(|source|Error::Device(crate::device_smoke::Error::Claim{stage,source}))?;
                devices.push(crate::input_device::initialize(host,device,frames,interpreter,launch).map_err(Error::Input)?);
                count+=1;
            }
            let mut usb_caps=aluminos_input::Capabilities::default();
            let mut usb_count=0;
            for (index,function) in inventory.functions().iter().enumerate() {
                if function.class!=0x0c || function.subclass!=3 || function.programming_interface!=0x30 {continue;}
                if evidence.input_functions!=0 {return Err(Error::MissingDevice);}
                let root=roots.iter().find(|r|r.segment()==function.address.segment && r.base_bus()==function.address.bus).ok_or(Error::EmptyRoot)?;
                let mut stage=crate::pci_device::ClaimStage::Inventory;
                writeln!(console,"AluminOS: USB PCI command={:#x} bars={:x?}",function.command,function.bars).ok();
                let usb_proof=launch.usb_handoff().ok_or(Error::Native(HostError::Denied))?;
                let device=crate::pci_device::claim_xhci(host,root,&inventory,index,&usb_proof,&mut stage)
                    .map_err(|source|Error::Device(crate::device_smoke::Error::Claim{stage,source}))?;
                let backend=crate::virtio_device::prepare(host,device,frames,interpreter,launch).map_err(Error::Input)?;
                let usb=crate::usb_device::initialize(host,backend).map_err(Error::Usb)?;
                use aluminos_input::InputSource;
                let caps=usb.capabilities();
                usb_caps=usb_caps.union(caps);usb_count+=1;
                writeln!(console,"AluminOS: USB ready controller=xhci keyboard={} relative={} absolute={}",caps.keyboard,caps.relative_pointer,caps.absolute_pointer).ok();
                devices.push(crate::input_device::NativeInput::Usb(Box::new(usb)));
                count+=1;
            }
            if devices.is_empty() || (usb_count!=0 && !usb_caps.desktop_ready()) {return Err(Error::MissingDevice);}
            evidence.inputs=Some(devices);
            evidence.devices=count;
        }
        #[cfg(feature="test-input")]
        stage(console,host,&mut previous,"input-ready");
        #[cfg(feature="test-network")]
        {
            let proof=launch.network_handoff();
            for (index,function) in inventory.functions().iter().enumerate() {
                if function.vendor_id!=0x1af4 || function.device_id!=0x1041 {continue;}
                if evidence.network.is_some() {return Err(Error::MissingDevice);}
                let root=roots.iter().find(|r|r.segment()==function.address.segment && r.base_bus()==function.address.bus).ok_or(Error::EmptyRoot)?;
                let mut stage=crate::pci_device::ClaimStage::Inventory;
                let device=crate::input_handoff::claim_network(host,root,&inventory,index,&proof,&mut stage)
                    .map_err(|source|Error::Device(crate::device_smoke::Error::Claim{stage,source}))?;
                evidence.network=Some(crate::net_device::initialize(host,device,frames,interpreter,launch).map_err(Error::Input)?);
            }
            if evidence.network.is_none() {return Err(Error::MissingDevice);}
        }
        #[cfg(feature="test-network")]
        stage(console,host,&mut previous,"network-ready");
        #[cfg(all(feature="test-gpu",not(feature="test-browser-nvidia")))]
        {
            let proof = launch.gpu_handoff().ok_or(Error::Native(HostError::Denied))?;
            for (index, function) in inventory.functions().iter().enumerate() {
                if function.vendor_id != 0x1af4 || function.device_id != 0x1050 { continue; }
                if evidence.gpu.is_some() { return Err(Error::MissingDevice); }
                let root = roots.iter().find(|r| r.segment() == function.address.segment
                    && r.base_bus() == function.address.bus).ok_or(Error::EmptyRoot)?;
                let mut stage = crate::pci_device::ClaimStage::Inventory;
                let device = crate::pci_device::claim_handoff(host, root, &inventory, index,
                    crate::input_handoff::FirmwareHandoff::Gpu(&proof), &mut stage)
                    .map_err(|source| Error::Device(crate::device_smoke::Error::Claim { stage, source }))?;
                let backend = crate::virtio_device::prepare(host, device, frames, interpreter, launch).map_err(Error::Input)?;
                let mut driver = aluminos_virtio::gpu::Driver::initialize(backend, 100_000).map_err(Error::Input)?;
                driver.display_info(10_000_000).map_err(Error::Input)?;
                let device = aluminos_virtio::gpu::ScanoutDevice::new(driver, 0).map_err(Error::Input)?;
                evidence.gpu = Some(aluminos_virtio::gpu::RetainedDisplay::new(device, 1024, 768, 10_000_000)
                    .map_err(|_| Error::Resources)?);
            }
            if evidence.gpu.is_none() { return Err(Error::MissingDevice); }
        }
        #[cfg(feature="test-block")]
        {
            let proof=launch.block_handoff().ok_or(Error::Resources)?;
            for (index,function) in inventory.functions().iter().enumerate() {
                // The firmware boot1001 device is inventory-only, never claimed.
                if function.vendor_id!=0x1af4 || function.device_id!=0x1042 {continue;}
                if evidence.block.is_some(){return Err(Error::MissingDevice);}
                let root=roots.iter().find(|r|r.segment()==function.address.segment && r.base_bus()==function.address.bus).ok_or(Error::EmptyRoot)?;
                let mut stage=crate::pci_device::ClaimStage::Inventory;
                let device=crate::pci_device::claim_handoff(host,root,&inventory,index,
                    crate::input_handoff::FirmwareHandoff::Block(&proof),&mut stage)
                    .map_err(|source|Error::Device(crate::device_smoke::Error::Claim{stage,source}))?;
                let backend=crate::virtio_device::prepare(host,device,frames,interpreter,launch).map_err(Error::Input)?;
                #[cfg(feature="native-ext4")]
                {evidence.block_source=Some(backend.service_source().map_err(Error::Input)?);}
                evidence.block=Some(aluminos_virtio::block::Driver::initialize(backend,100_000).map_err(Error::Input)?);
            }
            if evidence.block.is_none(){return Err(Error::MissingDevice);}
        }
        #[cfg(feature="test-block")]
        stage(console,host,&mut previous,"block-ready");
        #[cfg(feature="test-audio")]
        {
            for (index,function) in inventory.functions().iter().enumerate() {
                if function.vendor_id!=0x1af4 || function.device_id!=0x1059 {continue;}
                if evidence.audio.is_some(){return Err(Error::MissingDevice);}
                let root=roots.iter().find(|r|r.segment()==function.address.segment && r.base_bus()==function.address.bus).ok_or(Error::EmptyRoot)?;
                let proof=launch.sound_handoff().ok_or(Error::Resources)?;
                let mut stage=crate::pci_device::ClaimStage::Inventory;
                let device=crate::pci_device::claim_handoff(host,root,&inventory,index,
                    crate::input_handoff::FirmwareHandoff::Sound(&proof),&mut stage)
                    .map_err(|source|Error::Device(crate::device_smoke::Error::Claim{stage,source}))?;
                let backend=crate::virtio_device::prepare(host,device,frames,interpreter,launch).map_err(Error::Input)?;
                evidence.audio=Some(aluminos_virtio::sound::Driver::initialize(backend,100_000_000).map_err(Error::Input)?);
            }
            if evidence.audio.is_none(){return Err(Error::MissingDevice);}
        }
        drop(inventory);
        host.dispatch().map_err(Error::Native)?;
        Ok((host,evidence))
    }
}
