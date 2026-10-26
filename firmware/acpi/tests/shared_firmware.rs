use aluminos_acpi::{AcpiMemoryRegion, Error, init_with_regions};
fn sum(b: &mut [u8], i: usize) {
    b[i] = 0;
    b[i] = 0u8.wrapping_sub(b.iter().fold(0u8, |a, b| a.wrapping_add(*b)));
}
fn table(sig: &[u8; 4], len: usize) -> Vec<u8> {
    let mut b = vec![0; len];
    b[..4].copy_from_slice(sig);
    b[4..8].copy_from_slice(&(len as u32).to_le_bytes());
    b[8] = 6;
    sum(&mut b, 9);
    b
}
#[test]
fn shared_firmware_matrix() {
    for case in [
        "valid",
        "legacy",
        "absent",
        "reduced",
        "bad-signature",
        "short",
        "oversize",
        "not-nvs",
        "partial-nvs",
        "table-page",
        "dsdt-page",
        "root-page",
        "rsdt-page",
        "rsdp-page",
    ] {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "shared_firmware_process"])
            .env("FACS_CASE", case)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{case}: {} {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}
#[test]
fn shared_firmware_process() {
    let Ok(case) = std::env::var("FACS_CASE") else {
        return;
    };
    let ram = Box::leak(vec![0u8; 65536].into_boxed_slice());
    let address = match case.as_str() {
        "table-page" => 0x6080,
        "dsdt-page" => 0x5080,
        "rsdt-page" => 0x7080,
        "root-page" => 0x1080,
        "rsdp-page" => 0x180,
        _ => 0x8000,
    };
    let mut fadt = table(b"FACP", 276);
    fadt[46] = 9;
    fadt[140..148].copy_from_slice(&0x5000u64.to_le_bytes());
    fadt[132..140].copy_from_slice(&(address as u64).to_le_bytes());
    if case == "legacy" {
        fadt[36..40].copy_from_slice(&(address as u32).to_le_bytes());
        fadt[132..140].copy_from_slice(&0x9000u64.to_le_bytes());
    }
    if case == "absent" {
        fadt[132..140].fill(0);
    }
    if case == "reduced" {
        fadt[112..116].copy_from_slice(&(1u32 << 20).to_le_bytes());
    }
    sum(&mut fadt, 9);
    let tables = [
        (0x2000, table(b"APIC", 44)),
        (0x3000, fadt),
        (0x4000, table(b"MCFG", 44)),
        (0x6000, table(b"SSDT", 36)),
    ];
    let mut xsdt = table(b"XSDT", 36 + tables.len() * 8);
    for (i, (p, t)) in tables.iter().enumerate() {
        xsdt[36 + i * 8..44 + i * 8].copy_from_slice(&(*p as u64).to_le_bytes());
        ram[*p..*p + t.len()].copy_from_slice(t);
    }
    sum(&mut xsdt, 9);
    ram[0x1000..0x1000 + xsdt.len()].copy_from_slice(&xsdt);
    ram[0x5000..0x5024].copy_from_slice(&table(b"DSDT", 36));
    if case == "rsdt-page" {
        let mut rsdt = table(b"RSDT", 36 + tables.len() * 4);
        for (i, (p, _)) in tables.iter().enumerate() {
            rsdt[36 + i * 4..40 + i * 4].copy_from_slice(&(*p as u32).to_le_bytes());
        }
        sum(&mut rsdt, 9);
        ram[0x7000..0x7000 + rsdt.len()].copy_from_slice(&rsdt);
    }
    ram[address..address + 4].copy_from_slice(if case == "bad-signature" {
        b"BACS"
    } else {
        b"FACS"
    });
    ram[address + 4..address + 8].copy_from_slice(
        &(if case == "short" {
            63u32
        } else if case == "oversize" {
            u32::MAX
        } else {
            64
        })
        .to_le_bytes(),
    );
    let rsdp = &mut ram[0x100..0x124];
    rsdp[..8].copy_from_slice(b"RSD PTR ");
    rsdp[15] = 2;
    rsdp[20..24].copy_from_slice(&36u32.to_le_bytes());
    rsdp[24..32].copy_from_slice(&0x1000u64.to_le_bytes());
    if case == "rsdt-page" {
        rsdp[16..20].copy_from_slice(&0x7000u32.to_le_bytes());
    }
    sum(&mut rsdp[..20], 8);
    sum(rsdp, 32);
    let mut acpi = unsafe {
        init_with_regions(
            0x100,
            ram.as_ptr() as u64,
            &[AcpiMemoryRegion {
                start: 0,
                length: 65536,
            }],
        )
        .unwrap()
    };
    let nvs = match case.as_str() {
        "not-nvs" => vec![],
        "partial-nvs" => vec![AcpiMemoryRegion {
            start: address as u64,
            length: 64,
        }],
        _ => vec![AcpiMemoryRegion {
            start: (address as u64) & !4095,
            length: 4096,
        }],
    };
    let result = unsafe { acpi.claim_shared_firmware(&nvs) };
    if case == "absent" || case == "reduced" {
        assert!(result.unwrap().is_none());
        assert_eq!(acpi.shared_firmware_pages(), None);
    } else if case == "valid" || case == "legacy" {
        let token = result.unwrap().unwrap();
        let pages = token.pages();
        assert_eq!(pages.physical_start(), 0x8000);
        assert_eq!(pages.byte_length(), 4096);
        assert_eq!(pages.facs_physical(), 0x8000);
        assert_eq!(pages.facs_byte_length(), 64);
        assert_eq!(acpi.shared_firmware_pages(), Some(pages));
        assert!(matches!(
            unsafe { acpi.claim_shared_firmware(&nvs) },
            Err(Error::AlreadyInitialized)
        ));
        assert_eq!(&acpi.fadt()[..4], b"FACP");
    } else {
        if case.ends_with("-page") {
            assert!(
                matches!(result, Err(Error::SharedFirmwareOverlap)),
                "{case}: {result:?}"
            );
        } else {
            assert!(result.is_err(), "{case} unexpectedly accepted");
        }
        assert_eq!(acpi.shared_firmware_pages(), None);
    }
}
