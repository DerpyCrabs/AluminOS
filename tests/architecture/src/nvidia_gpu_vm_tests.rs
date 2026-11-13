#[path="../../../kernel/src/nvidia_gpu_vm.rs"]
mod vm;
use vm::{Aperture,Mapping};
#[test]
fn firmware_vram_directory_rejects_leaf_aperture_reserved_bits_and_bounds() {
    assert_eq!(vm::vram_directory(0,1<<33),Ok(None));
    assert_eq!(vm::vram_directory(0x175a2b02,1<<33),Ok(Some(0x175a2b000)));
    assert_eq!(vm::vram_directory(0x175a2b0a,1<<33),Ok(Some(0x175a2b000)));
    for raw in [2,0x175a2b03,0x175a2b04,0x175a2b06,0x175a2b12,(1u64<<33)|2] {
        assert!(vm::vram_directory(raw,1<<37).is_err());
    }
    assert!(vm::vram_directory(0x175a2b02,0x175a2bfff).is_err());
}
fn read(bytes:&[u8],at:usize)->u64 {u64::from_le_bytes(bytes[at..at+8].try_into().unwrap())}

#[test]
fn gpu_vm_walks_owned_five_level_tables_and_leaves_guards_invalid() {
    let root=0x12345000u64;
    let mut out=vec![0xcc;vm::TABLE_BYTES];
    let maps=[Mapping {va:0x200000,physical:0x172da0000,bytes:65536,aperture:Aperture::Vram},
        Mapping {va:0x220000,physical:0x30000000,bytes:65536,aperture:Aperture::CoherentRam}];
    vm::build(&mut out,root,&maps).unwrap();
    // Independent VA-bit walker, including dual PDE's small-page half.
    for map in maps {
        for offset in (0..map.bytes).step_by(4096) {
            let va=map.va+offset;let mut table=root;
            for (shift,mask,stride,half) in [(47,3,8,0),(38,511,8,0),(29,511,8,0),(21,255,16,8)] {
                let entry=read(&out,(table-root) as usize+((va>>shift)&mask) as usize*stride+half);
                assert_eq!(entry&15,12);table=(entry&!255)<<4;
            }
            let pte=read(&out,(table-root) as usize+((va>>12)&511) as usize*8);
            assert_eq!((pte&!255)<<4,map.physical+offset);
            assert_eq!(pte&15,match map.aperture {Aperture::Vram=>1,Aperture::CoherentRam=>13});
        }
    }
    assert_eq!(read(&out,3*4096+16),0); // no big-page alias
    assert_eq!(read(&out,4*4096+16*8),0); // guard after VRAM
    assert_eq!(read(&out,4*4096+48*8),0); // guard after sysmem
    assert!(out[8..4096].iter().all(|b|*b==0));
}
#[test]
fn gpu_vm_rejects_bad_extents_and_overlaps_before_mutating_tables() {
    let good=Mapping {va:vm::VA_BASE,physical:0x100000,bytes:4096,aperture:Aperture::Vram};
    let mut out=vec![0xcc;vm::TABLE_BYTES];
    for root in [0,1,1<<40,u64::MAX-4095] {assert!(vm::build(&mut out,root,&[good]).is_err());}
    for bad in [Mapping {va:0,..good},Mapping {va:vm::VA_BASE+1,..good},
        Mapping {physical:0,..good},Mapping {physical:1<<37,..good},Mapping {physical:1<<40,..good},Mapping {bytes:0,..good},
        Mapping {bytes:4097,..good},Mapping {bytes:vm::VA_BYTES+4096,..good}] {
        assert!(vm::build(&mut out,0x20000000,&[bad]).is_err());
    }
    assert_eq!(vm::build(&mut out,0x20000000,&[good,good]),Err(vm::Error::Overlap));
    assert!(out.iter().all(|b|*b==0xcc));
}

