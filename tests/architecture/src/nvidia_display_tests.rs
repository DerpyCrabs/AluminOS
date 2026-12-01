#[path="../../../kernel/src/nvidia/nvidia_display.rs"]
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
#[test]
fn nvidia_display_core_owns_only_one_bounded_push_page() {
    let p=display::push_context(0xc100003e).unwrap();
    assert_eq!(&p[..4],&[0;4]);
    assert_eq!(u32::from_le_bytes(p[4..8].try_into().unwrap()),1<<29);
    assert_eq!(u32::from_le_bytes(p[8..12].try_into().unwrap()),0xc100003e);
    assert_eq!(u64::from_le_bytes(p[16..24].try_into().unwrap()),0);
    assert_eq!(u64::from_le_bytes(p[24..32].try_into().unwrap()),4095);
    let p=display::core_channel(0xc1000002).unwrap();
    assert_eq!(u32::from_le_bytes(p[4..8].try_into().unwrap()),0xc1000002);
    assert!(p[..4].iter().chain(p[8..].iter()).all(|b|*b==0));
    assert_eq!(display::push_context(0),Err(Error::Identity));
    assert_eq!(display::core_channel(0),Err(Error::Identity));
}
#[test]
fn nvidia_display_physical_descriptor_requires_owned_aligned_extent() {
    let p=display::core_pushbuffer(0x12345000).unwrap();
    assert_eq!(u64::from_le_bytes(p[8..16].try_into().unwrap()),0x12345000);
    assert_eq!(u64::from_le_bytes(p[16..24].try_into().unwrap()),4095);
    for (offset,value) in [(0,1),(24,1),(28,0xc67d),(32,0),(36,1),(40,3),(44,0),(48,0)] {
        assert_eq!(u32::from_le_bytes(p[offset..offset+4].try_into().unwrap()),value);
    }
    for address in [0,1,0x12345004,1<<40,u64::MAX-4095] {assert!(display::core_pushbuffer(address).is_err());}
    assert!(display::core_pushbuffer((1<<40)-4096).is_ok());
}
#[test]
fn nvidia_display_core_drain_requires_consumption_and_bounds_wait() {
    use display::DrainError::*;
    assert_eq!(display::CORE_PROBE[0]>>29,3);
    assert_eq!(display::CORE_PROBE[0]&0xfff,1);
    assert_eq!(&display::CORE_PROBE[1..],&[0,0]);
    let mut get=0;
    assert_eq!(display::drain(||{get+=4;Ok::<_,()>(get)},||0,12,100,3),Ok(()));
    let mut calls=0;
    assert_eq!(display::drain(||{calls+=1;Ok::<_,()>(0)},||0,12,100,3),Err(Timeout));
    assert_eq!(calls,3);
    let mut time=0;
    assert_eq!(display::drain(||Ok::<_,()>(0),||{time+=1;time},12,2,100),Err(Timeout));
    let mut time=10;
    assert_eq!(display::drain(||Ok::<_,()>(0),||{time-=1;time},12,20,100),Err(Clock));
    assert_eq!(display::drain(||Err(7),||0,12,20,1),Err(Read(7)));
    for get in [1,16,u32::MAX] {
        assert_eq!(display::drain(||Ok::<_,()>(get),||0,12,20,1),Err(Pointer));
    }
    for target in [0,3,4096] {
        assert_eq!(display::drain(||Ok::<_,()>(0),||0,target,20,1),Err(Pointer));
    }
}
#[test]
fn nvidia_display_update_notifier_is_ordered_and_slot_bounded() {
    for offset in [0,16,4080] {
        let words=display::core_update(0xc1001002,offset).unwrap();
        assert_eq!(words[0],0x60000001);
        let mut methods=Vec::new();
        for pair in words[1..].chunks_exact(2) {
            assert_eq!(pair[0]>>29,0);assert_eq!((pair[0]>>18)&1023,1);
            methods.push((pair[0]&0x3ffc,pair[1]));
        }
        assert_eq!(methods,[(0x208,0xc1001002),(0x20c,0x1000|offset),(0x218,0),(0x21c,0),(0x200,1)]);
    }
    assert!(display::core_update(0,0).is_err());
    for offset in [1,4,4096,u32::MAX] {assert!(display::core_update(1,offset).is_err());}
    assert_eq!(display::completion_progress(0),Ok(0));
    assert_eq!(display::completion_progress(1<<30),Ok(0));
    assert_eq!(display::completion_progress(2<<30),Ok(4));
    assert_eq!(display::completion_progress((2<<30)|0x1234),Ok(4));
    assert_eq!(display::completion_progress(3<<30),Err(Error::Resources));
}
#[test]
fn nvidia_display_instance_routes_collisions_to_bounded_dma_descriptors() {
    use display::Binding;
    let bindings=[Binding {client:0x101,handle:1,channel:0,address:0x12345000,bytes:4096,memory:display::Memory::CoherentRam,layout:display::Layout::Pitch},
        Binding {client:0x101,handle:1024,channel:0,address:0x23456000,bytes:8192,memory:display::Memory::CoherentRam,layout:display::Layout::Pitch},
        Binding {client:0x102,handle:1,channel:2,address:0xfffff000,bytes:4096,memory:display::Memory::CoherentRam,layout:display::Layout::Pitch}];
    let mut bytes=vec![0xa5;display::INSTANCE_BYTES];
    display::instance_table(&mut bytes,&bindings).unwrap();
    let read=|at:usize|u32::from_le_bytes(bytes[at..at+4].try_into().unwrap());
    let mut entries=0;
    for slot in 0..1024 {
        let handle=read(slot*8);if handle==0 {continue;}entries+=1;
        let data=read(slot*8+4);let client=data&0x3fff;let channel=data>>25;
        let b=bindings.iter().find(|b|b.handle==handle && b.client==client && u32::from(b.channel)==channel).unwrap();
        let offset=((data>>14)&2047) as usize*32;
        assert!((0x2000..65536-32).contains(&offset));
        assert_eq!(read(offset),7);
        let base=(u64::from(read(offset+4))|(u64::from(read(offset+8))<<32))<<8;
        let end=((u64::from(read(offset+12))|(u64::from(read(offset+16))<<32))<<8)|255;
        assert_eq!((base,end),(b.address,b.address+b.bytes as u64-1));
        assert!(bytes[offset+20..offset+32].iter().all(|b|*b==0));
    }
    assert_eq!(entries,3);
    // These handles deliberately collide for the same client/channel.
    let slots:Vec<_>=(0..1024).filter(|i|[1,1024].contains(&read(i*8)) && read(i*8+4)&0x3fff==0x101).collect();
    assert_eq!(slots[1],(slots[0]+1)&1023);
    assert!(bytes[0x2060..].iter().all(|b|*b==0));
    assert!(display::instance_table(&mut bytes,&[bindings[0],bindings[0]]).is_err());
    for (address,size) in [(0,4096),(4097,4096),(4096,0),(4096,4097),((1<<40)-4096,8192)] {
        let b=Binding {address,bytes:size,..bindings[0]};assert!(display::instance_table(&mut bytes,&[b]).is_err());
    }
    assert!(display::instance_table(&mut bytes[..65535],&[]).is_err());
    for address in [0,4096,1<<40,u64::MAX-65535] {assert!(display::instance_memory(address).is_err());}
    let p=display::instance_memory(0x12340000).unwrap();
    assert_eq!(u64::from_le_bytes(p[..8].try_into().unwrap()),0x12340000);
    assert_eq!(u64::from_le_bytes(p[8..16].try_into().unwrap()),65536);
    assert_eq!(&p[16..],&[1,0,0,0,1,0,0,0]);
}
fn full_hd()->aluminos_display::edid::Timing {
    aluminos_display::edid::Timing {pixel_clock_hz:148_500_000,width:1920,height:1080,
        htotal:2200,vtotal:1125,hsync_start:2008,hsync_end:2052,vsync_start:1084,vsync_end:1089,
        hsync_positive:true,vsync_positive:true}
}
#[test]
fn nvidia_display_raster_converts_active_origin_to_sync_origin() {
    let t=full_hd();let r=display::Raster::checked(t,165_000_000).unwrap();
    let unpack=|word:u32|(word&65535,word>>16);
    assert_eq!(unpack(r.size),(2200,1125));assert_eq!(unpack(r.sync_end),(43,4));
    assert_eq!(unpack(r.blank_end),(191,40));assert_eq!(unpack(r.blank_start),(2111,1120));
    assert_eq!(unpack(r.idle),(41,4));
    for head in [0,3,7] {
        let methods=r.methods(head).unwrap();
        assert_eq!(methods[0],(0x2064+head*0x400,r.size));
        assert_eq!(methods[5],(0x200c+head*0x400,148_500_000));
        assert!(methods.iter().all(|(m,_)|*m&3==0 && *m<16384));
    }
    assert!(r.methods(8).is_err());
    for t in [aluminos_display::edid::Timing {pixel_clock_hz:0,..t},
        aluminos_display::edid::Timing {htotal:32768,..t},
        aluminos_display::edid::Timing {hsync_end:2200,..t},
        aluminos_display::edid::Timing {vsync_start:1080,..t},
        aluminos_display::edid::Timing {width:u32::MAX,..t},
        aluminos_display::edid::Timing {vsync_end:1083,..t}] {
        assert!(display::Raster::checked(t,u32::MAX).is_err());
    }
    assert!(display::Raster::checked(t,148_499_999).is_err());
}
#[test]
fn nvidia_display_mode_policy_uses_advertised_preference_and_link_limit() {
    use aluminos_display::edid::{Edid,Timing};
    let (d,c,r,a)=records();let mut caps=OutputCaps::decode(0x800,&d,&c,&r,Some(&a)).unwrap();
    let high=full_hd();let low=Timing {pixel_clock_hz:74_250_000,width:1280,height:720,
        htotal:1650,vtotal:750,hsync_start:1390,hsync_end:1430,vsync_start:725,vsync_end:730,
        hsync_positive:true,vsync_positive:true};
    let mut edid=Edid {audio:Default::default(),digital:true,hdmi:false,preferred:Some(low),detailed:vec![high,low],cta:vec![]};
    assert_eq!(display::Raster::select(&edid,&caps).unwrap().timing,low);
    edid.preferred=None;assert_eq!(display::Raster::select(&edid,&caps).unwrap().timing,high);
    edid.preferred=Some(high);caps.pixel_clock_limit_hz=100_000_000;
    assert_eq!(display::Raster::select(&edid,&caps).unwrap().timing,low);
    edid.detailed.clear();assert!(display::Raster::select(&edid,&caps).is_err());
    edid.detailed.push(high);edid.cta.push(low);
    assert_eq!(display::Raster::select(&edid,&caps).unwrap().timing,low);
    caps.pixel_clock_limit_hz=70_000_000;assert!(display::Raster::select(&edid,&caps).is_err());
    caps.pixel_clock_limit_hz=100_000_000;
    edid.detailed.push(low);edid.digital=false;assert!(display::Raster::select(&edid,&caps).is_err());
    edid.digital=true;caps.signal=Signal::DisplayPort;assert!(display::Raster::select(&edid,&caps).is_err());
}
#[test]
fn nvidia_display_surface_has_aligned_pitch_and_bounded_pixels() {
    let s=display::Surface::new(257,129).unwrap();
    assert_eq!((s.pitch,s.bytes),(1088,143360));
    let mut bytes=vec![0xa5;s.bytes];s.paint(&mut bytes).unwrap();
    let pixel=|x:usize,y:usize|u32::from_le_bytes(bytes[y*s.pitch as usize+x*4..y*s.pitch as usize+x*4+4].try_into().unwrap());
    for (x,y) in [(0,64),(256,64),(128,0),(128,128)] {assert_eq!(pixel(x,y),0xffffffff);}
    assert_eq!(pixel(1,1),0xffd84040);assert_eq!(pixel(255,1),0xff40c060);
    assert_eq!(pixel(1,127),0xff4070d8);assert_eq!(pixel(255,127),0xffe0c040);
    for row in bytes[..s.pitch as usize*129].chunks_exact(s.pitch as usize) {assert!(row[257*4..].iter().all(|b|*b==0));}
    assert!(bytes[s.pitch as usize*129..].iter().all(|b|*b==0));
    assert!(s.paint(&mut bytes[..100]).is_err());
    let methods=s.methods(0xc2000003).unwrap();
    assert_eq!(methods,[(0x224,257|(129<<16)),(0x228,0),(0x230,17),(0x22c,0xcf),(0x240,0xc2000003),(0x260,0),(0x308,0)]);
    for (w,h) in [(0,1),(1,0),(8193,1),(1,u32::MAX)] {assert!(display::Surface::new(w,h).is_err());}
    assert!(s.methods(0).is_err());
    for window in [0,7,31] {
        let p=display::window_channel(3,window).unwrap();assert_eq!(u32::from_le_bytes(p[..4].try_into().unwrap()),window);
        let p=display::window_pushbuffer(0x12345000,window).unwrap();
        assert_eq!(u32::from_le_bytes(p[28..32].try_into().unwrap()),0xc67e);
        assert_eq!(u32::from_le_bytes(p[32..36].try_into().unwrap()),window);
    }
    assert!(display::window_channel(3,32).is_err());assert!(display::window_pushbuffer(4096,32).is_err());
}
#[test]
fn nvidia_display_imp_uses_hardware_identities_and_discrete_performance_outputs() {
    let raster=display::Raster::checked(full_hd(),165_000_000).unwrap();
    let modes=[display::ModeUse {head:3,window:7,raster},display::ModeUse {head:1,window:4,raster}];
    let p=display::mode_possible(&modes).unwrap();
    let get=|at:usize|u32::from_le_bytes(p[at..at+4].try_into().unwrap());
    assert_eq!((p[4],p[5],p[8],p[100]),(2,2,3,1));
    assert_eq!((get(12),get(16),get(20)),(148500,2200,1125));
    assert_eq!((get(744),get(748),get(780),get(784)),(7,3,4,1));
    assert_eq!((get(752),get(760),get(764),p[772],p[777]),(4,1920,1024,2,1));
    assert_eq!((get(52),get(60),get(1896)),(16,16,2));
    let mut reply=p;reply[1904]=1;
    reply[1920..1924].copy_from_slice(&8u32.to_le_bytes());
    assert_eq!(display::mode_possible_result(&reply,&p).unwrap(),display::ModePerformance {virtual_state:0,pstate:8});
    reply[1920..1924].fill(0); // P0 and zero Tegra-only outputs are valid on dGPU.
    assert_eq!(display::mode_possible_result(&reply,&p).unwrap().pstate,0);
    reply[1904]=0;assert!(display::mode_possible_result(&reply,&p).is_err());
    reply[1904]=2;assert!(display::mode_possible_result(&reply,&p).is_err());
    reply[1904]=1;reply[8]=0;assert!(display::mode_possible_result(&reply,&p).is_err());
    assert!(display::mode_possible_result(&reply[..2047],&p).is_err());
    assert!(display::mode_possible(&[modes[0],modes[0]]).is_err());
    for m in [display::ModeUse {head:8,..modes[0]},display::ModeUse {window:32,..modes[0]},
        display::ModeUse {head:1,..modes[0]}] {
        assert!(display::mode_possible(&[m,modes[1]]).is_err());
    }
    let empty=display::mode_possible(&[]).unwrap();assert_eq!((empty[4],empty[5]),(0,0));
}
#[test]
fn nvidia_display_primary_path_preserves_rgb_and_has_matching_usage_bounds() {
    let t=full_hd();let raster=display::Raster::checked(t,u32::MAX).unwrap();
    for head in [0,3,7] {
        let methods=raster.primary_head(head,0x800).unwrap();
        let get=|m|methods.iter().find(|(a,_)|*a==m+head*0x400).unwrap().1;
        assert_eq!(get(0x2004),0xfc000041);assert_eq!(get(0x2020),0x800);
        assert_eq!(get(0x204c),1920|(1080<<16));assert_eq!(get(0x2058),get(0x204c));
        assert_eq!(get(0x2030),1<<12);assert_eq!(get(0x202c),1024|(1024<<16));
        for a in [0x2000,0x2008,0x2048,0x205c,0x2240,0x2288,0x229c] {assert_eq!(get(a),0);}
    }
    let negative=display::Raster::checked(aluminos_display::edid::Timing {hsync_positive:false,vsync_positive:false,..t},u32::MAX).unwrap();
    assert_eq!(negative.primary_head(0,1).unwrap()[1].1,0xfc00004d);
    assert!(raster.primary_head(8,1).is_err());assert!(raster.primary_head(0,3).is_err());
    for w in [0,7,31] {
        assert_eq!(raster.primary_usage(w).unwrap(),[(0x1004+w*128,4),(0x100c+w*128,1024|(1024<<16)),(0x1010+w*128,1920|(1<<20))]);
    }
    assert!(raster.primary_usage(32).is_err());
    let methods=display::Surface::new(257,129).unwrap().primary_window().unwrap();
    assert_eq!(methods[2],(0x298,257|(129<<16)));assert_eq!(methods[3],(0x2a4,257|(129<<16)));
    assert_eq!(methods[5],(0x2ec,1<<16));
    for row in 0..3 {for col in 0..4 {
        assert_eq!(methods[15+row*4+col],(0x400+(row*4+col) as u32*4,if row==col {65536} else {0}));
    }}
    assert!(methods.iter().enumerate().all(|(i,(a,_))|methods[..i].iter().all(|(b,_)|a!=b)));
}
#[test]
fn nvidia_display_interlocked_commit_routes_only_selected_resources() {
    for (sor,head,protocol) in [(0,0,1),(3,7,2),(2,3,5),(1,2,8),(2,1,9)] {
        assert_eq!(display::routed_output(sor,head,protocol,true).unwrap(),(0x300+sor*32,(1<<head)|(protocol<<8)));
        assert_eq!(display::routed_output(sor,head,protocol,false).unwrap(),(0x300+sor*32,0));
    }
    for (sor,head,protocol) in [(4,0,1),(0,8,1),(0,0,7)] {assert!(display::routed_output(sor,head,protocol,true).is_err());}
    assert_eq!(display::window_update(0x80000008),[0x40370,1,0x40374,0x80000008,0x40200,1]);
    let words=display::interlocked_update(7,64,0x80000008).unwrap();
    assert_eq!((words[2],words[4],words[8]),(7,0x1040,0x80000008));
    assert!(display::interlocked_update(7,65,1).is_err());
}
#[test]
fn nvidia_display_vram_descriptors_and_frame_notifiers_are_distinct_from_ram_and_core() {
    let mut table=vec![0;display::INSTANCE_BYTES];
    let binding=display::Binding {client:1,handle:2,channel:1,address:0x12340000,bytes:65536,memory:display::Memory::VideoRam,layout:display::Layout::Pitch};
    display::instance_table(&mut table,&[binding]).unwrap();
    assert_eq!(u32::from_le_bytes(table[0x2000..0x2004].try_into().unwrap()),5);
    display::instance_table(&mut table,&[display::Binding {memory:display::Memory::CoherentRam,layout:display::Layout::Pitch,..binding}]).unwrap();
    assert_eq!(u32::from_le_bytes(table[0x2000..0x2004].try_into().unwrap()),7);
    assert_eq!(display::presentation_progress(0),Ok(0));
    assert_eq!(display::presentation_progress(0x40000003),Ok(4));
    assert_eq!(display::presentation_progress(0x80000000),Ok(4));
    for value in [0x40000200,0x80000200,0xc0000000] {assert!(display::presentation_progress(value).is_err());}
    assert_eq!(display::completion_progress(0x40000003),Ok(0));
    let surface=display::Surface::new(257,129).unwrap();let mut a=vec![0;surface.bytes];let mut b=a.clone();
    surface.paint_frame(&mut a,false).unwrap();surface.paint_frame(&mut b,true).unwrap();
    let at=(surface.pitch+4) as usize;
    assert_eq!(&a[at..at+4],&0xffd84040u32.to_le_bytes());
    assert_eq!(&b[at..at+4],&0xff40c060u32.to_le_bytes());
    assert_eq!(&a[..surface.pitch as usize],&b[..surface.pitch as usize]);
    assert_eq!(&a[surface.pitch as usize*129..],&b[surface.pitch as usize*129..]);
    let p=display::hdmi_enable(0x200,true).unwrap();assert_eq!(p,[0,0,0,0,0,2,0,0,1,0,0,0]);
    assert!(display::hdmi_enable(3,true).is_err());
    let muted=display::hdmi_audio_mute(0x800,true).unwrap();
    assert_eq!(muted,[0,0,0,0,0,8,0,0,1,0,0,0]);
    let unmuted=display::hdmi_audio_mute(0x800,false).unwrap();
    assert_eq!(&unmuted[4..8],&0x800u32.to_le_bytes());
    assert_eq!(&unmuted[8..],&[0;4]);
    assert!(display::hdmi_audio_mute(3,false).is_err());
    assert!(display::hdmi_audio_mute(0,false).is_err());
    let gcp=display::hdmi_clear_avmute(0x800).unwrap();
    assert_eq!(&gcp[4..8],&0x800u32.to_le_bytes());
    assert_eq!(&gcp[8..12],&1u32.to_le_bytes());
    assert_eq!(&gcp[12..16],&10u32.to_le_bytes());
    assert_eq!(&gcp[21..31],&[3,0,0,0x10,0,0,0,0,0,0]);
    assert!(gcp[31..].iter().all(|&b|b==0));
    assert!(display::hdmi_clear_avmute(3).is_err());
}

