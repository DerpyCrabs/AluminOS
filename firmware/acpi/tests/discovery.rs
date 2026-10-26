//! Each fixture runs in a separate process because initialization is one-shot.
use aluminos_acpi::{
    AcpiMemoryRegion, AddressSpace, Error, MAX_REGIONS, SerialKind, init_with_regions,
};

fn checksum(b: &mut [u8], index: usize) {
    b[index] = 0;
    b[index] = 0u8.wrapping_sub(b.iter().fold(0u8, |a, b| a.wrapping_add(*b)));
}
fn table(signature: &[u8; 4], len: usize) -> Vec<u8> {
    let mut b = vec![0; len];
    b[..4].copy_from_slice(signature);
    b[4..8].copy_from_slice(&(len as u32).to_le_bytes());
    b[8] = 6;
    b
}
#[test]
fn discovery_matrix() {
    for case in [
        "no-spcr",
        "interrupt-tables",
        "bad-gtdt-length",
        "bad-iort-length",
        "spcr",
        "missing-madt",
        "missing-mcfg",
        "missing-fadt",
        "bad-spcr-gas",
        "bad-spcr-checksum",
        "bad-rsdp-checksum",
        "bad-xsdt-checksum",
        "outside-ram",
        "bad-madt-entry",
        "bad-mcfg-length",
        "bad-table-length",
        "capacity-exhausted",
        "region-capacity",
        "empty-regions",
        "invalid-region",
    ] {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "fixture_process", "--nocapture"])
            .env("ACPI_FIXTURE_CASE", case)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{case}:\n{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}
