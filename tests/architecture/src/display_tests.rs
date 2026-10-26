//! Pure framebuffer descriptor and cache-contract regression tests.
#[path = "../../../arch/aarch64/paging.rs"]
mod arm_paging;
#[path = "../../../arch/x86_64/paging.rs"]
mod x86_paging;
#[path = "../../../arch/x86_64/cache.rs"]
mod cache;
use aluminos_memory::{MemoryKind, Permissions, PhysAddr};
use aluminos_memory::tables::{Decoded, TableEncoder};
fn arm(mair: u64) -> arm_paging::Snapshot {
    arm_paging::Snapshot { physical_bits: 40, mair, normal_slot: 0, device_slot: 2,
        tcr: 0x2b5103510, sctlr: 0x30d0199d }
}
fn x86() -> x86_paging::Snapshot {
    x86_paging::Snapshot { physical_bits: 40, pat: 0x0000010500070406,
        normal_slot: 0, device_slot: 3, nx: true, pat_supported: true,
        cr0: 0x80010011, cr4: 0x20, efer: 0xd00, uniform_wb_mtrrs: true }
}
fn roundtrip<E: TableEncoder>(e: E, slot_mask: u64, slot_bits: u64, nx: u64) {
    let raw = e.encode_leaf(PhysAddr::new(0x200000), Permissions::ReadWrite, MemoryKind::BootFramebuffer).unwrap();
    assert_eq!(raw & slot_mask, slot_bits);
    assert!(e.encode_leaf(PhysAddr::new(0x200000), Permissions::ReadExecute, MemoryKind::BootFramebuffer).is_err());
    assert!(matches!(e.decode(3, raw, e.root_context(0)).unwrap(),
        Decoded::Leaf { kind: MemoryKind::BootFramebuffer, access, .. } if access.writable && !access.executable && !access.user));
    assert!(e.decode(3, raw & !nx, e.root_context(0)).is_err());
}
#[test]
fn distinct_arm_slot_accepts_only_firmware_wb_or_nc() {
    for attr in 0..=255u64 {
        let s = arm(0xff | attr << 8);
        let f = arm_paging::Format::new_with_framebuffer(s);
        assert_eq!(f.is_ok(), matches!(attr, 0xff | 0x44));
        if let Ok(f) = f { roundtrip(f, 7 << 2, 1 << 2, 1 << 53); }
    }
    assert!(arm_paging::Format::new(arm(0xffff)).unwrap()
        .encode_leaf(PhysAddr::new(0x200000), Permissions::ReadWrite, MemoryKind::BootFramebuffer).is_err());
}
#[test]
fn x86_slot_five_requires_wc_and_stays_nx() {
    roundtrip(x86_paging::Format::new_with_framebuffer(x86()).unwrap(), 0x98, 0x88, 1 << 63);
    for attr in [0, 4, 5, 6, 7, 255] {
        let mut s = x86(); s.pat = (s.pat & !(255 << 40)) | (attr << 40);
        assert!(x86_paging::Format::new_with_framebuffer(s).is_err());
    }
    let mut s = x86(); s.uniform_wb_mtrrs = false;
    assert!(x86_paging::Format::new_with_framebuffer(s).is_err());
}
fn mtrrs() -> cache::Mtrrs {
    cache::Mtrrs { bits: 40, cap: 0x508, default: 0xc06,
        fixed: [0x0606060606060606; 11], variable: [(0, 0); 16] }
}
#[test]
fn pat_wc_accepts_every_supported_resolved_mtrr_type() {
    let r = [cache::Range { start: 0x200000, end: 0x201000 }];
    for a in [0, 1, 4, 5, 6] {
        for b in [0, 1, 4, 5, 6] {
            let mut m = mtrrs();
            m.variable[0] = (0x200000 | a, 0xfffffff800);
            m.variable[1] = (0x200000 | b, 0xfffffff800);
            let defined = a == b || a == 0 || b == 0 || (a == 4 && b == 6) || (a == 6 && b == 4);
            assert_eq!(m.verify_framebuffer(&r).is_ok(), defined, "{a}/{b}");
            assert_eq!(m.verify(&r).is_ok(), a == 6 && b == 6);
        }
    }
}
#[test]
fn framebuffer_checks_boundaries_fixed_precedence_and_malformed_state() {
    let mut m = mtrrs();
    m.fixed[0] = 0;
    m.variable[0] = (1, 0xfffffff800);
    m.variable[1] = (5, 0xfffffff800);
    assert!(m.verify_framebuffer(&[cache::Range { start: 0, end: 4096 }]).is_ok());
    m.variable[0] = (0x201001, 0xfffffff800);
    m.variable[1] = (0x201005, 0xfffffff800);
    assert!(m.verify_framebuffer(&[cache::Range { start: 0x200000, end: 0x203000 }]).is_err());
    assert!(m.verify_framebuffer(&[cache::Range { start: 0x200000, end: 0x201000 }]).is_ok());
    m.variable[0].1 |= 1;
    assert!(m.verify_framebuffer(&[cache::Range { start: 0x200000, end: 0x201000 }]).is_err());
}
#[test]
fn arm_cache_clean_rounding_stays_inside_owned_pages() {
    use arm_paging::framebuffer_clean_range as plan;
    assert_eq!(plan(0x10004, 124, 0x10000, 0x11000, 4 << 16).unwrap(), (0x10000, 0x10080, 64));
    assert_eq!(plan(0x10000, 4096, 0x10000, 0x11000, 4 << 16).unwrap(), (0x10000, 0x11000, 64));
    assert!(plan(0x10004, 4096, 0x10000, 0x11000, 4 << 16).is_err());
    assert!(plan(0x11000, 64, 0x11000, 0x12000, 12 << 16).is_err());
    assert!(plan(u64::MAX - 3, 8, 0xfffffffffffff000, u64::MAX, 4 << 16).is_err());
    assert!(plan(0x10000, 0, 0x10000, 0x11000, 4 << 16).is_err());
}

