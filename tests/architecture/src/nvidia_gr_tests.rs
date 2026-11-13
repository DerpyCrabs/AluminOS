#[path="../../../kernel/src/nvidia_gr.rs"]
mod gr;

#[test]
fn nvidia_gr_release_decodes_complete_packets_and_system_visibility() {
    for class in [gr::Class::Graphics,gr::Class::Compute] {
        let address=(1u64<<40)-4;
        let packet=gr::release(class,0x10000|class.id(),address,0x12345678).unwrap();
        let words=packet.words();let mut regs=std::collections::BTreeMap::new();
        let mut i=0;
        while i<words.len() {
            let h=words[i];i+=1;
            assert_eq!(h>>29,1);assert_eq!((h>>13)&7,if class==gr::Class::Compute {1}else{0});
            let count=((h>>16)&0x1fff) as usize;
            assert!(count>0 && i+count<=words.len());
            for j in 0..count {regs.insert(((h&0xfff)+j as u32)*4,words[i+j]);}
            i+=count;
        }
        assert_eq!(regs[&0],0x10000|class.id());
        if class==gr::Class::Graphics {
            assert_eq!((u64::from(regs[&0x1b00])<<32)|u64::from(regs[&0x1b04]),address);
            assert_eq!(regs[&0x1b08],0x12345678);
            let d=regs[&0x1b0c];assert_eq!(d&15,0); // release, flush, no reduction
            assert_eq!((d>>12)&15,15);assert_eq!((d>>4)&1,1);assert_eq!((d>>28)&1,1);
        } else {
            assert_eq!((u64::from(regs[&0x164])<<32)|u64::from(regs[&0x160]),address);
            assert_eq!(regs[&0x158],0x12345678);assert_eq!(regs[&0x15c],0);
            assert_eq!(regs[&0x168],8); // release, one word, flush enabled
        }
        for bad in [0,1,1<<40,u64::MAX] {
            assert!(matches!(gr::release(class,class.id(),bad,1),Err(gr::Error::Address)));
        }
        for bad in [0,0xc7b5,(31<<16)|class.id()] {
            assert!(matches!(gr::release(class,bad,4,1),Err(gr::Error::Class)));
        }
    }
}

#[test]
fn nvidia_gr_context_requirements_bound_allocations_and_encode_owned_ram() {
    let mut info=[0u8;1664];
    let offset=(2*26+16)*8;
    info[offset..offset+4].copy_from_slice(&8193u32.to_le_bytes());
    info[offset+4..offset+8].copy_from_slice(&65536u32.to_le_bytes());
    let r=gr::requirement(&info,2,16).unwrap().unwrap();
    assert_eq!((r.size,r.allocation,r.alignment),(8193,12288,65536));
    assert_eq!(gr::requirement(&info,0,16),Ok(None));
    for (engine,property) in [(8,0),(0,26),(usize::MAX,usize::MAX)] {
        assert!(gr::requirement(&info,engine,property).is_err());
    }
    assert!(gr::requirement(&info[..1663],2,16).is_err());
    let p=gr::promote_entry(2,0x20000,1<<32,r,true).unwrap();
    assert_eq!(u64::from_le_bytes(p[..8].try_into().unwrap()),0x20000);
    assert_eq!(u64::from_le_bytes(p[8..16].try_into().unwrap()),1<<32);
    assert_eq!(u64::from_le_bytes(p[16..24].try_into().unwrap()),8193);
    assert_eq!(&p[24..],[5,0,0,0,2,0,1,0]);
    for (physical,va) in [(0,1<<32),(0x21000,1<<32),(0x20000,1<<40),(1<<40,1<<32)] {
        assert!(gr::promote_entry(2,physical,va,r,true).is_err());
    }
    assert!(gr::promote_entry(13,0x20000,1<<32,r,true).is_err());
    for alignment in [0u32,3,6144] {
        info[offset+4..offset+8].copy_from_slice(&alignment.to_le_bytes());
        assert!(gr::requirement(&info,2,16).is_err());
    }
}

