use aluminos_acpi::{
    dma::*,
    pci::{DmaTables, ResourceKind, Window},
};

fn tables(iort: Option<&[u8]>) -> DmaTables<'_> {
    DmaTables {
        iort,
        dmar: None,
        viot: None,
    }
}
fn root<'a>() -> RootInput<'a> {
    RootInput {
        segment: 0,
        first_bus: 0,
        last_bus: 255,
        requester_id: 0x1234,
        cca: Some(true),
        address_bits: None,
        local_dma: None,
    }
}
fn put(b: &mut [u8], at: usize, v: u32) {
    b[at..at + 4].copy_from_slice(&v.to_le_bytes());
}
fn checksum(b: &mut [u8]) {
    b[9] = 0;
    b[9] = 0u8.wrapping_sub(b.iter().fold(0u8, |a, b| a.wrapping_add(*b)));
}
fn table(sig: &[u8; 4], len: usize) -> Vec<u8> {
    let mut b = vec![0; len];
    b[..4].copy_from_slice(sig);
    put(&mut b, 4, len as u32);
    b
}
// DEN0049 E.b layouts, as emitted by virt's no-SMMU configuration.
fn iort() -> Vec<u8> {
    let mut b = table(b"IORT", 128);
    b[8] = 3;
    put(&mut b, 36, 2);
    put(&mut b, 40, 48);
    b[49..51].copy_from_slice(&24u16.to_le_bytes());
    b[51] = 1;
    put(&mut b, 64, 1);
    put(&mut b, 68, 7);
    b[72] = 2;
    b[73..75].copy_from_slice(&56u16.to_le_bytes());
    b[75] = 3;
    put(&mut b, 76, 1);
    put(&mut b, 80, 1);
    put(&mut b, 84, 36);
    put(&mut b, 88, 1);
    b[95] = 3;
    b[104] = 64;
    put(&mut b, 112, 0xffff);
    put(&mut b, 120, 48);
    checksum(&mut b);
    b
}
#[test]
fn its_route_is_not_memory_translation_or_admission() {
    let b = iort();
    let p = evaluate(root(), tables(Some(&b))).unwrap();
    assert_eq!(
        p.topology,
        Topology::ItsOnly(ItsRoute {
            its_identifier: 7,
            device_id: 0x1234
        })
    );
    assert_eq!(p.address_bits, Some(64));
    assert_eq!(p.coherence, Coherence::FirmwareCoherent);
    assert_eq!(p.obligations, PendingObligations::REQUIRED);
}
#[test]
fn no_tables_no_dma_no_cca_is_pending_not_identity() {
    let mut r = root();
    r.cca = None;
    let p = evaluate(r, tables(None)).unwrap();
    assert_eq!(p.topology, Topology::NoRemappingTableReported);
    assert_eq!(p.translation, Translation::LocalDmaAbsent);
    assert_eq!(p.coherence, Coherence::Unspecified);
    assert_eq!(p.address_bits, None);
    assert_eq!(p.obligations, PendingObligations::REQUIRED);
}
#[test]
fn translated_windows_are_numeric_constraints_only() {
    let w = [Window {
        kind: ResourceKind::Memory,
        bus_start: 0x1000,
        length: 0x1000,
        translation: 0x8000,
    }];
    let mut r = root();
    r.local_dma = Some(&w);
    r.address_bits = Some(16);
    assert_eq!(
        evaluate(r, tables(None)).unwrap().translation,
        Translation::LocalWindows { count: 1 }
    );
    r.address_bits = Some(12);
    assert_eq!(evaluate(r, tables(None)), Err(DmaError::AddressWidth));
    r.address_bits = Some(64);
    r.local_dma = Some(&[]);
    assert_eq!(evaluate(r, tables(None)), Err(DmaError::Bounds));
}
#[test]
fn reject_ambiguous_windows_and_numeric_overflow() {
    let w = Window {
        kind: ResourceKind::Memory,
        bus_start: 0,
        length: 4096,
        translation: 0,
    };
    let ws = [w, w];
    let mut r = root();
    r.local_dma = Some(&ws);
    assert_eq!(evaluate(r, tables(None)), Err(DmaError::Ambiguous));
    let ws = [Window {
        bus_start: u64::MAX,
        length: 2,
        ..w
    }];
    r.local_dma = Some(&ws);
    assert_eq!(evaluate(r, tables(None)), Err(DmaError::Bounds));
    r.local_dma = None;
    r.first_bus = 0x13;
    assert_eq!(evaluate(r, tables(None)), Err(DmaError::Requester));
}
#[test]
fn reject_noncoherent_conflicting_and_invalid_width_inputs() {
    let b = iort();
    let mut r = root();
    r.cca = Some(false);
    assert_eq!(evaluate(r, tables(Some(&b))), Err(DmaError::Coherence));
    for bits in [0, 65, 255] {
        r.cca = None;
        r.address_bits = Some(bits);
        assert_eq!(evaluate(r, tables(None)), Err(DmaError::AddressWidth));
    }
}
#[test]
fn remapping_presence_blocks_even_with_its_route() {
    let b = iort();
    for sig in [b"DMAR", b"VIOT"] {
        let mut remap = table(sig, 48);
        checksum(&mut remap);
        let mut t = tables(Some(&b));
        if sig == b"DMAR" {
            t.dmar = Some(&remap);
        } else {
            t.viot = Some(&remap);
        }
        assert_eq!(evaluate(root(), t), Err(DmaError::RemappingPresent));
    }
}
#[test]
fn reject_truncation_checksum_revision_capacity_and_bad_graphs() {
    let b = iort();
    for n in 0..b.len() {
        assert!(evaluate(root(), tables(Some(&b[..n]))).is_err());
    }
    for (at, value) in [
        (8, 9),
        (36, 65),
        (40, 49),
        (75, 9),
        (80, 65),
        (84, 16),
        (120, 49),
        (120, 72),
        (124, 1),
        (112, 0x10000),
        (100, 1),
    ] {
        let mut bad = b.clone();
        put(&mut bad, at, value);
        checksum(&mut bad);
        assert!(evaluate(root(), tables(Some(&bad))).is_err(), "offset {at}");
    }
    let mut bad = b.clone();
    bad[68] ^= 1;
    assert_eq!(evaluate(root(), tables(Some(&bad))), Err(DmaError::Table));
    let mut bad = b.clone();
    bad[72] = 4;
    checksum(&mut bad);
    assert_eq!(
        evaluate(root(), tables(Some(&bad))),
        Err(DmaError::UnsupportedGraph)
    );
}
#[test]
fn mapping_count_is_inclusive_and_device_id_is_translated() {
    let mut b = iort();
    put(&mut b, 108, 0x1234);
    put(&mut b, 112, 0);
    put(&mut b, 116, 99);
    checksum(&mut b);
    assert_eq!(
        evaluate(root(), tables(Some(&b))).unwrap().topology,
        Topology::ItsOnly(ItsRoute {
            its_identifier: 7,
            device_id: 99
        })
    );
    let mut r = root();
    r.requester_id += 1;
    assert_eq!(evaluate(r, tables(Some(&b))), Err(DmaError::Requester));
}

