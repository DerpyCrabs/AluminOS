//! Permanent native firmware service installation and first real PCI-root use.
use alloc::{boxed::Box, vec::Vec};
use aluminos_acpi::{Acpi, AddressSpace, SharedFirmware, host::{Host, HostError, PciAddress, Width}, pci::ResourceKind};
use aluminos_memory::{VirtAddr,VirtRange};
use crate::{acpi_host::{BootstrapHost,Config,Span}, acpi_resources::{fixed_resources,Space},
    arch::{memory::Active,runtime::Runtime}, boot_memory::Image,heap::BootstrapHeap};
#[derive(Debug)]
pub enum Error { Resources, Host(crate::acpi_host::InitError), Native(HostError), Firmware(aluminos_acpi::Error), Start(aluminos_acpi::Error, Option<crate::acpi_host::AllocationFailure>), Roots(aluminos_acpi::Error, Option<crate::acpi_host::AllocationFailure>), EmptyRoot, MissingDevice, Inventory(crate::pci_guest::Error) }
pub struct Evidence {pub roots:usize,pub memory_windows:usize,pub bus_windows:usize,pub pci_reads:usize,pub inventory:aluminos_pci::Summary}
fn span(start:u64,bytes:u64)->Result<Span,Error> {Span::new(start,bytes).map_err(Error::Native)}
/// # Safety
/// Permanent unique owners, authentic complete boot entries and firmware/image
/// reservations. Sole CPU, no callbacks/concurrent users. Runtime smoke finished
/// with IRQs masked; no live display borrow. All existing device claims are the
/// runtime controller/PIC, serial and optional boot framebuffer. Reserve the
/// unused [0x60000000,0x70000000) VA interval permanently for this Host. Stop and
/// retain all resources on error; never retry installation or reclaim backing.
pub unsafe fn start(
    heap:&'static BootstrapHeap,active:&'static mut Active,runtime:&'static mut Runtime,
    acpi:&mut Acpi,shared:Option<SharedFirmware>,image:Image,
    entries:&'static [&'static limine::memmap::Entry],
    display:Option<aluminos_display::ValidatedBootDisplay>,
)->Result<(&'static BootstrapHost,Evidence),Error> {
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
        let mut interpreter=acpi.start_interpreter().map_err(|error| Error::Start(error, host.allocation_failure()))?;
        let roots=interpreter.pci_roots().map_err(|error| Error::Roots(error, host.allocation_failure()))?;
        let mut evidence=Evidence {roots:0,memory_windows:0,bus_windows:0,pci_reads:0,inventory:aluminos_pci::Summary::default()};
        for root in roots.iter() {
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
        if inventory.functions().is_empty() {return Err(Error::MissingDevice);}
        drop(inventory);
        host.dispatch().map_err(Error::Native)?;
        Ok((host,evidence))
    }
}
