use aluminos_display::edid::{Edid,Error};
// Deterministic standard detailed timings; no captured monitor identity.
const FHD:[u8;18]=[0x02,0x3a,0x80,0x18,0x71,0x38,0x2d,0x40,0x58,0x2c,0x45,0,0,0,0,0,0,0x1e];
const HD:[u8;18]=[0x01,0x1d,0,0x72,0x51,0xd0,0x1e,0x20,0x6e,0x28,0x55,0,0,0,0,0,0,0x1e];
fn checksum(b:&mut [u8]) {b[127]=0u8.wrapping_sub(b[..127].iter().fold(0u8,|sum,v|sum.wrapping_add(*v)));}
fn base()->[u8;128] {
    let mut b=[0;128];b[..8].copy_from_slice(&[0,255,255,255,255,255,255,0]);
    b[18]=1;b[19]=4;b[20]=0x80;b[24]=2;b[54..72].copy_from_slice(&FHD);checksum(&mut b);b
}
#[test]
fn detailed_timings_derive_geometry_sync_and_refresh_from_bytes() {
    let b=base();let e=Edid::parse(&b).unwrap();let m=e.preferred.unwrap();
    assert!(e.digital);assert_eq!(e.detailed,[m]);
    assert_eq!((m.width,m.height,m.htotal,m.vtotal),(1920,1080,2200,1125));
    assert_eq!((m.hsync_start,m.hsync_end,m.vsync_start,m.vsync_end),(2008,2052,1084,1089));
    assert_eq!(m.pixel_clock_hz,148_500_000);assert_eq!(m.refresh_millihz(),Some(60_000));
    assert!(m.hsync_positive && m.vsync_positive);
    let mut other=b;other[54..72].copy_from_slice(&HD);checksum(&mut other);
    let m=Edid::parse(&other).unwrap().preferred.unwrap();
    assert_eq!((m.width,m.height,m.pixel_clock_hz),(1280,720,74_250_000));
    assert_eq!(m.refresh_millihz(),Some(60_000));
    let mut invalid=m;invalid.htotal=0;assert_eq!(invalid.refresh_millihz(),None);
}
#[test]
fn all_declared_blocks_must_be_present_and_checksum_valid() {
    assert_eq!(Edid::parse(&base()[..127]).unwrap_err(),Error::Length);
    for (offset,value,error) in [(0,1,Error::Header),(18,2,Error::Version),(19,2,Error::Version),
        (126,1,Error::Length),(127,0,Error::Checksum)] {
        let mut b=base();b[offset]=value;
        assert_eq!(Edid::parse(&b).unwrap_err(),error);
    }
    let mut b=[0;256];b[..128].copy_from_slice(&base());b[126]=1;checksum(&mut b[..128]);
    b[128]=2;b[129]=3;b[130]=4;b[132..150].copy_from_slice(&HD);checksum(&mut b[128..]);
    let e=Edid::parse(&b).unwrap();assert_eq!(e.detailed.len(),2);
    assert_eq!((e.detailed[1].width,e.detailed[1].height),(1280,720));
    b[140]^=1;assert_eq!(Edid::parse(&b).unwrap_err(),Error::Checksum);
}
#[test]
fn invalid_sync_and_extension_offsets_are_not_repaired() {
    for (offset,value) in [(54+9,0),(54+8,255),(54+6,1)] {
        let mut b=base();b[offset]=value;checksum(&mut b);
        assert_eq!(Edid::parse(&b).unwrap_err(),Error::Timing);
    }
    for start in [1,2,3,128,255] {
        let mut b=[0;256];b[..128].copy_from_slice(&base());b[126]=1;checksum(&mut b[..128]);
        b[128]=2;b[130]=start;checksum(&mut b[128..]);
        assert_eq!(Edid::parse(&b).unwrap_err(),Error::Extension);
    }
}
#[test]
fn unsupported_formats_never_become_a_guessed_progressive_mode() {
    for (offset,value) in [(71,0x9e),(71,0x3e),(71,0x1f),(71,0x16),(69,1),(70,1)] {
        let mut b=base();b[offset]=value;checksum(&mut b);
        let e=Edid::parse(&b).unwrap();assert!(e.preferred.is_none());assert!(e.detailed.is_empty());
    }
    let mut b=base();b[24]=0;checksum(&mut b);
    let e=Edid::parse(&b).unwrap();assert!(e.preferred.is_none());assert_eq!(e.detailed.len(),1);
}
#[test]
fn high_sync_bits_and_duplicate_descriptors_are_handled() {
    let mut b=base();b[57]=0;b[58]=0x74;b[60]=0;b[61]=0x42;
    b[62]=0;b[63]=0;b[64]=0;b[65]=0x55;
    let d:[u8;18]=b[54..72].try_into().unwrap();b[72..90].copy_from_slice(&d);checksum(&mut b);
    let e=Edid::parse(&b).unwrap();assert_eq!(e.detailed.len(),1);
    let m=e.detailed[0];assert_eq!((m.hsync_start-m.width,m.hsync_end-m.hsync_start),(256,256));
    assert_eq!((m.vsync_start-m.height,m.vsync_end-m.vsync_start),(16,16));
}
#[test]
fn hdmi_requires_a_bounded_vendor_block_not_just_a_digital_input() {
    assert!(!Edid::parse(&base()).unwrap().hdmi);
    let mut b=[0;256];b[..128].copy_from_slice(&base());b[126]=1;checksum(&mut b[..128]);
    b[128]=2;b[129]=3;b[130]=10;
    b[132..138].copy_from_slice(&[0x65,3,12,0,0x10,0]);checksum(&mut b[128..]);
    assert!(Edid::parse(&b).unwrap().hdmi);
    for (at,value,valid) in [(132,0x66,false),(132,0x62,false),(130,9,false),(133,4,true)] {
        let mut bad=b;bad[at]=value;checksum(&mut bad[128..]);
        if valid {assert!(!Edid::parse(&bad).unwrap().hdmi);} else {assert_eq!(Edid::parse(&bad).unwrap_err(),Error::Extension);}
    }
    let mut analog=b;analog[20]=0;checksum(&mut analog[..128]);assert!(!Edid::parse(&analog).unwrap().hdmi);
}