#[test]
fn nvidia_compute_dispatch_preserves_qmd_address_and_batches_without_waits() {
    for address in [256, 0x1234567800, (1u64<<40)-256] {
        let packet=gr::compute_dispatch(0xc7c0,address,256).unwrap();
        let mut methods=Vec::new();
        for pair in packet[..4].chunks_exact(2) {
            assert_eq!(pair[0]>>29,1);
            assert_eq!((pair[0]>>13)&7,1);
            assert_eq!((pair[0]>>16)&0x1fff,1);
            methods.push(((pair[0]&0xfff)*4,pair[1]));
        }
        assert_eq!(packet[4],0x800320b0);
        methods.push(((packet[4]&0xfff)*4,(packet[4]>>16)&0x1fff));
        assert_eq!(methods,[(0,0xc7c0),(0x2b4,(address>>8) as u32),(0x2c0,3)]);
        assert!(!methods.iter().any(|(method,_)|*method==0x110));
    }
    for address in [0,1,255,257,1<<40,u64::MAX] {
        assert!(gr::compute_dispatch(0xc7c0,address,256).is_err());
    }
    for bytes in [0,255,257,384,usize::MAX] {
        assert!(gr::compute_dispatch(0xc7c0,256,bytes).is_err());
    }
    for class in [0,0xc797,0xc7b5,(31<<16)|0xc7c0] {
        assert!(gr::compute_dispatch(class,256,256).is_err());
    }
}

#[test]
fn nvidia_compute_completion_orders_shader_idle_before_flushed_release() {
    let words=gr::compute_completion(0xc7c0,0xabcdef00,0x12345678).unwrap();
    let mut methods=Vec::new();
    let mut offset=0;
    while offset<words.len() {
        let h=words[offset];offset+=1;
        assert_eq!(h>>29,1);assert_eq!((h>>13)&7,1);
        for i in 0..((h>>16)&0x1fff) {
            methods.push((((h&0xfff)+i)*4,words[offset]));offset+=1;
        }
    }
    assert_eq!(methods,[(0,0xc7c0),(0x110,0),(0x158,0x12345678),
        (0x15c,0),(0x160,0xabcdef00),(0x164,0),(0x168,8)]);
    assert!(gr::compute_completion(0xc797,4,1).is_err());
    assert!(gr::compute_completion(0xc7c0,1<<40,1).is_err());
}

#[test]
fn nvidia_gr_context_layout_reserves_aligned_nonoverlapping_firmware_storage() {
    let mut info=[0u8;1664];
    for (property,size,alignment) in [(0,8193u32,4096u32),(16,4096,65536),(24,8192,4096)] {
        let offset=(3*26+property)*8;
        info[offset..offset+4].copy_from_slice(&size.to_le_bytes());
        info[offset+4..offset+8].copy_from_slice(&alignment.to_le_bytes());
    }
    let regions=gr::context_layout(&info,3,0x10001000,0x10020000).unwrap();
    let regions:Vec<_>=regions.into_iter().flatten().collect();
    assert_eq!(regions.iter().map(|r|(r.id,r.initialize,r.va,r.requirement.allocation)).collect::<Vec<_>>(),
        [(0,true,0x10001000,12288),(2,true,0x10010000,4096),(10,true,0x10011000,8192)]);
    assert!(gr::context_layout(&info,0,0x10001000,0x10020000).is_err());
    assert!(gr::context_layout(&info,8,0x10001000,0x10020000).is_err());
    assert!(gr::context_layout(&info[..1663],3,0x10001000,0x10020000).is_err());
    // Last page exactly fits; one page less must fail the entire plan.
    assert!(gr::context_layout(&info,3,0x10001000,0x10013000).is_ok());
    assert!(gr::context_layout(&info,3,0x10001000,0x10012000).is_err());
    for (base,limit) in [(0,4096),(4097,8192),(4096,8193),(8192,4096),
        (4096,(1<<40)+4096),((1<<40)-4096,1<<40),(u64::MAX-4095,u64::MAX)] {
        assert!(gr::context_layout(&info,3,base,limit).is_err());
    }
    // A malformed later requirement cannot yield a partial allocation plan.
    info[(3*26+24)*8+4..(3*26+24)*8+8].copy_from_slice(&3u32.to_le_bytes());
    assert!(gr::context_layout(&info,3,0x10001000,0x10020000).is_err());
}

