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

fn audio_edid(flags:u8,data:&[u8])->Vec<u8>{
    let mut b=vec![0;256];b[..128].copy_from_slice(&base());b[126]=1;
    b[8..12].copy_from_slice(&[0x12,0x34,0x78,0x56]);
    b[72..90].fill(0);b[75]=0xfc;b[77..90].copy_from_slice(b"Test panel\n  ");
    checksum(&mut b[..128]);b[128]=2;b[129]=3;b[130]=(4+data.len()) as u8;b[131]=flags;
    b[132..132+data.len()].copy_from_slice(data);checksum(&mut b[128..]);b
}
#[test]
fn audio_capabilities_do_not_cross_product_distinct_pcm_descriptors(){
    let e=Edid::parse(&audio_edid(0,&[0x26,9,4,1,9,2,4])).unwrap();
    assert!(e.audio.supports_pcm(2,48000,16));assert!(e.audio.supports_pcm(2,44100,24));
    assert!(!e.audio.supports_pcm(2,48000,24));assert!(!e.audio.supports_pcm(3,48000,16));
    assert!(!e.audio.supports_pcm(0,48000,16));assert!(!e.audio.supports_pcm(2,12345,16));
}
#[test]
fn eld_matches_wire_identity_descriptors_and_dword_length(){
    use aluminos_display::edid_audio::Connection;
    let e=Edid::parse(&audio_edid(0,&[0x23,9,4,1,0x83,1,0,0])).unwrap();
    let eld=e.audio.eld(Connection::DisplayPort,[1,2,3,4,5,6,7,8]).unwrap();let b=eld.bytes();
    assert_eq!(&b[..8],&[0x10,0,8,0,0x6a,0x14,0,1]);
    assert_eq!(&b[8..20],&[1,2,3,4,5,6,7,8,0x12,0x34,0x78,0x56]);
    assert_eq!(&b[20..33],b"Test panel\x09\x04\x01");
    assert_eq!(&b[33..],&[0,0,0]);assert_eq!(b.len(),4+usize::from(b[2])*4);
}
#[test]
fn basic_audio_is_explicit_and_silent_sinks_never_gain_pcm(){
    use aluminos_display::edid_audio::{Connection,EldError};
    let e=Edid::parse(&audio_edid(0x40,&[])).unwrap();
    for rate in [32000,44100,48000]{assert!(e.audio.supports_pcm(2,rate,16));}
    assert!(!e.audio.supports_pcm(2,96000,16));assert!(!e.audio.supports_pcm(2,48000,24));
    let eld=e.audio.eld(Connection::Hdmi,[0;8]).unwrap();assert_eq!(&eld.bytes()[30..33],&[9,7,1]);
    let e=Edid::parse(&audio_edid(0,&[])).unwrap();assert!(!e.audio.supports_pcm(2,48000,16));
    assert_eq!(e.audio.eld(Connection::Hdmi,[0;8]).unwrap_err(),EldError::NoAudio);
}
#[test]
fn malformed_audio_blocks_are_rejected_before_capabilities_are_used(){
    for data in [&[0x22,9,4][..],&[0x23,9,0,1],&[0x23,9,4,0],&[0x82,1,0]] {
        assert_eq!(Edid::parse(&audio_edid(0,data)).unwrap_err(),Error::Extension);
    }
}

#[test]
fn eld_rejects_unrepresentable_descriptor_count_without_truncating_edid(){
    use aluminos_display::edid_audio::{Connection,EldError};
    let mut data=Vec::new();let descriptors:Vec<[u8;3]>=(0..16).map(|i|[((1+i/8)<<3)|(i%8),4,1]).collect();
    for group in descriptors.chunks(10){data.push(0x20|(3*group.len()) as u8);for sad in group{data.extend_from_slice(sad);}}
    let e=Edid::parse(&audio_edid(0,&data)).unwrap();
    assert_eq!(e.audio.descriptors(),descriptors);assert_eq!(e.audio.maximum_rate_code(),3);
    assert_eq!(e.audio.eld(Connection::Hdmi,[0;8]).unwrap_err(),EldError::Capacity);
}

#[test]
fn dp_detailed_modes_preserve_distinct_refresh_rates_at_native_resolution() {
    let edid = Edid::parse(include_bytes!("fixtures/dp-high-refresh.edid")).unwrap();
    let mut rates: Vec<_> = edid.detailed.iter()
        .filter(|mode| (mode.width, mode.height) == (2560, 1600))
        .map(|mode| mode.refresh_millihz().unwrap())
        .collect();
    rates.sort_unstable();
    assert_eq!(rates, [59_996, 75_000, 119_998, 129_885]);
}

#[test]
fn displayid_2_0_type_vii_parses_2880x1800_120hz_and_60hz() {
    let mut raw = vec![0u8; 384];
    raw[..8].copy_from_slice(&[0, 255, 255, 255, 255, 255, 255, 0]);
    raw[18] = 1;
    raw[19] = 4;
    raw[20] = 0xb5;
    raw[126] = 2;
    raw[127] = 0u8.wrapping_sub(raw[..127].iter().fold(0u8, |s, b| s.wrapping_add(*b)));

    let make_did_block = |timing: [u8; 20]| -> [u8; 128] {
        let mut blk = [0u8; 128];
        blk[0] = 0x70;
        blk[1] = 0x20; // DisplayID 2.0
        blk[2] = 23;   // payload length (3-byte header + 20-byte Type VII descriptor)
        blk[5] = 0x22; // Type VII Detailed Timing
        blk[6] = 0x00;
        blk[7] = 20;
        blk[8..28].copy_from_slice(&timing);
        blk[28] = 0u8.wrapping_sub(blk[1..28].iter().fold(0u8, |s, b| s.wrapping_add(*b)));
        blk[127] = 0u8.wrapping_sub(blk[..127].iter().fold(0u8, |s, b| s.wrapping_add(*b)));
        blk
    };
    // Real ThinkPad ATNA40HQ09-0 2880x1800 @ 120Hz (preferred) and 60Hz Type VII descriptors.
    raw[128..256].copy_from_slice(&make_did_block([
        0x00, 0xd4, 0x0a, 0x85, 0x3f, 0x0b, 0xc7, 0x00, 0x07, 0x00,
        0x1f, 0x00, 0x07, 0x07, 0x77, 0x00, 0x4f, 0x00, 0x0f, 0x00,
    ]));
    raw[256..384].copy_from_slice(&make_did_block([
        0x00, 0xd4, 0x0a, 0x05, 0x3f, 0x0b, 0xc7, 0x00, 0x07, 0x00,
        0x1f, 0x00, 0x07, 0x07, 0xf7, 0x07, 0xcf, 0x07, 0x0f, 0x00,
    ]));

    let edid = Edid::parse(&raw).unwrap();
    let pref = edid.preferred.expect("DisplayID preferred 120Hz mode");
    assert_eq!((pref.width, pref.height, pref.pixel_clock_hz), (2880, 1800, 709_633_000));
    assert_eq!((pref.htotal, pref.vtotal), (3080, 1920));
    assert_eq!(pref.refresh_millihz(), Some(120_000));
    assert_eq!(edid.detailed.len(), 2);
    assert_eq!(edid.detailed[1].vtotal, 3840);
    assert_eq!(edid.detailed[1].refresh_millihz(), Some(60_000));
}
