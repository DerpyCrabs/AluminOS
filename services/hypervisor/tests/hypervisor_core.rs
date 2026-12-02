use aluminos_hypervisor::{ept::*, guest_memory::*, linux_boot::*, virtqueue::*};

fn slot(gpa: u64, readonly: bool) -> MemorySlot {
    MemorySlot {
        gpa,
        size: 4096,
        hpa: gpa + 8192,
        readonly,
    }
}

#[test]
fn memory_ranges() {
    let mut map = GuestMemoryMap::new();
    map.insert(slot(4096, true)).unwrap();
    map.insert(slot(0, false)).unwrap();
    assert_eq!(map.insert(slot(1, false)), Err(MemoryError::Overlap));
    assert_eq!(map.translate(GuestPhysAddr(33)), Ok(8225));
    assert_eq!(map.validate_range(4095, 2, false), Ok(()));
    assert_eq!(
        map.validate_range(4095, 2, true),
        Err(MemoryError::ReadOnly)
    );
    assert_eq!(
        map.validate_range(8191, 2, false),
        Err(MemoryError::Unmapped)
    );
    assert_eq!(
        map.validate_range(u64::MAX, 1, false),
        Err(MemoryError::Overflow)
    );
}

#[test]
fn ept_walk() {
    let mut frames = [[u64::MAX; 512]; 4];
    let mut pool = frames.iter_mut().enumerate();
    let mut builder =
        EptTableBuilder::new(|| pool.next().map(|(i, f)| ((i as u64 + 1) * 4096, f))).unwrap();
    let small = (1 << 39) + (2 << 30) + (3 << 21) + (4 << 12);
    let large = (1 << 39) + (2 << 30) + (5 << 21);
    let p = EptPermissions {
        read: true,
        write: true,
        execute: false,
    };
    builder
        .map(small, 0x91000, false, p, EptMemoryType::WriteBack)
        .unwrap();
    builder
        .map(large, 0x400000, true, p, EptMemoryType::WriteBack)
        .unwrap();
    assert_eq!(builder.pointer().0, 0x101e);
    assert_eq!(builder.table(0x1000).unwrap()[1], 0x2007);
    assert_eq!(builder.table(0x2000).unwrap()[2], 0x3007);
    assert_eq!(builder.table(0x3000).unwrap()[3], 0x4007);
    assert_eq!(builder.table(0x4000).unwrap()[4], 0x91033);
    assert_eq!(builder.table(0x3000).unwrap()[5], 0x4000b3);
    assert_eq!(builder.table(0x3000).unwrap()[4], 0);
    assert_eq!(
        builder.map(large, 0, false, p, EptMemoryType::Uncacheable),
        Err(EptError::Conflict)
    );
}

#[test]
fn linux_image_and_zero_page() {
    let mut image = vec![0; 4096];
    image[0x1fe..0x200].copy_from_slice(&0xaa55u16.to_le_bytes());
    image[0x200..0x202].copy_from_slice(&[0xeb, 0x6a]);
    image[0x202..0x206].copy_from_slice(b"HdrS");
    image[0x206..0x208].copy_from_slice(&0x20cu16.to_le_bytes());
    image[0x211] = 0x81;
    image[0x236] = 1;
    image[0x230..0x234].copy_from_slice(&0x200000u32.to_le_bytes());
    image[0x260..0x264].copy_from_slice(&0x800000u32.to_le_bytes());
    let info = parse_bzimage_header(&image).unwrap();
    assert_eq!(
        (
            info.setup_sects,
            info.payload_offset,
            info.kernel_alignment,
            info.init_size
        ),
        (4, 2560, 0x200000, Some(0x800000))
    );
    assert!(info.supports_64bit_entry);
    let entry = E820Entry {
        address: 4096,
        size: 8192,
        kind: 1,
    };
    let page = build_boot_params(&info, 123, 456, 789, &[entry]).unwrap();
    assert_eq!(&page[0x210..0x212], &[255, 1]);
    for (offset, value) in [(0x228, 123u32), (0x218, 456), (0x21c, 789)] {
        assert_eq!(&page[offset..offset + 4], &value.to_le_bytes());
    }
    assert_eq!(page[0x1e8], 1);
    assert_eq!(&page[0x2d0..0x2d8], &entry.address.to_le_bytes());
    assert_eq!(&page[0x2d8..0x2e0], &entry.size.to_le_bytes());
    assert_eq!(&page[0x2e0..0x2e4], &entry.kind.to_le_bytes());
    assert!(matches!(
        parse_bzimage_header(&image[..500]),
        Err(BootError::Truncated)
    ));
    image[0x206] = 5;
    assert!(matches!(
        parse_bzimage_header(&image),
        Err(BootError::Protocol)
    ));
    image[0x206] = 6;
    assert_eq!(parse_bzimage_header(&image).unwrap().init_size, None);
    image[0x202] = 0;
    assert!(matches!(
        parse_bzimage_header(&image),
        Err(BootError::Magic)
    ));
}

#[test]
fn split_queue() {
    let mut map = GuestMemoryMap::new();
    map.insert(slot(0, false)).unwrap();
    let mut descs = [
        VirtqDesc {
            addr: 16,
            len: 8,
            flags: DescFlags(1),
            next: 1,
        },
        VirtqDesc {
            addr: 24,
            len: 8,
            flags: DescFlags(2),
            next: 0,
        },
    ];
    let chain = DescriptorChain::walk(&descs, 0, &map).unwrap();
    assert_eq!(chain.readable.len(), 1);
    assert_eq!(chain.writable.len(), 1);
    assert_eq!((chain.readable[0].addr, chain.writable[0].addr), (16, 24));
    descs[1].flags = DescFlags(3);
    assert!(matches!(
        DescriptorChain::walk(&descs, 0, &map),
        Err(QueueError::Cycle)
    ));
    descs[1].addr = 4095;
    assert!(matches!(
        DescriptorChain::walk(&descs, 0, &map),
        Err(QueueError::Memory(MemoryError::Unmapped))
    ));
    let mut bytes = [0; 20];
    bytes[2..4].copy_from_slice(&u16::MAX.to_le_bytes());
    UsedRing::new(&mut bytes, 2).unwrap().push(1, 8).unwrap();
    assert_eq!(&bytes[2..4], &[0, 0]);
    assert_eq!(&bytes[12..20], &[1, 0, 0, 0, 8, 0, 0, 0]);
}