#[test]
fn gpu_vm_maps_full_frames_across_leaf_tables_without_mapping_holes() {
    let maps=[Mapping {va:0x200000,physical:0x10000000,bytes:4096,aperture:Aperture::CoherentRam},
        Mapping {va:0x5f8000,physical:0x20000000,bytes:33*4096,aperture:Aperture::CoherentRam},
        Mapping {va:0x2000000,physical:0x100000000,bytes:3840*2160*4,aperture:Aperture::Vram}];
    let root=0x40000000;let mut out=vec![0xcc;vm::table_bytes(&maps).unwrap()];
    vm::build(&mut out,root,&maps).unwrap();
    let translate=|va:u64| {
        let mut table=root;
        for (shift,mask,stride,half) in [(47,3,8,0),(38,511,8,0),(29,511,8,0),(21,255,16,8)] {
            let entry=read(&out,(table-root) as usize+((va>>shift)&mask) as usize*stride+half);
            if entry==0 {return None;}
            assert_eq!(entry&15,12);table=(entry&!255)<<4;
        }
        let pte=read(&out,(table-root) as usize+((va>>12)&511) as usize*8);
        if pte==0 {None} else {Some(((pte&!255)<<4,pte&15))}
    };
    for m in maps {for offset in (0..m.bytes).step_by(4096) {
        assert_eq!(translate(m.va+offset),Some((m.physical+offset,match m.aperture {Aperture::Vram=>1,Aperture::CoherentRam=>13})));
    }
        assert_eq!(translate(m.va+m.bytes),None);
        assert_eq!(translate(m.va-4096),None);
    }
    assert_eq!(translate(0x1000000),None);
    assert!(out.len()<40*4096,"sparse holes must not allocate leaf tables");
    let mut bad=vec![0xcc;out.len()-4096];assert!(vm::build(&mut bad,root,&maps).is_err());
    assert!(bad.iter().all(|&b|b==0xcc));
    assert_eq!(vm::table_bytes(&[maps[1],maps[0]]),Err(vm::Error::Overlap));
}

#[test]
fn gpu_vm_high_arenas_cross_every_directory_boundary_without_aliasing() {
    let mut maps=vec![Mapping {va:vm::VA_BASE,physical:0x100000,bytes:4096,aperture:Aperture::Vram}];
    for (i,shift) in [21,29,32,38,47,49].into_iter().enumerate() {
        let boundary=1u64<<shift;
        if shift==21 {continue;} // low reserved region ends at this boundary
        maps.push(Mapping {va:boundary-4096,physical:0x200000+i as u64*65536,
            bytes:if shift==49 {4096} else {8192},aperture:Aperture::CoherentRam});
    }
    let root=0x40000000;
    let mut out=vec![0xcc;vm::table_bytes(&maps).unwrap()];
    assert!(out.len()<64*4096,"VA gaps must not allocate page tables");
    vm::build(&mut out,root,&maps).unwrap();
    let translate=|va:u64| {
        let mut table=root;
        for (shift,mask,stride,half) in [(47,3,8,0),(38,511,8,0),(29,511,8,0),(21,255,16,8)] {
            let entry=read(&out,(table-root) as usize+((va>>shift)&mask) as usize*stride+half);
            if entry==0 {return None;}
            assert_eq!(entry&15,12);table=(entry&!255)<<4;
            assert!(table>=root && table<root+out.len() as u64);
        }
        let pte=read(&out,(table-root) as usize+((va>>12)&511) as usize*8);
        if pte==0 {None} else {Some(((pte&!255)<<4,pte&15))}
    };
    for m in &maps {
        for offset in (0..m.bytes).step_by(4096) {
            assert_eq!(translate(m.va+offset),Some((m.physical+offset,match m.aperture {Aperture::Vram=>1,Aperture::CoherentRam=>13})));
        }
        assert_eq!(translate(m.va-4096),None);
        if m.va+m.bytes<vm::VA_LIMIT {assert_eq!(translate(m.va+m.bytes),None);}
    }
    assert_eq!(translate(1<<40),None);
    let original=out.clone();
    for bad in [Mapping {va:vm::VA_LIMIT,..maps[0]},Mapping {va:vm::VA_LIMIT-4096,bytes:8192,..maps[0]}] {
        assert_eq!(vm::build(&mut out,root,&[bad]),Err(vm::Error::Address));assert_eq!(out,original);
    }
}