#[test]
fn nvidia_display_vram_pool_excludes_firmware_and_never_reuses_live_ranges() {
    use display::VramPool;
    let mut b=[0u8;904];b[..4].copy_from_slice(&1u32.to_le_bytes());
    b[8..16].copy_from_slice(&0x200000u64.to_le_bytes());
    b[16..24].copy_from_slice(&0x3fffffu64.to_le_bytes());b[8+29]=1;
    let mut pool=VramPool::from_regions(&b,0x400000).unwrap();
    assert_eq!(pool.allocate(1).unwrap(),(0x200000,65536));
    assert_eq!(pool.allocate(65537).unwrap(),(0x210000,131072));
    assert!(pool.allocate(0).is_err());assert!(pool.allocate(u64::MAX).is_err());
    assert!(pool.allocate(0x200000).is_err());
    assert_eq!(pool.allocate(65536).unwrap(),(0x230000,65536));
    assert!(VramPool::from_regions(&b,0x300000).is_err());
    for offset in [8+16,8+30,8+52] {let mut bad=b;bad[offset]=1;assert!(VramPool::from_regions(&bad,0x400000).is_err());}
    let mut bad=b;bad[8+29]=0;assert!(VramPool::from_regions(&bad,0x400000).is_err());
    let mut bad=b;bad[..4].copy_from_slice(&2u32.to_le_bytes());bad.copy_within(8..64,64);
    assert!(VramPool::from_regions(&bad,0x400000).is_err());
}