#[test]
fn nvidia_compute_initialization_programs_reserved_49bit_windows_and_ampere_caches() {
    let windows=gr::ComputeWindows {shared:1<<44,local:(1<<44)+(1<<32)};
    let words=gr::compute_initialize(0xc7c0,windows).unwrap();
    let mut methods=Vec::new();let mut offset=0;
    while offset<words.len() {
        let h=words[offset];offset+=1;
        assert_eq!(h>>29,1);assert_eq!((h>>13)&7,1);
        for i in 0..((h>>16)&0x1fff) {
            methods.push((((h&0xfff)+i)*4,words[offset]));offset+=1;
        }
    }
    assert_eq!(methods,[(0,0xc7c0),(0x2a0,4096),(0x2a4,0),
        (0x7b0,4097),(0x7b4,0),(0x298,0),(0x1424,0),(0x244,0)]);
    assert!(gr::compute_initialize(0xc797,windows).is_err());
    for bad in [0,1,(1<<44)+4096,1<<49,u64::MAX,windows.local] {
        assert!(gr::compute_initialize(0xc7c0,gr::ComputeWindows {shared:bad,..windows}).is_err());
        assert!(gr::compute_initialize(0xc7c0,gr::ComputeWindows {local:bad,shared:windows.local}).is_err());
    }
    assert!(gr::compute_initialize(0xc7c0,gr::ComputeWindows {shared:(1<<49)-(1<<32),local:1<<32}).is_ok());
}

#[test]
fn nvidia_compute_batches_bind_once_and_keep_dispatch_before_idle_and_release() {
    let windows=gr::ComputeWindows {shared:1<<44,local:(1<<44)+(1<<32)};
    for initial in [true,false] {
        let packet=gr::compute_batch(0xc7c0,initial.then_some(windows),Some(0x300000),0x222000,515).unwrap();
        let words=packet.words();let mut methods=Vec::new();let mut offset=0;
        while offset<words.len() {
            let h=words[offset];offset+=1;
            assert_eq!((h>>13)&7,1);
            if h>>29==4 {methods.push(((h&0xfff)*4,(h>>16)&0x1fff));continue;}
            assert_eq!(h>>29,1);
            for i in 0..((h>>16)&0x1fff) {methods.push((((h&0xfff)+i)*4,words[offset]));offset+=1;}
        }
        assert_eq!(methods.iter().filter(|(m,_)|*m==0).count(),usize::from(initial));
        assert_eq!(&methods[methods.len()-8..],&[(0x2b4,0x3000),(0x2c0,3),(0x110,0),
            (0x158,515),(0x15c,0),(0x160,0x222000),(0x164,0),(0x168,8)]);
    }
    assert!(gr::compute_batch(0xc797,None,None,4,1).is_err());
    assert!(gr::compute_batch(0xc7c0,None,Some(1),4,1).is_err());
}

#[test]
fn nvidia_qmd_release_preserves_compiler_fields_and_orders_system_visibility() {
    let mut qmd=[0u8;256];qmd[72..76].copy_from_slice(&0x10030u32.to_le_bytes());
    qmd[44..48].copy_from_slice(&0x04000000u32.to_le_bytes());
    let before=qmd;
    gr::qmd3_release(&mut qmd,(1<<40)-4,7).unwrap();
    let word=|i:usize|u32::from_le_bytes(qmd[i*4..i*4+4].try_into().unwrap());
    assert_eq!(word(11),0x04010000);assert_eq!(word(24),0xfffffffc);
    assert_eq!(word(25),0x408800ff);assert_eq!(word(26),7);assert_eq!(word(27),0);
    for i in 0..64 {if ![11,24,25,26,27].contains(&i) {assert_eq!(&qmd[i*4..i*4+4],&before[i*4..i*4+4]);}}
    let attached=qmd;assert!(gr::qmd3_release(&mut qmd,4,1).is_err());assert_eq!(qmd,attached);
    for address in [0,1,1<<40,u64::MAX] {
        let mut bad=before;assert!(gr::qmd3_release(&mut bad,address,1).is_err());assert_eq!(bad,before);
    }
    let mut bad=before;assert!(gr::qmd3_release(&mut bad[..255],4,1).is_err());assert_eq!(bad,before);
    bad[72]=0x22;let saved=bad;assert!(gr::qmd3_release(&mut bad,4,1).is_err());assert_eq!(bad,saved);
}

