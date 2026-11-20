#![no_std]
#![no_main]
#![feature(alloc_error_handler)]

#[cfg(not(panic = "unwind"))]
compile_error!("component recovery requires -Cpanic=unwind and rebuilt core/alloc");

extern crate alloc;
use core::fmt::Write;
#[cfg(feature="native-mesa")]
mod mesa_runtime;
#[cfg(feature="test-mesa")]
mod mesa_guest;
#[cfg(any(feature="test-mesa-nvidia",feature="test-browser-mesa",feature="test-vkquake"))]
mod mesa_gpu;
#[cfg(any(feature="test-mesa-nvidia",feature="test-browser-mesa",feature="test-vkquake"))]
mod completion_event_abi;
#[cfg(feature="test-vkquake")]
mod native_application;
#[cfg(feature="test-browser-skia")]
mod desktop_window;
#[cfg(feature="system")]
mod native_window;
#[cfg(feature="test-browser-mesa")]
mod browser_gpu;
#[cfg(feature="native-smp")]
mod completion_event;
mod boot_memory;
mod application;
#[cfg(feature="test-block")]
mod block_guest;
#[cfg(any(feature="test-ext4-read",feature="test-ext4-replay"))]
mod ext4_guest;
#[cfg(feature="test-ext4-namespace")]
mod ext4_parallel_guest;
#[cfg(feature="test-ext4-namespace")]
mod ext4_runtime;
#[cfg(feature="test-ext4-namespace")]
mod ext4_smp;
#[cfg(feature="native-ext4")]
mod ext4_service;
#[cfg(feature="test-ext4-namespace")]
mod ext4_libc;
#[cfg(all(feature="test-ext4-namespace",not(feature="test-cxx")))]
mod ext4_abi;
#[cfg(feature="native-ext4")]
mod ext4_channel;
#[cfg(feature="native-ext4")]
mod ext4_mount;
#[cfg(feature="native-ext4")]
mod block_device;
#[cfg(feature="native-ext4")]
mod ext4_read_contract;
#[cfg(all(feature="native-ext4",any(feature="test-cxx-threads",feature="test-browser")))]
mod ext4_read_diagnostic;
#[cfg(feature="native-ext4")]
mod service_publication;
#[cfg(feature="native-ext4")]
mod ext4_native;
#[cfg(feature="test-block-fault")]
mod block_fault;
#[cfg(all(feature="test-block-fault",not(any(feature="test-block-short-used",feature="test-block-bad-used-id",feature="test-block-timeout"))))]
compile_error!("block fault requires one explicit observation variant");
#[cfg(any(all(feature="test-block-short-used",feature="test-block-bad-used-id"),all(feature="test-block-short-used",feature="test-block-timeout"),all(feature="test-block-bad-used-id",feature="test-block-timeout")))]
compile_error!("block observation variants are mutually exclusive");
#[cfg(target_arch="x86_64")]
mod boot_console;
#[cfg(target_arch="x86_64")]
mod vtd;
mod boot_journal;
mod system_power;
mod boot_display;
#[cfg(feature = "test-network")]
mod boot_https;
#[cfg(feature = "test-network")]
mod network_guest;
mod boot_store;
mod component_runtime;
#[cfg(any(feature = "test-ext4-namespace", feature = "native-primary-idle", feature = "test-threads", feature = "test-cxx", feature = "test-smp-scheduler", feature = "test-smp-personality", feature = "test-smp-host"))]
mod thread_runtime;
#[cfg(any(feature = "test-cxx", feature = "test-smp-memory",feature="test-ext4-namespace"))]
mod personality_backend;
#[cfg(feature="test-cxx")]
mod application_runtime;
#[cfg(feature="test-cxx")]
mod cxx_guest;
#[cfg(feature = "test-browser")]
mod browser_guest;
#[cfg(feature="test-browser")]
mod ux_trace;
#[cfg(feature="test-browser-idle-counters")]
mod browser_idle_counters;
#[cfg(feature="test-browser-idle-counters")]
mod browser_idle;
#[cfg(feature="test-browser-audio")]
mod browser_audio;
#[cfg(feature="native-hda")]
mod native_hda;
#[cfg(feature="native-hda")]
mod audio_session;
mod copy_profile;
mod browser_diagnostics;
#[cfg(feature="test-cxx")]
#[path="../../arch/x86_64/memory_ops.rs"]
mod native_memory_copy;
#[cfg(feature="test-mapping-benchmark")]
mod mapping_benchmark;
#[cfg(feature="test-memory-compare")]
mod memory_compare;
#[cfg(feature="test-owner-ledger")]
mod owner_ledger_smoke;
#[cfg(feature="test-mapping-benchmark")]
mod memory_primitives;
#[cfg(feature = "test-mapping-benchmark")]
mod memory_fill;
#[cfg(feature="test-browser")]
mod browser_input;
#[cfg(feature="test-browser")]
mod browser_chrome;
#[cfg(feature="test-cxx")]
use application_runtime as foreign_image;
#[cfg(feature = "test-threads")]
mod thread_smoke;
#[cfg(feature="native-primary-idle")]
mod primary_idle;
#[cfg(feature="test-primary-idle-probe")]
mod primary_idle_probe;
mod desktop;
mod heap;
#[cfg(any(feature = "test-text", feature = "test-network", feature = "test-nvidia", feature = "test-ext4-replay"))]
mod heap_growth;
#[cfg(feature = "test-text")]
mod text_guest;
mod frame_owner;
mod irq_tokens;
#[cfg(feature = "test-smp-memory")]
mod smp_frames;
#[cfg(feature = "test-smp-memory")]
mod smp_threads;
#[cfg(feature = "test-smp-memory")]
mod smp_admission;
#[cfg(not(feature = "test-memory"))]
mod runtime_smoke;
#[cfg(not(feature = "test-memory"))]
mod owned_view_smoke;
#[cfg(not(feature = "test-memory"))]
mod acpi_host;
#[cfg(not(feature = "test-memory"))]
mod acpi_resources;
#[cfg(not(feature = "test-memory"))]
mod acpi_guest;
#[cfg(not(feature = "test-memory"))]
mod pci_guest;
#[cfg(not(feature = "test-memory"))]
mod pci_device;
#[cfg(not(feature = "test-memory"))]
mod dma;
#[cfg(not(feature = "test-memory"))]
mod boot_launch;
#[cfg(feature="native-ext4")]
mod boot_root;
#[cfg(feature = "test-nvidia")]
mod nvidia_probe;
#[cfg(any(feature = "test-nvidia", feature = "native-hda"))]
mod hda_device;
#[cfg(feature="test-nvidia")]
mod nvidia_falcon;
#[cfg(feature="test-nvidia")]
mod nvidia_firmware;
#[cfg(feature = "test-nvidia")]
mod nvidia_vbios;
#[cfg(feature = "test-nvidia")]
mod nvidia_fwsec;
#[cfg(feature = "test-nvidia")]
mod nvidia_gsp;
#[cfg(feature = "test-nvidia")]
mod nvidia_gsp_init;
#[cfg(feature = "test-nvidia")]
mod nvidia_gpu_vm;
#[cfg(feature="test-nvidia")]
mod nvidia_bar1_plan;
#[cfg(feature = "test-nvidia")]
mod nvidia_gpu_va;
#[cfg(feature = "test-nvidia")]
mod nvidia_gpu_vram;
#[cfg(feature = "test-nvidia")]
mod nvidia_gpu_bindings;
mod intel_gpu;
mod intel_gt;
mod intel_gmbus;
mod intel_dp_aux;
mod intel_display_timing;
mod intel_display_power;
mod intel_c10_bus;
mod intel_c20;
mod intel_irq;
mod intel_ggtt;
mod intel_memory;
mod shutdown_chord;
#[cfg(feature="test-vkquake")]
mod intel_application;
#[cfg(feature="test-vkquake")]
mod intel_scene;
mod intel_guc_firmware;
mod intel_guc_boot;
mod intel_guc_mmio;
mod intel_guc_ct_setup;
mod intel_guc_ct;
mod intel_hwconfig;
mod intel_topology;
mod intel_ppgtt;
mod intel_lrc;
mod intel_rcs;
mod intel_guc_transport;
mod intel_guc_upload;
mod nvidia_ce;
mod nvidia_gr;
mod nvidia_video;
#[cfg(feature="test-nvidia")]
mod nvidia_display;
#[cfg(feature = "test-browser")]
mod browser_resources;
#[cfg(feature = "test-browser")]
mod browser_owner;
#[cfg(feature="test-browser-shell")]
mod shell_native;
#[cfg(feature="test-browser-shell")]
mod derp_native;
#[cfg(feature="test-browser-shell")]
mod derp_local;
#[cfg(any(feature="test-browser", feature="test-smp-deadlines"))]
mod executor_wake;
#[cfg(feature="test-deadline-trace")]
mod deadline_trace;
#[cfg(feature = "test-browser")]
mod browser_services;
#[cfg(feature="test-browser")]
mod browser_route;
#[cfg(all(feature="test-browser",not(feature="test-browser-smp")))]
mod browser_http_admission;
#[cfg(any(feature = "test-browser", feature = "test-smp-memory"))]
mod native_surfaces;
#[cfg(any(feature = "test-browser",feature="test-cxx-threads"))]
mod personality_threads;
#[cfg(any(feature="test-browser",feature="test-cxx-threads"))]
mod thread_affinity;
mod local_lock;
#[cfg(feature="test-browser-smp")]
mod browser_smp;
#[cfg(feature="native-smp")]
mod smp_runtime;
#[cfg(feature="test-smp-runtime")]
#[cfg_attr(feature="test-smp-deadlines", path="deadline_probe.rs")]
mod smp_runtime_probe;
#[cfg(feature="test-smp-browser-owner")]
mod browser_smp_probe;
#[cfg(feature="test-smp-browser-owner")]
mod browser_http_probe;
#[cfg(any(feature="test-cxx",feature="test-smp-personality"))]
mod thread_records;
#[cfg(feature="test-smp-personality")]
mod smp_record_probe;
#[cfg(feature="test-smp-host")]
mod smp_host_probe;
#[cfg(feature="test-smp-host")]
mod smp_host_scheduler;
#[cfg(feature="test-smp-host")]
mod smp_operation_probe;
#[cfg(feature="test-smp-host")]
mod smp_request_probe;
#[cfg(feature="test-smp-host")]
mod native_operation;
#[cfg(feature="test-smp-foreign")]
mod smp_foreign;
#[cfg(feature="test-smp-foreign")]
mod smp_network_probe;
#[cfg(any(feature="test-smp-foreign", feature="test-browser-smp"))]
mod native_http;
#[cfg(feature="test-network")]
mod remote_control;
#[cfg(feature="test-browser-smp")]
mod browser_http;
#[cfg(feature="test-smp-foreign")]
mod smp_http_probe;
#[cfg(feature="test-smp-foreign")]
mod smp_executor_probe;
#[cfg(feature="test-smp-foreign")]
mod smp_reservation_probe;
#[cfg(any(feature="test-smp-foreign",feature="test-worker-panic"))]
mod worker_panic;
#[cfg(not(feature = "test-memory"))]
mod device_smoke;
#[cfg(not(feature = "test-memory"))]
mod input_device;
#[cfg(feature="test-input")]
mod usb_device;
#[cfg(not(feature="test-memory"))]
mod nvme_device;
#[cfg(feature="native-smp")]
mod nvme_service;
#[cfg(feature="native-smp")]
mod nvme_storage;
#[cfg(all(feature="test-input",feature="native-smp"))]
mod usb_storage;
#[cfg(all(feature="test-input",feature="native-smp"))]
mod usb_network;
#[cfg(all(feature="test-browser-shell",feature="test-browser-smp"))]
mod wifi_network;
#[cfg(all(feature="test-input",feature="native-smp"))]
mod usb_audio;
#[cfg(all(feature="test-input",feature="native-smp",feature="native-hda"))]
mod native_usb_audio;
#[cfg(all(feature="test-input",feature="native-smp"))]
mod usb_storage_probe;
#[cfg(all(feature="test-input",feature="native-smp"))]
mod usb_service;
#[cfg(not(feature = "test-memory"))]
mod virtio_device;
#[cfg(not(feature = "test-memory"))]
mod iwlwifi_device;
#[cfg(not(feature = "test-memory"))]
mod net_device;
#[cfg(not(feature = "test-memory"))]
mod input_handoff;
#[cfg(feature = "test-input")]
mod input_guest;
#[global_allocator]
static HEAP: heap::BootstrapHeap = heap::BootstrapHeap::new();
#[cfg(feature = "test-memory")]
mod memory_probe;
#[cfg(feature = "test-memory")]
mod probe_store;
use limine::{BaseRevision, RequestsEndMarker, RequestsStartMarker, request::*};
include!(concat!(env!("OUT_DIR"), "/platform.rs"));