#[test]
fn fixture_process() {
    let Ok(case) = std::env::var("ACPI_FIXTURE_CASE") else {
        return;
    };
    // Synthetic physical addresses are offsets in this permanent RAM arena.
    let ram = Box::leak(vec![0u8; 65536].into_boxed_slice());
    let offset = ram.as_ptr() as u64;
    let mut regions = vec![AcpiMemoryRegion {
        start: 0x100,
        length: 0xff00,
    }];
    let mut madt = table(b"APIC", if case == "bad-madt-entry" { 46 } else { 44 });
    if case == "bad-madt-entry" {
        madt[45] = 0;
    }
    let mcfg = table(b"MCFG", if case == "bad-mcfg-length" { 45 } else { 60 });
    let mut fadt = table(b"FACP", 276);
    fadt[129] = 3;
    fadt[140..148].copy_from_slice(&0x900u64.to_le_bytes()); // DSDT
    let dsdt = table(b"DSDT", 36);
    let mut spcr = table(b"SPCR", 80);
    spcr[8] = 2;
    spcr[36] = 3;
    spcr[40] = if case == "bad-spcr-gas" { 2 } else { 0 };
    spcr[41] = 32;
    spcr[43] = 3;
    // Intentionally outside RAM: discovery must never try mapping UART MMIO.
    spcr[44..52].copy_from_slice(&0x9000000u64.to_le_bytes());
    let mut entries = Vec::new();
    if matches!(case.as_str(), "interrupt-tables" | "bad-gtdt-length" | "bad-iort-length") {
        let mut gtdt = table(b"GTDT", if case == "bad-gtdt-length" { 95 } else { 96 });
        gtdt[8] = 2;
        let iort = table(b"IORT", if case == "bad-iort-length" { 47 } else { 48 });
        for (addr, mut bytes) in [(0xa00, gtdt), (0xb00, iort)] {
            checksum(&mut bytes, 9);
            ram[addr..addr + bytes.len()].copy_from_slice(&bytes);
            entries.push(addr as u64);
        }
    }
    for (sig, addr, mut bytes) in [
        ("madt", 0x300, madt),
        ("mcfg", 0x400, mcfg),
        ("fadt", 0x500, fadt),
        ("spcr", 0x700, spcr),
        ("dsdt", 0x900, dsdt),
    ] {
        if case == format!("missing-{sig}") || (case == "no-spcr" && sig == "spcr") {
            continue;
        }
        if case == "bad-table-length" && sig == "spcr" {
            bytes[4..8].copy_from_slice(&35u32.to_le_bytes());
        }
        checksum(&mut bytes, 9);
        if case == "bad-spcr-checksum" && sig == "spcr" {
            bytes[10] ^= 1;
        }
        ram[addr..addr + bytes.len()].copy_from_slice(&bytes);
        if sig != "dsdt" {
            entries.push(addr as u64);
        }
    }
    if case == "outside-ram" {
        entries.push(0x9000000);
    }
    if case == "capacity-exhausted" {
        for i in 0..400 {
            let addr = 0x2000 + i * 40;
            let mut bytes = table(b"SSDT", 36);
            checksum(&mut bytes, 9);
            ram[addr..addr + 36].copy_from_slice(&bytes);
            entries.push(addr as u64);
        }
    }
    let mut xsdt = table(b"XSDT", 36 + 8 * entries.len());
    for (i, addr) in entries.iter().enumerate() {
        xsdt[36 + i * 8..44 + i * 8].copy_from_slice(&addr.to_le_bytes());
    }
    checksum(&mut xsdt, 9);
    if case == "bad-xsdt-checksum" {
        xsdt[10] ^= 1;
    }
    ram[0x1000..0x1000 + xsdt.len()].copy_from_slice(&xsdt);
    let rsdp = &mut ram[0x100..0x124];
    rsdp[..8].copy_from_slice(b"RSD PTR ");
    rsdp[15] = 2;
    rsdp[20..24].copy_from_slice(&36u32.to_le_bytes());
    rsdp[24..32].copy_from_slice(&0x1000u64.to_le_bytes());
    checksum(&mut rsdp[..20], 8);
    checksum(rsdp, 32);
    if case == "bad-rsdp-checksum" {
        rsdp[9] ^= 1;
    }
    if case == "region-capacity" {
        regions.resize(MAX_REGIONS + 1, regions[0]);
    } else if case == "empty-regions" {
        regions.clear();
    } else if case == "invalid-region" {
        regions[0].length = u64::MAX;
    }
    let result = unsafe { init_with_regions(0x100, offset, &regions) };
    drop(regions); // The callback context must own its copy, not this allocation.

    match case.as_str() {
        "spcr" | "no-spcr" | "interrupt-tables" => {
            let acpi = result.unwrap();
            if case == "interrupt-tables" {
                assert_eq!(&acpi.gtdt().unwrap()[..4], b"GTDT");
                assert_eq!(&acpi.iort().unwrap()[..4], b"IORT");
            } else {
                assert!(acpi.gtdt().is_none() && acpi.iort().is_none());
            }
            assert_eq!(acpi.hhdm_offset(), offset);
            assert_eq!(acpi.retained_regions().unwrap()[0].start, 0x100);
            assert_eq!(acpi.retained_regions().unwrap()[0].length, 0xff00);
            unsafe extern "C" {
                fn aluminos_acpi_map(phys: u64, len: usize) -> *mut core::ffi::c_void;
                fn aluminos_acpi_rsdp() -> u64;
            }
            assert_eq!(unsafe { aluminos_acpi_rsdp() }, 0x100);
            assert_eq!(
                unsafe { aluminos_acpi_map(0x300, 44) } as u64,
                offset + 0x300
            );
            assert_eq!(
                unsafe { aluminos_acpi_map(0x9000000, 4) } as usize,
                usize::MAX
            );

            assert_eq!(&acpi.madt()[..4], b"APIC");
            assert_eq!(&acpi.mcfg()[..4], b"MCFG");
            assert_eq!(&acpi.fadt()[..4], b"FACP");
            assert!(acpi.summary().psci.compliant && acpi.summary().psci.use_hvc);
            if case == "no-spcr" {
                assert_eq!(acpi.summary().spcr, None);
                assert_eq!(acpi.spcr(), None);
            } else {
                let port = acpi.summary().spcr.unwrap();
                assert_eq!(port.kind, SerialKind::Pl011);
                assert_eq!(port.address_space, AddressSpace::SystemMemory);
                assert_eq!(port.base, 0x9000000);
            }
        }
        "region-capacity" => assert_eq!(result.unwrap_err(), Error::RegionCapacity),
        "empty-regions" | "invalid-region" => assert_eq!(result.unwrap_err(), Error::Mapping),
        "missing-madt" => assert_eq!(result.unwrap_err(), Error::MissingTable(*b"APIC")),
        "missing-mcfg" => assert_eq!(result.unwrap_err(), Error::MissingTable(*b"MCFG")),
        "missing-fadt" => assert_eq!(result.unwrap_err(), Error::MissingTable(*b"FACP")),
        "bad-spcr-gas" => assert_eq!(result.unwrap_err(), Error::UnsupportedAddressSpace(2)),
        "bad-rsdp-checksum" => assert_eq!(result.unwrap_err(), Error::BadChecksum),
        "bad-spcr-checksum" | "bad-xsdt-checksum" => {
            assert_eq!(result.unwrap_err(), Error::Uacpi(3))
        }
        "outside-ram" => assert_eq!(result.unwrap_err(), Error::Uacpi(1)),
        "bad-madt-entry" | "bad-mcfg-length" | "bad-gtdt-length" | "bad-iort-length" => {
            assert_eq!(result.unwrap_err(), Error::InvalidLength)
        }
        "bad-table-length" => assert_eq!(result.unwrap_err(), Error::Uacpi(5)),
        "capacity-exhausted" => assert_eq!(result.unwrap_err(), Error::Uacpi(2)),
        _ => unreachable!(),
    }
    assert_eq!(
        unsafe { init_with_regions(0x100, offset, &[]) }.unwrap_err(),
        Error::AlreadyInitialized
    );
}
