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