#[test]
fn nvidia_display_ring_reservations_never_touch_unread_commands() {
    for put in (0..256).step_by(4) {for get in (0..256).step_by(4) {
        for words in 1..=58 {
            let Some(p)=display::reserve_push(put,get,words,256).unwrap() else {continue;};
            let unread=|at|if get<=put {at>=get && at<put} else {at>=get || at<put};
            for at in (p.start..p.put).step_by(4) {assert!(!unread(at),"put={put} get={get} at={at}");}
            assert!(p.put<=252);assert_eq!(p.put-p.start,words*4);
            if let Some(jump)=p.jump {assert_eq!(jump,put);assert!(!unread(jump));assert_eq!(p.start,0);}
        }
    }}
    assert!(display::reserve_push(240,0,8,256).unwrap().is_none());
    assert_eq!(display::reserve_push(240,240,8,256).unwrap().unwrap(),display::PushReservation {start:0,put:32,jump:Some(240)});
    for (put,get,words,bytes) in [(1,0,1,256),(0,1,1,256),(256,0,1,256),(0,256,1,256),(0,0,0,256),(0,0,59,256),(0,0,1,28),(0,0,1,65540)] {
        assert!(display::reserve_push(put,get,words,bytes).is_err());
    }
}

#[test]
fn nvidia_display_ring_drain_accepts_wrap_but_bounds_invalid_or_stalled_get() {
    use display::DrainError::*;
    let mut gets=[4036,0,128].into_iter();
    assert_eq!(display::drain_ring(||Ok::<_,()>(gets.next().unwrap()),||0,128,100,3),Ok(()));
    let mut gets=[4036,0].into_iter();
    assert_eq!(display::drain_ring(||Ok::<_,()>(gets.next().unwrap()),||0,0,100,2),Ok(()));
    assert_eq!(display::drain_ring(||Ok::<_,()>(4036),||0,128,100,3),Err(Timeout));
    for get in [1,4096,u32::MAX] {
        assert_eq!(display::drain_ring(||Ok::<_,()>(get),||0,128,100,1),Err(Pointer));
    }
}