use aluminos_memory::tables::{TableStore, TableId, TableError, build};
use aluminos_memory::{Manifest, Mapping, PhysRange, VirtAddr, VirtRange};
struct Store(Vec<[u64; 512]>);
impl TableStore for Store {
    fn capacity(&self) -> usize { self.0.len() }
    fn physical_address(&self, id: TableId) -> Result<PhysAddr, TableError> {
        self.0.get(id.0).ok_or(TableError::Storage)?;
        Ok(PhysAddr::new(0x100000 + id.0 as u64 * 4096))
    }
    fn read(&self, id: TableId, slot: usize) -> Result<u64, TableError> {
        self.0.get(id.0).and_then(|p| p.get(slot)).copied().ok_or(TableError::Storage)
    }
    fn write(&mut self, id: TableId, slot: usize, value: u64) -> Result<(), TableError> {
        *self.0.get_mut(id.0).and_then(|p| p.get_mut(slot)).ok_or(TableError::Storage)? = value;
        Ok(())
    }
}
fn inspect_framebuffer<E: TableEncoder>(encoder: E) {
    let roots = encoder.root_count();
    let mut manifest = Manifest::<2>::new();
    let fb = Mapping::new(
        VirtRange::new(VirtAddr::new(0xffff8000001ff000), 8192).unwrap(),
        PhysRange::new(PhysAddr::new(0x400000), 8192).unwrap(),
        Permissions::ReadWrite, MemoryKind::BootFramebuffer).unwrap();
    manifest.insert(fb).unwrap();
    // Even WB framebuffer pages cannot be relabeled/aliased as Normal RAM.
    assert!(manifest.insert(Mapping::new(
        VirtRange::new(VirtAddr::new(0xffff800000800000), 8192).unwrap(),
        fb.physical_range(), Permissions::ReadWrite, MemoryKind::Normal).unwrap()).is_err());
    let tables = build::<_, _, 8, 2>(Store(vec![[0; 512]; 8]), encoder, manifest)
        .unwrap().verify().unwrap();
    let physical: Vec<_> = (0..roots).map(|r| tables.root_physical_address(r).unwrap()).collect();
    assert!(tables.inspect_roots(&physical).is_ok());
}
#[test]
fn both_owned_formats_inspect_framebuffer_across_leaf_table_boundary() {
    inspect_framebuffer(arm_paging::Format::new_with_framebuffer(arm(0xffff)).unwrap());
    inspect_framebuffer(arm_paging::Format::new_with_framebuffer(arm(0x44ff)).unwrap());
    inspect_framebuffer(x86_paging::Format::new_with_framebuffer(x86()).unwrap());
}
