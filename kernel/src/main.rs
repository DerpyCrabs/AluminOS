#![no_std]
#![no_main]

use core::fmt::Write;
mod boot_memory;
mod boot_store;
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
static STACK: StackSizeRequest = StackSizeRequest::new(256 * 1024);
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
    let acpi = unsafe { aluminos_acpi::init_with_regions(rsdp, hhdm, regions) }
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
    let manifest = boot_memory::prepare(owned_image, sections, hhdm, inputs)
        .expect("invalid retained boot map");
    // SAFETY: Limine supplies image identity; all classified bootloader/image/
    // firmware RAM is retained at its original VA. The sole CPU owns this console
    // and never reinitializes or reclaims its resource. No SMP or interrupts yet.
    let active =
        match unsafe { arch::memory::takeover(manifest, owned_image, summary.spcr.unwrap()) } {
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

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    // No console may exist yet. The host timeout is a failure, never a pass.
    arch::halt()
}

unsafe extern "C" {
    static __image_end: u8;
    static __requests_start: u8;
    static __text_start: u8;
    static __rodata_start: u8;
    static __data_start: u8;
}