#[test]
fn cta_modes_are_advertised_bounded_and_separate_from_detailed_timings() {
    let mut b=[0;256];b[..128].copy_from_slice(&base());b[54..126].fill(0);b[126]=1;checksum(&mut b[..128]);
    b[128]=2;b[129]=3;b[130]=12;b[132]=0x47;
    b[133..140].copy_from_slice(&[0x90,16,4,5,0,255,31]);checksum(&mut b[128..]);
    let e=Edid::parse(&b).unwrap();assert!(e.preferred.is_none());assert!(e.detailed.is_empty());
    assert_eq!(e.cta.len(),3);
    assert_eq!(e.cta.iter().map(|m|m.refresh_millihz().unwrap()).collect::<Vec<_>>(),[60000,60000,50000]);
    let expected=Edid::parse(&base()).unwrap().preferred.unwrap();assert_eq!(e.cta[0],expected);
    let mut bad=b;bad[132]=0x48;checksum(&mut bad[128..]);assert_eq!(Edid::parse(&bad).unwrap_err(),Error::Extension);
    b[132]=0x67;checksum(&mut b[128..]);assert!(Edid::parse(&b).unwrap().cta.is_empty());
}

#[test]
fn cta_720p120_is_available_only_when_advertised() {
    let mut b=[0;256];b[..128].copy_from_slice(&base());b[126]=1;checksum(&mut b[..128]);
    b[128]=2;b[129]=3;b[130]=7;b[132]=0x42;b[133]=47;b[134]=47|128;checksum(&mut b[128..]);
    let e=Edid::parse(&b).unwrap();assert_eq!(e.cta.len(),1);let m=e.cta[0];
    assert_eq!((m.width,m.height,m.htotal,m.vtotal,m.pixel_clock_hz,m.refresh_millihz()),(1280,720,1650,750,148_500_000,Some(120_000)));
    assert_eq!((m.hsync_start,m.hsync_end,m.vsync_start,m.vsync_end),(1390,1430,725,730));
    b[133]=4;b[134]=4;checksum(&mut b[128..]);assert!(Edid::parse(&b).unwrap().cta.iter().all(|m|m.refresh_millihz()!=Some(120_000)));
}
