#![forbid(unsafe_code)]
#[path = "../../../arch/aarch64/paging.rs"]
mod arm;
#[path = "../../../arch/x86_64/paging.rs"]
mod x86;
use aluminos_memory::tables::*;
use aluminos_memory::{MemoryKind as K, Permissions as P, PhysAddr, VirtAddr};
fn arm() -> arm::Format {
    arm::Format::new(arm::Snapshot {
        physical_bits: 48,
        mair: 0xff,
        normal_slot: 0,
        device_slot: 1,
        tcr: 0x5_b510_3510,
        sctlr: 1,
    })
    .unwrap()
}
fn x86() -> x86::Format {
    x86::Format::new(x86::Snapshot {
        physical_bits: 48,
        pat: 6,
        normal_slot: 0,
        device_slot: 1,
        nx: true,
        pat_supported: true,
        cr0: (1 << 31) | (1 << 16) | 1,
        cr4: 1 << 5,
        efer: (1 << 8) | (1 << 10) | (1 << 11),
        uniform_wb_mtrrs: true,
    })
    .unwrap()
}
#[test]
fn independent_bits() {
    let a = arm();
    let x = x86();
    let pa = PhysAddr::new(0x12345000);
    assert_eq!(a.encode_table(0, pa).unwrap(), 0x12345003);
    assert_eq!(
        a.encode_leaf(pa, P::ReadExecute, K::Normal).unwrap(),
        0x0040000012345783
    );
    assert_eq!(
        a.encode_leaf(pa, P::ReadWrite, K::Device).unwrap(),
        0x0060000012345707
    );
    assert_eq!(x.encode_table(0, pa).unwrap(), 0x12345003);
    assert_eq!(
        x.encode_leaf(pa, P::ReadExecute, K::Normal).unwrap(),
        0x12345001
    );
    assert_eq!(
        x.encode_leaf(pa, P::ReadWrite, K::Device).unwrap(),
        0x800000001234500b
    );
}
#[test]
fn geometry_and_strictness() {
    check(&arm());
    check(&x86());
    assert!(arm().locate(VirtAddr::new(0x0000800000000000)).is_ok());
    assert!(x86().locate(VirtAddr::new(0x0000800000000000)).is_err());
    assert!(arm().locate(VirtAddr::new(0xffff000000000000)).is_ok());
    assert!(x86().locate(VirtAddr::new(0xffff000000000000)).is_err());
}
fn check<F: TableEncoder>(f: &F) {
    assert!(f.validate_physical(PhysAddr::new((1 << 48) - 4096)).is_ok());
    for pa in [1, 1 << 48, u64::MAX] {
        assert!(
            f.encode_leaf(PhysAddr::new(pa), P::ReadOnly, K::Normal)
                .is_err()
        );
    }
    for va in [1 << 48, 0xfffe000000000000] {
        assert!(f.locate(VirtAddr::new(va)).is_err());
    }
    assert!(f.virtual_address(f.root_count(), 0).is_err());
    assert!(f.virtual_address(0, 1 << 48).is_err());
    assert!(f.encode_table(3, PhysAddr::new(4096)).is_err());
    assert!(f.decode(4, 0, f.root_context(0)).is_err());
    assert!(
        f.encode_leaf(PhysAddr::new(4096), P::ReadOnly, K::BootFramebuffer)
            .is_err()
    );
    assert!(
        f.encode_leaf(PhysAddr::new(4096), P::ReadExecute, K::Device)
            .is_err()
    );
    for level in 0..4 {
        assert!(f.decode(level, 2, f.root_context(0)).is_err());
    }
    for p in [P::ReadOnly, P::ReadWrite, P::ReadExecute] {
        for k in [K::Normal, K::Device] {
            if p.executable() && k == K::Device {
                continue;
            }
            let raw = f.encode_leaf(PhysAddr::new(4096), p, k).unwrap();
            match f.decode(3, raw, f.root_context(0)).unwrap() {
                Decoded::Leaf {
                    address,
                    access,
                    kind,
                } => {
                    assert_eq!(address.get(), 4096);
                    assert_eq!(access.writable, p.writable());
                    assert_eq!(access.executable, p.executable());
                    assert!(!access.user);
                    assert!(access.readable);
                    assert_eq!(kind, k);
                }
                _ => panic!(),
            }
            for bit in [48, 52, 55, 58] {
                assert!(f.decode(3, raw | 1 << bit, f.root_context(0)).is_err());
            }
        }
    }
}
#[test]
fn ancestors_and_hardware_bits() {
    let x = x86();
    let leaf = x
        .encode_leaf(PhysAddr::new(4096), P::ReadWrite, K::Normal)
        .unwrap();
    let c = match x
        .decode(0, 0x2001 | (1 << 63) | (1 << 5), x.root_context(0))
        .unwrap()
    {
        Decoded::Table { context, .. } => context,
        _ => panic!(),
    };
    match x.decode(3, leaf | 0x60, c).unwrap() {
        Decoded::Leaf { access, .. } => {
            assert!(!access.writable);
            assert!(!access.executable);
        }
        _ => panic!(),
    }
    assert!(x.decode(0, 0x2083, x.root_context(0)).is_err());
    assert!(x.decode(0, 0x2043, x.root_context(0)).is_err());
    let a = arm();
    let c = match a
        .decode(0, 0x2003 | (1 << 62) | (1 << 59), a.root_context(0))
        .unwrap()
    {
        Decoded::Table { context, .. } => context,
        _ => panic!(),
    };
    match a
        .decode(
            3,
            a.encode_leaf(PhysAddr::new(4096), P::ReadWrite, K::Normal)
                .unwrap(),
            c,
        )
        .unwrap()
    {
        Decoded::Leaf { access, .. } => {
            assert!(!access.writable);
            assert!(!access.executable);
        }
        _ => panic!(),
    }
    for level in 0..3 {
        assert!(a.decode(level, 0x2001, a.root_context(0)).is_err());
    }
    let raw = a
        .encode_leaf(PhysAddr::new(4096), P::ReadOnly, K::Normal)
        .unwrap();
    assert!(a.decode(3, raw & !(1 << 10), a.root_context(0)).is_err());
}
#[test]
fn rejects_unsupported_snapshots_and_validates_selected_slots() {
    let base = arm::Snapshot {
        physical_bits: 48,
        mair: 0xff,
        normal_slot: 0,
        device_slot: 1,
        tcr: 0x5_b510_3510,
        sctlr: 1,
    };
    for bit in [6, 7, 14, 23, 30, 37, 38, 39, 40, 41, 42, 59] {
        assert!(
            arm::Format::new(arm::Snapshot {
                tcr: base.tcr ^ (1 << bit),
                ..base
            })
            .is_err()
        );
    }
    for bit in [19, 24, 25] {
        assert!(
            arm::Format::new(arm::Snapshot {
                sctlr: base.sctlr | (1 << bit),
                ..base
            })
            .is_err()
        );
    }
    for width in [0, 31, 33, 47, 49, 52, 64] {
        assert!(
            arm::Format::new(arm::Snapshot {
                physical_bits: width,
                ..base
            })
            .is_err()
        );
    }
    for slot in [0, 8, 255] {
        assert!(
            arm::Format::new(arm::Snapshot {
                device_slot: slot,
                ..base
            })
            .is_err()
        );
    }
    for (width, ips) in [(32, 0), (36, 1), (40, 2), (42, 3), (44, 4), (48, 5)] {
        let f = arm::Format::new(arm::Snapshot {
            physical_bits: width,
            tcr: 0xb5103510 | (ips << 32),
            ..base
        })
        .unwrap();
        assert!(
            f.validate_physical(PhysAddr::new((1 << width) - 4096))
                .is_ok()
        );
        assert!(f.validate_physical(PhysAddr::new(1 << width)).is_err());
    }
    let base = x86::Snapshot {
        physical_bits: 48,
        pat: 6,
        normal_slot: 0,
        device_slot: 1,
        nx: true,
        pat_supported: true,
        cr0: 0x80010001,
        cr4: 32,
        efer: 0xd00,
        uniform_wb_mtrrs: true,
    };
    for bit in [7, 12, 17, 20, 21, 22, 23, 24, 27] {
        assert!(
            x86::Format::new(x86::Snapshot {
                cr4: base.cr4 | (1 << bit),
                ..base
            })
            .is_err()
        );
    }
    assert!(
        x86::Format::new(x86::Snapshot {
            uniform_wb_mtrrs: false,
            ..base
        })
        .is_err()
    );
    assert!(x86::Format::new(x86::Snapshot { nx: false, ..base }).is_err());
    assert!(
        x86::Format::new(x86::Snapshot {
            pat_supported: false,
            ..base
        })
        .is_err()
    );
    for bit in [0, 16, 31, 29, 30] {
        assert!(
            x86::Format::new(x86::Snapshot {
                cr0: base.cr0 ^ (1 << bit),
                ..base
            })
            .is_err()
        );
    }
    for bit in [8, 10, 11] {
        assert!(
            x86::Format::new(x86::Snapshot {
                efer: base.efer ^ (1 << bit),
                ..base
            })
            .is_err()
        );
    }
    for width in [0, 31, 53, 64] {
        assert!(
            x86::Format::new(x86::Snapshot {
                physical_bits: width,
                ..base
            })
            .is_err()
        );
    }
    for width in [32, 36, 48, 52] {
        let f = x86::Format::new(x86::Snapshot {
            physical_bits: width,
            ..base
        })
        .unwrap();
        assert!(
            f.validate_physical(PhysAddr::new((1 << width) - 4096))
                .is_ok()
        );
        assert!(f.validate_physical(PhysAddr::new(1 << width)).is_err());
    }
    let f = x86::Format::new(x86::Snapshot {
        pat: 6 | (6 << 56),
        normal_slot: 7,
        device_slot: 4,
        ..base
    })
    .unwrap();
    assert_eq!(
        f.encode_leaf(PhysAddr::new(4096), P::ReadOnly, K::Normal)
            .unwrap(),
        0x8000000000001099
    );
    assert_eq!(
        f.encode_leaf(PhysAddr::new(4096), P::ReadWrite, K::Device)
            .unwrap(),
        0x8000000000001083
    );
}
struct Store(Vec<[u64; 512]>);
impl TableStore for Store {
    fn capacity(&self) -> usize {
        self.0.len()
    }
    fn physical_address(&self, id: TableId) -> Result<PhysAddr, TableError> {
        if id.0 >= self.0.len() {
            Err(TableError::Storage)
        } else {
            Ok(PhysAddr::new((id.0 as u64 + 1) * 4096))
        }
    }
    fn read(&self, id: TableId, slot: usize) -> Result<u64, TableError> {
        self.0
            .get(id.0)
            .and_then(|p| p.get(slot))
            .copied()
            .ok_or(TableError::Storage)
    }
    fn write(&mut self, id: TableId, slot: usize, raw: u64) -> Result<(), TableError> {
        *self
            .0
            .get_mut(id.0)
            .and_then(|p| p.get_mut(slot))
            .ok_or(TableError::Storage)? = raw;
        Ok(())
    }
}
#[test]
fn both_production_formats_build_and_verify() {
    integrate(arm());
    integrate(x86());
}
fn integrate<F: TableEncoder + Copy>(f: F) {
    use aluminos_memory::{Manifest, Mapping, PhysRange, VirtRange};
    let mut m = Manifest::<16>::new();
    let vas = [
        0,
        (1 << 21) - 4096,
        1 << 21,
        (1 << 30) - 4096,
        1 << 30,
        (1 << 39) - 4096,
        1 << 39,
        0xffff800000000000,
    ];
    for (i, va) in vas.into_iter().enumerate() {
        m.insert(
            Mapping::new(
                VirtRange::new(VirtAddr::new(va), 4096).unwrap(),
                PhysRange::new(PhysAddr::new(0x100000 + i as u64 * 4096), 4096).unwrap(),
                P::ReadWrite,
                if i == 7 { K::Device } else { K::Normal },
            )
            .unwrap(),
        )
        .unwrap();
    }
    let v = build::<_, _, 32, 16>(Store(vec![[0; 512]; 32]), f, m)
        .unwrap()
        .verify()
        .unwrap();
    assert_eq!(v.report().leaf_pages, 8);
    for n in [f.root_count() + 2, f.root_count() + 3] {
        let mut m = Manifest::<1>::new();
        m.insert(
            Mapping::new(
                VirtRange::new(VirtAddr::new(0), 4096).unwrap(),
                PhysRange::new(PhysAddr::new(0x100000), 4096).unwrap(),
                P::ReadOnly,
                K::Normal,
            )
            .unwrap(),
        )
        .unwrap();
        let result = build::<_, _, 8, 1>(Store(vec![[0; 512]; n]), f, m);
        if n == f.root_count() + 2 {
            assert!(matches!(result, Err(TableError::Capacity)));
        } else {
            assert_eq!(result.unwrap().verify().unwrap().report().table_pages, n);
        }
    }
}
#[test]
fn reject_every_unowned_bit_and_propagate_user_restrictions() {
    let a = arm();
    let x = x86();
    for level in 0..3 {
        for bit in 0..64 {
            if (0x0000fffffffff003u64 | (15 << 59)) & (1 << bit) == 0 {
                assert!(
                    a.decode(level, 0x2003 | (1 << bit), a.root_context(0))
                        .is_err(),
                    "arm table bit {bit}"
                );
            }
        }
        for bit in 0..64 {
            if (0x8000fffffffff027u64) & (1 << bit) == 0 {
                assert!(
                    x.decode(level, 0x2003 | (1 << bit), x.root_context(0))
                        .is_err(),
                    "x86 table bit {bit}"
                );
            }
        }
    }
    for bit in 0..64 {
        if (0x0060fffffffff7dfu64) & (1 << bit) == 0 {
            assert!(
                a.decode(3, 0x0060000000002783 | (1 << bit), a.root_context(0))
                    .is_err(),
                "arm leaf bit {bit}"
            );
        }
        if (0x8000fffffffff0ffu64) & (1 << bit) == 0 {
            assert!(
                x.decode(3, 0x8000000000002001 | (1 << bit), x.root_context(0))
                    .is_err(),
                "x86 leaf bit {bit}"
            );
        }
    }
    let ac = match a.decode(0, 0x2003 | (1 << 61), a.root_context(0)).unwrap() {
        Decoded::Table { context, .. } => context,
        _ => panic!(),
    };
    for (c, expected) in [(a.root_context(0), true), (ac, false)] {
        match a.decode(3, 0x00600000000027c3, c).unwrap() {
            Decoded::Leaf { access, .. } => assert_eq!(access.user, expected),
            _ => panic!(),
        }
    }
    let xc = match x.decode(0, 0x2003, x.root_context(0)).unwrap() {
        Decoded::Table { context, .. } => context,
        _ => panic!(),
    };
    for (c, expected) in [(x.root_context(0), true), (xc, false)] {
        match x.decode(3, 0x8000000000002005, c).unwrap() {
            Decoded::Leaf { access, .. } => assert_eq!(access.user, expected),
            _ => panic!(),
        }
    }
    for va in [0, 0x00007fffffffffff, 0xffff800000000000, u64::MAX] {
        for f in [false, true] {
            let loc = if f {
                a.locate(VirtAddr::new(va)).unwrap()
            } else {
                x.locate(VirtAddr::new(va)).unwrap()
            };
            let offset = loc
                .indices
                .iter()
                .zip([39, 30, 21, 12])
                .fold(va & 4095, |v, (i, s)| v | (*i as u64) << s);
            assert_eq!(
                if f {
                    a.virtual_address(loc.root, offset)
                } else {
                    x.virtual_address(loc.root, offset)
                }
                .unwrap()
                .get(),
                va
            );
        }
    }
}

