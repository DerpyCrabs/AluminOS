#[path = "../../../arch/aarch64/irq_boot.rs"]
pub mod arm;
#[path = "../../../arch/x86_64/irq_boot.rs"]
pub mod x86;

#[test]
fn service_rd_partition_excludes_primary_and_preserves_exact_bounds() {
    use arm::{Error, service_rd_offset as offset};
    let base = arm::SECONDARY_GICR_VA;
    assert_eq!(offset(base, 0x80000, 0, base + 0x40000), Ok(0x40000));
    assert_eq!(offset(base, 0x80000, 0x40000, base), Ok(0));
    assert_eq!(offset(base, 0x80000, 0, base + 0x70000), Ok(0x70000));
    for address in [base - 0x10000, base, base + 0x10000,
        base + 0x40001, base + 0x80000] {
        assert_eq!(offset(base, 0x80000, 0, address), Err(Error::InvalidRange));
    }
    assert!(offset(base, 0x80000, usize::MAX, base + 0x40000).is_err());
    assert!(offset(usize::MAX - 0xffff, 0x80000, 0, usize::MAX - 0xffff).is_err());
    assert!(offset(base, 0x48000, 0, base + 0x40000).is_err());
}

macro_rules! ranges {
    ($name:ident, $arch:ident) => {
        #[test]
        fn $name() {
            use $arch::{Range, validate_ranges};
            let r = |start, len| Range::new(start, len).unwrap();
            let device = r(0x10000, 0x1000);
            assert!(validate_ranges(&[device], &[(r(0, 0x1000), false)], &[]).is_ok());
            assert!(validate_ranges(&[device], &[(device, true)], &[]).is_ok());
            assert!(validate_ranges(&[device], &[(device, false)], &[]).is_err());
            assert!(validate_ranges(&[device], &[(device, true)], &[device]).is_err());
            assert!(validate_ranges(&[device, device], &[(r(0, 0x1000), false)], &[]).is_err());
            // Validate the whole map, even overlaps far from the controller.
            assert!(
                validate_ranges(
                    &[device],
                    &[(r(0, 0x2000), true), (r(0x1000, 0x1000), false)],
                    &[]
                )
                .is_err()
            );
            assert!(validate_ranges(&[device], &[], &[]).is_err());
            assert!(Range::new(u64::MAX - 4095, 4096).is_err());
            assert!(Range::new(0, 0).is_err());
            assert!(validate_ranges(&[r(0x10001, 4096)], &[(r(0, 4096), false)], &[]).is_err());
            // Adjacent extents do not overlap; uncovered MMIO holes are permitted.
            assert!(
                validate_ranges(
                    &[device],
                    &[(r(0xf000, 4096), false), (r(0x11000, 4096), false)],
                    &[]
                )
                .is_ok()
            );
        }
    };
}
ranges!(arm_ranges, arm);
ranges!(x86_ranges, x86);

#[test]
fn topology_selection() {
    use aluminos_acpi::interrupts::Entry;
    let x = [
        Entry::LocalApic {
            uid: 0,
            id: 2,
            flags: 1,
        },
        Entry::IoApic {
            id: 3,
            address: 0xabc000,
            gsi_base: 0,
        },
        Entry::LocalAddressOverride { address: 0xdef000 },
    ];
    assert_eq!(x86::select(0x1000, 1, 2, x).unwrap().local.start, 0xdef000);
    assert!(x86::select(0x1000, 1, 4, x).is_err());
    assert!(x86::select(0x1000, 2, 2, x).is_err());
    let mut duplicate = x.to_vec();
    duplicate.push(x[1]);
    assert!(x86::select(0x1000, 1, 2, duplicate).is_err());
    let a = [
        Entry::GicCpu {
            interface: 0,
            uid: 0,
            flags: 1,
            cpu_address: 0,
            redistributor: 0,
            mpidr: 0x100,
        },
        Entry::GicDistributor {
            id: 0,
            address: 0x10000,
            gsi_base: 0,
            version: 3,
        },
        Entry::GicRedistributor {
            address: 0x20000,
            length: 0x40000,
        },
    ];
    assert_eq!(arm::select(0x100, a).unwrap().redistributors.len, 0x40000);
    assert!(arm::select(0x101, a).is_err());
    let mut duplicate = a.to_vec();
    duplicate.push(a[2]);
    assert!(arm::select(0x100, duplicate).is_err());
    assert_eq!(
        arm::redistributor_step(0, 0x40000, 0, 0),
        Ok((true, 0x20000, false))
    );
    assert_eq!(
        arm::redistributor_step(0, 0x40000, 2, 0),
        Ok((true, 0x40000, false))
    );
    assert!(arm::redistributor_step(0x20000, 0x30000, 0, 0).is_err());
    assert_eq!(
        arm::redistributor_step(0, 0x20000, (1 << 32) | 16, 0)
            .unwrap()
            .0,
        false
    );
}