#[test]
fn nvidia_present_window_has_no_cross_output_or_core_wait() {
    let surface=display::Surface::new(1920,1080).unwrap();
    for window in 0..32 {
        let words=display::present_window(surface,7,9,1024,window).unwrap();
        let awaken=display::present_window_awaken(surface,7,9,1024,window).unwrap();
        let mut expected=words;expected[18]|=1;assert_eq!(awaken,expected);
        let methods:std::collections::BTreeMap<_,_>=words[1..].chunks_exact(2).map(|p|(p[0]&0x3ffff,p[1])).collect();
        assert_eq!(methods[&0x240],7);
        assert_eq!(methods[&0x21c],9);assert_eq!(methods[&0x220],1024);
        assert_eq!(methods[&0x370],0);assert_eq!(methods[&0x374],1<<window);
        assert_eq!(methods[&0x308],1); // interval one, non-tearing
        assert_eq!(&words[23..],&[(1<<18)|0x200,1]);
    }
    for (context,notifier,offset,window) in [(0,9,0,0),(7,0,0,0),(7,9,1,0),(7,9,4096,0),(7,9,0,32)] {
        assert!(display::present_window(surface,context,notifier,offset,window).is_err());
        assert!(display::present_window_awaken(surface,context,notifier,offset,window).is_err());
    }
}