#[test]
fn nvidia_gr_main_context_includes_queried_subcontext_headers_without_overlap() {
    let mut raw=[0u8;1664];raw[..4].copy_from_slice(&8193u32.to_le_bytes());raw[4..8].copy_from_slice(&4096u32.to_le_bytes());
    raw[16*8..16*8+4].copy_from_slice(&4096u32.to_le_bytes());raw[16*8+4..16*8+8].copy_from_slice(&4096u32.to_le_bytes());
    let mut pdb=[0;8];pdb[0]=1;
    for count in [1u32,16,64,128] {
        let mut info=raw;
        gr::include_subcontext_headers(&mut info,&pdb,count,0).unwrap();
        let regions=gr::context_layout(&info,0,1<<32,1<<38).unwrap();
        let main=regions[0].unwrap();let patch=regions[1].unwrap();
        assert_eq!(main.requirement.size,12288+u64::from(count)*4096);
        assert_eq!(patch.va,main.va+main.requirement.allocation);
    }
    for count in [0u32,u32::MAX] {
        let mut info=raw;assert!(gr::include_subcontext_headers(&mut info,&pdb,count,0).is_err());assert_eq!(info,raw);
    }
    let mut info=raw;gr::include_subcontext_headers(&mut info,&[0;8],0,0).unwrap();assert_eq!(info,raw);
    assert!(gr::include_subcontext_headers(&mut info,&pdb,64,8).is_err());
    pdb[0]=2;assert!(gr::include_subcontext_headers(&mut info,&pdb,64,0).is_err());assert_eq!(info,raw);
}

#[test]
fn nvidia_gr_resident_batches_keep_boundaries_flags_and_ring_wrap() {
    let p=gr::Push {address:(1<<39)+0x1000,bytes:4,incomplete:false,no_prefetch:false};
    let q=gr::Push {address:p.address+4,bytes:8,incomplete:false,no_prefetch:true};
    let mut pushes=vec![p;508];pushes.push(gr::Push {incomplete:true,..p});pushes.push(q);
    let mut entries=vec![[0;2];511];
    assert_eq!(gr::fifo_batch(&pushes,p,2,&mut entries),Ok(1));
    assert_eq!(entries[0],[0x1000,0x80|1<<10]);
    assert_eq!(entries[509],[0x1004,0x80|2<<10|1<<31]);
    assert_eq!(entries[510],entries[0]);
    // Reuse the same queue scratch for a shorter submission. Only its active
    // prefix is encoded; stale descriptors beyond that prefix are not emitted.
    let unused=entries[1..].to_vec();
    assert_eq!(gr::fifo_batch(&[],q,1,&mut entries[..1]),Ok(2));
    assert_eq!(entries[0],[0x1004,0x80|2<<10|1<<31]);
    assert_eq!(&entries[1..],unused.as_slice());
    for bad in [gr::Push {bytes:0,..p},gr::Push {bytes:3,..p},
                gr::Push {bytes:1<<23,..p},gr::Push {address:1<<40,..p},
                gr::Push {address:(1<<40)-4,bytes:8,..p}] {
        assert!(bad.entry().is_err());
        let mut out=[[0xdeadbeef;2];2];
        assert!(gr::fifo_batch(&[bad],p,0,&mut out).is_err());
        assert_eq!(out,[[0xdeadbeef;2];2]);
    }
    for (pushes,put) in [(vec![gr::Push {incomplete:true,..p}],0),(vec![p;511],0),(vec![p],512)] {
        let mut out=vec![[0xdeadbeef;2];pushes.len()+1];let before=out.clone();
        assert!(gr::fifo_batch(&pushes,p,put,&mut out).is_err());assert_eq!(out,before);
    }
    assert!(gr::Push {address:(1<<40)-4,bytes:4,..p}.entry().is_ok());
    assert!(gr::Push {bytes:(1<<23)-4,..p}.entry().is_ok());
}