#[test]
fn gpu_vm_reservations_exclude_mappings_without_allocating_hole_tables() {
    let map=Mapping {va:vm::VA_BASE,physical:0x100000,bytes:4096,aperture:Aperture::CoherentRam};
    let high=vm::Reservation {va:1<<44,bytes:1<<32};
    let size=vm::table_bytes_reserved(&[map],&[high]).unwrap();
    assert_eq!(size,vm::table_bytes(&[map]).unwrap());
    let mut ordinary=vec![0;size];let mut reserved=vec![0xcc;size];
    vm::build(&mut ordinary,0x20000000,&[map]).unwrap();
    vm::build_reserved(&mut reserved,0x20000000,&[map],&[high]).unwrap();
    assert_eq!(ordinary,reserved);
    for va in [high.va,high.va+4096,high.va+high.bytes-4096] {
        let bad=[map,Mapping {va,..map}];let mut out=vec![0xcc;size];
        assert_eq!(vm::table_bytes_reserved(&bad,&[high]),Err(vm::Error::Overlap));
        assert_eq!(vm::build_reserved(&mut out,0x20000000,&bad,&[high]),Err(vm::Error::Overlap));
        assert!(out.iter().all(|&b|b==0xcc));
    }
    for va in [high.va-4096,high.va+high.bytes] {
        assert!(vm::table_bytes_reserved(&[map,Mapping {va,..map}],&[high]).is_ok());
    }
    for bad in [vm::Reservation {va:0,..high},vm::Reservation {va:high.va+1,..high},
        vm::Reservation {bytes:0,..high},vm::Reservation {bytes:4097,..high},
        vm::Reservation {va:vm::VA_LIMIT-4096,bytes:8192},vm::Reservation {va:u64::MAX-4095,bytes:8192}] {
        assert!(vm::table_bytes_reserved(&[map],&[bad]).is_err());
    }
    assert_eq!(vm::table_bytes_reserved(&[map],&[high,high]),Err(vm::Error::Overlap));
    let next=vm::Reservation {va:high.va+high.bytes,..high};
    assert!(vm::table_bytes_reserved(&[map],&[high,next]).is_ok());
    assert_eq!(vm::table_bytes_reserved(&[map],&[next,high]),Err(vm::Error::Overlap));
}

#[test]
fn gpu_vm_existing_leaf_rebind_keeps_other_pages_and_rejects_foreign_tables() {
    let root=0x10000000;
    let maps=[Mapping {va:0x400000,physical:0x20000000,bytes:8192,aperture:Aperture::CoherentRam},
        Mapping {va:1<<38,physical:0x30000000,bytes:4096,aperture:Aperture::CoherentRam}];
    let mut out=vec![0;vm::table_bytes(&maps).unwrap()];
    vm::build(&mut out,root,&maps).unwrap();
    for va in [0x400000,0x401000,1<<38] {
        let offset=vm::leaf_offset(root,out.len(),va,|at|Ok(read(&out,at))).unwrap();
        assert_eq!(read(&out,offset),vm::page_entry(if va<1<<38 {0x20000000+va-0x400000}else{0x30000000},Aperture::CoherentRam).unwrap());
    }
    let offset=vm::leaf_offset(root,out.len(),0x400000,|at|Ok(read(&out,at))).unwrap();
    let before=out.clone();
    let entry=vm::page_entry(0x40000000,Aperture::CoherentRam).unwrap();
    out[offset..offset+8].copy_from_slice(&entry.to_le_bytes());
    assert_eq!(&out[..offset],&before[..offset]);assert_eq!(&out[offset+8..],&before[offset+8..]);
    for va in [0,0x400001,1<<49,1<<47] {
        assert!(vm::leaf_offset(root,out.len(),va,|at|Ok(read(&out,at))).is_err());
    }
    for bad in [0,(root>>4)|12,((root-4096)>>4)|12,((root+out.len() as u64)>>4)|12,1<<40,13] {
        out[..8].copy_from_slice(&bad.to_le_bytes());
        assert!(vm::leaf_offset(root,out.len(),0x400000,|at|Ok(read(&out,at))).is_err());
    }
    for physical in [0,1,1<<40] {assert!(vm::page_entry(physical,Aperture::CoherentRam).is_err());}
    assert!(vm::page_entry(1<<37,Aperture::Vram).is_err());
}

#[test]
fn gpu_vm_invalidation_targets_owned_pdb_with_global_ack_and_sysmembar() {
    assert_eq!(vm::invalidate_pdb(0x1234567000),Ok([0x12345672,0,0x800000c1]));
    assert_eq!(vm::invalidate_pdb((1<<40)-4096),Ok([0xfffffff2,0,0x800000c1]));
    for bad in [0,1,4097,1<<40,u64::MAX] {assert!(vm::invalidate_pdb(bad).is_err());}
}