#[test]
fn x86_wc_device_uses_distinct_tagged_pat5_and_arm_rejects_it() {
    let mut snapshot = x86::Snapshot {
        physical_bits: 48, pat: 6 | (1 << 40), normal_slot: 0, device_slot: 1,
        nx: true, pat_supported: true, cr0: (1 << 31) | (1 << 16) | 1,
        cr4: 1 << 5, efer: (1 << 8) | (1 << 10) | (1 << 11),
        uniform_wb_mtrrs: true,
    };
    assert!(x86::Format::new(snapshot).unwrap().encode_leaf(PhysAddr::new(4096), P::ReadWrite, K::DeviceWriteCombining).is_err());
    let format = x86::Format::new_with_device_wc(snapshot).unwrap();
    let raw = format.encode_leaf(PhysAddr::new(4096), P::ReadWrite, K::DeviceWriteCombining).unwrap();
    assert_eq!(raw & ((1 << 63) | (1 << 9) | (1 << 7) | (1 << 3)), (1 << 63) | (1 << 9) | (1 << 7) | (1 << 3));
    assert!(matches!(format.decode(3, raw, format.root_context(0)).unwrap(), Decoded::Leaf { kind: K::DeviceWriteCombining, .. }));
    assert!(format.decode(3, raw & !(1 << 7), format.root_context(0)).is_err());
    // The software tag may only accompany PAT5 and an NX leaf.
    assert!(format.decode(3, raw & !(1 << 63), format.root_context(0)).is_err());
    assert!(format.decode(3, (raw & !((1 << 7) | (1 << 3))) | (1 << 9), format.root_context(0)).is_err());
    let dma = format.encode_leaf(PhysAddr::new(4096), P::ReadWrite, K::DmaWriteCombining).unwrap();
    assert!(matches!(format.decode(3, dma, format.root_context(0)).unwrap(),
        Decoded::Leaf { kind: K::DmaWriteCombining, .. }));
    assert_ne!(dma, raw);
    for malformed in [dma | (1 << 9), dma & !(1 << 63), dma & !(1 << 7)] {
        assert!(format.decode(3, malformed, format.root_context(0)).is_err());
    }
    let normal = format.encode_leaf(PhysAddr::new(4096), P::ReadWrite, K::Normal).unwrap();
    assert!(format.decode(3, normal | (1 << 9), format.root_context(0)).is_err());
    let fb = x86::Format::new_with_framebuffer(snapshot).unwrap();
    let fb_raw = fb.encode_leaf(PhysAddr::new(4096), P::ReadWrite, K::BootFramebuffer).unwrap();
    assert_eq!(fb_raw & (1 << 9), 0);
    assert!(matches!(fb.decode(3, fb_raw, fb.root_context(0)).unwrap(),
        Decoded::Leaf { kind: K::BootFramebuffer, .. }));
    let tagged = fb.encode_leaf(PhysAddr::new(4096), P::ReadWrite, K::DeviceWriteCombining).unwrap();
    assert!(matches!(fb.decode(3, tagged, fb.root_context(0)).unwrap(),
        Decoded::Leaf { kind: K::DeviceWriteCombining, .. }));

    assert!(format.encode_leaf(PhysAddr::new(4096), P::ReadExecute, K::DeviceWriteCombining).is_err());
    assert!(arm().encode_leaf(PhysAddr::new(4096), P::ReadWrite, K::DeviceWriteCombining).is_err());
    snapshot.pat = 6;
    assert!(x86::Format::new_with_device_wc(snapshot).is_err());
}