#[test]
fn render_wake_waits_for_each_participating_engine_before_notifying() {
    for compute in [false,true] {for copy in [false,true] {
        let base=(1u64<<32)+0x1000;
        let packet=gr::completion_wake(base,37,compute,copy).unwrap();
        let words=packet.words();let mut acquires=Vec::new();let mut i=0;
        while i<words.len() {
            let h=words[i];assert_eq!(h>>29,1);assert_eq!((h>>13)&7,0);
            let count=((h>>16)&0x1fff) as usize;let data=&words[i+1..i+1+count];
            match (h&0xfff)*4 {
                0x10=>{assert_eq!(count,4);assert_eq!(&data[2..],&[37,1]);acquires.push((u64::from(data[0])<<32)|u64::from(data[1]));},
                0x20=>{assert_eq!(count,1);assert_eq!(i+count+1,words.len());assert_eq!(data[0],0);},
                method=>panic!("unexpected completion method {method:x}"),
            }
            i+=count+1;
        }
        let expected:Vec<_>=[Some(base),compute.then_some(base+4),copy.then_some(base+8)].into_iter().flatten().collect();
        assert_eq!(acquires,expected);
    }}
    for (fence,value) in [(0,1),(3,1),(1<<40,1),(4,0),((1<<40)-8,1)] {
        assert!(gr::completion_wake(fence,value,true,true).is_err());
    }
    assert!(gr::completion_wake((1<<40)-12,1,true,true).is_ok());
}

#[test]
fn nvidia_gr_scratch_vram_preserves_initialization_policy_and_aperture() {
    let r=gr::Requirement {size:8193,alignment:65536,allocation:12288};
    for id in 3..=6 {
        let p=gr::scratch_vram_entry(id,0x20000,1<<32,r).unwrap();
        assert_eq!(u64::from_le_bytes(p[16..24].try_into().unwrap()),8193);
        assert_eq!(&p[24..],[4,0,0,0,id as u8,0,0,0]);
    }
    for id in [0,1,2,7,8,9,10,11,12,13] {
        assert!(gr::scratch_vram_entry(id,0x20000,1<<32,r).is_err());
    }
    for address in [0,0x21000,1<<37,(1<<37)-65536] {
        let result=gr::scratch_vram_entry(3,address,1<<32,r);
        if address==(1<<37)-65536 {assert!(result.is_ok());} else {assert!(result.is_err());}
    }
    let p=gr::promote_entry(2,0x20000,1<<32,r,true).unwrap();
    assert_eq!(&p[24..],[5,0,0,0,2,0,1,0]);
}

#[path="../../../kernel/src/nvidia_gpu_vm.rs"]
mod scratch_vm;