#[test]
fn gpu_vm_map_unmap_requires_expected_leaf_and_rejects_duplicate_mapping() {
    let old=0x20000000;let new=0x30000000;
    let present=vm::page_entry(old,Aperture::CoherentRam).unwrap();
    assert_eq!(vm::page_transition(present,Some(old),None),Ok(0));
    assert_eq!(vm::page_transition(0,None,Some(new)),vm::page_entry(new,Aperture::CoherentRam));
    assert!(vm::page_transition(present,None,Some(new)).is_err());
    assert!(vm::page_transition(0,Some(old),None).is_err());
    assert!(vm::page_transition(present,Some(new),None).is_err());
    assert!(vm::page_transition(0,None,None).is_err());
    for bad in [0,1,1<<40] {
        assert!(vm::page_transition(0,None,Some(bad)).is_err());
        assert!(vm::page_transition(present,Some(bad),None).is_err());
    }
}

#[test]
fn gpu_vm_grows_discontiguous_owned_directories_and_reuses_paths() {
    struct Model {pages:std::collections::BTreeMap<u64,[u64;512]>,next:u64,remaining:usize}
    impl vm::Tables for Model {
        fn read(&self,a:u64)->Result<u64,vm::Error> {self.pages.get(&(a&!4095)).map(|p|p[((a&4095)/8) as usize]).ok_or(vm::Error::Bounds)}
        fn write(&mut self,a:u64,v:u64)->Result<(),vm::Error> {self.pages.get_mut(&(a&!4095)).ok_or(vm::Error::Bounds)?[((a&4095)/8) as usize]=v;Ok(())}
        fn allocate(&mut self)->Result<u64,vm::Error> {
            if self.remaining==0 {return Err(vm::Error::Bounds);}
            self.remaining-=1;self.next-=0x3000;self.pages.insert(self.next,[0;512]);Ok(self.next)
        }
    }
    use vm::Tables;
    let root=0x1000000;let mut m=Model {pages:[(root,[0;512])].into(),next:root,remaining:16};
    let va=(1<<39)+0x600000;
    assert_eq!(vm::lookup_leaf(&mut m,root,va),Ok(None));assert_eq!(m.pages.len(),1);
    let at=vm::grow_leaf(&mut m,root,va,true).unwrap();assert_eq!(m.pages.len(),5);
    m.write(at,vm::page_entry(0x20000000,Aperture::CoherentRam).unwrap()).unwrap();
    assert_eq!(vm::grow_leaf(&mut m,root,va,false),Ok(at));
    assert_eq!(vm::lookup_leaf(&mut m,root,va),Ok(Some(at)));
    assert_eq!(vm::grow_leaf(&mut m,root,va+4096,true),Ok(at+8));assert_eq!(m.pages.len(),5);
    assert_eq!(m.read(at+8),Ok(0));
    assert!(vm::grow_leaf(&mut m,root,va+(1<<21),false).is_err());
    vm::grow_leaf(&mut m,root,va+(1<<21),true).unwrap();assert_eq!(m.pages.len(),6);
    m.remaining=0;assert!(vm::grow_leaf(&mut m,root,1<<47,true).is_err());
    assert_eq!(m.read(root+8),Ok(0)); // no parent published on allocation failure
    let before=m.pages.len();m.remaining=2;
    assert!(vm::grow_leaf(&mut m,root,1<<47,true).is_err());
    assert_eq!(m.pages.len(),before+2); // partial path remains owned
    m.remaining=2;vm::grow_leaf(&mut m,root,1<<47,true).unwrap();
    assert_eq!(m.pages.len(),before+4); // resume without leaking duplicate tables
    m.write(root+8,(root>>4)|12).unwrap();
    assert!(vm::grow_leaf(&mut m,root,1<<47,false).is_err()); // cycle
    assert!(vm::lookup_leaf(&mut m,root,1<<47).is_err());
    m.write(root+8,(0x80000000>>4)|12).unwrap();
    assert!(vm::grow_leaf(&mut m,root,1<<47,false).is_err()); // foreign page
    assert!(vm::lookup_leaf(&mut m,root,1<<47).is_err());
}

