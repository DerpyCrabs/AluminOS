#[path="../../../kernel/src/nvidia/nvidia_fwsec.rs"]
mod fwsec;
fn w(b:&mut [u8],o:usize,v:u32) {b[o..o+4].copy_from_slice(&v.to_le_bytes());}
fn fixture()->(Vec<u8>,Vec<u8>) {
    let mut d=vec![0;44+768];let mut image=vec![0xa5;1280];
    for (o,v) in [(0,((44+768)<<16)|0x301),(4,1280),(8,512),(12,0),(16,0),(20,256),(24,256),(28,0),(32,1024),(36,(2<<24)|(3<<16)|0x400),(40,3)] {w(&mut d,o,v);}
    d[44..428].fill(0x11);d[428..].fill(0x22);
    image[256..260].copy_from_slice(&[1,4,8,2]);w(&mut image,260,4);w(&mut image,264,64);w(&mut image,268,0);w(&mut image,272,0);
    w(&mut image,256+64+8,256);w(&mut image,256+64+12,48);(d,image)
}
#[test]
fn nvidia_fwsec_selects_signature_and_builds_frts_command() {
    let (d,i)=fixture();let p=fwsec::Program::parse(&d,&i).unwrap();
    assert_eq!((p.size(),p.code_bytes,p.data_bytes,p.code_pa,p.code_va,p.data_pa,p.signature_offset,p.engine,p.ucode),(1280,256,1024,0,256,0,512,0x400,3));
    for (fuses,value) in [(0,0x11),(1,0x22)] {
        let mut out=vec![0xff;4096];p.prepare(&mut out,fuses,0x1000000).unwrap();
        assert_eq!(&out[..256],&i[..256]);assert!(out[768..1152].iter().all(|v|*v==value));
        assert_eq!(&out[512..520],&[1,0,0,0,24,0,0,0]);
        assert_eq!(&out[544..548],&0x1000u32.to_le_bytes());
        assert_eq!(&out[364..368],&0x15u32.to_le_bytes());
        assert!(out[1280..].iter().all(|v|*v==0));
    }
}
#[test]
fn nvidia_fwsec_rejects_malformed_input_without_mutating_destination() {
    let (d,i)=fixture();
    for (o,v) in [(4,0),(8,u32::MAX),(12,1024),(16,256),(20,1),(24,1),(28,256),(32,65536),(36,0),(40,0)] {
        let mut d=d.clone();w(&mut d,o,v);assert!(fwsec::Program::parse(&d,&i).is_err());
    }
    let p=fwsec::Program::parse(&d,&i).unwrap();
    for (fuses,frts) in [(3,0x1000000),(0,1),(0,0),(u32::MAX,0x1000000)] {
        let mut out=vec![0x55;4096];assert!(p.prepare(&mut out,fuses,frts).is_err());assert!(out.iter().all(|v|*v==0x55));
    }
    for (o,v) in [(264,1020),(328,1000),(332,47),(328,512),(328,64)] {
        let mut i=i.clone();w(&mut i,o,v);let p=fwsec::Program::parse(&d,&i).unwrap();
        let mut out=vec![0x55;4096];assert!(p.prepare(&mut out,0,0x1000000).is_err());assert!(out.iter().all(|v|*v==0x55));
    }
}
#[test]
fn nvidia_fwsec_ga106_frts_stays_at_top_of_vram_without_ga100_mmu_lock() {
    assert_eq!(fwsec::frts_offset(6144,0),Ok((6144u64<<20)-0x200000));
    // Actual A2000: 6138 MiB usable, invalid VGA workspace. GA100 lock
    // register values must never move this carveout down to 255 MiB.
    assert_eq!(fwsec::frts_offset(6138,1),Ok((6138u64<<20)-0x200000));
    let vga=(((6144u64<<20)-0x20000)>>16) as u32*256|8;
    assert_eq!(fwsec::frts_offset(6144,vga),Ok((6144u64<<20)-0x120000));
    for (size,vga) in [(0,0),(6144,8),(6144,u32::MAX)] {assert!(fwsec::frts_offset(size,vga).is_err());}
}
#[test]
fn nvidia_fwsec_restore_boot_uses_only_read_vbios_descriptor() {
    let (d,i)=fixture();let p=fwsec::Program::parse(&d,&i).unwrap();
    let mut out=vec![0;4096];p.prepare_command(&mut out,0,fwsec::Command::RestoreBoot).unwrap();
    assert_eq!(&out[364..368],&0x19u32.to_le_bytes());
    assert_eq!(&out[512..520],&[1,0,0,0,24,0,0,0]);
    assert_eq!(&out[532..536],&2u32.to_le_bytes());
    assert_eq!(&out[536..560],&i[536..560]);
}