#[test]
fn reject_overlapping_edges_duplicate_roots_and_output_overflow() {
    let mut b = iort();
    let edge = b[108..128].to_vec();
    b.extend_from_slice(&edge);
    put(&mut b, 4, 148);
    b[73..75].copy_from_slice(&76u16.to_le_bytes());
    put(&mut b, 80, 2);
    checksum(&mut b);
    assert_eq!(evaluate(root(), tables(Some(&b))), Err(DmaError::Ambiguous));
    let mut b = iort();
    let rc = b[72..].to_vec();
    b.extend_from_slice(&rc);
    put(&mut b, 4, 184);
    put(&mut b, 36, 3);
    put(&mut b, 132, 2);
    checksum(&mut b);
    assert_eq!(evaluate(root(), tables(Some(&b))), Err(DmaError::Ambiguous));
    let mut b = iort();
    put(&mut b, 116, u32::MAX);
    checksum(&mut b);
    assert_eq!(evaluate(root(), tables(Some(&b))), Err(DmaError::Bounds));
}

#[test]
fn coherence_flags_do_not_substitute_for_cca() {
    for (cca, flags) in [(1, 0), (0, 3), (0, 0), (0, 1)] {
        let mut b = iort();
        put(&mut b, 88, cca);
        b[95] = flags;
        checksum(&mut b);
        let mut r = root();
        r.cca = None;
        assert_eq!(evaluate(r, tables(Some(&b))), Err(DmaError::Coherence));
    }
    let mut b = iort();
    b[95] = 7;
    checksum(&mut b);
    assert_eq!(
        evaluate(root(), tables(Some(&b))),
        Err(DmaError::UnsupportedGraph)
    );
}

