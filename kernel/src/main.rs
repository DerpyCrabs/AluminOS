#![no_std]
#![no_main]
#![feature(alloc_error_handler, allocator_ext)]

#[cfg(not(panic = "unwind"))]
compile_error!("component recovery requires -Cpanic=unwind and rebuilt core/alloc");

extern crate alloc;
use core::fmt::Write;
mod mesa_runtime;

mod mesa_guest;
mod mesa_gpu;
mod completion_event_abi;
mod native_application;
mod desktop_window;
mod native_window;
mod browser_gpu;
mod completion_event;
mod boot_memory;
mod application;

mod block_guest;
mod ext4_guest;
mod ext4_parallel_guest;
mod ext4_runtime;
mod ext4_smp;
mod ext4_service;
mod ext4_libc;
mod ext4_abi;
mod ext4_local;
mod ext4_channel;
static VRAM_BUDGET: local_lock::LocalLock<Option<aluminos_native_services::VramBudget>> =
    local_lock::LocalLock::new(None);
mod ext4_mount;
mod ext4_stress;
mod block_device;
mod ext4_read_contract;
mod ext4_read_diagnostic;
mod service_publication;
mod ext4_native;
mod block_fault;
mod boot_console;
mod vtd;
mod boot_journal;
mod fault_log;
mod system_power;
mod boot_display;
mod boot_https;
mod network_guest;
mod boot_store;
mod component_runtime;
mod thread_runtime;
mod personality_backend;
mod application_runtime;
mod cxx_guest;
mod browser_guest;
mod ux_trace;
mod browser_idle_counters;
mod browser_idle;
mod native_virtio_audio;
mod native_hda;
mod audio_session;
mod copy_profile;
mod browser_diagnostics;
#[path="../../arch/x86_64/memory_ops.rs"]
mod native_memory_copy;
mod mapping_benchmark;
mod memory_compare;
mod owner_ledger_smoke;
mod memory_primitives;
mod memory_fill;
mod browser_input;
use application_runtime as foreign_image;
mod thread_smoke;
mod primary_idle;
mod primary_idle_probe;
mod desktop;
mod heap;
mod heap_growth;
mod text_guest;
mod frame_owner;
mod irq_tokens;
mod runtime_smoke;
mod owned_view_smoke;
mod acpi_host;
mod acpi_resources;
mod acpi_guest;
mod pci_guest;
mod pci_device;
mod dma;
mod boot_launch;
mod boot_root;
mod hda_device;
mod intel;
mod nvidia;
use intel::*;
use nvidia::*;
mod shutdown_chord;
mod browser_resources;
mod browser_owner;
mod derpbird_controller;
mod derpbird_frames;
mod shell_native;
mod executor_wake;
mod deadline_trace;
mod browser_services;
mod browser_route;
mod native_surfaces;
mod personality_threads;
mod thread_affinity;
mod local_lock;
mod derpl_bridge;
mod browser_smp;
mod smp_runtime;
mod smp_runtime_probe;
mod deadline_probe;
mod browser_smp_probe;
mod browser_http_probe;
mod thread_records;
mod smp_record_probe;
mod smp_host_probe;
mod smp_host_scheduler;
mod smp_operation_probe;
mod smp_request_probe;
mod native_operation;
mod smp_foreign;
mod smp_network_probe;
mod native_http;
mod remote_control;
macro_rules! native_address {
    ($dll:expr, $name:expr, $($($lib:literal)|+ => { $($pattern:pat => $addr:expr,)* },)*) => {{
        let stem = $dll;
        $(if $(stem.eq_ignore_ascii_case($lib))||+ {
            return match $name {
                $($pattern => Some($addr as *const () as u64),)*
                _ => None,
            };
        })*
        None
    }};
}
mod win64_crt;
mod win64_heap;
mod file_cache;
pub mod folio_pool;
mod vfs_cache;
mod win64_page_cache;
mod win64_va_slab;
mod win64_runtime;
mod win64_extended;
mod win64_crypto;
mod win64_locale_ansi;
mod win64_sync_once;
mod win64_overlapped;
mod win64_sysinfo_fs;
mod win64_sysapi;
mod win64_security;
mod win64_jobs;
mod win64_isolated;
mod win64_winhttp;
mod win64_audio;
mod win64_registry;
mod win64_gdi;
mod win64_winsock;
mod win64_shell_net;
mod win64_user_gdi_ext;
mod win64_desktop_ext;
mod win64_gui_compat;
mod win64_dwrite;
mod win64_installer;
mod win64_multiprocess;
mod linux_vm;
mod linux_runtime;
mod linux_tmpfs;
mod browser_http;
mod smp_http_probe;
mod smp_executor_probe;
mod smp_reservation_probe;
mod worker_panic;
mod device_smoke;
mod input_device;
mod ps2_device;
mod lpss_i2c_device;
mod usb_device;
mod nvme_block;
mod nvme_device;
mod nvme_service;
mod nvme_storage;
mod usb_storage;
mod usb_network;
mod wifi_network;
mod usb_audio;
mod native_usb_audio;
mod usb_storage_probe;
mod usb_service;
mod virtio_device;
mod iwlwifi_device;
mod net_device;
mod input_handoff;
mod input_guest;
#[global_allocator]
static HEAP: heap::BootstrapHeap = heap::BootstrapHeap::with_cpu_identity(arch::runtime::current_cpu_index);
mod memory_probe;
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
#[used]
#[unsafe(link_section = ".requests")]
static EXECUTABLE: ExecutableFileRequest = ExecutableFileRequest::new();
#[used]
#[unsafe(link_section = ".requests")]
static FRAMEBUFFER: FramebufferRequest = FramebufferRequest::new();
#[used]
#[unsafe(link_section = ".requests")]
// Bounded bootstrap inspection/extension call graph, see ADR0017.
// One shared bootstrap stack covers the full browser and Mesa startup path.
static STACK: StackSizeRequest = StackSizeRequest::new(8*1024*1024);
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
    let firmware_display = board::early_display(|| boot_display::discover(&FRAMEBUFFER, hhdm, memory.entries()).ok());
    let launch = boot_launch::capture();
    let handoff=launch.as_ref().and_then(boot_launch::Verified::input_handoff);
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
    let mut console = board::select_console(serial_console);
    captured
        .report(&mut console)
        .expect("boot diagnostics failed");
    writeln!(
        console,
        "AluminOS: boot placement image-physical={:#018x} image-virtual={:#018x} hhdm={:#018x}",
        image.physical_base, image.virtual_base, hhdm
    )
    .expect("serial failed");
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
    assert!(abi_stack_aligned, "kernel entry ABI stack misaligned");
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
    let dma_wc = launch.as_ref().and_then(boot_launch::Verified::intel_gpu).filter(|_|board::intel_media_present()).map(|_| {
        const MEDIA_BYTES: u64 = 16 * 4096;
        // Reserve a prefix of ordinary available RAM before building the HHDM.
        // The media CTB, LRC, HWSP, fence and ring fit in sixteen pages.
        let entry = memory.entries().iter().filter(|e| e.type_ == limine::memmap::MEMMAP_USABLE
            && e.base >= 0x100000 && e.length > MEDIA_BYTES && e.base < (1 << 40) - MEDIA_BYTES)
            .max_by_key(|e| e.length).expect("media DMA control RAM");
        // Keep most of the extent for ordinary WB allocations. On 64 GiB systems,
        // up to 6 GiB of WC backing prevents large D3D12/Vulkan host-visible
        // pools from overflowing into CPU-snooped PAT[3].
        let bytes = (entry.length / 8).min(6144 << 20).min((1 << 40) - entry.base)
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
    let diagnostic = launch.as_ref().expect("verified boot request").diagnostic;
    browser_diagnostics::select_boot_diagnostic(diagnostic);
    diagnostic.activate_browser_profile();
    if browser_diagnostics::BrowserProfile::IdleCounters.selected() { arch::smp::enable_idle_timing(); }
    let display_boot = firmware_display.or_else(|| {
        if diagnostic == browser_diagnostics::Diagnostic::Display {
            boot_display::discover(&FRAMEBUFFER, hhdm, memory.entries()).ok()
        } else { None }
    });
    if let Some(display) = display_boot {
        manifest.insert(display.page_mapping()).expect("framebuffer overlaps retained memory");
    }
    let pre_probe = match diagnostic {
        browser_diagnostics::Diagnostic::MemoryPre(case) => Some((case, &mut console)),
        _ => None,
    };
    // SAFETY: Limine supplies image identity; all classified bootloader/image/
    // firmware RAM is retained at its original VA. The sole CPU owns this console
    // and never reinitializes or reclaims its resource. No SMP or interrupts yet.
    let mut active =
        match unsafe {
            arch::memory::takeover(manifest, owned_image, summary.spcr, display_boot, pre_probe, !diagnostic.post_probes().is_empty())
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
    if launch.as_ref().and_then(|v| v.watchdog_seconds).is_some() {
        arch::arm_early_trial_reset(acpi.fadt());
    }
    for &case in diagnostic.post_probes() {
        let id = case.id();
        memory_probe::begin(&mut console, BOOT_ARCH_NAME, id).expect("serial failed");
        let evidence = arch::memory_probe::run_after_activation(&mut active, case)
            .unwrap_or_else(|error| {
                memory_probe::failed(&mut console, BOOT_ARCH_NAME, id, error).expect("serial failed");
                panic!("post-activation memory diagnostic: {error:?}");
            });
        memory_probe::fault(&mut console, BOOT_ARCH_NAME, &evidence.record()).expect("serial failed");
        memory_probe::passed(&mut console, BOOT_ARCH_NAME, id).expect("serial failed");
    }
    let topology = aluminos_acpi::interrupts::Madt::parse(acpi.madt()).expect("MADT records");
    if let Some(bytes) = acpi.gtdt() {
        aluminos_acpi::interrupts::Gtdt::parse(bytes).expect("GTDT timer fields");
    }
    writeln!(console, "AluminOS: ACPI interrupt records={} gtdt={} iort={}",
        topology.entries().count(), acpi.gtdt().is_some(), acpi.iort().is_some()).expect("serial failed");
    {
        // SAFETY: Active retains the validated whole image. The static heap and
        // its metadata are in that image's permanently retained RW/NX data.
        // This sole bootstrap CPU has interrupts masked and never allocates in
        // exception handlers. No other alias accesses the private heap arena.
        unsafe { HEAP.init(owned_image.virtual_start, owned_image.virtual_end) }
            .expect("heap initialization failed");
        // SAFETY: owned takeover complete, sole CPU, interrupts masked; no FP owner.
        unsafe { PREPARE_COMPONENT_UNWIND() };
        if diagnostic == browser_diagnostics::Diagnostic::DeliberateFail {
            writeln!(console, "AluminOS: deliberate failure requested").expect("serial failed");
            writeln!(console, "AluminOS: TEST FAIL").expect("serial failed");
            console.drain().expect("serial drain failed");
            board::exit(false, summary.psci);
        }
        if matches!(diagnostic, browser_diagnostics::Diagnostic::ComponentRestart | browser_diagnostics::Diagnostic::ComponentFatal) {
            filesystem_smoke();
            writeln!(
                console,
                "AluminOS: RAM-FS create/write/read/truncate/remove=ok"
            )
            .expect("serial failed");
            component_runtime::smoke(&mut console, summary.psci, diagnostic == browser_diagnostics::Diagnostic::ComponentFatal);
        }
        // SAFETY: these are the unchanged boot inputs used for this Active.
        // All live bootstrap storage is image/firmware/bootloader memory;
        // USABLE RAM has no other allocator or references. The sole CPU has
        // interrupts masked and the image-backed heap is initialized above.
        let resources = alloc::boxed::Box::leak(alloc::boxed::Box::new(unsafe {
            frame_owner::FrameOwner::acquire(active, hhdm, owned_image, memory.entries(),dma_wc)
        }.expect("physical frame ownership")));
        let (frames, active) = resources.split();
        folio_pool::init(frames);
        // HEAP.init above authenticated and initialized the retained image arena.
        // Runtime intentions/free-VA metadata can now grow with actual memory;
        // bootstrap arrays and descriptor publication journals remain intact.
        active.enable_memory_backed_metadata().expect("runtime mapping metadata");
        {
            // SAFETY: authentic permanently retained Frames, initialized global
            // allocator, sole bootstrap CPU still masked before Runtime/Host.
            // Native surface ownership keeps both raster stores and overlapping
            // resize generations in the OS heap. Provision that shared resource
            // domain explicitly; the C++ allocator's separate owned mappings do
            // not provide storage to Rust Vec/Arc allocations.
            // Recovery currently bounds captured journal + replay output at 64 + 16 MiB.
            // Grow in two stages so the 8 MiB bootstrap arena only prepares
            // metadata for the initial 128 MiB region; larger regions then draw
            // their bitmap/index metadata from the expanded 136 MiB heap.
            const BASE_GROWTH: usize = 128 * 1024 * 1024;
            const MAX_REGION_GROWTH: usize = 512 * 1024 * 1024;
            const CONTIGUOUS_RESERVE_PAGES: u64 =
                256 * 1024 * 1024 / aluminos_memory::PAGE_SIZE;
            let mut growth = BASE_GROWTH;
            unsafe {
                heap_growth::grow(&HEAP, frames, BASE_GROWTH, false)
                    .expect("owned heap growth");
                let (_, free_pages, largest_pages) = frames.availability();
                let target = initial_heap_growth(free_pages, largest_pages);
                while growth < target {
                    let (_, _, cur_largest) = frames.availability();
                    let remaining = target - growth;
                    // First extra step brings total to 512 MiB (384 MiB chunk);
                    // subsequent steps add up to 512 MiB per region so each
                    // region's bitmap/segment-tree metadata stays compact.
                    let step = if growth < MAX_REGION_GROWTH {
                        remaining.min(MAX_REGION_GROWTH - growth)
                    } else {
                        remaining.min(MAX_REGION_GROWTH)
                    };
                    let step_pages = (step as u64) / aluminos_memory::PAGE_SIZE;
                    if cur_largest < step_pages.saturating_add(CONTIGUOUS_RESERVE_PAGES) {
                        break;
                    }
                    if heap_growth::grow(&HEAP, frames, step, false).is_err() {
                        break;
                    }
                    growth += step;
                }
            }
            writeln!(console, "AluminOS: HEAP capacity={} growth={growth}", HEAP.capacity_bytes()).expect("serial failed");
        }
        let bootstrap_probe = diagnostic == browser_diagnostics::Diagnostic::Bootstrap;
        let retained_page = bootstrap_probe.then(|| {
            let mut page = frames.allocate(1, 1).expect("retained frame");
            page.as_bytes_mut().fill(0x6d);
            page
        });
        if bootstrap_probe {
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
            arch::runtime::Runtime::initialize(active, &acpi, owned_image, memory.entries(),
                browser_diagnostics::qualify_cpu_irqs() || diagnostic == browser_diagnostics::Diagnostic::Bootstrap)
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
        if bootstrap_probe {
            // SAFETY: same permanently retained Active/Runtime and exclusive frame
            // pool; no application callbacks, live display borrow or other CPU.
            // The smoke retains every new alias backing even on failure.
            let runtime_evidence = match unsafe { runtime_smoke::run(frames, active, &mut runtime) } {
                Ok(evidence) => evidence,
                Err(error) => {
                    writeln!(console, "AluminOS: RUNTIME failure={error}").ok();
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
            writeln!(console,"AluminOS: OWNED-VIEWS aligned=262144 bytes=12288 read/write/unmap/reuse=ok").expect("serial failed");
            if arch::memory::owned::PREFERRED_ALIGNMENT_PAGES>1 {
                writeln!(console,"AluminOS: OWNED-VIEWS blocks=2 retained-l3-pages=512 tail-pages=1 ro/rw/unmap/backing/report=ok").expect("serial failed");
            }
        }
        if let Some(page) = retained_page {
            assert!(page.as_bytes().iter().all(|&byte| byte == 0x6d));
        }
        if matches!(diagnostic, browser_diagnostics::Diagnostic::SmpMemory | browser_diagnostics::Diagnostic::SmpTopology | browser_diagnostics::Diagnostic::SmpScheduler | browser_diagnostics::Diagnostic::SmpPersonality) {
            // SAFETY: all primary mapping tests have completed; no AP has been
            // released. The memory image serializes all subsequent table changes
            // and admits the initialized heap; Host/application services remain closed.
            let result = unsafe { arch::smp::exercise(active, &runtime, &acpi, frames, &mut console) };
            if let Err(error) = result { writeln!(console, "AluminOS: SMP FAIL {error}").ok(); }
            writeln!(console, "AluminOS: TEST {}", if result.is_ok() {"PASS"} else {"FAIL"}).ok();
            console.drain().ok();
            board::exit(result.is_ok(), summary.psci);
        }
        // SAFETY: authentic retained owners, no MP release; Host takes ownership
        // next and no mapping mutation runs while secondaries later join.
        let smp_prepared=unsafe{arch::smp::prepare(active,&runtime,&acpi,frames,4096)}.expect("Host SMP preparation");
        if diagnostic == browser_diagnostics::Diagnostic::Display && display_boot.is_some_and(|display| {
            let info = display.info();
            (info.width(), info.height()) == (1024, 768)
        }) {
            boot_console::release_screen();
            use aluminos_display::DisplayOutput;
            let output = active.claim_display().expect("exclusive display claim");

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
                owned_image, memory.entries(), display_boot, frames, launch.as_ref().expect("launch proof"), true, handoff.as_ref(), &mut console)
        } {
            Ok(result) => result,
            Err(error) => {
                if matches!(error, acpi_guest::Error::Start(..) | acpi_guest::Error::Roots(..) | acpi_guest::Error::Firmware(..)) {
                    let mut firmware_log = [0u8; 4096];
                    let used = aluminos_acpi::diagnostic_log(&mut firmware_log);
                    writeln!(console, "AluminOS: ACPI diagnostic begin").ok();
                    if let Ok(log) = core::str::from_utf8(&firmware_log[..used]) {
                        console.write_str(log).ok();
                    }
                    writeln!(console, "AluminOS: ACPI diagnostic end").ok();
                }
                writeln!(console, "AluminOS: ACPI runtime failure={error:?}").ok();
                writeln!(console, "AluminOS: TEST FAIL").ok();
                console.drain().ok();
                board::exit(false, summary.psci);
            }
        };
        writeln!(console, "AluminOS: ACPI namespace roots={} memory-windows={} bus-windows={} pci-reads={}",
            namespace.roots, namespace.memory_windows, namespace.bus_windows, namespace.pci_reads).expect("serial failed");
        writeln!(console, "AluminOS: PCI inventory roots={} buses={} functions={} reads={}",
            namespace.inventory.roots, namespace.inventory.buses, namespace.inventory.functions, namespace.inventory.reads).expect("serial failed");
        if diagnostic == browser_diagnostics::Diagnostic::NvidiaRetained {
            use aluminos_display::Display;
            let mut output=namespace.nvidia_display.take().expect("retained NVIDIA display");
            output.qualify_audio().expect("retained HDA restart");
            output.create_render_queue().expect("retained GR create");
            let info=output.info();
            let mut frame=aluminos_scene::Frame::new(info.width(),info.height(),info.pitch()).expect("retained frame");
            for pixel in frame.bytes_mut().chunks_exact_mut(4) {pixel.copy_from_slice(&[32,40,48,255]);}
            let (initial_uploads,initial_readbacks,_)=output.copy_evidence();
            let (mut total_ns,mut max_ns)=(0u64,0u64);
            for index in 0..1026u32 {
                // Change one pixel, not a flashing full-screen pattern. Full
                // upload/readback still verifies both buffers across ring wrap.
                frame.bytes_mut()[..4].copy_from_slice(&[32,index as u8,48,255]);
                let image=frame.freeze().expect("retained image");
                let damage=[aluminos_display::DamageRect {x:0,y:0,width:info.width(),height:info.height()}];
                output.present_image(image.clone(),&damage).expect("retained presentation");
                frame=image.try_into_frame().expect("completed source released");
                let (_,_,elapsed)=output.copy_evidence();
                total_ns+=elapsed;
                max_ns=max_ns.max(elapsed);
                assert_eq!(output.render_completion().expect("retained GR completion"),index+1);
            }
            let (final_uploads,final_readbacks,_)=output.copy_evidence();
            let uploads=final_uploads-initial_uploads;
            let verified=final_readbacks-initial_readbacks;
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
            output.qualify_render_views().expect("retained GPU virtual-address views");
            output.qualify_render_vram().expect("retained GPU VRAM ownership");
            output.qualify_render_compressed().expect("retained GPU compressed VRAM");
            writeln!(console,"AluminOS: NVIDIA retained-vram views=verified tiled=verified raw-compressed=verified").expect("serial");
            writeln!(console,"AluminOS: NVIDIA retained-memory allocations=12 cpu-map=direct commands=resident free-reuse=verified stale=denied").expect("serial");
            writeln!(console,"AluminOS: NVIDIA retained mode={}x{} frames=1026 source-release=verified lifetime=after-prepare",info.width(),info.height()).expect("serial");
            writeln!(console,"AluminOS: NVIDIA retained-gr class=c797 vm=independent submissions=1026 ce-scanout=coexisting").expect("serial");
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
        if matches!(diagnostic,browser_diagnostics::Diagnostic::NvidiaInventory | browser_diagnostics::Diagnostic::NvidiaCompute) {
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
            if diagnostic == browser_diagnostics::Diagnostic::NvidiaCompute {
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
            writeln!(console,"AluminOS: TEST PASS").expect("serial");
            console.drain().expect("serial drain");
            board::exit(true,summary.psci);
        }
        writeln!(console, "AluminOS: DMA namespace roots={} nodes={} definitions={} coherent={}",
            namespace.roots, namespace.dma_nodes, namespace.dma_definitions, namespace.dma_coherent).expect("serial failed");
        let mut diagnostic_display=None;
        if diagnostic == browser_diagnostics::Diagnostic::SmpForeign {
        // SAFETY: fresh retained native Host, immutable candidate image and boot
        // trust/time; MP preparation has not released any secondary yet.
        unsafe { smp_foreign::run(smp_prepared,host,frames,cxx_image,launch.as_ref().expect("foreign launch proof").https(),namespace.network.take().expect("SMP native network"),namespace.inputs.take().expect("SMP native inputs"),namespace.take_display(host),console,summary.psci) }
        }
        if matches!(diagnostic, browser_diagnostics::Diagnostic::SmpRuntime | browser_diagnostics::Diagnostic::SmpDeadlines) {
            let cpus=smp_prepared.cpu_count();
            let deadlines = diagnostic == browser_diagnostics::Diagnostic::SmpDeadlines;
            let hooks = if deadlines { deadline_probe::initialize(cpus) } else { smp_runtime_probe::initialize(cpus) };
            writeln!(console,"AluminOS: SMP BEGIN cpus={cpus}").expect("console");
            // SAFETY: authentic retained Host/MP owners before any AP release;
            // only safe native probe hooks, no browser or foreign state.
            let running=unsafe{smp_runtime::start(smp_prepared,host,hooks)}.unwrap_or_else(|_|component_runtime::fatal("native SMP runtime failure"));
            writeln!(console,"AluminOS: SMP ONLINE cpus={cpus} mask={:#x}",smp_runtime::ready_mask()).expect("console");
            if deadlines { deadline_probe::run(running,host,frames,console,summary.psci) }
            smp_runtime_probe::run(running,host,frames,console,summary.psci)
        }
        if let browser_diagnostics::Diagnostic::PrimaryIdle {legacy,activity} = diagnostic {
            // No Console borrow spans the actual masked timer/WFI trials.
            let console_cell=core::cell::RefCell::new(&mut console);
            let result=primary_idle_probe::run(host,frames,legacy,activity,&|args| {
                let mut console=console_cell.borrow_mut();
                console.write_fmt(args).ok();console.write_str("\n").ok();console.drain().ok();
            });
            let console=console_cell.into_inner();
            match &result {
                Ok(stats)=>for row in stats {writeln!(console,"AluminOS: PRIMARY-IDLE class-ns={} count={} p99-ns={} max-ns={} wfi={}",row.delay,row.count,row.p99,row.max,row.wfi).ok();},
                Err(error)=>{writeln!(console,"AluminOS: PRIMARY-IDLE FAIL {error}").ok();},
            }
            if result.is_err() {console.drain().ok();board::exit(false,summary.psci); }
            writeln!(console,"AluminOS: PRIMARY-IDLE completed before-ap-release=true").expect("serial");
        }
        if diagnostic == browser_diagnostics::Diagnostic::Threads {
            // SAFETY: the authentic Host/Frames are retained, unwind initialization
            // completed above, and its catch scope ended before Host creation.
            // This is the sole foreground CPU, outside Host callbacks/mask guards.
            match unsafe { thread_smoke::run(host, frames) } {
                Ok(e) => writeln!(console,
                    "AluminOS: THREADS threads={} yields={} parks={} wakes={} joins={} reclaimed={} tls={} fp={} restored={}",
                    e.threads, e.yields, e.parks, e.wakes, e.joins, e.reclaimed,
                    e.tls_checks, e.fp_checks, e.dispatcher_restored).expect("serial failed"),
                Err(error) => {
                    writeln!(console, "AluminOS: THREADS failure={error}").ok();
                    writeln!(console, "AluminOS: TEST FAIL").ok();
                    console.drain().ok();
                    board::exit(false, summary.psci);
                }
            }
        }

        {
            if namespace.input_functions!=0 {
                writeln!(console, "AluminOS: PCI input functions={} modern-regions=complete", namespace.input_functions).expect("serial failed");
            }
            if diagnostic == browser_diagnostics::Diagnostic::Audio {
                let (audio,_)=namespace.audio.as_mut().expect("native sound device");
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
            if matches!(diagnostic, browser_diagnostics::Diagnostic::Display | browser_diagnostics::Diagnostic::Gpu) {
                let output = namespace.gpu.as_mut().expect("display diagnostic requires virtio scanout");
                desktop::draw(output).expect("GPU panels");
                writeln!(console, "AluminOS: GPU panels fenced=complete").expect("serial");
                desktop::wait_for_capture(host, output, namespace.inputs.as_mut().expect("display diagnostic input"), &mut console).expect("capture panels");
            }
            if matches!(diagnostic, browser_diagnostics::Diagnostic::Input | browser_diagnostics::Diagnostic::Text) {
                let display=diagnostic_display.insert(namespace.take_display(host));
                let devices = namespace.inputs.as_mut().expect("initialized native inputs");
                let passed = match diagnostic {
                    browser_diagnostics::Diagnostic::Text => text_guest::run(host, devices, display.as_mut(), &mut console)
                        .inspect_err(|error| { writeln!(console, "AluminOS: TEXT failure={error}").ok(); }).is_ok(),
                    _ => input_guest::run(host, devices, display.as_mut(), &mut console)
                        .inspect_err(|error| { writeln!(console, "AluminOS: INPUT failure={error}").ok(); }).is_ok(),
                };
                if !passed {
                    writeln!(console, "AluminOS: TEST FAIL").ok();
                    console.drain().ok();
                    board::exit(false, summary.psci);
                }
            }
            if diagnostic == browser_diagnostics::Diagnostic::Network {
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
            crate::application_runtime::install(host,frames,
                launch.as_ref().expect("launch proof").https(),console,summary.psci)
                .unwrap_or_else(|reason|crate::application_runtime::fatal(reason));
            let system_root={
                let discovered_root=namespace.discovered_root.take();
                discovered_root.unwrap_or_else(||ext4_mount::MountedRoot::mount(
                namespace.block.take().expect("system root transport"),namespace.block_source.take().expect("system root IRQ source"),host,ext4_mount::clean_cache_limit(diagnostic))
                .unwrap_or_else(|reason|application_runtime::fatal(reason)))};
            let application=launch.as_ref().expect("launch proof").application();
            use browser_diagnostics::Diagnostic;
            let native=match diagnostic {
                Diagnostic::Program(program)=>Some(cxx_guest::Application::Program(program)),
                Diagnostic::MesaCompiler=>Some(cxx_guest::Application::Mesa{gpu:None,skia:false}),
                Diagnostic::MesaNvidia|Diagnostic::SkiaNvidia=>Some(cxx_guest::Application::Mesa{
                    gpu:Some(namespace.nvidia_display.take().expect("selected Mesa NVIDIA device")),skia:diagnostic==Diagnostic::SkiaNvidia}),
                _ if application==application::Application::IntelOffscreen=>Some(cxx_guest::Application::IntelOffscreen(namespace.intel.take().expect("selected Intel owner"))),
                _ if application==application::Application::VkQuake=>Some(match namespace.intel.take() {
                    Some(gpu)=>cxx_guest::Application::Intel(gpu),
                    None=>namespace.nvidia_display.take().expect("system GPU").into(),
                }),
                _=>None,
            };
            if let Some(hda)=namespace.hda.take() {
                let admission: native_hda::Admission=if native.is_some(){
                    || smp_runtime::homes().current().ok().map(|home|home.current_id())
                }else{browser_guest::audio_worker};
                let report: native_hda::Report = if native.is_some() {
                    |args| application_runtime::record(format_args!("HDA {args}"))
                } else {
                    browser_guest::audio_record
                };
                native_hda::install_platform(hda,admission,report)
                    .expect("platform HDA output");
            }
            if let Some(native)=native {
                // SAFETY: this is the shared boot image and its retained host, device,
                // filesystem and SMP owners, before entering any native application.
                unsafe {cxx_guest::run(host,frames,cxx_image,native,system_root,smp_prepared,
                    namespace.inputs.take().expect("system input"),core::mem::take(&mut namespace.nvme))}
            }
            {
                let mut seed = [0u8; 8];
                arch::entropy::fill(&mut seed).expect("browser hardware entropy unavailable");
                let proof = launch.as_ref().expect("browser launch proof");
                crate::native_usb_audio::install(browser_guest::audio_worker);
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
                let nvidia_device=|mut gpu:alloc::boxed::Box<nvidia_probe::RetainedDisplay>| {
                    gpu.install_audio(browser_guest::audio_worker,browser_guest::audio_record).expect("NVIDIA audio owner");
                    gpu
                };
                let gpu=if let Some(mut intel)=namespace.intel.take() {
                    let (mode,scanout)=intel_application::GraphicsOwner::start_outputs(&mut intel,true)
                        .unwrap_or_else(||{
                            application_runtime::log_line(format_args!("AluminOS: Intel primary DisplayPort startup failed"));
                            if let (Some(peer),Some(radio))=(proof.journal_peer,namespace.wifi.as_mut()) {
                                if matches!(wifi_network::early_journal(host,radio,peer,proof.journal_key.as_ref()),Ok(true)) {
                                    system_power::reset_machine();
                                }
                            }
                            application_runtime::fatal("Intel display startup failed")
                        });
                    Some(browser_gpu::Device::Intel(alloc::boxed::Box::new(intel),frames,mode,scanout))
                } else {
                    namespace.nvidia_display.take().map(|gpu|browser_gpu::Device::Nvidia(nvidia_device(alloc::boxed::Box::new(gpu))))
                };
                let display:alloc::boxed::Box<dyn aluminos_display::Display>=if let Some(native)=gpu.as_ref(){
                    let (width,height)=browser_gpu::output_layout(native).expect("native output layout").extent();
                    alloc::boxed::Box::new(browser_gpu::Geometry(aluminos_display::DisplayInfo::packed_rgba(width,height).expect("desktop geometry")))
                } else { diagnostic_display.unwrap_or_else(||namespace.take_display(host)) };
                // SAFETY: authentic retained Host/Frames, ELF capture, v3 launch
                // and image-owned resource token; the actual network
                // owner transfers once. Shared boot services are already installed. No prior standalone TCP stack, foreign
                // initialization, Host callback or mask spans this entry.
                unsafe { browser_guest::run(host, frames, cxx_image, proof.https(), proof.browser_url(), proof.diagnostic,
                    system_root,namespace.fixture.take(),
                    proof.resources(), namespace.network.take(),
                    namespace.wifi.take(),
                    namespace.inputs.take().expect("browser native inputs"),
                    core::mem::take(&mut namespace.nvme),
                    board::network::route(u64::from_le_bytes(seed)), proof.fixture_endpoint.unwrap_or_else(board::network::endpoint),
                    physical_pages, display,
                    gpu,
                    namespace.audio.take(),
                    smp_prepared,
                    proof.journal_peer,
                    proof.journal_key) }
            }

        }
    }

}

fn initial_heap_growth(free_pages: u64, largest_pages: u64) -> usize {
    const MIB: usize = 1024 * 1024;
    const PAGES_PER_MIB: u64 = MIB as u64 / aluminos_memory::PAGE_SIZE;

    // Larger tiers leave at least 256 MiB for contiguous boot allocations
    // while keeping each BootstrapHeap region <= 512 MiB so its bitmap/index
    // metadata stays within L3.
    if free_pages >= 16 * 1024 * PAGES_PER_MIB && largest_pages >= 768 * PAGES_PER_MIB {
        1024 * MIB
    } else if free_pages >= 6 * 1024 * PAGES_PER_MIB && largest_pages >= 512 * PAGES_PER_MIB {
        256 * MIB
    } else {
        128 * MIB
    }
}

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
    boot_console::panic(info);
    component_runtime::panic(info)
}

#[alloc_error_handler]
fn allocation_failed(layout: core::alloc::Layout) -> ! {
    boot_journal::record_reason(format_args!(
        "AluminOS: kernel-heap-oom size={} align={} capacity={}",
        layout.size(), layout.align(), HEAP.capacity_bytes()
    ));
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