#[test]
fn image_leaf_kind_does_not_alias_physical_address_or_aperture() {
    for (aperture,limit,flags) in [(Aperture::Vram,1u64<<37,1),(Aperture::CoherentRam,1u64<<40,13)] {
        for physical in [4096,limit-4096] {
            for kind in 0..=6 {
                let page=vm::Page {physical,aperture,kind,raw_compressed:false};
                let entry=page.entry().unwrap();
                assert_eq!(entry>>56,u64::from(kind));
                assert_eq!((entry&0x0000_000f_ffff_ff00)<<4,physical);
                assert_eq!(entry&255,flags);
                assert_eq!(entry&0x00ff_fff0_0000_0000,0);
                assert_eq!(vm::leaf_transition(0,None,Some(page)),Ok(entry));
                assert_eq!(vm::leaf_transition(entry,Some(page),None),Ok(0));
                let wrong_kind=vm::Page {kind:(kind+1)%7,..page};
                assert_eq!(vm::leaf_transition(entry,Some(wrong_kind),None),Err(vm::Error::Overlap));
                let wrong_aperture=vm::Page {aperture:match aperture {Aperture::Vram=>Aperture::CoherentRam,Aperture::CoherentRam=>Aperture::Vram},..page};
                assert!(vm::leaf_transition(entry,Some(wrong_aperture),None).is_err());
            }
        }
        for kind in 7..=255 {
            let page=vm::Page {physical:4096,aperture,kind,raw_compressed:false};
            assert_eq!(vm::leaf_transition(0,None,Some(page)),Err(vm::Error::Address));
        }
    }
}

#[test]
fn image_leaf_rebind_requires_exact_old_kind_and_retains_legacy_pitch_encoding() {
    let pitch=vm::Page::coherent(0x12345000);
    let tiled=vm::Page {kind:6,..pitch};
    assert_eq!(pitch.entry(),vm::page_entry(pitch.physical,Aperture::CoherentRam));
    let entry=vm::leaf_transition(pitch.entry().unwrap(),Some(pitch),Some(tiled)).unwrap();
    assert_eq!(entry,tiled.entry().unwrap());
    assert_eq!(vm::page_transition(entry,Some(pitch.physical),None),Err(vm::Error::Overlap));
    assert_eq!(vm::leaf_transition(entry,Some(tiled),Some(pitch)),pitch.entry());
    assert_eq!(vm::leaf_transition(0,None,None),Err(vm::Error::Address));
    for physical in [0,1,(1<<40),u64::MAX] {
        assert!(vm::Page::coherent(physical).entry().is_err());
    }
}

#[test]
fn image_leaf_matches_nvidia_ver2_wire_fields() {
    // MIT NVIDIA TU102 dev_mmu.h: VER2_VALID=0, APERTURE=2:1,
    // VOL=3, ADDRESS_SYS=53:8 (physical>>12), KIND=63:56.
    // Literal wire vectors catch confusing legacy PTE_KIND=43:36 with v2.
    assert_eq!(vm::Page {physical:0x12345000,aperture:Aperture::Vram,kind:2,raw_compressed:false}.entry(),
        Ok(0x0200_0000_0123_4501));
    assert_eq!(vm::Page {physical:0x12345000,aperture:Aperture::CoherentRam,kind:6,raw_compressed:false}.entry(),
        Ok(0x0600_0000_0123_450d));
}