#[test]
fn nvidia_gr_scratch_placement_rejects_incomplete_aliasing_or_invalid_storage() {
    let r=gr::Requirement {size:8193,alignment:65536,allocation:12288};
    let mut layout:[Option<gr::ContextRegion>;8]=std::array::from_fn(|_|None);
    for (slot,id) in [0,2,3,4,5,6,9,10].into_iter().enumerate() {
        layout[slot]=Some(gr::ContextRegion {id,initialize:id==0 || id==2 || id==10,va:(1<<32)+(slot as u64)*65536,requirement:r});
    }
    let scratch=[(3,0x20000,65536),(4,0x30000,65536),(5,0x40000,65536),(6,0x50000,65536)];
    assert_eq!(gr::validate_scratch(&layout,&scratch),Ok(()));
    for region in layout.iter().flatten() {
        match gr::context_placement(region.id,&scratch) {
            gr::ContextPlacement::Vram(physical)=> {
                assert!((3..=6).contains(&region.id));
                let entry=gr::scratch_vram_entry(region.id,physical,region.va,r).unwrap();
                assert_eq!(u64::from_le_bytes(entry[..8].try_into().unwrap()),physical);
                assert_eq!(entry[24],4);
                let page=scratch_vm::Page {physical,aperture:scratch_vm::Aperture::Vram,kind:0,raw_compressed:false}.entry().unwrap();
                assert_eq!(page, (physical>>4)|1);
            },
            gr::ContextPlacement::Ram=> {
                assert!([0,2,9,10].contains(&region.id));
                let page=scratch_vm::Page::coherent(0x80000).entry().unwrap();
                assert_eq!(page,(0x80000>>4)|13);
            },
        }
    }
    assert!(gr::validate_scratch(&layout,&[]).is_err());
    assert!(gr::validate_scratch(&layout,&scratch[..3]).is_err());
    for bad in [(3,0x20000,65536),(10,0x60000,65536),(7,0x60000,65536)] {
        let mut items=scratch.to_vec();items.push(bad);
        assert!(gr::validate_scratch(&layout,&items).is_err());
    }
    for bad in [(3,0,65536),(3,0x21000,65536),(3,0x20000,4096),
                (3,1<<37,65536),(3,0x30000,65536),(3,u64::MAX-65535,65536)] {
        let mut items=scratch;items[0]=bad;
        assert!(gr::validate_scratch(&layout,&items).is_err());
    }
    layout[2].as_mut().unwrap().requirement.alignment=262144;
    assert!(gr::validate_scratch(&layout,&scratch).is_err());
}

#[test]
fn nvidia_gr_pramin_window_clear_restores_after_partial_failure() {
    #[derive(Debug,PartialEq,Eq)] enum E {Invalid,Injected}
    struct Io {window:u32,operations:usize,fail:Option<usize>,corrupt:Option<usize>,writes:Vec<u32>,clears:Vec<(u32,usize)>}
    impl Io {
        fn step(&mut self)->Result<(),E> {
            self.operations+=1;
            if self.fail==Some(self.operations) {Err(E::Injected)}else{Ok(())}
        }
    }
    impl gr::VramClearIo for Io {
        type Error=E;
        fn invalid()->E {E::Invalid}
        fn read_window(&mut self)->Result<u32,E> {self.step()?;Ok(if self.corrupt==Some(self.operations) {self.window^1}else{self.window})}
        fn write_window(&mut self,value:u32)->Result<(),E> {
            self.writes.push(value);self.step()?;self.window=value;Ok(())
        }
        fn clear_window(&mut self,bytes:usize)->Result<(),E> {
            assert!(bytes>0 && bytes<=65536 && bytes%4==0);
            self.step()?;self.clears.push((self.window,bytes));Ok(())
        }
    }
    let saved=0xa4000017;
    let make=|fail|Io {window:saved,operations:0,fail,corrupt:None,writes:Vec::new(),clears:Vec::new()};
    let mut io=make(None);
    assert_eq!(gr::clear_vram_range(&mut io,0x20000,2*65536+12),Ok(()));
    assert_eq!(io.clears,vec![(0xa4000002,65536),(0xa4000003,65536),(0xa4000004,12)]);
    assert_eq!(io.writes,vec![0xa4000002,0xa4000003,0xa4000004,saved]);
    assert_eq!(io.window,saved);
    // Once the saved window is known, every selection/readback/clear error
    // must attempt restoration. Inject failure once, allowing restoration.
    for operation in 2..=10 {
        let mut io=make(Some(operation));
        assert_eq!(gr::clear_vram_range(&mut io,0x20000,2*65536+12),Err(E::Injected));
        assert_eq!(io.writes.last(),Some(&saved));
        assert_eq!(io.window,saved);
    }
    for operation in [11,12] { // restoration write/read failures propagate
        let mut io=make(Some(operation));
        assert_eq!(gr::clear_vram_range(&mut io,0x20000,2*65536+12),Err(E::Injected));
        assert_eq!(io.writes.last(),Some(&saved));
    }
    for operation in [3,6,9,12] {
        let mut io=make(None);io.corrupt=Some(operation);
        assert_eq!(gr::clear_vram_range(&mut io,0x20000,2*65536+12),Err(E::Invalid));
        assert_eq!(io.writes.last(),Some(&saved));
        assert_eq!(io.window,saved);
    }
    let mut io=make(Some(1));
    assert_eq!(gr::clear_vram_range(&mut io,0x20000,65536),Err(E::Injected));
    assert!(io.writes.is_empty());
    for (address,bytes) in [(0,65536),(0x21000,65536),(0x20000,0),(0x20000,3),((1<<37)-65536,65540)] {
        let mut io=make(None);
        assert_eq!(gr::clear_vram_range(&mut io,address,bytes),Err(E::Invalid));
        assert_eq!(io.operations,0);
    }
}