#[test]
fn nvidia_display_staging_converts_both_formats_and_preserves_pitch_padding() {
    use aluminos_scene::{Frame,PixelFormat};
    let surface=display::Surface::new(2,2).unwrap();
    for format in [PixelFormat::Rgba8Premultiplied,PixelFormat::Bgra8Premultiplied] {
        let mut frame=Frame::new_with_format(2,2,16,format).unwrap();
        for y in 0..2 {for x in 0..2 {
            let rgba=[10+x as u8,20+y as u8,30,255];
            let pixel=if format==PixelFormat::Rgba8Premultiplied {rgba} else {[rgba[2],rgba[1],rgba[0],rgba[3]]};
            frame.bytes_mut()[y*16+x*4..y*16+x*4+4].copy_from_slice(&pixel);
        }}
        let mut out=vec![0xa5;surface.bytes];
        surface.stage_frame(&mut out,&frame).unwrap();
        for y in 0..2 {for x in 0..2 {
            let at=y*surface.pitch as usize+x*4;
            assert_eq!(&out[at..at+4],&[30,20+y as u8,10+x as u8,0]);
        }
        assert!(out[y*surface.pitch as usize+8..(y+1)*surface.pitch as usize].iter().all(|&v|v==0xa5));}
        let image=frame.freeze().unwrap();let mut second=vec![0xa5;surface.bytes];
        assert_eq!(surface.stage_image(&mut second,&image).unwrap().copied_bytes,16);
        assert_eq!(second,out);
        let before=second.clone();
        assert!(surface.stage_image(&mut second[..surface.bytes-1],&image).is_err());
        assert_eq!(second,before);
    }
}

#[test]
fn nvidia_display_performance_lease_is_bounded_and_only_acknowledged_requests_delay_renewal() {
    use display::PerformanceDemand as Demand;
    assert_eq!(Demand::COMMAND,0x20800a9a);
    assert_eq!(Demand::REQUEST,[2,0,0,0,2,0,0,0]);
    let mut demand=Demand::default();
    assert!(!demand.can_overlap(10));
    assert!(demand.due(10).unwrap());
    assert!(demand.due(20).unwrap()); // failed/unacknowledged request is not cached
    demand.acknowledged(20).unwrap();
    assert!(demand.can_overlap(2_000_000_019));
    assert!(!demand.can_overlap(2_000_000_020));
    assert!(!demand.due(1_000_000_019).unwrap());
    assert!(demand.due(1_000_000_020).unwrap());
    assert!(demand.due(5_000_000_000).unwrap()); // expired during idle
    assert_eq!(demand.due(4_000_000_000),Err(display::Error::Clock));
    assert_eq!(demand.acknowledged(u64::MAX),Err(display::Error::Clock));
}

#[test]
fn nvidia_display_image_staging_handles_cropped_stride_and_rejects_small_source_before_writing() {
    use aluminos_scene::{Frame,PixelFormat};
    let surface=display::Surface::new(3,2).unwrap();
    for format in [PixelFormat::Rgba8Premultiplied,PixelFormat::Bgra8Premultiplied] {
        let mut source=Frame::new_with_format(5,4,32,format).unwrap();
        for y in 0..4 {for x in 0..5 {
            let rgb=[x as u8+1,y as u8+10,40];
            let pixel=if format==PixelFormat::Rgba8Premultiplied {[rgb[0],rgb[1],rgb[2],128]}else{[rgb[2],rgb[1],rgb[0],128]};
            source.bytes_mut()[y*32+x*4..y*32+x*4+4].copy_from_slice(&pixel);
        }}
        let image=source.freeze().unwrap().region(1,1,3,2).unwrap();
        let mut out=vec![0xa5;surface.bytes];
        assert_eq!(surface.stage_image(&mut out,&image).unwrap().copied_bytes,24);
        for y in 0..2 {for x in 0..3 {
            let at=y*surface.pitch as usize+x*4;
            assert_eq!(&out[at..at+4],&[40,y as u8+11,x as u8+2,0]);
        }}
        for (i,byte) in out.iter().enumerate() {
            if i>=surface.pitch as usize*2 || i%surface.pitch as usize>=12 {assert_eq!(*byte,0xa5);}
        }
        let before=out.clone();
        let small=image.region(0,0,2,2).unwrap();
        assert!(surface.stage_image(&mut out,&small).is_err());
        assert_eq!(out,before);
    }
}

