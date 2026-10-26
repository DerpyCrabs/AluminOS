#![no_std]
#![no_main]
#![feature(alloc_error_handler)]

#[cfg(not(panic = "unwind"))]
compile_error!("component recovery requires -Cpanic=unwind and rebuilt core/alloc");

extern crate alloc;
use core::fmt::Write;
mod boot_memory;
mod boot_display;
mod boot_store;
mod component_runtime;
mod desktop;
mod heap;
#[cfg(not(feature = "test-memory"))]
mod frame_owner;
#[cfg(not(feature = "test-memory"))]
mod runtime_smoke;
#[cfg(not(feature = "test-memory"))]
mod acpi_host;
#[cfg(not(feature = "test-memory"))]
mod acpi_resources;
#[cfg(not(feature = "test-memory"))]
mod acpi_guest;
mod pci_guest;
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
static RSDP: RsdpRequest = RsdpRequest::new();
#[used]
#[unsafe(link_section = ".requests")]
static MAP: MemmapRequest = MemmapRequest::new();
#[used]
#[unsafe(link_section = ".requests")]
static IMAGE: ExecutableAddressRequest = ExecutableAddressRequest::new();
#[used]
#[unsafe(link_section = ".requests")]
static FRAMEBUFFER: FramebufferRequest = FramebufferRequest::new();
#[used]
#[unsafe(link_section = ".requests")]
// Bounded bootstrap inspection/extension call graph, see ADR0017.
static STACK: StackSizeRequest = StackSizeRequest::new(512 * 1024);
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
    assert!(PAGING.response().expect("paging response required").mode == arch::BOOT_PAGING_MODE);
    let hhdm = HHDM.response().expect("HHDM required").offset;
    let rsdp = (RSDP.response().expect("ACPI required").address as u64)
        .checked_sub(hhdm)
        .expect("RSDP must be an HHDM pointer");
    let image = IMAGE.response().expect("image addresses required");
    let memory = MAP.response().expect("memory map required");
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
    let mut console = unsafe {
        board::console(
            summary.spcr.expect("SPCR required"),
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
    }
    .expect("unsupported serial console");
    captured
        .report(&mut console)
        .expect("boot diagnostics failed");
    writeln!(
        console,
        "AluminOS: boot placement image-physical={:#018x} image-virtual={:#018x} hhdm={:#018x}",
        image.physical_base, image.virtual_base, hhdm
    )
    .expect("serial failed");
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
    let mut manifest = boot_memory::prepare_with_shared_firmware(owned_image, sections, hhdm, inputs, shared_range)
        .expect("invalid retained boot map");
    let display_boot = if DISPLAY_CASE {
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
    let active =
        match unsafe {
            match display_boot {
                Some(display) => arch::memory::takeover_display(manifest, owned_image, summary.spcr.unwrap(), display),
                None => arch::memory::takeover(manifest, owned_image, summary.spcr.unwrap()),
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
        filesystem_smoke();
        writeln!(
            console,
            "AluminOS: RAM-FS create/write/read/truncate/remove=ok"
        )
        .expect("serial failed");
        component_runtime::smoke(&mut console, summary.psci);
        // SAFETY: these are the unchanged boot inputs used for this Active.
        // All live bootstrap storage is image/firmware/bootloader memory;
        // USABLE RAM has no other allocator or references. The sole CPU has
        // interrupts masked and the image-backed heap is initialized above.
        let resources = alloc::boxed::Box::leak(alloc::boxed::Box::new(unsafe {
            frame_owner::FrameOwner::acquire(active, hhdm, owned_image, memory.entries())
        }.expect("physical frame ownership")));
        let (frames, active) = resources.split();
        let mut retained_page = frames.allocate(1, 1).expect("retained frame");
        retained_page.as_bytes_mut().fill(0x6d);
        frame_smoke(frames);
        writeln!(console, "AluminOS: FRAMES allocate/write/release/reuse=ok").expect("serial failed");
        mapping_smoke(frames, active);
        writeln!(console, "AluminOS: MAPPINGS add/reject/recover/readback=ok").expect("serial failed");
        // SAFETY: retained Active/image/firmware describe these unchanged boot
        // resources. Sole bootstrap CPU remains masked, with no other device
        // owners except the validated serial/display exclusions. All mappings
        // finish before the explicit IRQ-vector handoff; handlers only count.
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
        assert_eq!(timer.roots, active.roots());
        writeln!(console,
            "AluminOS: TIMER frequency={} first={} cancelled={} second={} cancel-ticks={}",
            timer.frequency_hz, timer.first_count, timer.cancelled_count,
            timer.second_count, timer.cancel_elapsed_ticks).expect("serial failed");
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
        assert_eq!(runtime_evidence.roots, active.roots());
        writeln!(console,
            "AluminOS: RUNTIME frequency={} baseline={} masked={} first={} second={} masked-ticks={} aliases={} roots=unchanged",
            runtime_evidence.frequency_hz, runtime_evidence.baseline_count,
            runtime_evidence.masked_count, runtime_evidence.first_count,
            runtime_evidence.second_count, runtime_evidence.masked_elapsed_ticks,
            runtime_evidence.alias_pages).expect("serial failed");
        if DISPLAY_CASE {
            use aluminos_display::DisplayOutput;
            let mut output = active.claim_display().expect("exclusive display claim");
            desktop::draw(&mut output).expect("desktop presentation");
            assert!(retained_page.as_bytes().iter().all(|&byte| byte == 0x6d));
            writeln!(console, "AluminOS: DISPLAY cache={:?} pitch={} shifts={:?}",
                output.cache_policy(), output.info().pitch(), output.info().shifts()).expect("serial failed");
        }
        let runtime = alloc::boxed::Box::leak(alloc::boxed::Box::new(runtime));
        // SAFETY: FrameOwner, Runtime and all leases are permanently retained;
        // the exclusive display borrow ended above. No other service/CPU exists.
        // Reserve the documented Host aperture and stop permanently on any error.
        let (_host, namespace) = match unsafe {
            acpi_guest::start(&HEAP, active, runtime, &mut acpi, shared_firmware,
                owned_image, memory.entries(), display_boot)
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
        if DISPLAY_CASE {
            writeln!(console, "AluminOS: DISPLAY ready width=1024 height=768").expect("serial failed");
            writeln!(console, "AluminOS: TEST PASS").expect("serial failed");
            console.drain().expect("serial drain failed");
            // The display harness captures real scanout then explicitly quits
            // QEMU. This halt is not reported as a guest shutdown.
            arch::halt();
        }
    }
    #[cfg(feature = "test-memory")]
    {
        use memory_probe::{Case, PostCase};
        let case = match SELECTED_MEMORY_CASE {
            Case::WriteText => PostCase::WriteText,
            Case::WriteRodata => PostCase::WriteRodata,
            Case::ExecuteData => PostCase::ExecuteData,
            Case::RetiredAlias => PostCase::RetiredAlias,
            _ => unreachable!(),
        };
        let mut active = active;
        memory_probe::begin(&mut console, BOOT_ARCH_NAME, SELECTED_MEMORY_CASE)
            .expect("serial failed");
        let passed = match arch::memory_probe::run_after_activation(&mut active, case) {
            Ok(evidence) => {
                memory_probe::fault(&mut console, BOOT_ARCH_NAME, &evidence.record())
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