#[test]
fn nvidia_gr_bounded_fifo_accounts_for_unretired_entries_across_wrap() {
    for retired in [0,1,509,510,511,512,1023,u64::MAX-1024] {
        for used in [0,1,7,8,255,510,511] {
            let produced=retired+used;
            for entries in [1,2,8,255,510,511] {
                assert_eq!(gr::fifo_capacity(produced,retired,entries).unwrap(),
                    entries as u64+used<=511);
            }
        }
    }
    assert!(gr::fifo_capacity(0,1,1).is_err());
    assert!(gr::fifo_capacity(512,0,1).is_err());
    assert!(gr::fifo_capacity(0,0,0).is_err());
    assert!(gr::fifo_capacity(0,0,512).is_err());
}

#[test]
fn nvidia_pramin_read_crosses_windows_and_restores_on_failures() {
    struct Io {window:u32,reads:usize,fail:bool,writes:Vec<u32>}
    impl gr::VramReadIo for Io {
        type Error=();
        fn invalid() {}
        fn read_window(&mut self)->Result<u32,()> {Ok(self.window)}
        fn write_window(&mut self,value:u32)->Result<(),()> {self.window=value;self.writes.push(value);Ok(())}
        fn read_words(&mut self,offset:usize,out:&mut [u32])->Result<(),()> {
            self.reads+=1;
            assert!(offset+out.len()*4<=65536);
            if self.fail && self.reads==2 {return Err(());}
            for (i,word) in out.iter_mut().enumerate() {*word=((self.window&0x3ffffff)<<16)+offset as u32+i as u32*4;}
            Ok(())
        }
    }
    for fail in [false,true] {
        let mut io=Io {window:0xa4000017,reads:0,fail,writes:Vec::new()};
        let mut out=[0;4];
        assert_eq!(gr::read_vram_words(&mut io,0x2fff8,&mut out),if fail {Err(())} else {Ok(())});
        assert_eq!(io.window,0xa4000017);
        assert_eq!(io.writes,vec![0xa4000002,0xa4000003,0xa4000017]);
        if !fail {assert_eq!(out,[0x2fff8,0x2fffc,0x30000,0x30004]);}
    }
    for address in [0,1,(1<<37)-4] {
        let mut io=Io {window:0,reads:0,fail:false,writes:Vec::new()};
        assert!(gr::read_vram_words(&mut io,address,&mut [0;2]).is_err());
        assert!(io.writes.is_empty());
    }
}

#[test]
fn nvidia_gr_retirement_accepts_get_past_multiple_boundaries() {
    // Four batches straddle the physical ring boundary. One observation can
    // retire every earlier descriptor boundary without equality to each one.
    let retired=508;let produced=520;
    for get_absolute in retired..=produced {
        for end in [509,512,517,520] {
            assert_eq!(gr::fifo_passed(produced,retired,end,(get_absolute%512) as u32),
                Ok(get_absolute>=end));
        }
    }
    assert_eq!(gr::fifo_passed(520,508,512,8),Ok(true));
    // A stale/backward observation cannot silently free the current interval.
    assert!(gr::fifo_passed(520,512,517,511).is_err());
    assert!(gr::fifo_passed(520,508,521,8).is_err());
    assert!(gr::fifo_passed(520,508,507,8).is_err());
    assert!(gr::fifo_passed(520,508,512,512).is_err());
    assert!(gr::fifo_passed(1024,508,512,0).is_err());
}