#[used]
#[unsafe(link_section = ".requests_start")]
static START: RequestsStartMarker = RequestsStartMarker::new();
#[used]
#[unsafe(link_section = ".requests")]
static BASE: BaseRevision = BaseRevision::with_revision(6);
#[used]
#[unsafe(link_section = ".requests")]
static HHDM: HhdmRequest = HhdmRequest::new();
#[used]
#[unsafe(link_section = ".requests")]
static BOOT_DATE: DateAtBootRequest = DateAtBootRequest::new();
#[used]
#[unsafe(link_section = ".requests")]
static RSDP: RsdpRequest = RsdpRequest::new();
#[used]
#[unsafe(link_section = ".requests")]
static MAP: MemmapRequest = MemmapRequest::new();
#[used]
#[unsafe(link_section = ".requests")]
static IMAGE: ExecutableAddressRequest = ExecutableAddressRequest::new();
#[cfg(feature = "test-cxx")]
#[used]
#[unsafe(link_section = ".requests")]
static EXECUTABLE: ExecutableFileRequest = ExecutableFileRequest::new();
#[used]
#[unsafe(link_section = ".requests")]
static FRAMEBUFFER: FramebufferRequest = FramebufferRequest::new();
#[used]
#[unsafe(link_section = ".requests")]
// Bounded bootstrap inspection/extension call graph, see ADR0017.
static STACK: StackSizeRequest = StackSizeRequest::new(
    if cfg!(all(feature="test-browser-google",not(feature="test-browser-speedometer"))) {8*1024*1024}
    else if cfg!(feature="test-browser-google") {4*1024*1024}
    // Native Mesa's combined bootstrap frame alone is about 1 MiB; callees
    // need separate headroom before owned fault/guard resources are installed.
    else if cfg!(feature="native-mesa") {2*1024*1024}
    else {1024*1024});
#[used]
#[unsafe(link_section = ".requests")]
static PAGING: PagingModeRequest = PagingModeRequest::new(
    arch::BOOT_PAGING_MODE,
    arch::BOOT_PAGING_MODE,
    arch::BOOT_PAGING_MODE,
);
#[used]
#[unsafe(link_section = ".requests_end")]
static END: RequestsEndMarker = RequestsEndMarker::new();

