#[path="../../../kernel/src/nvidia_display.rs"]
mod display;
use display::{Error,OutputCaps,Signal};

fn word(b:&mut [u8],offset:usize,value:u32) {b[offset..offset+4].copy_from_slice(&value.to_le_bytes());}
fn record<const N:usize>()->[u8;N] {let mut b=[0;N];word(&mut b,4,0x800);b}
fn records()->([u8;16],[u8;20],[u8;56],[u8;16]) {
    let dfp=record();let mut clock=record();let mut resource=record();let mut dongle=record();
    word(&mut clock,8,600_000);word(&mut clock,12,330_000);
    word(&mut resource,8,u32::MAX);word(&mut resource,12,2);word(&mut resource,16,1);word(&mut resource,36,3);
    word(&mut dongle,8,0x13);word(&mut dongle,12,165_000_000);
    (dfp,clock,resource,dongle)
}
#[test]
fn nvidia_display_adapter_limits_and_unassigned_resource() {
    let (d,c,r,mut a)=records();
    let caps=OutputCaps::decode(0x800,&d,&c,&r,Some(&a)).unwrap();
    assert_eq!(caps.signal,Signal::Tmds);assert_eq!(caps.pixel_clock_limit_hz,165_000_000);
    assert_eq!((caps.resource_index,caps.resource_type,caps.protocol,caps.dcb_index),(u32::MAX,2,1,3));
    word(&mut a,8,0x113);word(&mut a,12,300_000_000);
    assert_eq!(OutputCaps::decode(0x800,&d,&c,&r,Some(&a)).unwrap().pixel_clock_limit_hz,300_000_000);
    word(&mut a,12,600_000_000);
    assert_eq!(OutputCaps::decode(0x800,&d,&c,&r,Some(&a)).unwrap().pixel_clock_limit_hz,330_000_000);
    word(&mut a,12,0);
    assert_eq!(OutputCaps::decode(0x800,&d,&c,&r,Some(&a)),Err(Error::Clock));
    word(&mut a,8,0); // No attached adapter: its clock field is irrelevant.
    assert_eq!(OutputCaps::decode(0x800,&d,&c,&r,Some(&a)).unwrap().pixel_clock_limit_hz,330_000_000);
    word(&mut a,8,3); // DVI dual-mode adapter uses its specified ceiling.
    assert_eq!(OutputCaps::decode(0x800,&d,&c,&r,Some(&a)).unwrap().pixel_clock_limit_hz,165_000_000);
}
#[test]
fn nvidia_display_signal_controls_optional_dongle_query() {
    let (mut d,c,r,mut a)=records();
    assert_eq!(OutputCaps::decode(0x800,&d,&c,&r,None),Err(Error::Length));
    word(&mut a,8,0x23);
    assert_eq!(OutputCaps::decode(0x800,&d,&c,&r,Some(&a)),Err(Error::Signal));
    word(&mut d,8,3);
    assert_eq!(OutputCaps::decode(0x800,&d,&c,&r,None).unwrap().signal,Signal::DisplayPort);
    assert_eq!(OutputCaps::decode(0x800,&d,&c,&r,Some(&a)),Err(Error::Signal));
    for signal in [1,2,4,5,6,7] {
        word(&mut d,8,signal);
        assert_eq!(OutputCaps::decode(0x800,&d,&c,&r,None),Err(Error::Signal));
    }
}
#[test]
fn nvidia_display_rejects_mismatched_truncated_or_overflowing_records() {
    let (d,c,r,a)=records();
    for n in 0..16 {assert_eq!(OutputCaps::decode(0x800,&d[..n],&c,&r,Some(&a)),Err(Error::Length));}
    for n in 0..20 {assert_eq!(OutputCaps::decode(0x800,&d,&c[..n],&r,Some(&a)),Err(Error::Length));}
    for n in 0..56 {assert_eq!(OutputCaps::decode(0x800,&d,&c,&r[..n],Some(&a)),Err(Error::Length));}
    for n in 0..16 {assert_eq!(OutputCaps::decode(0x800,&d,&c,&r,Some(&a[..n])),Err(Error::Length));}
    for id in [0,0x801,0x400] {assert_eq!(OutputCaps::decode(id,&d,&c,&r,Some(&a)),Err(Error::Identity));}
    for field in 0..4 {
        let (mut d,mut c,mut r,mut a)=records();
        let b:&mut [u8]=match field {0=>&mut d,1=>&mut c,2=>&mut r,_=>&mut a};
        word(b,0,1);
        assert_eq!(OutputCaps::decode(0x800,&d,&c,&r,Some(&a)),Err(Error::Identity));
        word(match field {0=>&mut d[..],1=>&mut c[..],2=>&mut r[..],_=>&mut a[..]},0,0);
        word(match field {0=>&mut d[..],1=>&mut c[..],2=>&mut r[..],_=>&mut a[..]},4,0x400);
        assert_eq!(OutputCaps::decode(0x800,&d,&c,&r,Some(&a)),Err(Error::Identity));
    }
    for limit in [0,u32::MAX/1000+1] {
        let mut bad=c;word(&mut bad,12,limit);
        assert_eq!(OutputCaps::decode(0x800,&d,&bad,&r,Some(&a)),Err(Error::Clock));
    }
}
#[test]
fn nvidia_display_heads_are_bounded_by_method_owner_mask() {
    for n in 1..=8 {
        let mut p=[0;12];word(&mut p,8,n);assert_eq!(display::head_count(&p),Ok(n));
    }
    for n in [0,9,u32::MAX] {
        let mut p=[0;12];word(&mut p,8,n);assert_eq!(display::head_count(&p),Err(Error::Resources));
    }
    for offset in [0,4] {
        let mut p=[0;12];word(&mut p,8,2);word(&mut p,offset,1);
        assert_eq!(display::head_count(&p),Err(Error::Identity));
    }
    assert_eq!(display::head_count(&[0;11]),Err(Error::Length));
    assert_eq!(display::head_count(&[0;13]),Err(Error::Length));
}