#[test]
fn nvidia_display_aux_validates_wire_lengths_identity_and_status() {
    use display::{AuxRead,AuxReply};
    assert_eq!(AuxRead::new(3,0,16),Err(Error::Identity));
    for (address,length) in [(0,0),(0,17),(0xfffff,2),(u32::MAX,1)] {
        assert_eq!(AuxRead::new(1,address,length),Err(Error::Length));
    }
    let read=AuxRead::new(0x400,0x202,6).unwrap();
    let mut p=read.parameters();
    assert_eq!(u32::from_le_bytes(p[36..40].try_into().unwrap()),5);
    p[20..26].copy_from_slice(&[0x77,0x77,1,0,0,0]);word(&mut p,36,6);
    assert_eq!(read.reply(&p),Ok(AuxReply::Data(&[0x77,0x77,1,0,0,0])));
    word(&mut p,36,2);assert_eq!(read.reply(&p),Ok(AuxReply::Data(&[0x77,0x77])));
    word(&mut p,36,0);assert_eq!(read.reply(&p),Err(Error::Length));
    word(&mut p,36,7);assert_eq!(read.reply(&p),Err(Error::Length));
    word(&mut p,40,2);word(&mut p,44,4);
    assert_eq!(read.reply(&p),Ok(AuxReply::Defer {retry_ms:4}));
    word(&mut p,40,1);assert_eq!(read.reply(&p),Ok(AuxReply::Nack));
    word(&mut p,40,3);assert_eq!(read.reply(&p),Ok(AuxReply::Timeout));
    word(&mut p,40,4);assert_eq!(read.reply(&p),Err(Error::Signal));
    word(&mut p,4,0x200);assert_eq!(read.reply(&p),Err(Error::Identity));
    assert_eq!(read.reply(&p[..47]),Err(Error::Length));
    let edge=AuxRead::new(1,0xfffff,1).unwrap();
    assert_eq!(u32::from_le_bytes(edge.parameters()[36..40].try_into().unwrap()),0);
}

#[test]
fn nvidia_display_dp_link_obeys_source_sink_and_all_active_lane_status() {
    use display::DpLink;
    let mut caps=[0u8;16];caps[0]=0x14;caps[1]=20;caps[2]=0xc4;
    let link=DpLink::receiver(&caps,30).unwrap();
    assert_eq!(link.payload_bits_per_second(),17_280_000_000);
    assert_eq!(DpLink::receiver(&caps,10).unwrap().rate,10);
    assert_eq!(link.trained(&[0x77,0x77,1,0,0,0]),Ok(true));
    for lane in 0..4 {
        let mut status=[0x77,0x77,1,0,0,0];status[lane/2]&=!(1<<((lane%2)*4));
        assert_eq!(link.trained(&status),Ok(false));
    }
    assert_eq!(link.trained(&[0x77,0x77,0,0,0,0]),Ok(false));
    assert_eq!(link.trained(&[0;5]),Err(Error::Length));
    let p=link.training(0x400,true).unwrap();
    assert_eq!(u32::from_le_bytes(p[8..12].try_into().unwrap()),0x83);
    assert_eq!(u32::from_le_bytes(p[12..16].try_into().unwrap()),0x1404);
    assert_eq!(link.training(3,true),Err(Error::Identity));
    assert_eq!(&link.training(0x400,false).unwrap()[12..16],&0x1400u32.to_le_bytes());
    caps[2]=3;assert_eq!(DpLink::receiver(&caps,20),Err(Error::Signal));
    caps[2]=2;let two=DpLink::receiver(&caps,20).unwrap();
    assert_eq!(two.trained(&[0x77,0,1,0,0,0]),Ok(true));
    caps[1]=0;assert_eq!(DpLink::receiver(&caps,20),Err(Error::Signal));
}

#[test]
fn nvidia_display_requested_mode_is_advertised_and_dp_transport_bounded() {
    use display::{DpLink,Raster};
    use aluminos_display::edid::Edid;
    let (d,c,r,a)=records();let mut caps=OutputCaps::decode(0x800,&d,&c,&r,Some(&a)).unwrap();
    caps.signal=Signal::DisplayPort;caps.protocol=8;caps.pixel_clock_limit_hz=600_000_000;
    let low=full_hd();let high=aluminos_display::edid::Timing {pixel_clock_hz:296_995_000,..low};
    let edid=Edid {audio:Default::default(),digital:true,hdmi:false,preferred:Some(low),detailed:vec![low,high],cta:vec![]};
    let link=DpLink {rate:20,lanes:4,enhanced:true};
    let mode=Raster::requested(&edid,&caps,Some(link),1920,1080,120_000).unwrap();
    assert_eq!(mode.timing,high);
    assert!(Raster::requested(&edid,&caps,None,1920,1080,120_000).is_err());
    assert!(Raster::requested(&edid,&caps,Some(link),2560,1600,120_000).is_err());
    assert!(Raster::requested(&edid,&caps,Some(link),1920,1080,144_000).is_err());
    let slow=DpLink {rate:6,lanes:1,enhanced:false};
    assert!(Raster::requested(&edid,&caps,Some(slow),1920,1080,120_000).is_err());
    assert_eq!(display::dp::Stream::calculate(slow,mode,true),Err(Error::Clock));
    let stream=display::dp::Stream::calculate(link,mode,true).unwrap();
    assert!(stream.min_hblank<280);
    assert!((22..=39).contains(&stream.watermark));
    let params=stream.parameters(2,1,9).unwrap();
    let u32at=|at|u32::from_le_bytes(params[at..at+4].try_into().unwrap());
    assert_eq!((u32at(4),u32at(8),u32at(12)),(2,1,1));
    assert_eq!((params[16],params[17],params[68]),(1,0,1));
    assert_eq!((u32at(72),u32at(76)),(64,stream.watermark));
    assert!(stream.parameters(8,1,9).is_err());
    assert!(stream.parameters(0,4,9).is_err());
    assert!(stream.parameters(0,0,1).is_err());
    let short=aluminos_display::edid::Timing {htotal:1930,hsync_start:1921,hsync_end:1922,..low};
    assert_eq!(display::dp::Stream::calculate(link,Raster::checked(short,u32::MAX).unwrap(),true),Err(Error::Resources));
}