#[test]
fn nvidia_gr_slot_fences_keep_all_engine_gates_independent() {
    for slot in 0..8 {
        let address=0x222000+slot*16;
        let serial=1+slot as u32;
        let wake=gr::completion_wake(address,serial,true,true).unwrap();
        let w=wake.words();assert_eq!(w.len(),17);
        for (i,offset) in [0,4,8].into_iter().enumerate() {
            let base=i*5;
            assert_eq!((u64::from(w[base+1])<<32)|u64::from(w[base+2]),address+offset);
            assert_eq!(w[base+3],serial);
            assert_eq!(w[base+4],1); // PFIFO acquire, before next submission.
        }
        assert_eq!(w[15]&0xfff,0x20>>2); // IRQ follows every acquire.
    }
}

#[path="../../../kernel/src/nvidia_scanout_pool.rs"]
mod scanout_pool;

fn imported_scanout_pool()->scanout_pool::Pool {
    let mut pool=scanout_pool::Pool::new(1,0).unwrap();
    pool.install(0,scanout_pool::Import {id:11,address:0x1000,bytes:0x1000}).unwrap();
    pool.install(1,scanout_pool::Import {id:12,address:0x2000,bytes:0x1000}).unwrap();
    pool
}

#[test]
fn nvidia_scanout_pool_reuses_imports_with_new_write_generations() {
    let mut pool=imported_scanout_pool();let imports=pool.imports;
    assert_eq!(pool.acquire(0,100),Ok(Some(1)));
    assert_eq!(pool.acquire(0,101),Ok(None));
    assert_eq!(pool.begin(100),Ok(1));
    assert!(pool.cancel(100).is_err());
    assert_eq!(pool.acquire(1,101),Ok(None));
    pool.retire(100).unwrap();
    assert!(pool.begin(100).is_err());assert!(pool.cancel(100).is_err());
    assert!(pool.retire(100).is_err());
    assert_eq!(pool.acquire(1,101),Ok(Some(0)));
    assert!(pool.begin(100).is_err());
    pool.cancel(101).unwrap();
    assert_eq!(pool.acquire(1,102),Ok(Some(0)));
    assert!(pool.begin(101).is_err());
    assert_eq!(pool.imports,imports); // Neither import is recreated per frame.
}

#[test]
fn nvidia_scanout_pool_cannot_close_or_retire_imports_while_leased() {
    let mut pool=imported_scanout_pool();
    assert!(pool.can_close().is_err());
    assert_eq!(pool.acquire(0,100),Ok(Some(1)));
    for slot in 0..2 {assert!(pool.can_forget(slot,pool.imports[slot].unwrap().id).is_err());}
    pool.begin(100).unwrap();
    assert!(pool.can_close().is_err());assert!(pool.cancel(100).is_err());
    pool.retire(100).unwrap();
    for slot in 0..2 {
        let id=pool.imports[slot].unwrap().id;pool.can_forget(slot,id).unwrap();
        pool.imports[slot]=None;
        assert!(pool.can_forget(slot,id).is_err());
    }
    pool.can_close().unwrap();
}

#[test]
fn nvidia_scanout_pool_requires_real_imported_inactive_slots() {
    assert!(scanout_pool::Pool::new(0,0).is_err());
    let mut pool=scanout_pool::Pool::new(1,0).unwrap();
    assert!(pool.acquire(0,100).is_err());
    let import=scanout_pool::Import {id:11,address:0x1000,bytes:0x1000};
    assert!(pool.install(2,import).is_err());pool.install(0,import).unwrap();
    assert!(pool.acquire(0,100).is_err());
    assert!(pool.install(0,import).is_err());assert!(pool.install(1,import).is_err());
    pool.install(1,scanout_pool::Import {id:12,..import}).unwrap();
    assert!(pool.acquire(2,100).is_err());assert!(pool.acquire(0,0).is_err());
    assert_eq!(pool.acquire(0,100),Ok(Some(1)));
    assert!(pool.begin(99).is_err());assert!(pool.cancel(99).is_err());
    pool.cancel(100).unwrap();
    assert_eq!(pool.acquire(1,101),Ok(Some(0)));
}