#[test]
fn malformed_and_capacity_fail_closed() {
    macro_rules! check {
        ($a:ident) => {{
            use $a::{Range, validate_ranges};
            let d = Range::new(0x10000, 4096).unwrap();
            assert!(
                validate_ranges(
                    &[d],
                    &[(
                        Range {
                            start: u64::MAX,
                            len: 2
                        },
                        true
                    )],
                    &[]
                )
                .is_err()
            );
            assert!(
                validate_ranges(
                    &[d],
                    &[(Range::new(0, 4096).unwrap(), false)],
                    &[Range { start: 0, len: 0 }]
                )
                .is_err()
            );
            let map: Vec<_> = (0..257)
                .map(|i| (Range::new(i * 4096, 4096).unwrap(), true))
                .collect();
            assert!(validate_ranges(&[d], &map, &[]).is_err());
            // An explicitly excluded image/ACPI/serial range wins over RESERVED.
            for start in [0xf001, 0x10000, 0x10fff] {
                assert!(
                    validate_ranges(&[d], &[(d, true)], &[Range::new(start, 4096).unwrap()])
                        .is_err()
                );
            }
        }};
    }
    check!(arm);
    check!(x86);
}

#[test]
fn missing_disabled_and_unsupported_topologies() {
    use aluminos_acpi::interrupts::Entry;
    assert!(arm::select(0, []).is_err());
    assert!(x86::select(0, 0, 0, []).is_err());
    let cpu = Entry::GicCpu {
        interface: 0,
        uid: 0,
        flags: 1,
        cpu_address: 0,
        redistributor: 0x40000,
        mpidr: 0,
    };
    let dist = Entry::GicDistributor {
        id: 0,
        address: 0x10000,
        version: 3,
        gsi_base: 0,
    };
    assert_eq!(
        arm::select(0, [cpu, dist]).unwrap().redistributors.start,
        0x40000
    );
    assert!(
        arm::select(
            0,
            [
                cpu,
                dist,
                Entry::GicRedistributor {
                    address: 0x20000,
                    length: 0x20000
                }
            ]
        )
        .is_err()
    );
    assert!(
        arm::select(
            0,
            [
                cpu,
                Entry::GicDistributor {
                    id: 0,
                    address: 0x10000,
                    version: 2,
                    gsi_base: 0
                }
            ]
        )
        .is_err()
    );
    let io = Entry::IoApic {
        id: 0,
        address: 0x10000,
        gsi_base: 0,
    };
    assert!(
        x86::select(
            0x20000,
            1,
            0,
            [
                io,
                Entry::LocalApic {
                    uid: 0,
                    id: 0,
                    flags: 0
                }
            ]
        )
        .is_err()
    );
    let selected = x86::select(
        0x20000,
        0,
        0,
        [
            io,
            Entry::LocalApic {
                uid: 0,
                id: 0,
                flags: 1,
            },
        ],
    )
    .unwrap();
    assert!(!selected.pcat);
    assert_eq!(selected.local.start, 0x20000);
    assert!(arm::redistributor_step(u64::MAX, u64::MAX, 0, 0).is_err());
    assert!(arm::redistributor_step(0, 131072, 2, 0).is_err());
    let affinity = 0x12_00345678;
    assert!(
        arm::redistributor_step(0, 131072, 0x12345678_00000010, affinity)
            .unwrap()
            .0
    );
}

#[test]
fn retained_controller_exclusions_follow_selection() {
    use aluminos_acpi::interrupts::Entry;
    let entries = [
        Entry::LocalApic {
            uid: 0,
            id: 0,
            flags: 1,
        },
        Entry::IoApic {
            id: 0,
            address: 0x12340000,
            gsi_base: 0,
        },
        Entry::LocalAddressOverride {
            address: 0x56780000,
        },
    ];
    let selected = x86::select(0x1000, 1, 0, entries).unwrap();
    let mmio = selected.reserved_mmio();
    assert_eq!((mmio[0].start, mmio[0].len), (0x56780000, 4096));
    assert_eq!((mmio[1].start, mmio[1].len), (0x12340000, 4096));
    assert_eq!(
        selected.reserved_ports(),
        &[
            x86::Range {
                start: 0x20,
                len: 2
            },
            x86::Range {
                start: 0xa0,
                len: 2
            }
        ]
    );
    assert!(
        x86::select(0x1000, 0, 0, entries)
            .unwrap()
            .reserved_ports()
            .is_empty()
    );
    let selected = arm::select(
        0,
        [
            Entry::GicCpu {
                interface: 0,
                uid: 0,
                flags: 1,
                cpu_address: 0,
                redistributor: 0,
                mpidr: 0,
            },
            Entry::GicDistributor {
                id: 0,
                address: 0x10000,
                gsi_base: 0,
                version: 3,
            },
            Entry::GicRedistributor {
                address: 0x20000,
                length: 0x80000,
            },
        ],
    )
    .unwrap();
    let mmio = selected.reserved_mmio();
    assert_eq!((mmio[0].start, mmio[0].len), (0x10000, 65536));
    assert_eq!((mmio[1].start, mmio[1].len), (0x20000, 0x80000));
    assert!(selected.reserved_ports().is_empty());
}

#[test]
fn physical_x2apic_madt_selects_boot_processor_and_io_controller() {
    let madt = aluminos_acpi::interrupts::Madt::parse(include_bytes!("../fixtures/mind-madt.bin")).unwrap();
    let select = |id| x86::select(madt.local_controller_address(), madt.flags(), id, madt.entries());
    let selected = select(0).unwrap();
    assert_eq!(selected.io.start, 0xfec00000);
    assert_eq!(selected.local.start, 0xfee00000);
    assert!(select(0x100).is_err());
}
