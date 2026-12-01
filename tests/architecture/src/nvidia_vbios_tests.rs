#[path="../../../kernel/src/nvidia/nvidia_vbios.rs"]
mod vbios;
fn w(b:&mut [u8],o:usize,v:u32) {b[o..o+4].copy_from_slice(&v.to_le_bytes());}
fn s(b:&mut [u8],o:usize,v:u16) {b[o..o+2].copy_from_slice(&v.to_le_bytes());}
fn fixture()->Vec<u8> {
    let mut b=vec![0;1024];s(&mut b,0,0xaa55);s(&mut b,0x18,32);
    w(&mut b,32,0x52494350);s(&mut b,42,24);s(&mut b,48,2);b[53]=128;
    b[128..134].copy_from_slice(&[255,184,66,73,84,0]);s(&mut b,134,0x100);
    b[136]=12;b[137]=6;b[138]=1;
    b[139]=0u8.wrapping_sub(b[128..139].iter().fold(0u8,|a,v|a.wrapping_add(*v)));
    b[140]=0x70;b[141]=2;s(&mut b,142,4);s(&mut b,144,160);w(&mut b,160,192);
    b[192..198].copy_from_slice(&[1,6,6,1,1,6]);b[198]=5;w(&mut b,200,256);
    w(&mut b,256,(44<<16)|(3<<8)|1);w(&mut b,260,256);b[300..556].fill(0x5a);b
}
#[test]
fn nvidia_vbios_locates_fwsec_and_ifr_prefix() {
    let b=fixture();let v=vbios::Vbios::parse(&b).unwrap();let f=v.fwsec().unwrap();
    assert_eq!((v.prom_offset,v.bytes.len(),v.expansion,f.offset,f.version,f.descriptor.len()),(0,1024,0,256,3,44));
    assert_eq!(f.image,&[0x5a;256]);
    let mut prefixed=vec![0;256];w(&mut prefixed,0,0x4947564e);w(&mut prefixed,4,(16<<16)|(2<<8));w(&mut prefixed,20,256);
    prefixed.extend_from_slice(&b);let v=vbios::Vbios::parse(&prefixed).unwrap();
    assert_eq!(v.prom_offset,256);assert_eq!(v.fwsec().unwrap().image.len(),256);
}
#[test]
fn nvidia_vbios_rejects_bad_chains_and_out_of_bounds_pointers() {
    let good=fixture();
    for n in [0,23,32,55,127,512,1023] {assert!(vbios::Vbios::parse(&good[..n]).is_err());}
    for (o,v) in [(0,0),(32,0),(48,0),(48,65535),(0x18,65535)] {
        let mut b=good.clone();s(&mut b,o,v);assert!(vbios::Vbios::parse(&b).is_err());
    }
    for (o,v) in [(160,u32::MAX),(200,u32::MAX),(260,u32::MAX),(256,0)] {
        let mut b=good.clone();w(&mut b,o,v);assert!(vbios::Vbios::parse(&b).unwrap().fwsec().is_err());
    }
    let mut b=good;b[139]^=1;assert!(vbios::Vbios::parse(&b).unwrap().fwsec().is_err());
}
#[test]
fn nvidia_vbios_npde_subimages_and_extension_translation() {
    let mut b=fixture();s(&mut b,48,4);w(&mut b,64,0x4544504e);s(&mut b,68,0x100);s(&mut b,70,12);s(&mut b,72,2);b[74]=0;
    b.resize(2048,0);s(&mut b,1024+24,32);w(&mut b,1056,0x5344504e);s(&mut b,1066,24);s(&mut b,1072,2);b[1076]=0xe0;b[1077]=128;
    let v=vbios::Vbios::parse(&b).unwrap();assert_eq!((v.bytes.len(),v.expansion),(2048,0));assert!(v.fwsec().is_ok());
    s(&mut b,72,0);assert!(vbios::Vbios::parse(&b).is_err());
}
#[test]
fn nvidia_vbios_rejects_ambiguous_bit_and_exercises_bounded_mutations() {
    let good=fixture();let mut b=good.clone();let header=b[128..140].to_vec();b[600..612].copy_from_slice(&header);
    assert!(matches!(vbios::Vbios::parse(&b).unwrap().fwsec(),Err(vbios::Error::Ambiguous)));
    // Every byte is corrupted independently; either a bounded error or a safe
    // borrowed image is allowed, never an out-of-bounds access or infinite walk.
    for i in 0..good.len() {
        let mut b=good.clone();b[i]^=255;
        if let Ok(v)=vbios::Vbios::parse(&b) {let _=v.fwsec();}
    }
}
#[test]
fn nvidia_vbios_ifr3_rom_directory_is_bounded() {
    let mut b=vec![0;8192];w(&mut b,0,0x4947564e);w(&mut b,4,3<<8);w(&mut b,8,16);w(&mut b,16,0);
    w(&mut b,4096,0x44524652);w(&mut b,4104,8192);b.extend_from_slice(&fixture());
    let v=vbios::Vbios::parse(&b).unwrap();assert_eq!(v.prom_offset,8192);assert!(v.fwsec().is_ok());
    w(&mut b,16,u32::MAX);assert!(vbios::Vbios::parse(&b).is_err());
}
