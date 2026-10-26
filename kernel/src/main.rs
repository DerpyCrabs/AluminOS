#![no_std]
#![no_main]

use core::fmt::Write;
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
static STACK: StackSizeRequest = StackSizeRequest::new(64 * 1024);
#[used]
#[unsafe(link_section = ".requests_end")]
static END: RequestsEndMarker = RequestsEndMarker::new();

static mut ACPI_REGIONS: [aluminos_acpi::AcpiMemoryRegion; 128] =
    [aluminos_acpi::AcpiMemoryRegion {
        start: 0,
        length: 0,
    }; 128];

#[unsafe(no_mangle)]
extern "C" fn kernel_main(abi_stack_aligned: bool) -> ! {
    let captured = arch::boot_state::capture();
    if !BASE.is_supported() {
        arch::halt();
    }
    let hhdm = HHDM.response().expect("HHDM required").offset;
    let rsdp = (RSDP.response().expect("ACPI required").address as u64)
        .checked_sub(hhdm)
        .expect("RSDP must be an HHDM pointer");
    let image = IMAGE.response().expect("image addresses required");
    let memory = MAP.response().expect("memory map required");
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
            // Single bootstrap CPU, no aliases exposed until the array is finalized.
            unsafe {
                core::ptr::addr_of_mut!(ACPI_REGIONS)
                    .cast::<aluminos_acpi::AcpiMemoryRegion>()
                    .add(count)
                    .write(aluminos_acpi::AcpiMemoryRegion {
                        start: entry.base,
                        length: entry.length,
                    });
            }
            count += 1;
        }
    }
    // These retained Limine v6 ranges are mapped RAM; no boot memory is reclaimed.
    let regions = unsafe {
        core::slice::from_raw_parts(
            core::ptr::addr_of!(ACPI_REGIONS).cast::<aluminos_acpi::AcpiMemoryRegion>(),
            count,
        )
    };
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
    captured.report(&mut console).expect("boot diagnostics failed");
    writeln!(console, "AluminOS: boot placement image-physical={:#018x} image-virtual={:#018x} hhdm={:#018x}",
        image.physical_base, image.virtual_base, hhdm).expect("serial failed");
    // These are only the bounded, overflow-checked firmware intervals above,
    // not a complete mapping manifest or proof of full live-stack coverage.
    for region in regions {
        writeln!(console, "AluminOS: firmware-range start={:#018x} length={:#x}",
            region.start, region.length).expect("serial failed");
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