#[test]
fn leaf_batch_reuses_paths_but_checks_every_mapping_and_region_boundary() {
    struct Model {pages:std::collections::BTreeMap<u64,[u64;512]>,reads:std::cell::Cell<usize>,next:u64}
    impl vm::Tables for Model {
        fn read(&self,a:u64)->Result<u64,vm::Error> {
            self.reads.set(self.reads.get()+1);
            self.pages.get(&(a&!4095)).map(|p|p[((a&4095)/8) as usize]).ok_or(vm::Error::Bounds)
        }
        fn write(&mut self,a:u64,v:u64)->Result<(),vm::Error> {
            self.pages.get_mut(&(a&!4095)).ok_or(vm::Error::Bounds)?[((a&4095)/8) as usize]=v;Ok(())
        }
        fn allocate(&mut self)->Result<u64,vm::Error> {
            self.next-=0x3000;self.pages.insert(self.next,[0;512]);Ok(self.next)
        }
    }
    let root=0x1000000;let mut m=Model {pages:[(root,[0;512])].into(),reads:0.into(),next:root};
    let base=vm::VA_BASE;let page=|i|vm::Page::coherent(0x20000000+i*4096);
    {
        let mut batch=vm::LeafBatch::new(&mut m,root).unwrap();
        // Cross a 2 MiB boundary into a separately allocated leaf table.
        for i in 0..513 {batch.replace(base+i*4096,None,Some(page(i))).unwrap();}
        assert_eq!(batch.replace(base+512*4096,None,Some(page(512))),Err(vm::Error::Overlap));
        assert_eq!(batch.replace(base+512*4096,Some(page(0)),None),Err(vm::Error::Overlap));
        assert!(!batch.is_unmapped(base+512*4096).unwrap());
        for bad in [0,base+1,vm::VA_LIMIT,u64::MAX] {assert!(batch.is_unmapped(bad).is_err());}
        // Failed lookups must not poison a cached, valid region.
        batch.replace(base+512*4096,Some(page(512)),None).unwrap();
        assert!(batch.is_unmapped(base+512*4096).unwrap());
        assert_eq!(batch.replace(base+512*4096,Some(page(512)),None),Err(vm::Error::Overlap));
    }
    // One current-PTE read per access, plus five reads per newly walked path;
    // not four directory reads repeated for all 513 pages.
    assert!(m.reads.get()<540,"unexpected directory rereads: {}",m.reads.get());
    let pages=m.pages.len();m.reads.set(0);
    {
        let mut batch=vm::LeafBatch::new(&mut m,root).unwrap();
        assert!(batch.is_unmapped(base+(1<<22)).unwrap());
        for i in 0..512 {
            assert!(!batch.is_unmapped(base+i*4096).unwrap());
            batch.replace(base+i*4096,Some(page(i)),None).unwrap();
            assert!(batch.is_unmapped(base+i*4096).unwrap());
        }
    }
    assert_eq!(m.pages.len(),pages); // A release check never grows absent paths.
    assert!(m.reads.get()<1550);
    // A new batch re-walks the tree: no cache survives a directory mutation.
    use vm::Tables;
    m.write(root,(root>>4)|12).unwrap();
    let mut batch=vm::LeafBatch::new(&mut m,root).unwrap();
    assert_eq!(batch.is_unmapped(base),Err(vm::Error::Overlap));
}