#[unsafe(no_mangle)]
extern "C" fn kernel_main(abi_stack_aligned: bool) -> ! {
    let captured = arch::boot_state::capture();
    if !BASE.is_supported() {
        arch::halt();
    }
    let hhdm = HHDM.response().expect("HHDM required").offset;
    let memory = MAP.response().expect("memory map required");
    #[cfg(target_arch="x86_64")]
    let firmware_display = boot_display::discover(&FRAMEBUFFER, hhdm, memory.entries()).ok();
    #[cfg(target_arch="x86_64")]
    if let Some(display) = firmware_display {
        boot_console::install(display);
        writeln!(board::Console::framebuffer(), "AluminOS: entering ACPI discovery").ok();
    }
    #[cfg(not(feature = "test-memory"))]
    let launch = boot_launch::capture();
    #[cfg(not(feature = "test-memory"))]
    let handoff=launch.as_ref().and_then(boot_launch::Verified::input_handoff);
    #[cfg(not(feature = "test-memory"))]
    assert!(launch.is_some(), "trusted launch module required before memory reuse");
    assert!(PAGING.response().expect("paging response required").mode == arch::BOOT_PAGING_MODE);
    let rsdp = (RSDP.response().expect("ACPI required").address as u64)
        .checked_sub(hhdm)
        .expect("RSDP must be an HHDM pointer");
    let image = IMAGE.response().expect("image addresses required");
    let mut region_storage = [aluminos_acpi::AcpiMemoryRegion {
        start: 0,
        length: 0,
    }; 128];
    let mut count = 0;
    for entry in memory.entries() {
        if matches!(
            entry.type_,
            limine::memmap::MEMMAP_ACPI_RECLAIMABLE
                | limine::memmap::MEMMAP_ACPI_NVS
                | limine::memmap::MEMMAP_MAPPED_RESERVED
        ) {
            assert!(entry.base.checked_add(entry.length).is_some());
            assert!(count < 128, "too many ACPI regions");
            region_storage[count] = aluminos_acpi::AcpiMemoryRegion {
                start: entry.base,
                length: entry.length,
            };
            count += 1;
        }
    }
    // These retained Limine v6 ranges are mapped RAM; no boot memory is reclaimed.
    // uACPI copies this allowlist into its permanent one-shot owner.
    let regions = &region_storage[..count];
    let mut acpi = unsafe { aluminos_acpi::init_with_regions(rsdp, hhdm, regions) }
        .expect("uACPI discovery failed");
    let summary = acpi.summary();
    let serial_console = summary.spcr.and_then(|port| unsafe {
        board::console(
            port,
            image.physical_base,
            image.virtual_base,
            memory
                .entries()
                .iter()
                .filter(|entry| entry.type_ != limine::memmap::MEMMAP_RESERVED)
                .map(|entry| aluminos_acpi::AcpiMemoryRegion {
                    start: entry.base,
                    length: entry.length,
                }),
        )
    });
    #[cfg(target_arch="x86_64")]
    let use_screen_console = serial_console.is_none();
    #[cfg(target_arch="x86_64")]
    let mut console = {
        if serial_console.is_some() { boot_console::release_screen(); }
        serial_console.unwrap_or_else(board::Console::framebuffer)
    };
    #[cfg(target_arch="aarch64")]
    let mut console = serial_console.expect("unsupported serial console");
    captured
        .report(&mut console)
        .expect("boot diagnostics failed");
    writeln!(
        console,
        "AluminOS: boot placement image-physical={:#018x} image-virtual={:#018x} hhdm={:#018x}",
        image.physical_base, image.virtual_base, hhdm
    )
    .expect("serial failed");
    #[cfg(feature="test-browser")]
    {
        let (physical,bytes)=ux_trace::location(image.physical_base,image.virtual_base);
        writeln!(console,"AluminOS: UX-TRACE v=1 physical={physical:#x} bytes={bytes}").expect("trace descriptor");
    }
    // These are only the bounded, overflow-checked firmware intervals above,
    // not a complete mapping manifest or proof of full live-stack coverage.
    for region in regions {
        writeln!(
            console,
            "AluminOS: firmware-range start={:#018x} length={:#x}",
            region.start, region.length
        )
        .expect("serial failed");
    }
    writeln!(
        console,
        "AluminOS: Limine revision 6; uACPI MADT={} MCFG={} FADT={}",
        acpi.madt().len(),
        acpi.mcfg().len(),
        acpi.fadt().len()
    )
    .expect("serial failed");
    writeln!(console, "AluminOS: ABI stack aligned={abi_stack_aligned}").expect("serial failed");
    // Linker symbols are address-only; every extent is checked before acquisition.
    // Use one symbol for the image/requests start: distinct extern statics may
    // be assumed distinct by the optimizer even when the linker aliases them.
    // test-kernel-layout.py verifies that __image_start equals this boundary.
    let (image_start, image_end, sections) = (
        &raw const __requests_start as u64,
        &raw const __image_end as u64,
        [
            &raw const __requests_start as u64,
            &raw const __text_start as u64,
            &raw const __rodata_start as u64,
            &raw const __data_start as u64,
            &raw const __image_end as u64,
        ],
    );
    assert_eq!(image_start, image.virtual_base);
    let owned_image = boot_memory::Image {
        physical: image.physical_base,
        virtual_start: image_start,
        virtual_end: image_end,
    };
    #[cfg(feature = "test-cxx")]
    let cxx_image = match foreign_image::capture(
        EXECUTABLE.response().expect("C++ executable file response").executable_file().data(),
        owned_image, sections,
    ) {
        Ok(prepared) => prepared,
        Err(error) => {
            writeln!(console, "AluminOS: CXX ELF failure={error:?}").ok();
            writeln!(console, "AluminOS: TEST FAIL").ok();
            console.drain().ok();
            board::exit(false, summary.psci);
        }
    };
    let inputs = memory.entries().iter().map(|entry| {
        use aluminos_memory::boot::RegionKind as Kind;
        let kind = match entry.type_ {
            limine::memmap::MEMMAP_USABLE => Kind::Usable,
            limine::memmap::MEMMAP_BOOTLOADER_RECLAIMABLE => Kind::Bootloader,
            limine::memmap::MEMMAP_EXECUTABLE_AND_MODULES => Kind::Image,
            limine::memmap::MEMMAP_ACPI_RECLAIMABLE
            | limine::memmap::MEMMAP_ACPI_NVS
            | limine::memmap::MEMMAP_MAPPED_RESERVED => Kind::Firmware,
            limine::memmap::MEMMAP_RESERVED
            | limine::memmap::MEMMAP_BAD_MEMORY
            | limine::memmap::MEMMAP_FRAMEBUFFER => Kind::Reserved,
            _ => panic!("unsupported memory classification"),
        };
        (entry.base, entry.length, kind)
    });
    let mut nvs = [aluminos_acpi::AcpiMemoryRegion { start: 0, length: 0 }; 128];
    let mut nvs_count = 0;
    for entry in memory.entries() {
        if entry.type_ == limine::memmap::MEMMAP_ACPI_NVS {
            assert!(nvs_count < nvs.len(), "NVS region capacity");
            nvs[nvs_count] = aluminos_acpi::AcpiMemoryRegion { start: entry.base, length: entry.length };
            nvs_count += 1;
        }
    }
    // SAFETY: authentic retained NVS entries, sole bootstrap CPU; no FACS
    // references or writers exist. The token remains owned throughout this boot,
    // and only its authenticated pages become writable in the new manifest.
    let shared_firmware = match unsafe { acpi.claim_shared_firmware(&nvs[..nvs_count]) } {
        Ok(owner) => owner,
        Err(error) => {
            writeln!(console, "AluminOS: ACPI shared-firmware failure={error:?}").ok();
            writeln!(console, "AluminOS: TEST FAIL").ok();
            console.drain().ok();
            board::exit(false, summary.psci);
        }
    };
    if let Some(pages) = acpi.shared_firmware_pages() {
        writeln!(console, "AluminOS: ACPI shared-firmware physical={:#x} length={:#x} facs={:#x}",
            pages.physical_start(), pages.byte_length(), pages.facs_physical()).expect("serial failed");
    }
    let shared_range = acpi.shared_firmware_pages().map(|p|
        aluminos_memory::PhysRange::new(aluminos_memory::PhysAddr::new(p.physical_start()), p.byte_length())
            .expect("shared firmware page range"));
    #[cfg(not(all(target_arch="x86_64",not(feature="test-memory"))))]
    let dma_wc: Option<aluminos_memory::PhysRange> = None;
    #[cfg(all(target_arch="x86_64",not(feature="test-memory")))]
    let dma_wc = launch.as_ref().and_then(boot_launch::Verified::intel_gpu).filter(|_|board::intel_media_present()).map(|_| {
        const MEDIA_BYTES: u64 = 16 * 4096;
        // Reserve a prefix of ordinary available RAM before building the HHDM.
        // The media CTB, LRC, HWSP, fence and ring fit in sixteen pages.
        let entry = memory.entries().iter().filter(|e| e.type_ == limine::memmap::MEMMAP_USABLE
            && e.base >= 0x100000 && e.length > MEDIA_BYTES && e.base < (1 << 40) - MEDIA_BYTES)
            .max_by_key(|e| e.length).expect("media DMA control RAM");
        // Keep most of the extent for ordinary WB allocations. ANV can use
        // coherent backing when this optional WC capacity is exhausted.
        let bytes = (entry.length / 8).min(256 << 20).min((1 << 40) - entry.base)
            .max(MEDIA_BYTES) & !4095;
        let range=aluminos_memory::PhysRange::new(aluminos_memory::PhysAddr::new(entry.base),bytes).unwrap();
        // SAFETY: the sole boot CPU owns these unused pages; remove any WB
        // cache lines before switching to the new root's only mapping (WC).
        unsafe {
            let base = entry.base.checked_add(hhdm).expect("DMA boot RAM address") as *mut u8;
            base.write_bytes(0,bytes as usize);
            arch::dma::clean_owned_pages(core::slice::from_raw_parts_mut(base,bytes as usize))
        }.expect("DMA cache transition");
        range
    });
    let inputs=inputs.flat_map(|(start,len,kind)| {
        if let Some(range)=dma_wc.filter(|r|r.start().get()==start) {
            let size=range.end().get()-start;
            [Some((start,size,aluminos_memory::boot::RegionKind::Reserved)),Some((start+size,len-size,kind))]
        } else { [Some((start,len,kind)),None] }
    }).flatten();
    let mut manifest = boot_memory::prepare_with_shared_firmware(owned_image, sections, hhdm, inputs, shared_range)
        .expect("invalid retained boot map");
    if let Some(range)=dma_wc {
        let ordinary=boot_memory::hhdm_ram_mapping(range,hhdm).unwrap();
        manifest.insert(aluminos_memory::Mapping::new(ordinary.virtual_range(),range,
            aluminos_memory::Permissions::ReadWrite,aluminos_memory::MemoryKind::DmaWriteCombining).unwrap())
            .expect("exclusive DMA control mapping");
    }
    let display_boot = if DISPLAY_CASE && !cfg!(feature="test-gpu") {
        match boot_display::discover(&FRAMEBUFFER, hhdm, memory.entries()) {
            Ok(display) => {
                manifest.insert(display.page_mapping()).expect("framebuffer aliases retained RAM");
                Some(display)
            }
            Err(error) => {
                writeln!(console, "AluminOS: DISPLAY ERROR {error}").ok();
                writeln!(console, "AluminOS: TEST FAIL").ok();
                console.drain().ok();
                board::exit(false, summary.psci)
            }
        }
    } else {
        None
    };
    #[cfg(target_arch="x86_64")]
    // The desktop can use GOP even when boot diagnostics go to a UART.
    let display_boot = if (use_screen_console || cfg!(feature="test-browser-mesa")) && display_boot.is_none() {
        if let Some(display) = firmware_display {
            manifest.insert(display.page_mapping()).expect("framebuffer overlaps retained memory");
        }
        firmware_display
    } else { display_boot };
    #[cfg(feature = "test-memory")]
    if SELECTED_MEMORY_CASE.phase() == memory_probe::Phase::Pre {
        use memory_probe::{Case, PreCase};
        let case = match SELECTED_MEMORY_CASE {
            Case::Capacity => PreCase::Capacity,
            Case::MalformedTable => PreCase::MalformedTable,
            _ => unreachable!(),
        };
        memory_probe::begin(&mut console, BOOT_ARCH_NAME, SELECTED_MEMORY_CASE)
            .expect("serial failed");
        // SAFETY: same validated image, retained map and sole-CPU ownership as
        // takeover below. The test consumes its inactive store and cannot activate it.
        let result = unsafe {
            arch::memory_probe::reject_before_activation(
                case,
                manifest,
                owned_image,
                summary.spcr.unwrap(),
            )
        };
        let passed = match result {
            Ok(evidence) => {
                memory_probe::rejection(&mut console, BOOT_ARCH_NAME, &evidence.record())
                    .expect("serial failed");
                memory_probe::passed(&mut console, BOOT_ARCH_NAME, SELECTED_MEMORY_CASE)
                    .expect("serial failed");
                abi_stack_aligned
            }
            Err(error) => {
                memory_probe::failed(&mut console, BOOT_ARCH_NAME, SELECTED_MEMORY_CASE, error)
                    .expect("serial failed");
                false
            }
        };
        writeln!(
            console,
            "AluminOS: TEST {}",
            if passed { "PASS" } else { "FAIL" }
        )
        .expect("serial failed");
        console.drain().expect("serial drain failed");
        board::exit(passed, summary.psci)
    }
    // SAFETY: Limine supplies image identity; all classified bootloader/image/
    // firmware RAM is retained at its original VA. The sole CPU owns this console
    // and never reinitializes or reclaims its resource. No SMP or interrupts yet.
    #[cfg(target_arch="x86_64")]
    let takeover_serial = summary.spcr;
    #[cfg(target_arch="aarch64")]
    let takeover_serial = summary.spcr.expect("PL011 console required");
    let active =
        match unsafe {
            match display_boot {
                Some(display) => arch::memory::takeover_display(manifest, owned_image, takeover_serial, display),
                None => arch::memory::takeover(manifest, owned_image, takeover_serial),
            }
        } {
            Ok(active) => active,
            Err(error) => {
                writeln!(console, "AluminOS: MEMORY ERROR {error:?}").ok();
                writeln!(console, "AluminOS: TEST FAIL").ok();
                console.drain().ok();
                board::exit(false, summary.psci)
            }
        };
    let proof = active.report();
    writeln!(
        console,
        "AluminOS: OWNED-MEMORY roots={} tables={} leaves={} page-size=4096",
        proof.root_pages, proof.table_pages, proof.leaf_pages
    )
    .expect("serial failed");
    writeln!(console,"AluminOS: bootstrap-blocks descriptors={} read-only={} read-write={} read-execute={} block-bytes=2097152 base-page-bytes=4096 canonical-leaf-runs={}",proof.block_leaves,proof.block_read_only,proof.block_read_write,proof.block_read_execute,proof.canonical_leaf_runs).expect("serial failed");
    writeln!(console, "AluminOS: active roots={:x?}", active.roots()).expect("serial failed");
    let mut checksum_ok = true;
    for bytes in [
        Some(acpi.madt()),
        Some(acpi.mcfg()),
        Some(acpi.fadt()),
        acpi.spcr(),
        acpi.gtdt(),
        acpi.iort(),
    ]
    .into_iter()
    .flatten()
    {
        let mut sum = 0u8;
        for offset in 0..bytes.len() {
            // SAFETY: the owner permanently retains these table bytes; the new
            // manifest preserves their mappings. Volatile forces post-switch reads.
            sum = sum.wrapping_add(unsafe { bytes.as_ptr().add(offset).read_volatile() });
        }
        checksum_ok &= sum == 0;
    }
    assert!(checksum_ok, "post-switch ACPI checksum failure");
    writeln!(console, "AluminOS: ACPI reread checksum=ok").expect("serial failed");
    let topology = aluminos_acpi::interrupts::Madt::parse(acpi.madt()).expect("MADT records");
    if let Some(bytes) = acpi.gtdt() {
        aluminos_acpi::interrupts::Gtdt::parse(bytes).expect("GTDT timer fields");
    }
    writeln!(console, "AluminOS: ACPI interrupt records={} gtdt={} iort={}",
        topology.entries().count(), acpi.gtdt().is_some(), acpi.iort().is_some()).expect("serial failed");
    #[cfg(not(feature = "test-memory"))]
    {
        // SAFETY: Active retains the validated whole image. The static heap and
        // its metadata are in that image's permanently retained RW/NX data.
        // This sole bootstrap CPU has interrupts masked and never allocates in
        // exception handlers. No other alias accesses the private heap arena.
        unsafe { HEAP.init(owned_image.virtual_start, owned_image.virtual_end) }
            .expect("heap initialization failed");
        // SAFETY: owned takeover complete, sole CPU, interrupts masked; no FP owner.
        unsafe { PREPARE_COMPONENT_UNWIND() };
        #[cfg(not(feature = "system"))]
        {
            filesystem_smoke();
            writeln!(
                console,
                "AluminOS: RAM-FS create/write/read/truncate/remove=ok"
            )
            .expect("serial failed");
            component_runtime::smoke(&mut console, summary.psci);
        }
        // SAFETY: these are the unchanged boot inputs used for this Active.
        // All live bootstrap storage is image/firmware/bootloader memory;
        // USABLE RAM has no other allocator or references. The sole CPU has
        // interrupts masked and the image-backed heap is initialized above.
        let resources = alloc::boxed::Box::leak(alloc::boxed::Box::new(unsafe {
            frame_owner::FrameOwner::acquire(active, hhdm, owned_image, memory.entries(),dma_wc)
        }.expect("physical frame ownership")));
        let (frames, active) = resources.split();
        // HEAP.init above authenticated and initialized the retained image arena.
        // Runtime intentions/free-VA metadata can now grow with actual memory;
        // bootstrap arrays and descriptor publication journals remain intact.
        active.enable_memory_backed_metadata().expect("runtime mapping metadata");
        #[cfg(any(feature = "test-text", feature = "test-network", feature = "test-nvidia", feature = "test-ext4-replay"))]
        {
            // SAFETY: authentic permanently retained Frames, initialized global
            // allocator, sole bootstrap CPU still masked before Runtime/Host.
            // Native surface ownership keeps both raster stores and overlapping
            // resize generations in the OS heap. Provision that shared resource
            // domain explicitly; the C++ allocator's separate owned mappings do
            // not provide storage to Rust Vec/Arc allocations.
            // Recovery currently bounds captured journal + replay output at 64 + 16 MiB.
            let growth = if cfg!(feature = "test-browser-google") { 128 * 1024 * 1024 } else if cfg!(feature = "test-ext4-replay") { 96 * 1024 * 1024 } else { 32 * 1024 * 1024 };
            unsafe { heap_growth::grow(&HEAP, frames, growth) }
                .expect("owned heap growth");
            writeln!(console, "AluminOS: HEAP capacity={} growth={growth}", HEAP.capacity_bytes()).expect("serial failed");
        }
        #[cfg(not(feature = "system"))]
        let retained_page = {
            let mut page = frames.allocate(1, 1).expect("retained frame");
            page.as_bytes_mut().fill(0x6d);
            page
        };
        #[cfg(not(feature = "system"))]
        {
            frame_smoke(frames);
            writeln!(console, "AluminOS: FRAMES allocate/write/release/reuse=ok").expect("serial failed");
            mapping_smoke(frames, active);
            writeln!(console, "AluminOS: MAPPINGS add/reject/recover/readback=ok").expect("serial failed");
        }
        // SAFETY: retained Active/image/firmware describe these unchanged boot
        // resources. Sole bootstrap CPU remains masked, with no other device
        // owners except the validated serial/display exclusions. All mappings
        // finish before the explicit IRQ-vector handoff; handlers only count.
        assert!(!arch::interrupt::is_foreground_context(), "foreground published before controller");
        let (mut runtime, timer) = match unsafe {
            arch::runtime::Runtime::initialize(active, &acpi, owned_image, memory.entries())
        } {
            Ok(evidence) => evidence,
            Err(error) => {
                writeln!(console, "AluminOS: IRQ failure={error:?}").ok();
                writeln!(console, "AluminOS: TEST FAIL").ok();
                console.drain().ok();
                board::exit(false, summary.psci);
            }
        };
        assert!(arch::interrupt::is_foreground_context(), "foreground ownership after timer IRQs");
        if let Some(timer) = timer {
            assert_eq!(timer.roots, active.roots());
            writeln!(console,
                "AluminOS: TIMER frequency={} first={} cancelled={} second={} cancel-ticks={}",
                timer.frequency_hz, timer.first_count, timer.cancelled_count,
                timer.second_count, timer.cancel_elapsed_ticks).expect("serial failed");
        }
        #[cfg(not(feature = "system"))]
        {
            // SAFETY: same permanently retained Active/Runtime and exclusive frame
            // pool; no application callbacks, live display borrow or other CPU.
            // The smoke retains every new alias backing even on failure.
            let runtime_evidence = match unsafe { runtime_smoke::run(frames, active, &mut runtime) } {
                Ok(evidence) => evidence,
                Err(error) => {
                    writeln!(console, "AluminOS: RUNTIME failure={error:?}").ok();
                    writeln!(console, "AluminOS: TEST FAIL").ok();
                    console.drain().ok();
                    board::exit(false, summary.psci);
                }
            };
            assert!(arch::interrupt::is_foreground_context(), "foreground ownership after runtime IRQs");
            assert_eq!(runtime_evidence.roots, active.roots());
            writeln!(console,
                "AluminOS: RUNTIME frequency={} baseline={} masked={} first={} second={} masked-ticks={} aliases={} roots=unchanged",
                runtime_evidence.frequency_hz, runtime_evidence.baseline_count,
                runtime_evidence.masked_count, runtime_evidence.first_count,
                runtime_evidence.second_count, runtime_evidence.masked_elapsed_ticks,
                runtime_evidence.alias_pages).expect("serial failed");
            // SAFETY: retained bootstrap stack and same authentic resource owners;
            // no application callbacks or aliases exist. Failure is terminal.
            if let Err(error) = unsafe { owned_view_smoke::run(frames, active, &mut runtime) } {
                writeln!(console, "AluminOS: OWNED-VIEWS failure={error}").ok();
                writeln!(console, "AluminOS: TEST FAIL").ok();
                console.drain().ok();
                board::exit(false, summary.psci);
            }
            writeln!(console, "AluminOS: OWNED-VIEWS guarded/ro/rw/unmap/reuse=ok").expect("serial failed");
            #[cfg(feature="test-browser-google")]
            writeln!(console,"AluminOS: OWNED-VIEWS aligned=262144 bytes=12288 read/write/unmap/reuse=ok").expect("serial failed");
            if arch::memory::owned::PREFERRED_ALIGNMENT_PAGES>1 {
                writeln!(console,"AluminOS: OWNED-VIEWS blocks=2 retained-l3-pages=512 tail-pages=1 ro/rw/unmap/backing/report=ok").expect("serial failed");
            }
        }
        #[cfg(all(feature="test-smp",not(feature="test-smp-host")))]
        {
            // SAFETY: all primary mapping tests have completed; no AP has been
            // released. The memory image serializes all subsequent table changes
            // and admits the initialized heap; Host/application services remain closed.
            let result = unsafe { arch::smp::exercise(active, &runtime, &acpi, frames, &mut console) };
            if let Err(error) = result { writeln!(console, "AluminOS: SMP FAIL {error}").ok(); }
            writeln!(console, "AluminOS: TEST {}", if result.is_ok() {"PASS"} else {"FAIL"}).ok();
            console.drain().ok();
            board::exit(result.is_ok(), summary.psci);
        }
        #[cfg(feature="test-smp-host")]
        // SAFETY: authentic retained owners, no MP release; Host takes ownership
        // next and no mapping mutation runs while secondaries later join.
        let smp_prepared=unsafe{arch::smp::prepare(active,&runtime,&acpi,frames,if cfg!(any(feature="test-smp-foreign",feature="test-browser-smp",feature="test-cxx-threads")){4096}else{256})}.expect("Host SMP preparation");
        if DISPLAY_CASE && !cfg!(feature="test-gpu") {
            #[cfg(target_arch="x86_64")]
            boot_console::release_screen();
            use aluminos_display::DisplayOutput;
            let output = active.claim_display().expect("exclusive display claim");
            #[cfg(not(feature = "system"))]
            assert!(retained_page.as_bytes().iter().all(|&byte| byte == 0x6d));
            writeln!(console, "AluminOS: DISPLAY cache={:?} pitch={} shifts={:?}",
                output.cache_policy(), output.info().pitch(), output.info().shifts()).expect("serial failed");
            drop(output);
            desktop::draw_owned(active).expect("owned desktop redraw");
        }
        let runtime = alloc::boxed::Box::leak(alloc::boxed::Box::new(runtime));
        assert!(launch.is_some(), "trusted launch module missing or mismatched");
        writeln!(console, "AluminOS: LAUNCH contract=verified").expect("serial failed");
        // SAFETY: FrameOwner, Runtime and all leases are permanently retained;
        // the exclusive display borrow ended above. No other service/CPU exists.
        // Reserve the documented Host aperture and stop permanently on any error.
        let acpi=alloc::boxed::Box::leak(alloc::boxed::Box::new(acpi));
        let (host, mut namespace) = match unsafe {
            acpi_guest::start(&HEAP, active, runtime, acpi, shared_firmware,
                owned_image, memory.entries(), display_boot, frames, launch.as_ref().expect("launch proof"), DISPLAY_CASE, handoff.as_ref(), &mut console)
        } {
            Ok(result) => result,
            Err(error) => {
                writeln!(console, "AluminOS: ACPI runtime failure={error:?}").ok();
                let mut firmware_log = [0u8; 4096];
                let used = aluminos_acpi::diagnostic_log(&mut firmware_log);
                writeln!(console, "AluminOS: ACPI diagnostic begin").ok();
                if let Ok(log) = core::str::from_utf8(&firmware_log[..used]) {
                    console.write_str(log).ok();
                }
                writeln!(console, "AluminOS: ACPI diagnostic end").ok();
                writeln!(console, "AluminOS: TEST FAIL").ok();
                console.drain().ok();
                board::exit(false, summary.psci);
            }
        };
        writeln!(console, "AluminOS: ACPI namespace roots={} memory-windows={} bus-windows={} pci-reads={}",
            namespace.roots, namespace.memory_windows, namespace.bus_windows, namespace.pci_reads).expect("serial failed");
        writeln!(console, "AluminOS: PCI inventory roots={} buses={} functions={} reads={}",
            namespace.inventory.roots, namespace.inventory.buses, namespace.inventory.functions, namespace.inventory.reads).expect("serial failed");
        #[cfg(all(feature="test-nvidia-retained",not(any(feature="test-browser-nvidia",feature="test-mesa-nvidia",feature="test-vkquake"))))]
        {
            use aluminos_display::Display;
            let mut output=namespace.nvidia_display.take().expect("retained NVIDIA display");
            output.qualify_audio().expect("retained HDA restart");
            output.create_render_queue().expect("retained GR create");
            let info=output.info();
            let mut frame=aluminos_scene::Frame::new(info.width(),info.height(),info.pitch()).expect("retained frame");
            for pixel in frame.bytes_mut().chunks_exact_mut(4) {pixel.copy_from_slice(&[32,40,48,255]);}
            for index in 0..1026u32 {
                // Change one pixel, not a flashing full-screen pattern. Full
                // upload/readback still verifies both buffers across ring wrap.
                frame.bytes_mut()[..4].copy_from_slice(&[32,index as u8,48,255]);
                let image=frame.freeze().expect("retained image");
                let damage=[aluminos_display::DamageRect {x:0,y:0,width:info.width(),height:info.height()}];
                output.present_image(image.clone(),&damage).expect("retained presentation");
                frame=image.try_into_frame().expect("completed source released");
                assert_eq!(output.render_completion().expect("retained GR completion"),index+1);
            }
            let (outputs,overlaps)=match output.qualify_render_outputs() {
                Ok(value)=>value,
                Err(error)=>{
                    writeln!(console,"AluminOS: NVIDIA retained-outputs failure={error:?}").ok();
                    writeln!(console,"AluminOS: TEST FAIL").ok();console.drain().ok();
                    board::exit(false,summary.psci);
                }
            };
            writeln!(console,"AluminOS: NVIDIA retained-outputs count={outputs} rounds=12 overlap={overlaps} duplicate=denied pending-free=denied stale=denied reacquire=independent").expect("serial");
            output.qualify_render_memory().expect("retained GR memory resources");
            writeln!(console,"AluminOS: NVIDIA retained-memory allocations=12 cpu-map=direct commands=resident free-reuse=verified stale=denied").expect("serial");
            writeln!(console,"AluminOS: NVIDIA retained mode={}x{} frames=1026 source-release=verified lifetime=after-prepare",info.width(),info.height()).expect("serial");
            writeln!(console,"AluminOS: NVIDIA retained-gr class=c797 vm=independent submissions=1026 ce-scanout=coexisting").expect("serial");
            let (uploads,verified,total_ns,max_ns)=output.copy_evidence();
            writeln!(console,"AluminOS: NVIDIA uploads engine=ce frames={uploads} readbacks={verified} staging=owned-dma cpu-copies=1 total-ns={total_ns} max-ns={max_ns}").expect("serial");
            // Exercise consuming teardown with an actual frame still pending.
            let image=frame.freeze().expect("shutdown source");
            let damage=[aluminos_display::DamageRect {x:0,y:0,width:info.width(),height:info.height()}];
            assert!(matches!(output.begin_present(image.clone(),&damage),Ok(aluminos_display::PresentProgress::Pending)));
            let stopped=match output.shutdown() {
                Ok(stopped)=>stopped,
                Err(error)=>{
                    writeln!(console,"AluminOS: NVIDIA shutdown failed phase={:?} source={:?}",error.phase,error.source).ok();
                    writeln!(console,"AluminOS: TEST FAIL").ok();console.drain().ok();board::exit(false,summary.psci);
                }
            };
            image.try_into_frame().expect("shutdown releases pending source");
            writeln!(console,"AluminOS: HDA retained restarts=2 pcm=refilled stopped=true").expect("serial");
            writeln!(console,"AluminOS: NVIDIA shutdown pending-source=released reclaimed-buffers={} reclaimed-bytes={} firmware=unloaded reset=verified dma=disabled",stopped.reclaimed_buffers,stopped.reclaimed_bytes).expect("serial");
            writeln!(console,"AluminOS: TEST PASS").expect("serial");console.drain().ok();
            board::exit(true,summary.psci);
        }
        #[cfg(all(feature = "test-nvidia",not(feature="test-nvidia-retained")))]
        {
            let nvidia = namespace.nvidia.as_ref().expect("A2000 native inventory");
            for function in [&nvidia.inventory.gpu, &nvidia.inventory.audio] {
                writeln!(console, "AluminOS: NVIDIA PCI bus={} device={} function={} id={:04x}:{:04x} command={:04x} bars={:08x?}",
                    function.address.bus, function.address.device(), function.address.function(),
                    function.vendor_id, function.device_id, function.command, function.bars).expect("serial failed");
            }
            writeln!(console, "AluminOS: NVIDIA boot0={:08x} register-window-bytes={} command={:04x}", nvidia.boot0, nvidia.register_bytes, nvidia.command).expect("serial failed");
            writeln!(console, "AluminOS: NVIDIA VBIOS prom={} bytes={} FWSEC offset={} version={} bytes={}", nvidia.vbios.0,nvidia.vbios.1,nvidia.vbios.2,nvidia.vbios.3,nvidia.vbios.4).expect("serial failed");
            writeln!(console, "AluminOS: NVIDIA FWSEC frts={:#x} wpr2={:08x}:{:08x} fb-mb={}", nvidia.frts.0,nvidia.frts.1,nvidia.frts.2,nvidia.frts.3).expect("serial failed");
            for (id,bytes,edid) in &nvidia.monitors {
                let preferred=edid.preferred.map(|m|(m.width,m.height,m.pixel_clock_hz,m.refresh_millihz().unwrap_or(0))).unwrap_or((0,0,0,0));
                writeln!(console, "AluminOS: NVIDIA monitor id={:#x} edid-bytes={} checksum=verified digital={} detailed-modes={} preferred={}x{} pixel-clock={} refresh-millihz={}",id,bytes,edid.digital,edid.detailed.len(),preferred.0,preferred.1,preferred.2,preferred.3).expect("serial failed");
            }
            writeln!(console, "AluminOS: NVIDIA display-engine class=c670 core-class=c67d heads={} common-caps={:#x} engine-caps={:#x} alloc-free=verified",nvidia.display_engine.0,nvidia.display_engine.1,nvidia.display_engine.2).expect("serial failed");
            writeln!(console,"AluminOS: NVIDIA display-core class=c67d memory=owned-coherent-ram bytes=4096 commands=100 get=100 updates=2 notifier=finished guards=unchanged alloc-free=verified").expect("serial failed");
            writeln!(console,"AluminOS: NVIDIA mode-check heads={} windows={} possible=verified min-vpstate={} min-pstate={}",nvidia.rasters.len(),nvidia.windows.len(),nvidia.mode_check.virtual_state,nvidia.mode_check.pstate).expect("serial failed");
            for (i,(display,window,surface)) in nvidia.windows.iter().enumerate() {
                writeln!(console,"AluminOS: NVIDIA window id={:#x} window={} size={}x{} pitch={} bytes={} format=argb8888 memory=owned-vram pipeline=rgb-direct assembly=readback-verified active=false",display,window,surface.width,surface.height,surface.pitch,surface.bytes).expect("serial failed");
                let stamps=nvidia.presentations[i];
                writeln!(console,"AluminOS: NVIDIA scanout id={:#x} window={} buffers=2 upload=verified timestamps={},{},{} presentation=non-tearing notifier=begun disabled=verified",display,window,stamps[0],stamps[1],stamps[2]).expect("serial failed");
            }
            for (display,elapsed,intervals) in &nvidia.cadence {
                writeln!(console,"AluminOS: NVIDIA cadence id={:#x} host-ns={} periods-ns={:?}",display,elapsed,intervals).expect("serial failed");
            }
            for (display,head,raster) in &nvidia.rasters {
                writeln!(console,"AluminOS: NVIDIA raster id={:#x} head={} mode={}x{} clock={} refresh-millihz={} pipeline=rgb-direct assembly=readback-verified active=false",display,head,raster.timing.width,raster.timing.height,raster.timing.pixel_clock_hz,raster.timing.refresh_millihz().unwrap_or(0)).expect("serial failed");
            }
            for (display,sor) in &nvidia.routes {
                writeln!(console,"AluminOS: NVIDIA route id={:#x} sor={} assignment=readback-verified",display,sor).expect("serial failed");
            }
            for output in &nvidia.outputs {
                writeln!(console, "AluminOS: NVIDIA output id={:#x} signal={:?} resource={}:{} protocol={} dcb={} clock-limit={} dongle-flags={:#x} dongle-clock={}",output.display,output.signal,output.resource_type,output.resource_index,output.protocol,output.dcb_index,output.pixel_clock_limit_hz,output.dongle_flags,output.dongle_clock_hz).expect("serial failed");
            }
            writeln!(console, "AluminOS: NVIDIA displays supported={:#x} connected={:#x}",nvidia.displays.0,nvidia.displays.1).expect("serial failed");
            writeln!(console, "AluminOS: NVIDIA RM objects={} alloc-free=verified invalid-class=22 gpu-vm=copy-translation-verified pramin=64k-two-patterns vram-offset={:#x} vram-bytes={}",19+nvidia.windows.len()*5,nvidia.vram.0,nvidia.vram.1).expect("serial failed");
            writeln!(console, "AluminOS: NVIDIA channel=alloc-free-verified class=c56f ce=c7b5 engine=copy2 schedule=enable-submit-disable token={:#x} method-bytes={}",nvidia.channel.0,nvidia.channel.1).expect("serial failed");
            writeln!(console, "AluminOS: NVIDIA MSI source=gpu-leaf-trigger delivered=2 masked=verified ack-rearm=verified disabled=verified").expect("serial failed");
            writeln!(console, "AluminOS: NVIDIA recovery fault=unmapped-input va=0x300000 mmu-events=1 fence-timeout=verified polls={} elapsed-ns={} buffers=unchanged vram=unchanged channel=recreated retry=copy-fence-irq-verified",nvidia.fault_wait.0,nvidia.fault_wait.1).expect("serial failed");
            #[cfg(feature="test-nvidia-compute")]
            {
                assert_eq!(nvidia.compute_stores,2);
                writeln!(console,"AluminOS: NVIDIA NAK sm=86 qmd=3 nop=1 stores=2 code-va-bits=39 push=resident split=true ring-wrap=true rebind=allocate-unmap-map grow=verified va-recycle=verified results=verified guards=unchanged compiler=host gpu-executed=true").expect("serial failed");
            }
            assert_eq!(nvidia.gr_completions,2);assert_eq!(nvidia.gr_submissions,1028);
            writeln!(console, "AluminOS: NVIDIA GR graphics=c797 compute=c7c0 completions=2 fence=system-visible guards=unchanged alloc-free=verified submissions=1028 ring-wrap=verified admission=exclusive").expect("serial failed");
            writeln!(console, "AluminOS: NVIDIA CE IRQ source=gsp-table vector={} delivered=1 acknowledged=verified",nvidia.copy_irq).expect("serial failed");
            writeln!(console, "AluminOS: NVIDIA CE bytes=65536 ram-vram-ram=verified fence=a2000001 input=unchanged guard=verified pramin=copy-verified").expect("serial failed");
            writeln!(console, "AluminOS: NVIDIA GSP init-status=0 static-bytes={} hs-executions={} suspend=verified unload=verified", nvidia.gsp.0,nvidia.gsp.1).expect("serial failed");
            for row in &nvidia.hda.widgets {
                let w=row.widget;
                writeln!(console,"AluminOS: HDA widget codec={} group={} node={} caps={:x} pcm={:x} formats={:x} pin={:x} config={:x} connections={:?}",
                    w.codec,w.group,w.node,w.capabilities,w.pcm,w.formats,w.pin_caps,w.configuration,row.connections).expect("serial failed");
            }
            for &(display,frames,elapsed,refills) in &nvidia.hda.pcm {
                writeln!(console,"AluminOS: HDA PCM display={:#x} frames={} elapsed-ns={} refills={} silent=true stopped=true",display,frames,elapsed,refills).expect("serial failed");
            }
            for &(display,codec,pin,bytes) in &nvidia.hda.outputs {
                writeln!(console,"AluminOS: HDA output display={:#x} codec={} pin={} eld-bytes={} eld-readback=verified",display,codec,pin,bytes).expect("serial failed");
            }
            writeln!(console, "AluminOS: HDA codec-vendors={:x?} command-dma=stopped", nvidia.hda.vendors).expect("serial failed");
            writeln!(console, "AluminOS: NVIDIA inventory=verified reset=flr mmio=ga106 windows=verified native-dma=falcon-256b-verified firmware=booter-upload-verified vbios=fwsec-located fwsec=frts-verified gsp=init-unload-verified").expect("serial failed");
        }
        writeln!(console, "AluminOS: DMA namespace roots={} nodes={} definitions={} coherent={}",
            namespace.roots, namespace.dma_nodes, namespace.dma_definitions, namespace.dma_coherent).expect("serial failed");
        #[cfg(feature="test-smp-foreign")]
        // SAFETY: fresh retained native Host, immutable candidate image and boot
        // trust/time; MP preparation has not released any secondary yet.
        unsafe { smp_foreign::run(smp_prepared,host,frames,cxx_image,launch.as_ref().expect("foreign launch proof").https(),namespace.network.take().expect("SMP native network"),namespace.inputs.take().expect("SMP native inputs"),console,summary.psci) }
        #[cfg(feature="test-smp-runtime")]
        {
            let cpus=smp_prepared.cpu_count();
            let hooks=smp_runtime_probe::initialize(cpus);
            writeln!(console,"AluminOS: SMP BEGIN cpus={cpus}").expect("console");
            // SAFETY: authentic retained Host/MP owners before any AP release;
            // only safe native probe hooks, no browser or foreign state.
            let running=unsafe{smp_runtime::start(smp_prepared,host,hooks)};
            smp_runtime_probe::run(running,host,frames,console,summary.psci)
        }
        #[cfg(all(feature="test-smp-host",not(any(feature="test-smp-foreign",feature="test-browser-smp",feature="test-smp-runtime",feature="test-ext4-namespace",feature="test-cxx-threads"))))]
        {
            writeln!(console,"AluminOS: SMP BEGIN cpus=4").expect("serial");
            let before=frames.availability();
            // SAFETY: Host permanently owns the captured primary resources;
            // native probe uses shared services on APs and device State on CPU0.
            let result=(||->Result<(),&'static str>{
                smp_host_scheduler::initialize()?;
                let running=unsafe{smp_prepared.start_host(host,smp_host_probe::run)}?;
                if running.service_destination(0).is_ok() || running.service_destination(usize::MAX).is_ok() {
                    return Err("invalid service destination admitted");
                }
                let (_, affinity, address)=running.service_destination(2)?.into_parts()?;
                let rd=host.take_service_redistributor(running.service_destination(2)?)
                    .map_err(|_|"service RD lease")?;
                if rd.home!=2 || rd.affinity!=affinity || rd.frame.virtual_base()!=address
                    || rd.frame.len()!=65536 || rd.frame.physical()==0 || rd.frame.physical()%65536!=0 {
                    return Err("service RD identity/extent");
                }
                if host.take_service_redistributor(running.service_destination(2)?).is_ok() {
                    return Err("service RD lease duplicated");
                }
                let stale=running.service_destination(2)?;
                smp_host_probe::run(0,host,frames);
                running.finish(&mut console)?;
                if stale.into_parts().is_ok() {return Err("service destination survived shutdown");}
                writeln!(console,"AluminOS: SMP-HOST RD-LEASE PASS home=2 bytes=65536 duplicate=rejected stopped=rejected")
                    .map_err(|_|"console")?;
                if !smp_host_probe::passed() || before!=frames.availability(){return Err("native Host work/restoration");}
                smp_host_scheduler::finish(&mut console)?;
                host.dispatch().map_err(|_|"retained primary Runtime")?;
                for cpu in 0..4{writeln!(console,"AluminOS: SMP-HOST CPU id={cpu} rounds=64 maps=64 protects=128 unmaps=64 ns={}",smp_host_probe::elapsed(cpu)).map_err(|_|"console")?;}
                writeln!(console,"AluminOS: SMP-HOST PASS cpus=4 shared=real primary-runtime=retained").map_err(|_|"console")?;
                Ok(())
            })();
            if let Err(error)=result{writeln!(console,"AluminOS: SMP-HOST FAIL {error}").ok();}
            writeln!(console,"AluminOS: TEST {}",if result.is_ok(){"PASS"}else{"FAIL"}).ok();
            console.drain().ok();board::exit(result.is_ok(),summary.psci);
        }
        #[cfg(feature="test-primary-idle-probe")]
        {
            // No Console borrow spans the actual masked timer/WFI trials.
            let console_cell=core::cell::RefCell::new(console);
            let result=primary_idle_probe::run(host,frames,&|args| {
                let mut console=console_cell.borrow_mut();
                console.write_fmt(args).ok();console.write_str("\n").ok();console.drain().ok();
            });
            let mut console=console_cell.into_inner();
            match &result {
                Ok(stats)=>for row in stats {writeln!(console,"AluminOS: PRIMARY-IDLE class-ns={} count={} p99-ns={} max-ns={} wfi={}",row.delay,row.count,row.p99,row.max,row.wfi).ok();},
                Err(error)=>{writeln!(console,"AluminOS: PRIMARY-IDLE FAIL {error}").ok();},
            }
            writeln!(console,"AluminOS: TEST {}",if result.is_ok(){"PASS"}else{"FAIL"}).ok();
            console.drain().ok();board::exit(result.is_ok(),summary.psci);
        }
        #[cfg(feature = "test-threads")]
        {
            // SAFETY: the authentic Host/Frames are retained, unwind initialization
            // completed above, and its catch scope ended before Host creation.
            // This is the sole foreground CPU, outside Host callbacks/mask guards.
            match unsafe { thread_smoke::run(host, frames) } {
                Ok(e) => writeln!(console,
                    "AluminOS: THREADS threads={} yields={} parks={} wakes={} joins={} reclaimed={} tls={} fp={} restored={}",
                    e.threads, e.yields, e.parks, e.wakes, e.joins, e.reclaimed,
                    e.tls_checks, e.fp_checks, e.dispatcher_restored).expect("serial failed"),
                Err(error) => {
                    writeln!(console, "AluminOS: THREADS failure={error:?}").ok();
                    writeln!(console, "AluminOS: TEST FAIL").ok();
                    console.drain().ok();
                    board::exit(false, summary.psci);
                }
            }
        }
        #[cfg(all(feature="test-block",not(any(feature="test-cxx-ext4",feature="native-browser-storage"))))]
        {
            #[cfg(not(any(feature="test-ext4-read",feature="test-ext4-replay")))]
            let result=block_guest::run(namespace.block.take().expect("modern test block"),frames,&mut console);
            #[cfg(all(not(feature="test-ext4-namespace"),any(feature="test-ext4-read",feature="test-ext4-replay")))]
            let result=ext4_guest::run(namespace.block.take().expect("modern ext4 test block"),&mut console);
            #[cfg(feature="test-ext4-namespace")]
            ext4_smp::run(smp_prepared,namespace.block.take().expect("modern ext4 test block"),host,frames,console,summary.psci);
            #[cfg(not(feature="test-ext4-namespace"))]
            {
            if let Err(error)=result {writeln!(console,"AluminOS: BLOCK FAIL {error}").ok();}
            writeln!(console,"AluminOS: TEST {}",if result.is_ok(){"PASS"}else{"FAIL"}).ok();
            console.drain().ok();board::exit(result.is_ok(),summary.psci);
            }
        }
        if DISPLAY_CASE {
            #[cfg(not(feature="test-input"))]
            writeln!(console, "AluminOS: DEVICES claimed={} reset={} dma-buffers={} reclaimed={}",
                namespace.devices, namespace.devices, namespace.devices, namespace.devices).expect("serial failed");
            if namespace.input_functions!=0 {
                writeln!(console, "AluminOS: PCI input functions={} modern-regions=complete", namespace.input_functions).expect("serial failed");
            }
            #[cfg(all(feature="test-input", not(any(feature="test-browser",feature="test-vkquake"))))]
            {
                writeln!(console,"AluminOS: DEVICES claimed=2 queues=4 dma=active").expect("serial failed");
                let devices=namespace.inputs.as_mut().expect("initialized native inputs");
                #[cfg(not(feature="test-text"))]
                let result=input_guest::run(host,devices,&mut console);
                #[cfg(feature="test-text")]
                let result=text_guest::run(host,devices,&mut console);
                if let Err(error)=result {
                    writeln!(console,"AluminOS: INPUT failure={error:?}").ok();
                    writeln!(console,"AluminOS: TEST FAIL").ok();console.drain().ok();board::exit(false,summary.psci);
                }
            }
            #[cfg(all(feature="test-network", not(feature="test-browser")))]
            {
                let mut seed=[0u8;8];
                arch::entropy::fill(&mut seed).expect("hardware entropy unavailable");
                let route=board::network::route(u64::from_le_bytes(seed));
                let proof=launch.as_ref().expect("launch proof");
                if let Err(error)=network_guest::run(host,namespace.network.as_mut().expect("native network device"),
                    proof.https(),route,board::network::endpoint(),board::network::wall_time,&mut console) {
                    writeln!(console,"AluminOS: NET guest failure={error:?}").ok();
                    writeln!(console,"AluminOS: TEST FAIL").ok();console.drain().ok();board::exit(false,summary.psci);
                }
            }
            #[cfg(any(feature="test-browser",feature="test-cxx"))]
            crate::application_runtime::install(host,frames,
                launch.as_ref().expect("launch proof").https(),console,summary.psci)
                .unwrap_or_else(|reason|crate::application_runtime::fatal(reason));
            #[cfg(any(all(feature="test-browser",feature="native-browser-storage"),all(feature="test-cxx",feature="test-cxx-ext4")))]
            let system_root={
                #[cfg(feature="test-input")]
                let discovered_root=namespace.discovered_root.take();
                #[cfg(not(feature="test-input"))]
                let discovered_root=None;
                discovered_root.unwrap_or_else(||ext4_mount::MountedRoot::mount(
                namespace.block.take().expect("system root transport"),namespace.block_source.take().expect("system root IRQ source"),host)
                .unwrap_or_else(|reason|application_runtime::fatal(reason)))};
            #[cfg(all(feature="test-browser",feature="test-vkquake"))]
            if launch.as_ref().expect("launch proof").application()==application::Application::IntelOffscreen {
                unsafe {cxx_guest::run(host,frames,cxx_image,
                    cxx_guest::Graphics::IntelOffscreen(namespace.intel.take().expect("selected Intel owner")),
                    system_root,smp_prepared,namespace.inputs.take().expect("system input"),
                    core::mem::take(&mut namespace.nvme))}
            }
            #[cfg(all(feature="test-browser",feature="test-vkquake"))]
            if launch.as_ref().expect("launch proof").application()==application::Application::VkQuake {
                // One boot ELF and one native ABI. The session request chooses
                // its initial application after the same device admission.
                unsafe {cxx_guest::run(host,frames,cxx_image,
                    match namespace.intel.take(){Some(gpu)=>cxx_guest::Graphics::Intel(gpu),None=>namespace.nvidia_display.take().expect("system GPU").into()},
                    system_root,smp_prepared,
                    namespace.inputs.take().expect("system input"),core::mem::take(&mut namespace.nvme))}
            }
            #[cfg(feature="test-browser")]
            {
                let mut seed = [0u8; 8];
                arch::entropy::fill(&mut seed).expect("browser hardware entropy unavailable");
                let proof = launch.as_ref().expect("browser launch proof");
                #[cfg(all(feature="test-input",feature="native-smp",feature="native-hda"))]
                crate::native_usb_audio::install(|| browser_guest::audio_thread_identity().and_then(|(id,engine)| (!engine).then_some(id)));
                // Report classified physical RAM, not a fabricated host-memory
                // size or the currently free frame count. Non-RAM holes and
                // framebuffer/MMIO reservations are excluded.
                let physical_pages = memory.entries().iter().filter(|entry| matches!(entry.type_,
                    limine::memmap::MEMMAP_USABLE | limine::memmap::MEMMAP_BOOTLOADER_RECLAIMABLE
                    | limine::memmap::MEMMAP_EXECUTABLE_AND_MODULES
                    | limine::memmap::MEMMAP_ACPI_RECLAIMABLE | limine::memmap::MEMMAP_ACPI_NVS
                )).try_fold(0u64, |total, entry| {
                    (entry.length % 4096 == 0).then_some(entry.length / 4096)
                        .and_then(|pages| total.checked_add(pages))
                }).expect("classified physical page count");
                #[cfg(feature="test-browser-nvidia")]
                let nvidia_device=|mut gpu:alloc::boxed::Box<nvidia_probe::RetainedDisplay>| {
                    gpu.install_audio(|| browser_guest::audio_thread_identity().and_then(|(id,engine)| (!engine).then_some(id)),browser_guest::audio_record).expect("NVIDIA audio owner");
                    gpu
                };
                #[cfg(feature="test-browser-mesa")]
                let gpu=if let Some(mut intel)=namespace.intel.take() {
                    let (mode,scanout)=if let Some(hdmi)=intel_application::discover_display(&intel) {
                        let scanout=intel_application::GraphicsOwner::start_outputs(&mut intel,&hdmi,true);
                        ((hdmi.0,hdmi.1),scanout)
                    } else {
                        let (dp,scanout)=intel.start_primary_dp().unwrap_or_else(||{
                            application_runtime::log_line(format_args!("AluminOS: Intel primary DisplayPort startup failed"));
                            #[cfg(all(target_arch="x86_64",feature="test-input",feature="test-network",feature="test-browser-shell",feature="test-browser-smp"))]
                            if let (Some(peer),Some(radio))=(proof.journal_peer,namespace.wifi.as_mut()) {
                                if matches!(wifi_network::early_journal(host,radio,peer,proof.journal_key.as_ref()),Ok(true)) {
                                    remote_control::reset_machine();
                                }
                            }
                            application_runtime::fatal("Intel display startup failed")
                        });
                        ((dp.mode,dp.timings),scanout)
                    };
                    Some(browser_gpu::Device::Intel(alloc::boxed::Box::new(intel),frames,mode,scanout))
                } else {
                    namespace.nvidia_display.take().map(|gpu|browser_gpu::Device::Nvidia(nvidia_device(alloc::boxed::Box::new(gpu))))
                };
                #[cfg(all(feature="test-browser-nvidia",not(feature="test-browser-mesa")))]
                let gpu=nvidia_device(alloc::boxed::Box::new(namespace.nvidia_display.take().expect("selected NVIDIA display")));
                #[cfg(feature="test-browser-mesa")]
                let display:alloc::boxed::Box<dyn aluminos_display::Display>=if let Some(native)=gpu.as_ref(){
                    let (width,height)=browser_gpu::output_layout(native).expect("native output layout").extent();
                    alloc::boxed::Box::new(browser_gpu::Geometry(aluminos_display::DisplayInfo::packed_rgba(width,height).expect("desktop geometry")))
                } else if let Some(virtio) = namespace.gpu.take() {
                    alloc::boxed::Box::new(virtio)
                } else {
                    alloc::boxed::Box::new(acpi_host::HostDisplay::new(host).expect("firmware framebuffer"))
                };
                #[cfg(all(feature="test-browser-nvidia",not(feature="test-browser-mesa")))]
                let display:alloc::boxed::Box<dyn aluminos_display::Display>=gpu;
                #[cfg(all(feature="test-gpu",not(feature="test-browser-nvidia")))]
                let display: alloc::boxed::Box<dyn aluminos_display::Display> = alloc::boxed::Box::new(namespace.gpu.take().expect("browser display"));
                #[cfg(not(feature="test-gpu"))]
                let display: alloc::boxed::Box<dyn aluminos_display::Display> = alloc::boxed::Box::new(acpi_host::HostDisplay::new(host).expect("browser display"));
                // SAFETY: authentic retained Host/Frames, ELF capture, v3 launch
                // and image-owned resource token; the actual network
                // owner transfers once. Shared boot services are already installed. No prior standalone TCP stack, foreign
                // initialization, Host callback or mask spans this entry.
                unsafe { browser_guest::run(host, frames, cxx_image, proof.https(), proof.browser_url(),
                    #[cfg(feature="native-browser-storage")] system_root,
                    proof.resources(), namespace.network.take(),
                    #[cfg(feature="test-browser-shell")] namespace.wifi.take(),
                    namespace.inputs.take().expect("browser native inputs"),
                    #[cfg(feature="native-smp")] core::mem::take(&mut namespace.nvme),
                    board::network::route(u64::from_le_bytes(seed)), board::network::endpoint(),
                    physical_pages, display,
                    #[cfg(feature="test-browser-mesa")] gpu,
                    #[cfg(feature="test-browser-audio")] namespace.audio.take(),
                    #[cfg(feature="test-browser-smp")] smp_prepared) }
            }
            #[cfg(all(feature="test-cxx", not(feature="test-browser")))]
            unsafe {
                // This runs after authenticated
                // HTTPS, outside Host callbacks/catch scopes and all masks.
                cxx_guest::run(host, frames, cxx_image,
                    #[cfg(any(feature="test-mesa-nvidia",feature="test-vkquake"))] namespace.nvidia_display.take().expect("Mesa GPU owner").into(),
                    #[cfg(feature="test-cxx-ext4")] system_root,
                    #[cfg(feature="test-cxx-threads")] smp_prepared,
                    #[cfg(feature="test-vkquake")] namespace.inputs.take().expect("application inputs"),
                    #[cfg(feature="native-smp")] core::mem::take(&mut namespace.nvme));
            }
            #[cfg(all(feature="test-gpu",not(feature="test-browser")))]
            {
                desktop::draw(namespace.gpu.as_mut().expect("native GPU display")).expect("GPU panels");
                writeln!(console, "AluminOS: GPU panels fenced=complete").expect("serial failed");
            }
            #[cfg(all(feature="test-audio",not(feature="test-browser-audio")))]
            {
                let audio=namespace.audio.as_mut().expect("native sound device");
                use aluminos_audio::{Playback,QueuedPlayback};
                let now_ns=||aluminos_acpi::host::Host::now_ns(host);
                audio.begin().expect("PCM begin");
                let mut pcm=[0i16;960];
                for period in 0..24 {
                    for frame in 0..480 {
                        let sample=if (period*480+frame)%48<24 {6000} else {-6000};
                        pcm[frame*2]=sample;pcm[frame*2+1]=-sample;
                    }
                    audio.try_write_period(&pcm).expect("PCM submit");
                    assert_eq!(audio.try_write_period(&pcm),Err(aluminos_audio::Error::Busy));
                    let deadline=now_ns()+1_000_000_000;
                    loop {
                        if let Some(done)=audio.poll_period().expect("PCM poll") {assert_eq!(done.frames,480);break;}
                        assert!(now_ns()<deadline,"PCM completion timeout");
                        core::hint::spin_loop();
                    }
                }
                writeln!(console,"AluminOS: AUDIO tone retired=24").expect("serial");
                audio.end().expect("PCM end");
                // STOP while a TX descriptor is still driver-owned, then acquire
                // completion before releasing its DMA memory. Reopen repeatedly.
                for cycle in 0..6 {
                    audio.begin().expect("discard begin");
                    audio.try_write_period(&[0;960]).expect("discard submit");
                    writeln!(console,"AluminOS: AUDIO discard submitted cycle={}",cycle).expect("serial");
                    match audio.stop(10_000) {
                        Ok(())=>writeln!(console,"AluminOS: AUDIO discard stopped cycle={}",cycle).expect("serial"),
                        Err(e)=>{writeln!(console,"AluminOS: AUDIO discard STOP error={e:?}").ok();console.drain().ok();board::exit(false,summary.psci);}
                    }
                    assert!(audio.release(100_000_000).is_err(),"released pending DMA");
                    let done=audio.discard(100_000_000).expect("discard release flush").expect("pending completion");
                    assert_eq!(done.frames,480);
                    writeln!(console,"AluminOS: AUDIO discard cycle={} pending-release=busy retired=480 released=1",cycle).expect("serial");
                }
                audio.begin().expect("reopen after discard");
                audio.write_period(&[0;960]).expect("reopened PCM");
                audio.end().expect("reopened end");
                writeln!(console,"AluminOS: AUDIO discard reopened=1 cycles=6").expect("serial");
                writeln!(console,"AluminOS: AUDIO rate=48000 channels=2 frames=11520 completed=24").expect("serial");
            }
            writeln!(console, "AluminOS: DISPLAY ready width=1024 height=768").expect("serial failed");
            writeln!(console, "AluminOS: TEST PASS").expect("serial failed");
            console.drain().expect("serial drain failed");
            // The display harness captures real scanout then explicitly quits
            // QEMU. This halt is not reported as a guest shutdown.
            #[cfg(all(feature="test-gpu",not(feature="test-browser")))]
            loop {
                use aluminos_display::Display;
                let output=namespace.gpu.as_mut().expect("GPU owner");
                if let Some(info)=output.poll_mode_change().expect("GPU mode event") {
                    let mut frame=aluminos_scene::Frame::new(info.width(),info.height(),info.pitch()).expect("mode frame");
                    for pixel in frame.bytes_mut().chunks_exact_mut(4) { pixel.copy_from_slice(&[40,80,120,255]); }
                    let image=frame.freeze().expect("mode image");
                    output.present_image(image.clone(),&[aluminos_display::DamageRect{x:0,y:0,width:info.width(),height:info.height()}]).expect("mode present");
                    if info.width()>=16 {
                    let now_ns=||aluminos_acpi::host::Host::now_ns(host);
                    let strips: alloc::vec::Vec<_>=(0..16).map(|x|aluminos_display::DamageRect {
                        x:x*(info.width()/16), y:0, width:info.width()/16, height:1 }).collect();
                    let start=now_ns();
                    for _ in 0..32 { output.present_image(image.clone(),&strips).expect("damage strips"); }
                    let elapsed=now_ns()-start;
                    writeln!(console,"AluminOS: GPU damage rects=16 frames=32 ns={elapsed}").expect("serial");
                    }
                    writeln!(console,"AluminOS: GPU mode width={} height={} fenced=complete",info.width(),info.height()).expect("serial");
                    console.drain().expect("serial drain");
                }
                core::hint::spin_loop();
            }
            #[cfg(not(all(feature="test-gpu",not(feature="test-browser"))))]
            arch::halt();
        }
    }
    #[cfg(feature = "test-memory")]
    {
        use memory_probe::{Case, PostCase};
        let mut active = active;
        let mut passed = abi_stack_aligned;
        for &selected in SELECTED_MEMORY_CASES {
            let case = match selected {
                Case::WriteText => PostCase::WriteText,
                Case::WriteRodata => PostCase::WriteRodata,
                Case::ExecuteData => PostCase::ExecuteData,
                Case::RetiredAlias => PostCase::RetiredAlias,
                _ => unreachable!(),
            };
            memory_probe::begin(&mut console, BOOT_ARCH_NAME, selected)
                .expect("serial failed");
            passed &= match arch::memory_probe::run_after_activation(&mut active, case) {
                Ok(evidence) => {
                    memory_probe::fault(&mut console, BOOT_ARCH_NAME, &evidence.record())
                        .expect("serial failed");
                    memory_probe::passed(&mut console, BOOT_ARCH_NAME, selected)
                        .expect("serial failed");
                    abi_stack_aligned
                }
                Err(error) => {
                    memory_probe::failed(&mut console, BOOT_ARCH_NAME, selected, error)
                        .expect("serial failed");
                    false
                }
            };
            if !passed { break; }
        }
        writeln!(
            console,
            "AluminOS: TEST {}",
            if passed { "PASS" } else { "FAIL" }
        )
        .expect("serial failed");
        console.drain().expect("serial drain failed");
        board::exit(passed, summary.psci)
    }
    let passed = abi_stack_aligned && !DELIBERATE_FAILURE;
    writeln!(
        console,
        "AluminOS: TEST {}",
        if passed { "PASS" } else { "FAIL" }
    )
    .expect("serial result failed");
    console.drain().expect("serial drain failed");
    board::exit(passed, summary.psci)
}

#[cfg(not(feature = "test-memory"))]
fn frame_smoke(frames: &frame_owner::Frames) {
    let mut first = frames.allocate(16, 16).expect("aligned frames");
    let mut second = frames.allocate(32, 1).expect("second frames");
    assert_eq!(first.range().start().get() % 65536, 0);
    assert!(!first.range().overlaps(second.range()));
    assert!(first.as_bytes().iter().chain(second.as_bytes()).all(|&b| b == 0));
    first.as_bytes_mut().fill(0xa5);
    second.as_bytes_mut().fill(0x5a);
    assert!(first.as_bytes().iter().all(|&b| b == 0xa5));
    assert!(second.as_bytes().iter().all(|&b| b == 0x5a));
    let released = first.range();
    drop(first);
    let reused = frames.allocate(16, 16).expect("released frames reused");
    assert_eq!(reused.range(), released);
    assert!(reused.as_bytes().iter().all(|&b| b == 0));
    assert!(second.as_bytes().iter().all(|&b| b == 0x5a));
}

#[cfg(not(feature = "test-memory"))]
fn mapping_smoke(frames: &frame_owner::Frames, active: &mut arch::memory::Active) {
    use aluminos_memory::{Mapping, MemoryKind, Permissions, VirtAddr, VirtRange};
    let first = frames.allocate(1, 1).expect("first mapped page");
    let second = frames.allocate(1, 1).expect("second mapped page");
    let roots = active.roots();
    let mapping = |va, range| Mapping::new(
        VirtRange::new(VirtAddr::new(va), 4096).unwrap(), range,
        Permissions::ReadWrite, MemoryKind::Normal,
    ).unwrap();
    let first_map = mapping(0x4000_0000, first.range());
    // SAFETY: genuine exclusive leases retain the WB RAM for these aliases.
    // No slice into either allocation is live, no other CPU/IRQ can access it,
    // and the aliases are never handed to another component. Leases remain
    // reserved permanently below because this API deliberately cannot unmap.
    unsafe { active.extend_mapping(first_map) }.expect("first additive mapping");
    // SAFETY: the same resource and exclusion contract holds. The existing VA
    // must be rejected before any descriptor change, preserving its owner.
    assert!(unsafe { active.extend_mapping(first_map) }.is_err());
    // SAFETY: disjoint owned allocation, same permanent retention contract.
    unsafe { active.extend_mapping(mapping(0x4000_1000, second.range())) }
        .expect("mapping after recoverable rejection");
    assert_eq!(active.roots(), roots);
    for (address, page, value) in [(0x4000_0000usize, &first, 0x1234_5678_9abc_def0u64),
                                 (0x4000_1000usize, &second, 0xfedc_ba98_7654_3210u64)] {
        // SAFETY: successfully published and inspected exact RW/NX mapping,
        // aligned initialized owned page, no live HHDM slice during access.
        unsafe {
            let start = core::ptr::with_exposed_provenance_mut::<u64>(address);
            start.write_volatile(value);
            start.add(511).write_volatile(!value);
            assert_eq!(start.read_volatile(), value);
            assert_eq!(start.add(511).read_volatile(), !value);
        }
        assert_eq!(&page.as_bytes()[..8], &value.to_ne_bytes());
        assert_eq!(&page.as_bytes()[4088..], &(!value).to_ne_bytes());
    }
    // The initial additive mapping API is permanent. These two explicit boot
    // reservations may never return to the pool while their aliases exist.
    core::mem::forget(first);
    core::mem::forget(second);
}

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    #[cfg(target_arch="x86_64")]
    boot_console::panic(info);
    component_runtime::panic(info)
}

#[alloc_error_handler]
fn allocation_failed(_: core::alloc::Layout) -> ! {
    component_runtime::fatal("allocation")
}

fn filesystem_smoke() {
    use aluminos_filesystem::{Filesystem, RamFilesystem};
    let mut fs = RamFilesystem::new(1024 * 1024);
    fs.create_dir("/home").expect("create directory");
    fs.create_file("/home/welcome.txt").expect("create file");
    assert_eq!(fs.write("/home/welcome.txt", 0, b"AluminOS").unwrap(), 8);
    let mut bytes = [0; 16];
    assert_eq!(fs.read("/home/welcome.txt", 0, &mut bytes).unwrap(), 8);
    assert_eq!(&bytes[..8], b"AluminOS");
    fs.truncate("/home/welcome.txt", 3).unwrap();
    assert_eq!(fs.read("/home/welcome.txt", 0, &mut bytes).unwrap(), 3);
    assert_eq!(&bytes[..3], b"Alu");
    assert_eq!(fs.read_dir("/home").unwrap().len(), 1);
    fs.remove("/home/welcome.txt").unwrap();
    fs.remove("/home").unwrap();
    assert!(fs.read_dir("/").unwrap().is_empty());
}

unsafe extern "C" {
    static __image_end: u8;
    static __requests_start: u8;
    static __text_start: u8;
    static __rodata_start: u8;
    static __data_start: u8;
}
