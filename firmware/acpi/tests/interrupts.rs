use aluminos_acpi::interrupts::{Entry, Gtdt, Madt, Timer};

#[test]
fn generic_timer_fields_and_revision_bounds() {
    let mut bytes = vec![0; 96];
    bytes[..4].copy_from_slice(b"GTDT");
    bytes[4..8].copy_from_slice(&96u32.to_le_bytes());
    bytes[8] = 2;
    bytes[56..60].copy_from_slice(&30u32.to_le_bytes());
    bytes[60..64].copy_from_slice(&4u32.to_le_bytes());
    bytes[64..68].copy_from_slice(&27u32.to_le_bytes());
    bytes[68..72].copy_from_slice(&2u32.to_le_bytes());
    sum(&mut bytes);
    let timers = Gtdt::parse(&bytes).unwrap();
    assert_eq!(timers.physical_el1, Timer { interrupt:30, flags:4 });
    assert_eq!(timers.virtual_el1, Timer { interrupt:27, flags:2 });
    for len in 0..96 { assert!(Gtdt::parse(&bytes[..len]).is_err()); }
    bytes[8] = 3; sum(&mut bytes);
    assert!(Gtdt::parse(&bytes).is_err());
    bytes.resize(104,0); bytes[4..8].copy_from_slice(&104u32.to_le_bytes()); sum(&mut bytes);
    assert!(Gtdt::parse(&bytes).is_ok());
}

fn table(entries: &[u8]) -> Vec<u8> {
    let mut b = vec![0; 44];
    b[..4].copy_from_slice(b"APIC");
    b[8] = 5;
    b[36..40].copy_from_slice(&0xfee00000u32.to_le_bytes());
    b.extend_from_slice(entries);
    let len = b.len() as u32;
    b[4..8].copy_from_slice(&len.to_le_bytes());
    sum(&mut b);
    b
}
fn sum(b: &mut [u8]) {
    b[9] = 0;
    b[9] = 0u8.wrapping_sub(b.iter().fold(0u8, |a, &v| a.wrapping_add(v)));
}
#[test]
fn x86_controller_and_override_fields_are_decoded() {
    let bytes = table(&[
        0, 8, 7, 3, 1, 0, 0, 0, 1, 12, 2, 0, 0, 0, 192, 254, 24, 0, 0, 0, 2, 10, 0, 9, 25, 0, 0, 0,
        15, 0, 5, 12, 0, 0, 0, 0, 224, 254, 1, 0, 0, 0,
    ]);
    let madt = Madt::parse(&bytes).unwrap();
    assert_eq!(madt.local_controller_address(), 0xfee00000);
    assert_eq!(
        madt.entries().collect::<Vec<_>>(),
        vec![
            Entry::LocalApic {
                uid: 7,
                id: 3,
                flags: 1
            },
            Entry::IoApic {
                id: 2,
                address: 0xfec00000,
                gsi_base: 24
            },
            Entry::SourceOverride {
                bus: 0,
                source: 9,
                gsi: 25,
                flags: 15
            },
            Entry::LocalAddressOverride {
                address: 0x1fee00000
            },
        ]
    );
}
#[test]
fn gic_addresses_identifiers_and_affinity_are_not_guessed() {
    let mut cpu = vec![0; 80];
    cpu[0] = 11;
    cpu[1] = 80;
    cpu[8..12].copy_from_slice(&42u32.to_le_bytes());
    cpu[12..16].copy_from_slice(&1u32.to_le_bytes());
    cpu[60..68].copy_from_slice(&0x12340000u64.to_le_bytes());
    cpu[68..76].copy_from_slice(&0x1020304u64.to_le_bytes());
    cpu.extend_from_slice(&[
        12, 24, 0, 0, 7, 0, 0, 0, 0, 0, 52, 18, 0, 0, 0, 0, 0, 0, 0, 0, 3, 0, 0, 0,
    ]);
    cpu.extend_from_slice(&[14, 16, 0, 0, 0, 0, 64, 18, 0, 0, 0, 0, 0, 0, 2, 0]);
    cpu.extend_from_slice(&[
        15, 20, 0, 0, 9, 0, 0, 0, 0, 0, 80, 18, 0, 0, 0, 0, 0, 0, 0, 0,
    ]);
    let bytes = table(&cpu);
    let entries = Madt::parse(&bytes).unwrap().entries().collect::<Vec<_>>();
    assert_eq!(
        entries[0],
        Entry::GicCpu {
            interface: 0,
            uid: 42,
            flags: 1,
            cpu_address: 0,
            redistributor: 0x12340000,
            mpidr: 0x1020304
        }
    );
    assert_eq!(
        entries[1],
        Entry::GicDistributor {
            id: 7,
            address: 0x12340000,
            gsi_base: 0,
            version: 3
        }
    );
    assert_eq!(
        entries[2],
        Entry::GicRedistributor {
            address: 0x12400000,
            length: 0x20000
        }
    );
    assert_eq!(
        entries[3],
        Entry::GicIts {
            id: 9,
            address: 0x12500000
        }
    );
}
#[test]
fn validates_entire_stream_before_exposing_any_entry() {
    for entry in [
        &[0, 0][..],
        &[0, 1],
        &[0, 7, 0, 0, 0, 0, 0],
        &[1, 12, 0],
        &[250],
    ] {
        assert!(Madt::parse(&table(entry)).is_err());
    }
    let valid = table(&[0, 8, 0, 0, 1, 0, 0, 0]);
    for len in 0..valid.len() {
        assert!(Madt::parse(&valid[..len]).is_err());
    }
    let mut corrupt = valid.clone();
    corrupt[10] ^= 1;
    assert!(Madt::parse(&corrupt).is_err());
    let mut bad = valid;
    bad.extend_from_slice(&[15, 2]);
    let len = bad.len() as u32;
    bad[4..8].copy_from_slice(&len.to_le_bytes());
    sum(&mut bad);
    assert!(Madt::parse(&bad).is_err());
}
#[test]
fn unknown_records_and_future_extension_bytes_are_preserved() {
    let bytes = table(&[250, 4, 3, 4, 0, 10, 7, 3, 1, 0, 0, 0, 9, 8]);
    let madt = Madt::parse(&bytes).unwrap();
    assert_eq!(
        madt.entries().next(),
        Some(Entry::Unknown {
            kind: 250,
            bytes: &bytes[44..48]
        })
    );
    assert_eq!(
        madt.entries().nth(1),
        Some(Entry::LocalApic {
            uid: 7,
            id: 3,
            flags: 1
        })
    );
}