#[test]
fn nvidia_display_mode_requests_are_per_output_and_unambiguous() {
    use display::mode_requests;
    let modes=mode_requests("400:2560x1600@120000,0x200:1920x1280@60000").unwrap();
    assert_eq!(modes.len(),2);assert_eq!((modes[0].display,modes[0].refresh),(1024,120000));
    assert!(mode_requests("").unwrap().is_empty());
    for input in ["0:1x1@60000","3:1x1@60000","400:0x1@60000","400:9000x1@60000","400:1x1@0","400:1x1@60,400:1x1@120","400:1x1@60,","400:2560x1600","garbage"] {assert!(mode_requests(input).is_err(),"{input}");}
}
#[test]
fn nvidia_display_sst_matches_mit_reference_for_120hz_edid_timing() {
    // Independently executed upstream isModePossibleSST: TU64, watermark22,
    // hblank131, vblank2506 (four HBR2 lanes, enhanced framing, RGB8).
    let t=aluminos_display::edid::Timing {pixel_clock_hz:536_920_000,width:2560,height:1600,
        htotal:2720,vtotal:1645,hsync_start:2608,hsync_end:2640,vsync_start:1604,vsync_end:1609,
        hsync_positive:true,vsync_positive:false};
    let r=display::Raster::checked(t,u32::MAX).unwrap();
    let s=display::dp::Stream::calculate(display::DpLink {rate:20,lanes:4,enhanced:true},r,true).unwrap();
    assert_eq!((s.watermark,s.min_hblank,s.hblank_symbols,s.vblank_symbols),(22,21,131,2506));
}

#[test]
fn nvidia_display_dp_status_distinguishes_lane_counts_from_errors() {
    use display::DpLink;
    for status in [0,0x1100,0x2200,0x4400,0x8800] {assert!(DpLink::training_status(status));}
    for bit in [0,1,2,4,5,6,7,29,30,31] {assert!(!DpLink::training_status(0x4400|(1<<bit)));}
    for status in [0x3300,0x5500,0x10000] {assert!(!DpLink::training_status(status));}
}

#[test]
fn explicit_cta_override_preserves_transport_limits_and_auto_policy() {
    let (d,c,r,a)=records();let mut caps=OutputCaps::decode(0x800,&d,&c,&r,Some(&a)).unwrap();
    let low=full_hd();let edid=aluminos_display::edid::Edid {audio:Default::default(),digital:true,hdmi:true,preferred:Some(low),detailed:vec![low],cta:vec![]};
    let request=display::mode_requests("800:cta47").unwrap()[0];
    assert_eq!((request.width,request.height,request.refresh,request.cta),(1280,720,120000,Some(47)));
    assert!(display::Raster::requested(&edid,&caps,None,1280,720,120000).is_err());
    assert_eq!(display::Raster::select(&edid,&caps).unwrap().timing,low);
    assert_eq!(display::Raster::explicit_cta(&edid,&caps,None,47).unwrap().timing.refresh_millihz(),Some(120000));
    caps.pixel_clock_limit_hz=148_499_999;assert!(display::Raster::explicit_cta(&edid,&caps,None,47).is_err());
    for text in ["800:cta0","800:cta175","800:cta5","800:cta47,800:cta4"] {assert!(display::mode_requests(text).is_err());}
}

#[test]
fn eld_control_has_fixed_rm_layout_and_explicit_disconnect(){
    let mut eld=[0;24];eld[0]=0x10;eld[2]=5;
    let p=display::eld_audio(0x800,Some(&eld),3,0).unwrap();
    assert_eq!(&p[4..12],&[0,8,0,0,96,0,0,0]);assert_eq!(&p[12..36],&eld);
    assert!(p[36..108].iter().all(|&v|v==0));assert_eq!(&p[108..],&[3,0,0,0,3,0,0,0,0,0,0,0]);
    let p=display::eld_audio(0x800,None,0,7).unwrap();assert!(p[8..116].iter().all(|&v|v==0));
    assert_eq!(&p[116..],&[7,0,0,0]);
    assert!(display::eld_audio(3,Some(&eld),3,0).is_err());
    assert!(display::eld_audio(1,Some(&eld),0,0).is_err());
    assert!(display::eld_audio(1,None,0,0).is_err());
}

#[test]
fn nvidia_immediate_flip_preserves_retirement_and_has_no_refresh_interval() {
    let surface=display::Surface::new(1280,720).unwrap();
    let fifo=display::present_window(surface,7,9,1024,0).unwrap();
    let immediate=display::present_window_mode(surface,7,9,1024,0,display::PresentMode::Immediate).unwrap();
    let method=fifo.iter().position(|&v|v==((1<<18)|0x308)).unwrap();
    assert_eq!(fifo[method+1],1);
    assert_eq!(immediate[method+1],1<<4);
    for i in 0..fifo.len() {if i!=method+1 {assert_eq!(fifo[i],immediate[i]);}}
    assert_eq!(display::presentation_progress_mode(0,display::PresentMode::Immediate),Ok(0));
    assert_eq!(display::presentation_progress_mode(0x40000200,display::PresentMode::Immediate),Ok(4));
    assert_eq!(display::presentation_progress(0x40000200), Err(display::Error::PresentationStatus {mode:display::PresentMode::Fifo,word:0x40000200}));
    assert_eq!(display::presentation_progress_mode(0x80000200,display::PresentMode::Immediate),Ok(4));
    assert!(display::presentation_progress_mode(0xc0000200,display::PresentMode::Immediate).is_err());
}

#[test]
fn firmware_compression_bool_and_tail_transfer() {
    let mut b=[0u8;904];b[..4].copy_from_slice(&2u32.to_le_bytes());
    for (i,compressed) in [0u8,1].into_iter().enumerate() {
        let at=8+i*56;let base=0x200000u64+i as u64*0x200000;
        b[at..at+8].copy_from_slice(&base.to_le_bytes());
        b[at+8..at+16].copy_from_slice(&(base+0x1fffff).to_le_bytes());
        b[at+28]=compressed;b[at+29]=1;
    }
    let mut pool=display::VramPool::from_regions(&b,0x600000).unwrap();
    pool.allocate(65536).unwrap();let tails=pool.take_remaining();
    assert_eq!(tails[0],(0x210000,0x400000,false));
    assert_eq!(tails[1],(0x400000,0x600000,true));
    assert!(pool.allocate(65536).is_err());
    assert_eq!(pool.take_remaining(),[(0,0,false);16]);
    for value in [2,255] {
        let mut bad=b;bad[8+28]=value;
        assert!(display::VramPool::from_regions(&bad,0x600000).is_err());
        bad[8+30]=1; // invalid bool must also fail in excluded regions
        assert!(display::VramPool::from_regions(&bad,0x600000).is_err());
    }
}

