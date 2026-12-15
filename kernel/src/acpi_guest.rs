//! Permanent native firmware service installation and first real PCI-root use.
use alloc::{boxed::Box, vec::Vec};
use core::fmt::Write;
use aluminos_acpi::{Acpi, AddressSpace, SharedFirmware, host::{Host, HostError, PciAddress, Width}, pci::ResourceKind};
use aluminos_memory::{VirtAddr,VirtRange};
use crate::{acpi_host::{BootstrapHost,Config,Span}, acpi_resources::{fixed_resources,Space},
    arch::{memory::Active,runtime::Runtime}, boot_memory::Image,heap::BootstrapHeap};
#[allow(dead_code, reason = "The derived Debug implementation reports the full native failure payload")]
#[derive(Debug)]
pub enum Error { Hda(aluminos_hda::controller::Fault), WifiFirmware(aluminos_iwlwifi::firmware::Error), Root(&'static str), Resources, Host(crate::acpi_host::InitError), Native(HostError), Firmware(aluminos_acpi::Error), Start(aluminos_acpi::Error, Option<crate::acpi_host::AllocationFailure>), Roots(aluminos_acpi::Error, Option<crate::acpi_host::AllocationFailure>), EmptyRoot, MissingDevice, Inventory(crate::pci_guest::Error), Device(crate::device_smoke::Error), Input(aluminos_virtio::Error), Block(aluminos_virtio::Error), Usb(aluminos_usb::Error), Nvme(aluminos_nvme::Error), Nvidia(crate::nvidia_probe::Error, crate::pci_device::ClaimStage) }
static POWER: crate::local_lock::LocalLock<Option<aluminos_native_services::PowerReading>> =
    crate::local_lock::LocalLock::new(None);
static SAMPLING_POWER: spin::Mutex<()> = spin::Mutex::new(());
static POWER_REFRESH_REQUESTED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

pub(crate) fn request_power_refresh() {
    POWER_REFRESH_REQUESTED.store(true, core::sync::atomic::Ordering::Release);
}

pub(crate) fn has_power_refresh_request() -> bool {
    POWER_REFRESH_REQUESTED.load(core::sync::atomic::Ordering::Acquire)
}

fn publish_power(host: &BootstrapHost, power: aluminos_acpi::pci::PowerReading) {
    let observed_ns = host.now_ns();
    POWER.with(|cached| *cached = Some(aluminos_native_services::PowerReading {
        observed_ns,
        ac_online: power.ac_online,
        battery_flags: power.battery_flags,
        battery_percent: power.battery_percent,
        battery_millivolts: power.battery_millivolts,
        hottest_zone_decikelvin: power.hottest_zone_decikelvin,
        fixed_button_latched: power.fixed_button_latched,
        battery_power_unit: power.battery_power_unit,
        battery_present_rate: power.battery_present_rate,
        battery_remaining_capacity: power.battery_remaining_capacity,
        battery_full_capacity: power.battery_full_capacity,
        battery_design_capacity: power.battery_design_capacity,
        battery_design_millivolts: power.battery_design_millivolts,
        battery_cycle_count: power.battery_cycle_count,
        battery_rate_mw: power.battery_rate_mw(),
        battery_remaining_mwh: power.battery_remaining_mwh(),
        battery_full_mwh: power.battery_full_mwh(),
        battery_design_mwh: power.battery_design_mwh(),
        ec_attached: power.ec_attached,
        ec_reads: power.ec_reads,
        ec_errors: power.ec_errors,
    }));
}

pub(crate) fn cached_power() -> Option<aluminos_native_services::PowerReading> { POWER.with(|value| *value) }

pub(crate) fn sync_platform_profile() {
    if crate::arch::runtime::current_cpu_index() != Some(0)
        || crate::arch::runtime::host_mask_depth() != 0
        || !crate::arch::interrupt::is_foreground_context()
    {
        crate::system_power::mark_platform_profile_dirty();
        return;
    }
    let Some(_sampling) = SAMPLING_POWER.try_lock() else {
        crate::system_power::mark_platform_profile_dirty();
        return;
    };
    let profile = crate::system_power::power_profile();
    let _ = aluminos_acpi::pci::set_platform_profile(profile);
}

pub(crate) fn power_reading(host: &BootstrapHost) -> Option<aluminos_native_services::PowerReading> {
    let cached = POWER.with(|value| *value)?;
    // ThinkPad ACPI EC reads (_BST/_TMP/_PSR) take tens of synchronous I/O port
    // cycles on CPU 0; cap refreshes to 5 s (matching Linux acpi_battery cache)
    // so telemetry or battery UI polling cannot pull P-core CPU 0 out of PC10.
    let min_interval_ns = 5_000_000_000;
    if crate::arch::runtime::current_cpu_index() != Some(0)
        || crate::arch::runtime::host_mask_depth() != 0
        || !crate::arch::interrupt::is_foreground_context()
        || host.now_ns().saturating_sub(cached.observed_ns) < min_interval_ns {
        return Some(cached);
    }
    // A concurrent request can read the previous sample while AML sleeps.
    let Some(_sampling) = SAMPLING_POWER.try_lock() else { return Some(cached) };
    POWER_REFRESH_REQUESTED.store(false, core::sync::atomic::Ordering::Release);
    // SAFETY: the boot sample proves namespace initialization. Only the host's
    // foreground CPU enters AML, and the sampling guard serializes refreshes.
    publish_power(host, unsafe { aluminos_acpi::pci::sample_power() });
    POWER.with(|value| *value)
}
pub struct WifiBoot {
    rescan: Option<(usize,u64,Vec<aluminos_iwlwifi::station::Bss>)>,
    pending_scan: Option<(usize,u64,u8)>,
    pub(crate) tx_sequence: u16,
    pub(crate) data_tx_sequence: u16,
    pub(crate) management_pending: bool,
    pub(crate) management_status: Option<u8>,
    pub(crate) legacy_tlc_v4: bool,
    pub(crate) peer_queue_supported: bool,
    pub(crate) rx_baid_supported: bool,
    pub(crate) explicit_mfp: bool,
    pub(crate) management_queue: Option<(u16, u16)>,
    pub(crate) data_queue: Option<(u16, u16)>,
    pub(crate) data_tail: u16,
    pub(crate) data_inflight: usize,
    pub(crate) data_retired_pending: usize,
    pub(crate) tx_epoch: u64,
    pub(crate) tx_tag: u64,
    pub(crate) rx_released: usize,
    pub(crate) rx_free_write: usize,
    pub(crate) rx1_released: usize,
    pub(crate) rx1_free_write: usize,
    pub(crate) command_write: Option<u16>,
    pub profile: Option<aluminos_network::wifi::PersonalProfile>,
    pub association: Option<crate::iwlwifi_device::Association>,
    pub(crate) error_tables: Vec<(u8, u32)>,
    pub(crate) phy_band: Option<u8>,
    pub dual_band_concurrent: bool,
    pub station_address: [u8; 6],
    pub networks: Vec<aluminos_iwlwifi::station::Bss>,
    pub radio: Option<aluminos_iwlwifi::nvm::Radio>,
    pub backend: crate::virtio_device::Backend,
    pub memory: crate::dma::DeviceBuffer<'static,'static,'static,'static>,
    pub context: aluminos_iwlwifi::context::BootContext,
    pub(crate) irq_route: Option<crate::arch::irq_boot::ServiceRoute>,
}

impl WifiBoot {
    pub(crate) fn poll_rescan(&mut self, host: &BootstrapHost) -> Result<bool, aluminos_virtio::Error> {
        if self.rescan.is_none() && crate::shell_native::take_wifi_scan() {
            if self.association.is_some() { return Ok(false); }
            let scan = self.radio.as_ref().ok_or(aluminos_virtio::Error::Backend)?.passive_scan();
            let slot = self.command(host, 1, 0xd, &scan)?;
            self.rescan = Some((aluminos_iwlwifi::context::next_rx_slot(slot),host.now_ns(),core::mem::take(&mut self.networks)));
        }
        let Some((index, started, previous)) = self.rescan.take() else { return Ok(false); };
        match self.poll_survey(index, None) {
            Ok((_, _, true)) => { crate::shell_native::publish_wifi_scan(&self.networks); Ok(false) }
            Ok((next, _, false)) if host.now_ns().saturating_sub(started) < 8_000_000_000 => {
                self.rescan = Some((next, started, previous)); Ok(true)
            }
            result => {
                self.networks = previous;
                Err(result.err().unwrap_or(aluminos_virtio::Error::Backend))
            }
        }
    }
    pub(crate) fn scanning(&self) -> bool { self.rescan.is_some() }

    fn finish_boot_scan(&mut self, host:&BootstrapHost, console:&mut crate::board::Console, _launch:&crate::boot_launch::Verified) {
        let Some((index, started, channels))=self.pending_scan.take() else {return;};
        let survey=self.survey(host,index,started,console);
        writeln!(console,"AluminOS: AX211 survey={survey:?} channels={channels} head={:?}",self.rx_head()).ok();
        if survey.is_ok() {
            crate::shell_native::publish_wifi_scan(&self.networks);
            if let Some(profile)=_launch.wifi_profile.lock().take() {crate::shell_native::autoconnect(profile);}
        }
    }
}

pub struct Evidence {pub hda:Option<crate::hda_device::Device>,pub wifi:Option<WifiBoot>,pub discovered_root:Option<crate::ext4_mount::MountedRoot>,pub intel:Option<crate::intel_memory::Retained>,pub nvme:Vec<crate::nvme_device::NativeNvme>,pub block_source:Option<crate::arch::irq_boot::ServiceSource>,pub nvidia_display:Option<crate::nvidia_probe::RetainedDisplay>,pub nvidia:Option<crate::nvidia_probe::Evidence>,pub block:Option<aluminos_virtio::block::Driver<crate::virtio_device::Backend>>,pub fixture:Option<aluminos_virtio::block::Driver<crate::virtio_device::Backend>>,pub audio:Option<crate::native_virtio_audio::Device>,pub gpu:Option<aluminos_virtio::gpu::RetainedDisplay<crate::virtio_device::Backend>>,pub network:Option<crate::net_device::NativeNet>,pub roots:usize,pub memory_windows:usize,pub bus_windows:usize,pub pci_reads:usize,pub inventory:aluminos_pci::Summary,pub input_functions:usize,pub dma_nodes:u32,pub dma_definitions:u32,pub dma_coherent:usize,pub devices:usize, pub inputs:Option<alloc::vec::Vec<crate::input_device::NativeInput>>}
impl Evidence {
    pub(crate) fn take_display(&mut self,host:&'static BootstrapHost)->alloc::boxed::Box<dyn aluminos_display::Display> {
        if let Some(virtio)=self.gpu.take() {alloc::boxed::Box::new(virtio)}
        else {alloc::boxed::Box::new(crate::acpi_host::HostDisplay::new(host).expect("firmware framebuffer"))}
    }
}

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
    frames:&'static crate::frame_owner::Frames,
    acpi:&mut Acpi,shared:Option<SharedFirmware>,image:Image,
    entries:&'static [&'static limine::memmap::Entry],
    display:Option<aluminos_display::ValidatedBootDisplay>,
)->Result<&'static BootstrapHost,Error> {
    let mut mmio=Vec::new(); let mut ports: Vec<Span> = Vec::new();
    for request in fixed_resources(acpi.fadt()).map_err(|_|Error::Resources)?.into_iter().flatten()
        .chain(crate::board::network::rtc_resource(acpi.fadt()))
        .chain(crate::board::network::ps2_resources().into_iter().flatten())
        .chain(crate::board::network::ec_resources().into_iter().flatten()) {
        let value=span(request.start,request.bytes)?;
        match request.space {
            Space::Port=>if !ports.iter().any(|existing| existing.overlaps(value)) { ports.push(value); },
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
    let boot_framebuffer = if let Some(display) = display {
        let p = display.page_mapping().physical_range();
        Some(span(p.start().get(), p.end().get() - p.start().get())?)
    } else {
        None
    };
    let config=Config {entries,image,
        aperture:VirtRange::new(VirtAddr::new(0x60000000),0x10000000).map_err(|_|Error::Resources)?,
        mmio:Box::leak(mmio.into_boxed_slice()),ports:Box::leak(ports.into_boxed_slice()),
        excluded_devices:Box::leak(excluded_devices.into_boxed_slice()),boot_framebuffer,
        excluded_ports:Box::leak(excluded_ports.into_boxed_slice()),shared_firmware:shared};
    // SAFETY: the caller transfers these permanent same-CPU owners. Config is
    // derived exclusively from validated ACPI and actual retained device claims;
    // Host checks complete RAM/cache/exclusion and actual FACS mapping coverage.
    // No borrowed service state or lock survives the interpreter callback boundary.
    unsafe {
        let host=Box::leak(Box::new(BootstrapHost::new(heap,active,runtime,frames,acpi,config).map_err(Error::Host)?));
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
    let host=unsafe {install_host(heap,active,runtime,frames,acpi,shared,image,entries,display)?};
    crate::board::network::capture_rtc(host, acpi.fadt());
    stage(console,host,&mut previous,"host-installed");
    unsafe {
        let reset=crate::arch::FirmwareReset::discover(acpi.fadt());
        crate::system_power::configure(acpi.fadt());
        crate::remote_control::configure(launch);
        let mut interpreter=acpi.start_interpreter().map_err(|error| Error::Start(error, host.allocation_failure()))?;
        stage(console,host,&mut previous,"interpreter-ready");
        let roots=interpreter.pci_roots().map_err(|error| Error::Roots(error, host.allocation_failure()))?;
        stage(console,host,&mut previous,"roots-ready");
        // The interpreter is a permanent system service; Domain borrows must
        // retain actual firmware storage, never lifetime-cast a stack view.
        let irq=host.disable_interrupts();
        let interpreter:&'static aluminos_acpi::pci::Interpreter<'static>=Box::leak(Box::new(interpreter));
        host.restore_interrupts(irq);
        // Power AML may sleep; defer a masked bootstrap sample to the first
        // sleepable foreground refresh.
        let power = if crate::arch::runtime::host_mask_depth() == 0
            && crate::arch::interrupt::is_foreground_context() {
            aluminos_acpi::pci::sample_power()
        } else { Default::default() };
        publish_power(host, power);
        let mut evidence=Evidence {hda:None,wifi:None,discovered_root:None,intel:None,nvme:Vec::new(),block_source:None,nvidia_display:None,nvidia:None,block:None,fixture:None,audio:None,gpu:None,network:None,roots:0,memory_windows:0,bus_windows:0,pci_reads:0,inventory:aluminos_pci::Summary::default(),input_functions:0,dma_nodes:0,dma_definitions:0,dma_coherent:0,devices:0, inputs:None};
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
        // Read the firmware-owned ASLS while the device still has its boot
        // configuration. The later exclusive driver claim performs PCIe FLR.
        let intel_connectors = if let Some(f) = crate::intel_gpu::discover(inventory.functions()) {
            let a = f.address;
            let config = host.pci_open(PciAddress::new(a.segment, a.bus, a.device(), a.function())
                .map_err(Error::Native)?).map_err(Error::Native)?;
            let result = host.pci_read(&config, 0xfc, Width::U32);
            host.pci_close(config);
            let address = result.map_err(Error::Native)?;
            writeln!(console, "AluminOS: Intel firmware ASLS={address:#x}").ok();
            if address == 0 {
                launch.intel_wiring.as_ref().map(|wiring| Ok(wiring.iter().flatten().copied().collect()))
            } else {
                let wiring = crate::intel_memory::firmware_connectors(host, address);
                writeln!(console, "AluminOS: Intel firmware connector wiring={wiring:?}").ok();
                match wiring {
                    Ok(connectors) => Some(Ok(connectors)),
                    Err(err) => launch.intel_wiring.as_ref()
                        .map(|w| Ok(w.iter().flatten().copied().collect()))
                        .or(Some(Err(err))),
                }
            }
        } else { None };
        if let Some(seconds) = launch.watchdog_seconds {
            crate::board::start_trial_watchdog(host, interpreter.acpi().fadt(), inventory.functions(), seconds, console)?;
        }
        crate::remote_control::inventory(inventory.functions());
        for (index, function) in inventory.functions().iter().enumerate() {
            if let Some(wifi_kind) = aluminos_iwlwifi::device_kind(function.class, function.subclass, function.vendor_id, function.device_id, function.subsystem) {
                let Some(root) = roots.iter().find(|r| r.segment() == function.address.segment
                    && r.base_bus() == function.address.bus) else { continue };
                let mut stage = crate::pci_device::ClaimStage::Inventory;
                let device = match crate::pci_device::claim_diagnosed(host, root, &inventory, index, &mut stage) {
                    Ok(device) => device,
                    Err(error) => {
                        writeln!(console, "AluminOS: AX211 PCI claim stage={stage:?} error={error:?}").ok();
                        continue;
                    }
                };
                device.enable_memory().map_err(Error::Native)?;
                let mut csr = device.bar_window(0, 0, 0x4000).map_err(Error::Native)?;
                let revision = csr.read32(0x028).map_err(Error::Native)?;
                let radio = csr.read32(0x09c).map_err(Error::Native)?;
                writeln!(console, "AluminOS: AX211 CSR kind={wifi_kind:?} revision={revision:#010x} radio={radio:#010x}").ok();
                let bytes: &[u8] = match wifi_kind {
                    aluminos_iwlwifi::DeviceKind::Ax211Bz => include_bytes!(concat!(env!("OUT_DIR"), "/iwlwifi-bz-b0-gf-a0-100.ucode")),
                    aluminos_iwlwifi::DeviceKind::Be211Sc => include_bytes!(concat!(env!("OUT_DIR"), "/iwlwifi-sc-a0-wh-b0-101.ucode")),
                };
                let firmware = aluminos_iwlwifi::firmware::Firmware::parse(bytes).map_err(Error::WifiFirmware)?;
                drop(csr);
                let mut backend = match crate::virtio_device::prepare(host, device, frames, interpreter, launch) {
                    Ok(backend) => backend,
                    Err(err) => {
                        writeln!(console, "AluminOS: AX211 DMA admission failed {err:?}").ok();
                        continue;
                    }
                };
                let mut memory = backend.allocate_dma(aluminos_iwlwifi::context::DMA_BYTES).map_err(Error::Input)?;
                let base = memory.address().get();
                // PCI claim reset the function and disabled bus mastering. No
                // context or ring address has been published to this device.
                let context = aluminos_iwlwifi::context::prepare(&firmware, revision as u16, base,
                    memory.quiescent_bytes_mut()).map_err(Error::WifiFirmware)?;
                memory.before_doorbell();
                writeln!(console, "AluminOS: AX211 DMA context={:#x} loader={:#x} bytes={} ver phy={:?} link={:?} sta={:?} tlc={:?} scd={:?} baid={:?}",
                    context.context_address, context.loader.address, context.loader.length,
                    firmware.command_version(1, 8),
                    firmware.command_version(3, 9),
                    firmware.command_version(3, 10),
                    firmware.command_version(5, 15),
                    firmware.command_version(5, 0x17),
                    firmware.command_version(5, 0x16)).ok();
                let station_address = WifiBoot::read_station_address(&mut backend).map_err(Error::Input)?;
                let mut wifi = WifiBoot { rescan: None, pending_scan: None, profile: None, legacy_tlc_v4: firmware.command_version(5, 15) == Some(4), peer_queue_supported: firmware.command_version(5, 0x17) == Some(3) && firmware.command_version(3, 10).is_some_and(|v| v >= 2), rx_baid_supported: firmware.command_version(5, 0x16).is_some(), explicit_mfp: firmware.has_capability(114), association: None, error_tables: firmware.error_tables().collect(), phy_band: None, dual_band_concurrent: false, tx_sequence: 0, data_tx_sequence: 0, management_pending: false, management_status: None, management_queue: None, data_queue: None, data_tail: 0, data_inflight: 0, data_retired_pending: 0, tx_epoch: 0, tx_tag: 0, rx_released: 0, rx_free_write: aluminos_iwlwifi::context::RX0_BUFFERS, rx1_released: 0, rx1_free_write: aluminos_iwlwifi::context::RX1_BUFFERS, command_write: Some(0), station_address, backend, memory, context, radio: None, networks: Vec::new(), irq_route: None };
                let started = wifi.start_rom(host);
                let received = started.and_then(|_| wifi.receive_boot(host));
                let status = wifi.boot_status();
                writeln!(console, "AluminOS: AX211 ROM receive={received:?} gp/iml/irq/msix-hw/msix-fh/scratch/stage={status:x?}").ok();
                if let Ok(head) = received {
                    for index in 0..usize::from(head).min(256) {
                        let packet = wifi.boot_packet(index);
                        writeln!(console, "AluminOS: AX211 boot packet index={index} len/header/payload={packet:x?}").ok();
                    }
                }
                if let Ok(head) = received {
                    let calibration = wifi.calibrate(host, &firmware, head);
                    writeln!(console, "AluminOS: AX211 PNVM completion={calibration:x?}").ok();
                    if calibration.is_ok() {
                        let config = wifi.command(host, 2, 3, &2u32.to_le_bytes());
                        let nvm = config.and_then(|_| wifi.command(host, 12, 0, &[0;4]));
                        if let Ok(nvm_slot) = nvm {
                            let init_done = wifi.wait_init_complete(host, aluminos_iwlwifi::context::next_rx_slot(nvm_slot));
                            writeln!(console, "AluminOS: AX211 INIT_COMPLETE={init_done}").ok();
                            match wifi.read_radio(host) {
                                Ok(radio) => {
                                    writeln!(console, "AluminOS: AX211 NVM version={:#x} channel profiles={} tx={:#x} rx={:#x}", radio.version, radio.count, radio.tx_chains, radio.rx_chains).ok();
                                    let scan = radio.passive_scan();
                                    let mut scan_config = [0; 12];
                                    scan_config[4..8].copy_from_slice(&radio.tx_chains.to_le_bytes());
                                    scan_config[8..].copy_from_slice(&radio.rx_chains.to_le_bytes());
                                    // Match iwlmvm boot init sequence for BZ-100 ([005]..[019]).
                                    let _ = wifi.command(host, 1, 0xf6, &[0x2b, 0, 0, 0, 1, 0, 1, 0]); // LDBG_CONFIG_CMD
                                    let _ = wifi.command(host, 2, 0, &[]); // SHARED_MEM_CFG_CMD
                                    let antenna = wifi.command(host, 1, 0x98, &radio.tx_chains.to_le_bytes());
                                    let _ = wifi.command(host, 1, 0x9b, &[1, 0, 0, 0, 0x15, 0, 0, 0]); // BT_CONFIG
                                    let _ = wifi.command(host, 2, 1, &[0x0a, 0, 0, 0, 0xe0, 0x2e, 0, 0]); // SOC_CONFIGURATION_CMD
                                    let mut lari = [0u8; 48];
                                    lari[0] = 1;
                                    if firmware.command_version(12, 8).is_some() {
                                        let _ = wifi.command(host, 12, 8, &lari); // LARI_CONFIG_CHANGE (48B)
                                    }
                                    // Match Linux num_rxqs == 1: all 1536 4 KiB RX buffers live on Q0 (no RFH Q1 / RSS split).
                                    let _ = wifi.command(host, 4, 4, &[0u8; 20]); // TEMP_REPORTING_THRESHOLDS_CMD
                                    let pwr_cmd = if crate::system_power::power_profile() == crate::system_power::PROFILE_PERFORMANCE {
                                        [0u8; 4]
                                    } else {
                                        aluminos_iwlwifi::station::device_power_cmd()
                                    };
                                    let _ = wifi.command(host, 1, 0x77, &pwr_cmd); // POWER_TABLE_CMD
                                    let ltr_res = wifi.command(host, 1, 0xee, &aluminos_iwlwifi::station::ltr_config_cmd()); // LTR_CONFIG
                                    writeln!(console, "AluminOS: AX211 LTR_CONFIG={ltr_res:?}").ok();
                                    let _ = wifi.command(host, 1, 0xc8, &aluminos_iwlwifi::station::mcc_update_cmd(*b"ZZ", 16));
                                    let _ = wifi.command(host, 1, 0xc8, &aluminos_iwlwifi::station::mcc_update_cmd(*b"RU", 5));
                                    let configured = antenna
                                        .and_then(|_| if matches!(firmware.command_version(1, 8), Some(4..=6))
                                            && firmware.command_version(5, 8).is_some_and(|v| v >= 3)
                                        {
                                            Ok(())
                                        } else {
                                            Err(aluminos_virtio::Error::Backend)
                                        })
                                        .and_then(|_| wifi.command(host, 1, 0xc, &scan_config));
                                    let mut tas = [0u8; 44];
                                    tas[0..6].copy_from_slice(&[0x02, 0x00, b'S', b'U', b'A', b'C']);
                                    tas[36..38].copy_from_slice(&[0x01, 0x01]);
                                    if configured.is_ok() {
                                        let _ = wifi.command(host, 12, 4, &[0u8; 340]); // SAR_OFFSET_MAPPING_TABLE_CMD
                                        let _ = wifi.command(host, 12, 3, &tas); // TAS_CONFIG
                                        let _ = wifi.command(host, 1, 0x48, &1u32.to_le_bytes()); // LEDS_CMD
                                        let _ = wifi.command(host, 1, 0x9f, &aluminos_iwlwifi::station::reduce_tx_power_cmd());
                                    }
                                    let mac = aluminos_iwlwifi::station::add_station_mac(wifi.station_address);
                                    let station = configured.and_then(|_| wifi.command(host, 3, 8, &mac));
                                    let _ = wifi.command(host, 1, 0xa9, &aluminos_iwlwifi::station::mac_power_cmd());
                                    let _ = wifi.command(host, 1, 0xd2, &aluminos_iwlwifi::station::beacon_filter_cmd(false));
                                    writeln!(console, "AluminOS: AX211 station={:02x?} MAC_CONFIG={station:?}", wifi.station_address).ok();
                                    let link = aluminos_iwlwifi::station::add_station_link(wifi.station_address);
                                    let linked = station.and_then(|_| wifi.command(host, 3, 9, &link));
                                    writeln!(console, "AluminOS: AX211 LINK_CONFIG={linked:?}").ok();
                                    match linked.and_then(|_| wifi.command(host, 1, 0xd, &scan)) {
                                        Ok(index) => wifi.pending_scan = Some((aluminos_iwlwifi::context::next_rx_slot(index), host.now_ns(), scan[45])),
                                        Err(error) => { writeln!(console,"AluminOS: AX211 scan command failed {error:?}").ok(); }
                                    }
                                    wifi.radio = Some(radio);
                                }
                                Err(err) => { writeln!(console, "AluminOS: AX211 NVM read failed {err:?}").ok(); }
                            }
                        }
                    }
                }
                if received.is_err() {
                    for (kind, address) in firmware.error_tables() {
                        let words = wifi.firmware_error(address);
                        writeln!(console, "AluminOS: AX211 error-table type={kind} addr={address:#x} valid/id={words:x?}").ok();
                    }
                }
                evidence.wifi = Some(wifi);
            }
        }
        evidence.inventory=inventory.summary();
        stage(console,host,&mut previous,"pci-inventory-ready");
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
        if probe_devices && !true {
            evidence.devices=crate::device_smoke::run(host,interpreter,&roots,&inventory,frames,launch,handoff).map_err(Error::Device)?;
        }
        {
            let proof=handoff.ok_or(Error::Native(HostError::Denied))?;
            let mut devices=Vec::new(); let mut count=0;
            let mut has_virtio_input = false;
            for (index,function) in inventory.functions().iter().enumerate() {
                if function.vendor_id!=0x1af4 || function.device_id!=0x1052 {continue;}
                let root=roots.iter().find(|r|r.segment()==function.address.segment && r.base_bus()==function.address.bus).ok_or(Error::EmptyRoot)?;
                let mut stage=crate::pci_device::ClaimStage::Inventory;
                let device=crate::input_handoff::claim(host,root,&inventory,index,proof,&mut stage)
                    .map_err(|source|Error::Device(crate::device_smoke::Error::Claim{stage,source}))?;
                devices.push(crate::input_device::initialize(host,device,frames,interpreter,launch).map_err(Error::Input)?);
                has_virtio_input = true;
                count+=1;
            }
            use aluminos_input::InputSource;
            let xhci_count = inventory.functions().iter()
                .filter(|f| f.class == 0x0c && f.subclass == 3 && f.programming_interface == 0x30)
                .count();
            for (index,function) in inventory.functions().iter().enumerate() {
                if function.class!=0x0c || function.subclass!=3 || function.programming_interface!=0x30 {continue;}
                let root=roots.iter().find(|r|r.segment()==function.address.segment && r.base_bus()==function.address.bus).ok_or(Error::EmptyRoot)?;
                let mut stage=crate::pci_device::ClaimStage::Inventory;
                if let Some(table) = interpreter.dma_tables().map_err(Error::Firmware)?.dmar {
                    let address = function.address;
                    let unit = aluminos_acpi::dma::dmar_root_endpoint(table, address.segment, address.bus,
                        address.device(), address.function()).map_err(|_|Error::Native(HostError::Unsupported))?;
                    let (version, cap, ecap, status) = host.remapper_capabilities(unit).map_err(Error::Native)?;
                    writeln!(console,"AluminOS: VT-d version={version:#x} cap={cap:#x} ecap={ecap:#x} status={status:#x}").ok();
                    writeln!(console,"AluminOS: USB VT-d register-base={:#x} bytes={} host-address-bits={}",
                        unit.register_base,unit.register_bytes,unit.host_address_bits).ok();
                }
                writeln!(console,"AluminOS: USB PCI command={:#x} bars={:x?}",function.command,function.bars).ok();
                let usb_proof=launch.usb_handoff().ok_or(Error::Native(HostError::Denied))?;
                let device = match crate::pci_device::claim_xhci(host,root,&inventory,index,&usb_proof,&mut stage) {
                    Ok(device) => device,
                    Err(source) if xhci_count > 1 => {
                        writeln!(console,"AluminOS: xHCI claim skipped at {:?} stage={stage:?} err={source:?}",function.address).ok();
                        continue;
                    }
                    Err(source) => return Err(Error::Device(crate::device_smoke::Error::Claim{stage,source})),
                };
                let backend = match crate::virtio_device::prepare(host,device,frames,interpreter,launch) {
                    Ok(backend) => backend,
                    Err(error) if xhci_count > 1 => {
                        writeln!(console,"AluminOS: xHCI DMA skipped at {:?}: {error:?}",function.address).ok();
                        continue;
                    }
                    Err(error) => return Err(Error::Input(error)),
                };
                let has_msix = function.capabilities().iter().any(|c| matches!(c.kind, aluminos_pci::CapabilityKind::Msix(_)));
                let usb=match crate::usb_device::initialize(host,backend,has_msix) {
                    Ok(usb)=>usb,
                    Err(error)=>{
                        writeln!(console,"AluminOS: xHCI initialization failed at {:?}: {error:?}",function.address).ok();
                        if xhci_count > 1 {
                            continue;
                        }
                        if let (Some(peer),Some(radio))=(launch.journal_peer,evidence.wifi.as_mut()) {
                            radio.finish_boot_scan(host,console,launch);
                            if matches!(crate::wifi_network::early_journal(host,radio,peer,launch.journal_key.as_ref()),Ok(true)) {
                                reset.ok_or(Error::Resources)?.trigger();
                            }
                        }
                        return Err(Error::Usb(error));
                    }
                };
                let mut usb_device_count = 0usize;
                for (route,vendor,product) in usb.devices() {
                    usb_device_count += 1;
                    writeln!(console,"AluminOS: USB device root-port={} route={:#x} id={vendor:04x}:{product:04x}",route.root_port(),route.string()).ok();
                }
                let caps=usb.capabilities();
                if xhci_count > 1
                    && usb_device_count == 0
                    && !caps.keyboard
                    && !caps.relative_pointer
                    && !caps.absolute_pointer
                    && (function.command & 0x6) == 0
                {
                    let d3 = usb.shutdown_and_suspend_d3hot().unwrap_or(false);
                    writeln!(console,"AluminOS: USB empty secondary xhci {:02x}:{:02x}.{} suspended d3={d3}",
                        function.address.bus, function.address.device(), function.address.function()).ok();
                    continue;
                }
                writeln!(console,"AluminOS: USB ready controller=xhci keyboard={} relative={} absolute={}",caps.keyboard,caps.relative_pointer,caps.absolute_pointer).ok();
                devices.push(crate::input_device::NativeInput::Usb(Box::new(usb)));
                count+=1;
            }
            if !has_virtio_input {
                if let Some(ps2) = crate::ps2_device::NativePs2::probe(host) {
                    let (st, before, after, ack) = ps2.probe_summary();
                    writeln!(console, "AluminOS: PS/2 ready controller=i8042 keyboard=true status={st:#04x} ctr={before:?}->{after:?} f4-ack={ack:?}").ok();
                    devices.push(crate::input_device::NativeInput::Ps2(ps2));
                    count += 1;
                }
            }
            for (index, function) in inventory.functions().iter().enumerate() {
                if !crate::lpss_i2c_device::is_supported_pci(function.vendor_id, function.device_id)
                    || (function.class, function.subclass) != (0x0c, 0x80)
                {
                    continue;
                }
                let Some(root) = roots.iter().find(|r| {
                    r.segment() == function.address.segment && r.base_bus() == function.address.bus
                }) else {
                    continue;
                };
                let mut stage = crate::pci_device::ClaimStage::Inventory;
                let device = match crate::pci_device::claim_lpss_i2c(host, root, &inventory, index, &mut stage) {
                    Ok(device) => device,
                    Err(error) => {
                        writeln!(console, "AluminOS: LPSS I2C claim skipped id={:04x}:{:04x} stage={stage:?} err={error:?}",
                            function.vendor_id, function.device_id).ok();
                        continue;
                    }
                };
                match crate::lpss_i2c_device::NativeI2cHid::probe(host, device) {
                    Ok(pad) => {
                        let d = pad.descriptor();
                        let (feat04, feat0b) = pad.feature_summary();
                        writeln!(console,
                            "AluminOS: I2C-HID ready controller=lpss-dw pci={:04x}:{:04x} id={:04x}:{:04x} max-input={} ptp={} feat04={feat04:?} feat0b={feat0b:?}",
                            function.vendor_id, function.device_id, d.vendor_id, d.product_id, d.max_input_length, pad.ptp_enabled()).ok();
                        devices.push(crate::input_device::NativeInput::I2cHid(Box::new(pad)));
                        count += 1;
                    }
                    Err((error, d3)) => {
                        writeln!(console, "AluminOS: LPSS I2C no touchpad pci={:04x}:{:04x} err={error:?} d3={d3}",
                            function.vendor_id, function.device_id).ok();
                    }
                }
            }
            evidence.inputs=Some(devices);
            evidence.devices=count;
        }
        stage(console,host,&mut previous,"input-ready");
        // The radio scans autonomously. Claim storage during that interval,
        // retaining any failure until the early journal can report it.
        let nvme_ready = (|| -> Result<(), Error> {
            if probe_devices {
                for (index,function) in inventory.functions().iter().enumerate() {
                    if function.class!=1 || function.subclass!=8 || function.programming_interface!=2 {continue;}
                    let attachment = roots.iter().find_map(|root| {
                        if root.segment() != function.address.segment { return None; }
                        if root.base_bus() == function.address.bus { return Some((root, None)); }
                        let parent = inventory.functions().iter().find(|candidate|
                            candidate.address.segment == root.segment() && candidate.address.bus == root.base_bus()
                            && candidate.bridge.is_some_and(|b| b.directly_connects(root.base_bus(), function.address.bus)))?;
                        Some((root, Some(parent)))
                    });
                    let Some((root, parent)) = attachment else { continue; };
                    let mut claim_stage=crate::pci_device::ClaimStage::Inventory;
                    let device=crate::pci_device::claim_nvme(host,root,&inventory,index,parent,&mut claim_stage)
                        .map_err(|source|Error::Device(crate::device_smoke::Error::Claim{stage:claim_stage,source}))?;
                    let backend=crate::virtio_device::prepare(host,device,frames,interpreter,launch).map_err(Error::Input)?;
                    let nvme=crate::nvme_device::initialize(host,backend,console).map_err(Error::Nvme)?;
                    writeln!(console,"AluminOS: NVMe ready controller={} namespaces={}",evidence.nvme.len(),nvme.namespaces.len()).ok();
                    for ns in &nvme.namespaces {
                        writeln!(console,"AluminOS: NVMe namespace id={} sectors={} block-bytes={} read-only={}",
                            ns.id(),ns.sectors(),ns.block_bytes(),ns.read_only()).ok();
                    }
                    evidence.nvme.push(nvme);
                }
            }
            Ok(())
        })();
        if let Some(radio)=evidence.wifi.as_mut(){radio.finish_boot_scan(host,console,launch);}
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
            let usb_network = evidence.inputs.iter().flatten().any(|input|
                matches!(input, crate::input_device::NativeInput::Usb(usb) if usb.has_ethernet()));
            if let Some(peer) = launch.journal_peer {
                for input in evidence.inputs.iter_mut().flatten() {
                    if let crate::input_device::NativeInput::Usb(usb) = input {
                        if usb.has_ethernet() {
                            let Some((config,reboot)) = usb.boot_ethernet(peer,launch.journal_key.as_ref(),crate::usb_device::BootNetworkPhase::Startup).map_err(Error::Usb)? else {
                                writeln!(console,"AluminOS: early journal receiver unavailable").ok();
                                break
                            };
                            if reboot {
                                reset.ok_or(Error::Resources)?.trigger();
                                return Err(Error::Resources);
                            }
                            let [a,b,c,d] = config.address;
                            writeln!(console, "AluminOS: early USB Ethernet DHCP {a}.{b}.{c}.{d}/{}", config.prefix_len).ok();
                            break;
                        }
                    }
                }
            }
            if !usb_network && evidence.network.is_none()
                && let (Some(peer),Some(radio))=(launch.journal_peer,evidence.wifi.as_mut()) {
                match crate::wifi_network::early_journal(host,radio,peer,launch.journal_key.as_ref()) {
                    Ok(true) => {
                        reset.ok_or(Error::Resources)?.trigger();
                        return Err(Error::Resources);
                    }
                    Err(error) => {writeln!(console,"AluminOS: early Wi-Fi journal={error:?}").ok();}
                    Ok(false) => {}
                }
            }
            // The desktop offers network configuration before a transport is available.
            if !true && evidence.network.is_none() && !usb_network {
                return Err(Error::MissingDevice);
            }
        }
        stage(console,host,&mut previous,"network-ready");
        let initialize_devices = || -> Result<(), Error> {
        nvme_ready?;
        if probe_devices {
            for (index,function) in inventory.functions().iter().enumerate() {
                if (function.class,function.subclass,function.programming_interface)!=(4,3,0){continue;}
                let Some(root)=roots.iter().find(|r| r.segment()==function.address.segment &&
                    r.base_bus()==function.address.bus) else{continue};
                let mut stage=crate::pci_device::ClaimStage::Inventory;
                let pci=crate::pci_device::claim_hda(host,root,&inventory,index,&mut stage)
                    .map_err(|source|Error::Device(crate::device_smoke::Error::Claim{stage,source}))?;
                let hda=crate::hda_device::start(pci,host,frames,crate::hda_device::DmaSetup::Discovered(interpreter,launch)).map_err(Error::Hda)?;
                if hda.default_output().is_some(){
                    writeln!(console,"AluminOS: HDA output ready pci={:04x}:{:04x}",function.vendor_id,function.device_id).ok();
                    evidence.hda=Some(hda);
                    break;
                }
                hda.stop().map_err(Error::Hda)?;
            }
        }
        let has_display = |vendor| inventory.functions().iter().any(|f| f.class == 3 && f.vendor_id == vendor);
        if crate::intel_gpu::discover(inventory.functions()).is_some() {
            crate::boot_console::release_screen();
            let proof = launch.intel_gpu().ok_or(Error::Native(HostError::Denied))?;
            let root=roots.iter().find(|r|r.segment()==0 && r.base_bus()==0).ok_or(Error::EmptyRoot)?;
            let mut claim_stage=crate::pci_device::ClaimStage::Inventory;
            let device=crate::pci_device::claim_intel_gpu(host,root,&inventory,&proof,&mut claim_stage)
                .map_err(|source|Error::Device(crate::device_smoke::Error::Claim{stage:claim_stage,source}))?;
            let bytes=device.bar_bytes(0).map_err(Error::Native)?;
            let command=device.config_read(4,aluminos_acpi::host::Width::U16).map_err(Error::Native)?;
            if bytes!=16*1024*1024 || command&7!=0 {return Err(Error::Native(HostError::Denied));}
            // The host permanently owns the function and reserved BARs. Retain
            // this affine handle for the upcoming GT/GuC owner; DMA stays off.
            let device=Box::leak(Box::new(device));
            let address = device.address();
            let pci_id = (device.config_read(0, aluminos_acpi::host::Width::U32).map_err(Error::Native)? >> 16) as u16;
            writeln!(console,"AluminOS: Intel PCI ownership=flr id=8086:{pci_id:04x} bdf={:02x}:{:02x}.{} bar0-bytes={bytes} command={}",address.bus,address.device(),address.function(),command&7).ok();
            let qualify_render = launch.application() == crate::application::Application::IntelOffscreen;
            match crate::intel_gt::inspect_owned(crate::intel_gt::Tile::Render,device,host) {
                Ok(snapshot) if qualify_render=>{writeln!(console,"AluminOS: Intel GT forcewake=verified released=1 registers={snapshot:?}").ok();}
                Ok(_)=>{}
                Err(error)=>{writeln!(console,"AluminOS: Intel GT failure={error:?}").ok();return Err(Error::Native(HostError::Denied));}
            }
            // Immediately enforce safe 5-nit OLED minimum brightness over eDP DDI A AUX
            // right after Render GT BAR0 window initialization so static screens never risk burn-in.
            match crate::intel_backlight::apply_default_on_device(device, host) {
                Ok(info) => {
                    writeln!(
                        console,
                        "AluminOS: Intel eDP backlight protocol={:?} prev_millinits={:?} applied_millinits={}",
                        info.protocol, info.previous_millinits, info.applied_millinits
                    ).ok();
                }
                Err(crate::intel_backlight::Error::UnsupportedPanel) => {
                    writeln!(console, "AluminOS: Intel eDP backlight unsupported-panel").ok();
                }
                Err(error) => {
                    writeln!(console, "AluminOS: Intel eDP backlight skipped={error:?}").ok();
                }
            }
            match crate::intel_gt::inspect_owned(crate::intel_gt::Tile::Media,device,host) {
                Ok(snapshot) if qualify_render=>{writeln!(console,"AluminOS: Intel media GT registers={snapshot:?}").ok();}
                Ok(_)=>{}
                Err(error)=>{writeln!(console,"AluminOS: Intel media GT unavailable={error:?}").ok();}
            }
            match crate::intel_memory::prepare(device,host,interpreter,frames,&proof) {
                Ok(mut memory)=>{
                    writeln!(console,"AluminOS: Intel GGTT initialized table-bytes={} address-bytes={} readback=verified bme=admitted",
                        memory.geometry.table_bytes(),memory.geometry.address_bytes()).ok();
                    writeln!(console,"AluminOS: Intel GGTT pending-reads={}",memory.ggtt_pending_reads).ok();
                    let guc_ver = crate::intel_guc_firmware::version_label(memory.pci_id);
                    writeln!(console,"AluminOS: Intel GuC backing version={guc_ver} firmware-bytes={} signature-bytes={} ggtt=02000000,02100000 upload=not-started",
                        memory.firmware.len(),memory.signature.len()).ok();
                    writeln!(console,"AluminOS: Intel GuC discovery ads-bytes={} log-bytes={} params=verified engines=1 upload=not-started",
                        memory.ads.len(),memory.log.len()).ok();
                    match crate::intel_memory::boot(&memory,device,host){
                        Ok(status)=>{writeln!(console,"AluminOS: Intel GuC firmware=ready version={guc_ver} status={status:#x} submissions=0").ok();}
                        Err(error)=>{writeln!(console,"AluminOS: Intel GuC boot failure={error:?}").ok();return Err(Error::Native(HostError::Denied));}
                    }
                    match crate::intel_memory::boot_media(&mut memory,device,host,qualify_render) {
                        Ok(status)=>{writeln!(console,"AluminOS: Intel media GuC ready status={status:#x} CTB=enabled TLB=acknowledged VCS0=ppgtt-batch-flushed-disabled").ok();}
                        Err(error)=>{writeln!(console,"AluminOS: Intel media GuC unavailable={error:?}").ok();}
                    }
                    match crate::intel_memory::read_hwconfig(&mut memory,device,host){
                        Ok(summary)=>{writeln!(console,"AluminOS: Intel GuC HWCONFIG bytes={} data={summary:?} response=verified",
                            memory.hwconfig_copy.as_ref().map_or(0,|bytes|bytes.len())).ok();
                            if let Some(bytes)=memory.hwconfig_copy.as_ref().filter(|_| qualify_render){
                                write!(console,"AluminOS: Intel GuC HWCONFIG raw=").ok();
                                for byte in bytes{write!(console,"{byte:02x}").ok();}
                                writeln!(console).ok();
                            }
                        }
                        Err(error)=>{writeln!(console,"AluminOS: Intel GuC MMIO failure={error:?}").ok();return Err(Error::Native(HostError::Denied));}
                    }
                    if let Some(topology)=memory.topology.as_ref(){writeln!(console,"AluminOS: Intel topology={topology:?}").ok();}
                    writeln!(console,"AluminOS: Intel PPGTT root={:#x} bytes={} completion-dma={:#x} completion-gpu=0x100000 active=0",
                        memory.ppgtt.address().get(),memory.ppgtt.len(),memory.completion.address().get()).ok();
                    writeln!(console,"AluminOS: Intel RCS context-bytes={} ring-bytes={} lrca={:#x} registered=0",
                        memory.context.len(),memory.ring.len(),memory.lrca).ok();
                    match crate::intel_memory::enable_ct(&mut memory,device,host){
                        Ok((rpn,rp0,limits))=>{
                            writeln!(console,"AluminOS: Intel GuC CTB enabled bytes={} pat=3",memory.ct.len()).ok();
                            writeln!(console,"AluminOS: Intel GuC SLPC fused-ratios={rpn}..{rp0} task-limits={limits:#010x}").ok();
                        }
                        Err(error)=>{writeln!(console,"AluminOS: Intel GuC CTB failure={error:?}").ok();return Err(Error::Native(HostError::Denied));}
                    }
                    if qualify_render {
                        match crate::intel_memory::probe_ct(&mut memory,device,host){
                            Ok(reply)=>{writeln!(console,"AluminOS: Intel GuC CTB response={reply:?} gpu-commands=0").ok();
                                if reply.kind!=crate::intel_guc_transport::ReplyKind::Failure{return Err(Error::Native(HostError::Denied));}
                            }
                            Err(error)=>{writeln!(console,"AluminOS: Intel GuC CTB exchange failure={error:?}").ok();return Err(Error::Native(HostError::Denied));}
                        }
                    }
                    match crate::intel_memory::register_rcs(&mut memory,device,host){
                        Ok(reply)=>{writeln!(console,"AluminOS: Intel RCS registration={reply:?} context=1 scheduled=0").ok();
                            if reply.kind!=crate::intel_guc_transport::ReplyKind::Success || reply.data!=0{return Err(Error::Native(HostError::Denied));}
                        }
                        Err(error)=>{writeln!(console,"AluminOS: Intel RCS registration failure={error:?}").ok();return Err(Error::Native(HostError::Denied));}
                    }
                    if qualify_render {
                        match crate::intel_memory::execute_rcs(&mut memory,device,host){
                            Ok(result)=>{writeln!(console,"AluminOS: Intel RCS scheduled={:?} context=1 completion={:#x} high={} gpu-commands=1 log-pending={}",result.scheduled,result.low,result.high,result.log_pending).ok();
                                writeln!(console,"AluminOS: Intel RCS IRQ count={} identity={:#x} msi=disabled source=masked",result.irq_count,result.irq_identity).ok();
                                writeln!(console,"AluminOS: Intel RCS fence-gpu=0x07400000 space=ggtt batch-space=ppgtt").ok();
                                writeln!(console,"AluminOS: Intel RCS batch=1 value={:#x} gpu=0x101000 ppgtt=read-only",result.first_batch).ok();
                                for (index,receipt) in result.repeated.iter().enumerate(){
                                    if let Some((sequence,reply))=receipt.tlb {
                                        writeln!(console,"AluminOS: Intel RCS tlb-before={} sequence={} reply={reply:?} mode=heavy cache-flush=1",index+2,sequence).ok();
                                    }
                                    if let (Some(disabled),Some(resumed))=(receipt.disabled,receipt.resumed) {
                                        writeln!(console,"AluminOS: Intel RCS remap={} old-value={:#x} disabled={disabled:?} resumed={resumed:?} ppgtt=cleaned backing=retained",index+2,receipt.old_value).ok();
                                    }
                                    writeln!(console,"AluminOS: Intel RCS repeat={} completion={:#x} high={} irq-count={} identity={:#x} tail={} context=1",index+2,receipt.value,receipt.high,receipt.irq_count,receipt.identity,receipt.tail).ok();
                                    writeln!(console,"AluminOS: Intel RCS batch={} value={:#x} gpu={:#x} ppgtt=read-only",index+2,receipt.batch_value,0x101000+(index+1)*64).ok();
                                }
                                writeln!(console,"AluminOS: Intel RCS stream count={} sequence={:#x} tail={} wraps={} fence-bits=64 irq=each batch-value=0xba7c0003",result.stream.count,result.stream.sequence,result.stream.tail,result.stream.wraps).ok();
                            }
                            Err(error)=>{writeln!(console,"AluminOS: Intel RCS execution failure={error:?}").ok();return Err(Error::Native(HostError::Denied));}
                        }
                        match crate::intel_memory::owner::qualify(&mut memory,device,host){
                            Ok(())=>{writeln!(console,"AluminOS: Intel ANV provider address-space-switch=verified zero-bytes=8589934592 zero-ends=verified fallback=verified rebind=verified fence-irq=verified c-owner=not-started").ok();}
                            Err(error)=>{writeln!(console,"AluminOS: Intel ANV provider failure={error:?}").ok();return Err(Error::Native(HostError::Denied));}
                        }
                    }
                    evidence.intel=Some(crate::intel_memory::Retained{memory,device,host,dp_sinks:Vec::new(),connectors:intel_connectors.transpose().map_err(Error::Native)?});
                }
                Err(error)=>{writeln!(console,"AluminOS: Intel GGTT failure={error:?}").ok();return Err(Error::Native(HostError::Denied));}
            }
        }

        if evidence.intel.is_none() && has_display(0x10de) {
            crate::boot_console::release_screen();
            let proof=launch.nvidia_handoff().ok_or(Error::Native(HostError::Denied))?;
            let root=roots.iter().find(|r|r.segment()==0 && r.base_bus()==0).ok_or(Error::MissingDevice)?;
            let mut stage=crate::pci_device::ClaimStage::Inventory;
            if matches!(launch.diagnostic,crate::browser_diagnostics::Diagnostic::NvidiaInventory | crate::browser_diagnostics::Diagnostic::NvidiaCompute) {
                evidence.nvidia=Some(crate::nvidia_probe::initialize(host,root,&inventory,&proof,launch,interpreter,frames,&mut stage)
                .map_err(|e|Error::Nvidia(e,stage))?); }
            else { let display=crate::nvidia_probe::prepare(host,root,&inventory,&proof,launch,interpreter,frames,&mut stage)
                .map_err(|e|Error::Nvidia(e,stage))?;
                let ([prom_ns,firmware_ns,display_ns],rom_bytes)=display.startup_timing();
                evidence.nvidia_display=Some(display);
                let total_ns=aluminos_acpi::host::Host::now_ns(host).saturating_sub(previous);
                writeln!(console,"AluminOS: NVIDIA startup total_ns={total_ns} prom_ns={prom_ns} firmware_ns={firmware_ns} display_ns={display_ns} rom_bytes={rom_bytes}").ok();
            }
        }
        if inventory.functions().iter().any(|f| (f.vendor_id, f.device_id) == (0x1af4, 0x1050)) {
            crate::boot_console::release_screen();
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
        stage(console,host,&mut previous,"graphics-probed");


        {
            use crate::browser_diagnostics::{BlockMode, Diagnostic};
            let mut fixture = matches!(launch.diagnostic, Diagnostic::Block(_) | Diagnostic::Ext4Read | Diagnostic::Ext4Replay | Diagnostic::Ext4Namespace).then_some(launch.diagnostic);
            let proof=launch.block_handoff().ok_or(Error::Resources)?;
            for (index,function) in inventory.functions().iter().enumerate() {
                // The firmware boot1001 device is inventory-only, never claimed.
                if function.vendor_id!=0x1af4 || function.device_id!=0x1042 {continue;}
                let address = function.address;
                let mode = if address.segment == 0 && address.bus == 0 && address.device() == 0x1e && address.function() == 0 {
                    fixture.take()
                } else { None };
                if mode.is_none() && evidence.block.is_some() { return Err(Error::MissingDevice); }
                let root=roots.iter().find(|r|r.segment()==function.address.segment && r.base_bus()==function.address.bus).ok_or(Error::EmptyRoot)?;
                let mut stage=crate::pci_device::ClaimStage::Inventory;
                let device=crate::pci_device::claim_handoff(host,root,&inventory,index,
                    crate::input_handoff::FirmwareHandoff::Block(&proof),&mut stage)
                    .map_err(|source|Error::Device(crate::device_smoke::Error::Claim{stage,source}))?;
                let mut backend=crate::virtio_device::prepare(host,device,frames,interpreter,launch).map_err(Error::Block)?;
                if let Some(diagnostic) = mode {
                    if let Diagnostic::Block(BlockMode::Fault(kind)) = diagnostic { backend.block_fault = Some(kind); }
                    let fixture_driver = aluminos_virtio::block::Driver::initialize(backend, 100_000).map_err(Error::Block)?;
                    match diagnostic {
                        Diagnostic::Ext4Namespace => { evidence.fixture=Some(fixture_driver); Ok(()) }
                        Diagnostic::Block(mode) => crate::block_guest::run(fixture_driver, mode, frames, console),
                        Diagnostic::Ext4Read | Diagnostic::Ext4Replay => {
                            writeln!(console, "AluminOS: EXT4 fixture begin").map_err(|_| Error::Resources)?;
                            if diagnostic == Diagnostic::Ext4Read {
                                crate::ext4_guest::read(fixture_driver,console)
                            } else {
                                crate::ext4_guest::replay(fixture_driver,console)
                            }.map_err(Error::Root)?;
                            writeln!(console,"AluminOS: EXT4 fixture end").map_err(|_| "console")
                        }
                        _ => unreachable!("selected fixture diagnostic"),
                    }.map_err(Error::Root)?;
                    continue;
                }
                {evidence.block_source=Some(backend.service_source().map_err(Error::Block)?);}
                evidence.block=Some(aluminos_virtio::block::Driver::initialize(backend,100_000).map_err(Error::Block)?);
            }
            if fixture.is_some() { return Err(Error::MissingDevice); }
            if evidence.block.is_none(){
                {
                    evidence.discovered_root=crate::ext4_mount::MountedRoot::mount_nvme(&mut evidence.nvme,host,crate::ext4_mount::clean_cache_limit(launch.diagnostic),console).map_err(Error::Root)?;
                }
                for input in evidence.inputs.iter_mut().flatten() {
                    if evidence.discovered_root.is_some(){break}
                    if let crate::input_device::NativeInput::Usb(usb)=input {
                        evidence.discovered_root=crate::ext4_mount::MountedRoot::mount_usb(usb,host,crate::ext4_mount::clean_cache_limit(launch.diagnostic),console).map_err(Error::Root)?;
                        if evidence.discovered_root.is_some(){break}
                    }
                }
                let mounted=evidence.discovered_root.is_some();
                if !mounted{return Err(Error::MissingDevice)}
            }
        }

        stage(console,host,&mut previous,"block-ready");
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
                let mut backend=crate::virtio_device::prepare(host,device,frames,interpreter,launch).map_err(Error::Input)?;
                let runtime=backend.runtime_candidate().map_err(Error::Input)?;
                evidence.audio=Some((aluminos_virtio::sound::Driver::initialize(backend,100_000_000).map_err(Error::Input)?,runtime));
            }
            if launch.diagnostic == crate::browser_diagnostics::Diagnostic::Audio && evidence.audio.is_none(){return Err(Error::MissingDevice);}
        }
        Ok(())
        };
        if let Err(error) = initialize_devices() {
            writeln!(console,"AluminOS: device initialization failure={error:?}").ok();
            if let Some(peer) = launch.journal_peer {
                if !evidence.inputs.iter().flatten().any(|i|matches!(i,crate::input_device::NativeInput::Usb(usb) if usb.has_ethernet()))
                    && let Some(radio)=evidence.wifi.as_mut() {
                    if matches!(crate::wifi_network::early_journal(host,radio,peer,launch.journal_key.as_ref()),Ok(true)) {
                        if let Some(reset)=reset { reset.trigger(); }
                    }
                }
                for input in evidence.inputs.iter_mut().flatten() {
                    if let crate::input_device::NativeInput::Usb(usb) = input {
                        if usb.has_ethernet() {
                            if let Ok(Some((_,true)))=usb.boot_ethernet(peer,launch.journal_key.as_ref(),crate::usb_device::BootNetworkPhase::Recovery) {
                                if let Some(reset)=reset { reset.trigger(); }
                            }
                            break;
                        }
                    }
                }
            }
            return Err(error);
        }
        power_down_unclaimed_accelerators(host, inventory.functions(), &evidence, console);
        drop(inventory);
        host.dispatch().map_err(Error::Native)?;
        Ok((host,evidence))
    }
}