fn assignment(index:usize,excluded:u8)->[u8;80] {
    let mut p=display::assign_sor(0x400,excluded).unwrap();
    word(&mut p,24+index*4,0x400);word(&mut p,40+index*8,0x400);word(&mut p,44+index*8,1);p
}
#[test]
fn nvidia_display_routes_follow_firmware_assignment_not_connector_order() {
    for i in 0..4 {
        let excluded=15&!(1<<i);let p=assignment(i,excluded);
        assert_eq!(display::assigned_sor(&p,0x400,excluded),Ok(i as u32));
    }
    for id in [0,3,u32::MAX] {assert_eq!(display::assign_sor(id,0),Err(Error::Identity));}
    assert_eq!(display::assign_sor(0x400,16),Err(Error::Identity));
}
#[test]
fn nvidia_display_rejects_missing_duplicate_or_reserved_routes() {
    let p=assignment(2,0);
    assert_eq!(display::assigned_sor(&p[..79],0x400,0),Err(Error::Length));
    assert_eq!(display::assigned_sor(&display::assign_sor(0x400,0).unwrap(),0x400,0),Err(Error::Resources));
    for kind in [0,2,3,u32::MAX] {
        let mut bad=p;word(&mut bad,44+2*8,kind);
        assert_eq!(display::assigned_sor(&bad,0x400,0),Err(Error::Resources));
    }
    let mut bad=p;word(&mut bad,24+2*4,0x800);
    assert_eq!(display::assigned_sor(&bad,0x400,0),Err(Error::Resources));
    let mut bad=p;word(&mut bad,24,0x400);word(&mut bad,40,0x400);word(&mut bad,44,1);
    assert_eq!(display::assigned_sor(&bad,0x400,0),Err(Error::Resources));
    assert_eq!(display::assigned_sor(&assignment(2,4),0x400,4),Err(Error::Resources));
    for offset in [0,4,8,12,16,20] {
        let mut bad=p;word(&mut bad,offset,1);
        assert_eq!(display::assigned_sor(&bad,0x400,0),Err(Error::Identity));
    }
}