#[test]
fn gpu_vm_big_leaves_match_mit_dual_pde_vectors_and_keep_retired_tables_owned() {
    use vm::Tables;
    struct Model {pages:std::collections::BTreeMap<u64,[u64;512]>,next:u64,remaining:usize}
    impl vm::Tables for Model {
        fn read(&self,a:u64)->Result<u64,vm::Error> {
            if a&7!=0 {return Err(vm::Error::Address);}
            self.pages.get(&(a&!4095)).map(|p|p[((a&4095)/8) as usize]).ok_or(vm::Error::Bounds)
        }
        fn write(&mut self,a:u64,v:u64)->Result<(),vm::Error> {
            if a&7!=0 {return Err(vm::Error::Address);}
            self.pages.get_mut(&(a&!4095)).ok_or(vm::Error::Bounds)?[((a&4095)/8) as usize]=v;Ok(())
        }
        fn allocate(&mut self)->Result<u64,vm::Error> {
            if self.remaining==0 {return Err(vm::Error::Bounds);}
            self.remaining-=1;self.next+=4096;self.pages.insert(self.next,[0;512]);Ok(self.next)
        }
    }
    let root=0x1000000;let va=0x400000;
    let mut m=Model {pages:[(root,[0;512])].into(),next:root,remaining:32};
    let first=vm::Page {physical:0x20000000,aperture:Aperture::Vram,kind:0,raw_compressed:false};
    let second=vm::Page {physical:0x20010000,..first};
    {
        let mut batch=vm::LeafBatch::with_size(&mut m,root,vm::LeafSize::Big64K).unwrap();
        batch.replace(va,None,Some(first)).unwrap();
        batch.replace(va+65536,None,Some(second)).unwrap();
        assert!(batch.replace(va,None,Some(first)).is_err());
        assert!(batch.replace(va+4096,None,Some(first)).is_err());
    }
    // Independent expected vectors from MIT gp100 dev_mmu.h and GA10X layout:
    // PD0 dual BIG half0, SMALL half8; BIG system address shift8/fieldbit4;
    // full4KiB table alignment permits same pointer numeric encoding as SMALL.
    let pd0=root+3*4096;let big=root+4*4096;
    assert_eq!(m.read(pd0+2*16),Ok(0x10040c));
    assert_eq!(m.read(pd0+2*16+8),Ok(0));
    assert_eq!(m.read(big),Ok(0x02000001));
    assert_eq!(m.read(big+8),Ok(0x02001001));
    assert_eq!(vm::walk_leaf_sized(&mut m,root,va+65536,false,vm::LeafSize::Big64K),Ok(Some(big+8)));
    assert!(vm::grow_leaf(&mut m,root,va,true).is_err());
    // A different PD0 span can retain small pages alongside the big mapping.
    let small=vm::Page::coherent(0x30000000);
    vm::LeafBatch::new(&mut m,root).unwrap().replace(va+(1<<21),None,Some(small)).unwrap();
    assert_eq!(m.read(pd0+3*16),Ok(0));
    assert_ne!(m.read(pd0+3*16+8),Ok(0));
    {
        let mut batch=vm::LeafBatch::with_size(&mut m,root,vm::LeafSize::Big64K).unwrap();
        assert!(batch.replace(va,Some(second),None).is_err());
        batch.replace(va,Some(first),None).unwrap();
        batch.replace(va+65536,Some(second),None).unwrap();
        for offset in (0..1<<21).step_by(65536) {assert!(batch.is_unmapped(va+offset).unwrap());}
    }
    let retained=m.pages.len();
    // SameVA may change leaf granularity only after all big leaves disappear.
    vm::LeafBatch::new(&mut m,root).unwrap().replace(va,None,Some(small)).unwrap();
    assert_eq!(m.read(pd0+2*16),Ok(0));
    assert_ne!(m.read(pd0+2*16+8),Ok(0));
    assert_eq!(m.pages.len(),retained+1);assert!(m.pages.contains_key(&big));
    assert!(vm::walk_leaf_sized(&mut m,root,va,false,vm::LeafSize::Big64K).is_err());
    vm::LeafBatch::new(&mut m,root).unwrap().replace(va,Some(small),None).unwrap();
    let retained=m.pages.len();
    vm::LeafBatch::with_size(&mut m,root,vm::LeafSize::Big64K).unwrap().replace(va,None,Some(first)).unwrap();
    assert_eq!(m.pages.len(),retained+1);
    // Existing PDB invalidate carries system membar/global acknowledgement.
    assert_eq!(vm::invalidate_pdb(root),Ok([0x10002,0,0x800000c1]));
    let count=m.pages.len();
    let misaligned=vm::Page {physical:0x20001000,..first};
    assert!(vm::LeafBatch::with_size(&mut m,root,vm::LeafSize::Big64K).unwrap().replace(1<<38,None,Some(misaligned)).is_err());
    assert_eq!(m.pages.len(),count); // validation before directory publication
    m.remaining=0;
    assert!(vm::walk_leaf_sized(&mut m,root,1<<38,true,vm::LeafSize::Big64K).is_err());
    assert_eq!(m.pages.len(),count); // failed allocation never frees existing tables
    for kind in [7,8,0x0d,255] {assert!(vm::Page {kind,..first}.entry_for(vm::LeafSize::Big64K).is_err());}
}

#[test]
fn raw_compressed_pages_require_explicit_vram_big_leaf_and_encode_hardware_tag() {
    for kind in [8,10,11,12,13,14] {
        let p=vm::Page {physical:0x12340000,aperture:Aperture::Vram,kind,raw_compressed:true};
        assert_eq!(p.entry_for(vm::LeafSize::Big64K).unwrap(),
            (u64::from(kind)<<56)|(1u64<<36)|0x01234001);
        assert!(p.entry().is_err());
        assert!(vm::Page {aperture:Aperture::CoherentRam,..p}.entry_for(vm::LeafSize::Big64K).is_err());
        assert!(vm::Page {raw_compressed:false,..p}.entry_for(vm::LeafSize::Big64K).is_err());
        let observed=p.entry_for(vm::LeafSize::Big64K).unwrap();
        assert!(vm::leaf_transition_sized(observed,Some(vm::Page {kind:0,raw_compressed:false,..p}),None,vm::LeafSize::Big64K).is_err());
    }
    for kind in [0,1,6,7,9,15,255] {
        assert!(vm::Page {physical:0x200000,aperture:Aperture::Vram,kind,raw_compressed:true}.entry_for(vm::LeafSize::Big64K).is_err());
    }
}
