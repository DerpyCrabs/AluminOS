use aluminos_acpi::{AddressSpace, SerialKind, parse_psci, parse_spcr};

fn table(sig: &[u8; 4], len: usize) -> Vec<u8> {
    let mut bytes = vec![0; len];
    bytes[..4].copy_from_slice(sig);
    bytes[4..8].copy_from_slice(&(len as u32).to_le_bytes());
    bytes[8] = 2;
    bytes
}
fn checksum(bytes: &mut [u8]) {
    bytes[9] = 0;
    bytes[9] = 0u8.wrapping_sub(bytes.iter().fold(0u8, |a, b| a.wrapping_add(*b)));
}
fn spcr() -> Vec<u8> {
    let mut b = table(b"SPCR", 80);
    b[36] = 3;
    b[41] = 32;
    b[43] = 3;
    b[44..52].copy_from_slice(&0x9000000u64.to_le_bytes());
    checksum(&mut b);
    b
}
#[test]
fn pl011_and_system_io_are_reported_without_mapping() {
    let mut b = spcr();
    let port = parse_spcr(&b).unwrap();
    assert_eq!(port.kind, SerialKind::Pl011);
    assert_eq!(port.address_space, AddressSpace::SystemMemory);
    assert_eq!(port.base, 0x9000000);
    b[36] = 0;
    b[40] = 1;
    checksum(&mut b);
    let port = parse_spcr(&b).unwrap();
    assert_eq!(port.kind, SerialKind::Ns16550);
    assert_eq!(port.address_space, AddressSpace::SystemIo);
}
#[test]
fn rejects_truncation_and_inconsistent_lengths() {
    let b = spcr();
    for len in 0..80 {
        assert!(parse_spcr(&b[..len]).is_err(), "len={len}");
    }
    for len in [0u32, 35, 52, 79, 81, u32::MAX] {
        let mut bad = b.clone();
        bad[4..8].copy_from_slice(&len.to_le_bytes());
        checksum(&mut bad);
        assert!(parse_spcr(&bad).is_err(), "declared={len}");
    }
}
#[test]
fn rejects_unsupported_address_space_and_malformed_gas() {
    for (offset, value) in [(40, 2), (40, 0x7f), (42, 1), (43, 5)] {
        let mut b = spcr();
        b[offset] = value;
        checksum(&mut b);
        assert!(parse_spcr(&b).is_err());
    }
    let mut b = spcr();
    b[44..52].fill(0);
    checksum(&mut b);
    assert!(parse_spcr(&b).is_err());
}
#[test]
fn unknown_serial_type_is_preserved() {
    let mut b = spcr();
    b[36] = 0xfe;
    checksum(&mut b);
    assert_eq!(parse_spcr(&b).unwrap().kind, SerialKind::Other(0xfe));
}
#[test]
fn rejects_bad_checksum_and_signature() {
    let mut b = spcr();
    b[10] ^= 1;
    assert!(parse_spcr(&b).is_err());
    b[..4].copy_from_slice(b"APIC");
    checksum(&mut b);
    assert!(parse_spcr(&b).is_err());
}
#[test]
fn psci_flags_and_legacy_fadt() {
    let mut b = table(b"FACP", 276);
    b[8] = 6;
    b[129] = 3;
    checksum(&mut b);
    let flags = parse_psci(&b).unwrap();
    assert!(flags.compliant && flags.use_hvc);
    b[129] = 1;
    checksum(&mut b);
    assert!(!parse_psci(&b).unwrap().use_hvc);
    let mut old = table(b"FACP", 116);
    old[8] = 1;
    checksum(&mut old);
    assert!(!parse_psci(&old).unwrap().compliant);
    for len in [0, 35, 115, 129, 130] {
        assert!(parse_psci(&b[..len]).is_err());
    }
}

#[test]
fn forged_spcr_cannot_alias_any_retained_ram_or_framebuffer() {
    use aluminos_acpi::AcpiMemoryRegion;
    // Distinct examples of usable/image/bootloader/ACPI/framebuffer/mapped RAM.
    let protected: Vec<_> = (0..6)
        .map(|n| AcpiMemoryRegion {
            start: 0x40000000 + n * 0x10000,
            length: 0x3000,
        })
        .collect();
    let mut bytes = spcr();
    for region in &protected {
        bytes[44..52].copy_from_slice(&region.start.to_le_bytes());
        checksum(&mut bytes);
        let forged = parse_spcr(&bytes).unwrap();
        assert!(
            forged
                .validate_mmio_page(protected.iter().copied())
                .is_err()
        );
    }
    let legitimate = parse_spcr(&spcr()).unwrap();
    assert_eq!(
        legitimate
            .validate_mmio_page(protected.iter().copied())
            .unwrap()
            .physical(),
        0x9000000
    );
    // Even a one-byte overlap with the page is forbidden, not just the UART base.
    assert!(
        legitimate
            .validate_mmio_page([AcpiMemoryRegion {
                start: 0x9000fff,
                length: 1
            }])
            .is_err()
    );
    assert!(
        legitimate
            .validate_mmio_page([AcpiMemoryRegion {
                start: u64::MAX,
                length: 2
            }])
            .is_err()
    );
}