/// Place unclaimed standalone auxiliary PCIe endpoints (Processing Accelerators
/// class 0x12 such as NPU, Intel GNA system peripheral 0x08/0x80, unclaimed
/// USB4/Thunderbolt Host Interfaces 0x0c/0x03/0x40, unclaimed HD Audio
/// 0x04/0x01 or 0x04/0x03) and empty PCIe root ports (0x06/0x04 with no child
/// functions on their downstream bus range) into architectural PCI D3hot via
/// the PCI PM Capability (0x01), matching Linux PCI runtime PM so idle SoC
/// units do not consume shared package/PSYS power budget.
fn power_down_unclaimed_accelerators(
    host: &BootstrapHost,
    functions: &[aluminos_pci::Function],
    evidence: &Evidence,
    console: &mut crate::board::Console,
) {
    for function in functions {
        let header = function.header_type & 0x7f;
        let is_unclaimed_aux = if header == 0 {
            function.class == 0x12
                || (function.vendor_id == 0x8086 && function.class == 0x08 && function.subclass == 0x80)
                || (function.class == 0x0c
                    && function.subclass == 0x03
                    && function.programming_interface == 0x40)
                || (function.vendor_id == 0x8086 && function.class == 0x04 && function.subclass == 0x80)
                || (function.class == 0x0d && function.subclass == 0x11)
                || (function.class == 0x04
                    && (function.subclass == 0x01 || function.subclass == 0x03)
                    && evidence.hda.is_none())
        } else if header == 1 && function.class == 0x06 && function.subclass == 0x04 {
            function.bridge.is_some_and(|b| {
                b.secondary > 0
                    && b.secondary <= b.subordinate
                    && !functions.iter().any(|other| {
                        other.address.segment == function.address.segment
                            && other.address.bus >= b.secondary
                            && other.address.bus <= b.subordinate
                    })
            })
        } else {
            false
        };
        if !is_unclaimed_aux {
            continue;
        }
        let Some(pm_cap) = function.capabilities().iter().find(|cap| cap.id == 0x01) else {
            continue;
        };
        let pmcsr_offset = usize::from(pm_cap.offset) + 4;
        let a = function.address;
        let Ok(addr) = PciAddress::new(a.segment, a.bus, a.device(), a.function()) else {
            continue;
        };
        let Ok(dev) = host.pci_open(addr) else {
            continue;
        };
        if let Ok(pmcsr) = host.pci_read(&dev, pmcsr_offset, Width::U16) {
            if (pmcsr & 0x3) != 0x3 {
                if header == 0 {
                    if let Ok(cmd) = host.pci_read(&dev, 0x04, Width::U16) {
                        let _ = host.pci_write(&dev, 0x04, Width::U16, cmd & !0x7);
                    }
                }
                let target = (pmcsr & !0x3) | 0x3;
                let _ = host.pci_write(&dev, pmcsr_offset, Width::U16, target);
                let after = host.pci_read(&dev, pmcsr_offset, Width::U16).unwrap_or(pmcsr);
                writeln!(
                    console,
                    "AluminOS: PCI D3hot {:02x}:{:02x}.{} class={:#04x}/{:#04x} pmcsr={:#06x}->{:#06x}",
                    a.bus,
                    a.device(),
                    a.function(),
                    function.class,
                    function.subclass,
                    pmcsr,
                    after,
                )
                .ok();
            }
        }
        host.pci_close(dev);
    }
}