#[test]
fn explicit_capacity_and_parent_side_overlap() {
    let w = Window {
        kind: ResourceKind::Memory,
        bus_start: 0,
        length: 4096,
        translation: 8192,
    };
    let windows = [w; MAX_WINDOWS + 1];
    let mut r = root();
    r.local_dma = Some(&windows);
    assert_eq!(evaluate(r, tables(None)), Err(DmaError::Capacity));
    let windows = [
        w,
        Window {
            bus_start: 8192,
            translation: 0,
            ..w
        },
    ];
    r.local_dma = Some(&windows);
    assert_eq!(evaluate(r, tables(None)), Err(DmaError::Ambiguous));
    let mut b = iort();
    put(&mut b, 36, (MAX_NODES + 1) as u32);
    checksum(&mut b);
    assert_eq!(evaluate(root(), tables(Some(&b))), Err(DmaError::Capacity));
    let b = vec![0; MAX_TABLE_BYTES + 1];
    assert_eq!(evaluate(root(), tables(Some(&b))), Err(DmaError::Capacity));
}

#[test]
fn dmar_root_endpoint_selects_scoped_unit_before_segment_default() {
    let mut b = table(b"DMAR", 48 + 16 + 24);
    b[36] = 41;
    let default = &mut b[48..64];
    default[2..4].copy_from_slice(&16u16.to_le_bytes());
    default[4] = 1;
    default[8..16].copy_from_slice(&0xfc801000u64.to_le_bytes());
    let scoped = &mut b[64..];
    scoped[2..4].copy_from_slice(&24u16.to_le_bytes());
    scoped[8..16].copy_from_slice(&0xfc800000u64.to_le_bytes());
    scoped[16..].copy_from_slice(&[1, 8, 0, 0, 0, 0, 2, 0]);
    checksum(&mut b);

    let igpu = dmar_root_endpoint(&b, 0, 0, 2, 0).unwrap();
    assert_eq!(igpu.register_base, 0xfc800000);
    let xhci = dmar_root_endpoint(&b, 0, 0, 20, 0).unwrap();
    assert_eq!(xhci.register_base, 0xfc801000);
    assert_eq!(xhci.host_address_bits, 42);
    assert_eq!(dmar_root_endpoint(&b, 1, 0, 20, 0), Err(DmaError::Requester));
}

#[test]
fn dmar_bridge_scope_covers_only_downstream_requesters() {
    let mut b = table(b"DMAR", 72);
    b[36] = 41;
    b[50..52].copy_from_slice(&24u16.to_le_bytes());
    b[56..64].copy_from_slice(&0xfc800000u64.to_le_bytes());
    b[64..].copy_from_slice(&[2, 8, 0, 0, 0, 4, 6, 1]);
    checksum(&mut b);
    assert!(dmar_endpoint(&b, 0, 4, &[[6, 1], [0, 0]]).is_ok());
    assert_eq!(dmar_endpoint(&b, 0, 4, &[[6, 1]]), Err(DmaError::Requester));
    assert_eq!(dmar_endpoint(&b, 0, 4, &[[7, 1], [0, 0]]), Err(DmaError::Requester));
}