#[test]
fn nvidia_blocklinear_surface_matches_context_and_padded_extent() {
    use display::{Binding,Layout,Memory,BlockLinearSurface};
    let mut table=vec![0;display::INSTANCE_BYTES];
    let binding=Binding {client:1,handle:2,channel:1,address:0x12340000,bytes:8847360,
        memory:Memory::VideoRam,layout:Layout::BlockLinear};
    display::instance_table(&mut table,&[binding]).unwrap();
    assert_eq!(u32::from_le_bytes(table[0x2000..0x2004].try_into().unwrap()),0x00100005);
    let surface=BlockLinearSurface::new(1920,1080,7680,4,8847360).unwrap();
    assert_eq!(surface.bytes(),8847360);
    let methods=surface.methods(2).unwrap();
    assert_eq!(methods[1],(0x228,4));
    assert_eq!(methods[2],(0x230,120));
    assert_eq!(methods[3],(0x22c,0xcf));
    assert!(surface.methods(0).is_err());
    // Visible rows fit, but the final hardware block does not.
    assert!(BlockLinearSurface::new(1920,1080,7680,4,8294400).is_err());
    for (w,h,p,b,n) in [(0,1,64,0,4096),(1,0,64,0,4096),
        (17,1,64,0,4096),(1,1,65,0,4096),(1,1,64,6,32768),
        (1,1,64,0,4095),(1,1,8192*64,0,4194304)] {
        assert!(BlockLinearSurface::new(w,h,p,b,n).is_err());
    }
    for block in 0..=5 {
        let rows=8u64<<block;
        let bytes=4096u64.max(512u64<<block);
        assert!(BlockLinearSurface::new(1,rows as u32,64,block,bytes).is_ok());
        assert!(BlockLinearSurface::new(1,rows as u32+1,64,block,bytes).is_err()
            || bytes>512u64<<block);
    }
}

#[test]
fn nvidia_instance_append_preserves_live_entries_and_rejects_duplicates() {
    use display::{Binding,Memory,Layout};
    let mut table=vec![0;display::INSTANCE_BYTES];
    let a=Binding {client:1,handle:1,channel:1,address:0x100000,bytes:65536,memory:Memory::VideoRam,layout:Layout::Pitch};
    let first=display::instance_entry(&table,a).unwrap();first.apply(&mut table).unwrap();
    let before=table.clone();
    assert!(display::instance_entry(&table,a).is_err());assert_eq!(table,before);
    // Handles 1 and 1024 collide in the hardware hash; append must probe.
    let b=Binding {handle:1024,address:0x200000,layout:Layout::BlockLinear,..a};
    let second=display::instance_entry(&table,b).unwrap();
    assert_ne!(first.hash_offset,second.hash_offset);
    assert_eq!(second.object[0],0x100005);second.apply(&mut table).unwrap();
    for i in 0..table.len() {
        if (second.object_offset..second.object_offset+32).contains(&i)
            || (second.hash_offset..second.hash_offset+8).contains(&i) {continue;}
        assert_eq!(table[i],before[i],"existing byte {i}");
    }
    // Retired entries may be reused without moving any still-live entry.
    table[first.hash_offset..first.hash_offset+8].fill(0);
    table[first.object_offset..first.object_offset+32].fill(0);
    let third=display::instance_entry(&table,Binding {handle:2,..a}).unwrap();
    assert_eq!(third.object_offset,first.object_offset);
    assert_eq!(&table[second.object_offset..second.object_offset+4],&0x100005u32.to_le_bytes());
}
#[test]
fn nvidia_tiled_flip_preserves_notifier_and_present_mode_contract() {
    let surface=display::BlockLinearSurface::new(1280,720,5120,4,3932160).unwrap();
    let words=display::present_blocklinear_mode(surface,2,3,1024,1,display::PresentMode::Immediate).unwrap();
    assert_eq!(words[4],4);assert_eq!(words[6],80);assert_eq!(words[14],16);
    assert_eq!(words[16],3);assert_eq!(words[18],1024);assert_eq!(words[22],2);
    assert!(display::present_blocklinear_mode(surface,2,3,1025,1,display::PresentMode::Fifo).is_err());
    assert!(display::present_blocklinear_mode(surface,2,0,1024,1,display::PresentMode::Fifo).is_err());
}

#[test]
fn window_timestamp_accepts_early_boot_and_waits_for_both_limb_writes() {
    let decode=|words:[u32;4]|display::window_timestamp(|offset|Ok::<u32,()>(words[offset/4])).unwrap();
    assert_eq!(decode(display::WINDOW_NOTIFIER_PENDING),None);
    // Status is already BEGUN; neither publication ordering may expose a limb
    // left over from rearm. High zero is a valid fully published early timer.
    assert_eq!(decode([1<<30,0,17,u32::MAX]),None);
    assert_eq!(decode([1<<30,0,1,0]),None);
    assert_eq!(decode([1<<30,0,17,0]),Some(17));
    assert_eq!(decode([1<<30,0,0,0]),Some(0));
    assert_eq!(decode([1<<30,0,0,1]),Some(1<<32));
    assert_eq!(decode([1<<30,0,17,0x20000000]),None);
}

#[test]
fn window_timestamp_rejects_torn_snapshots_and_propagates_read_failure() {
    for changed in [8,12] {
        let mut reads=[0usize;4];
        let stamp=display::window_timestamp(|offset| {
            reads[offset/4]+=1;
            Ok::<u32,()>(if offset==changed && reads[offset/4]>1 {9}else if offset==8 {5}else{0})
        }).unwrap();
        assert_eq!(stamp,None);
    }
    assert_eq!(display::window_timestamp(|_|Err::<u32,_>("DMA read failed")),Err("DMA read failed"));
}


#[test]
fn flip_waits_for_a_timestamp_after_the_previous_surface() {
    for (low, expected) in [(99, None), (100, None), (101, Some(101))] {
        let words = [0x80000200, 0, low, 0];
        assert_eq!(display::next_window_timestamp(100, |i| Ok::<_, ()>(words[i / 4])), Ok(expected));
    }
}
