#[path="../../../kernel/src/nvidia/nvidia_gsp.rs"]
mod gsp;
#[path="../../../kernel/src/nvidia/nvidia_gsp_init.rs"]
mod init;
fn w(b:&mut [u8],o:usize,v:u32) {b[o..o+4].copy_from_slice(&v.to_le_bytes());}
fn q(b:&mut [u8],o:usize,v:u64) {b[o..o+8].copy_from_slice(&v.to_le_bytes());}
fn get(b:&[u8],o:usize)->u64 {u64::from_le_bytes(b[o..o+8].try_into().unwrap())}
fn loader()->Vec<u8> {
    let mut b=vec![0;108+16384];
    for (o,v) in [(0,0x10de),(4,1),(8,16640),(12,24),(16,108),(20,16384),(24,5),
        (28,8192),(32,1024),(36,9216),(40,16),(56,0),(60,2048),(64,2048),(68,4096),(72,6144),(76,2048),(80,1),(100,16384)] {w(&mut b,o,v);}
    b
}
fn container()->Vec<u8> {
    let mut b=vec![0;12288];b[..7].copy_from_slice(b"\x7fELF\x02\x01\x01");b[18]=243;b[52]=64;b[58]=64;b[60]=5;b[62]=4;q(&mut b,40,64);
    let names=b"\0.fwimage\0.fwsignature_ga10x\0.fwversion\0.shstrtab\0";b[512..512+names.len()].copy_from_slice(names);
    for (index,name,offset,size,kind) in [(1,1,4096,4096,1),(2,10,8192,4096,1),(3,29,600,10,1),(4,40,512,names.len() as u64,3)] {
        let o=64+index*64;w(&mut b,o,name);w(&mut b,o+4,kind);q(&mut b,o+24,offset);q(&mut b,o+32,size);
    }
    b[600..610].copy_from_slice(b"615.78.08\0");b
}
#[test]
fn nvidia_gsp_parses_pinned_version_and_ga10x_signature() {
    let b=container();let f=gsp::Firmware::parse(&b).unwrap();assert_eq!((f.image.len(),f.signature.len()),(4096,4096));
    let b=loader();let l=gsp::Bootloader::parse(&b).unwrap();assert_eq!((l.image.len(),l.code,l.data,l.manifest),(16384,6144,2048,0));
}
#[test]
fn nvidia_gsp_rejects_truncation_version_and_section_overflow() {
    let good=container();for n in [0,6,40,64,200,8192,12287] {assert!(gsp::Firmware::parse(&good[..n]).is_err());}
    for (o,v) in [(40,u64::MAX),(128+24,u64::MAX),(128+32,u64::MAX),(256+24,u64::MAX)] {
        let mut b=good.clone();q(&mut b,o,v);assert!(gsp::Firmware::parse(&b).is_err());
    }
    let mut b=good.clone();b[600]=b'5';b[601]=b'3';assert!(gsp::Firmware::parse(&b).is_err());
    let good=loader();for (o,v) in [(0,0),(24,4),(72,u32::MAX),(76,u32::MAX),(100,1)] {
        let mut b=good.clone();w(&mut b,o,v);assert!(gsp::Bootloader::parse(&b).is_err());
    }
}
#[test]
fn nvidia_gsp_radix_three_levels_cover_page_boundaries_and_zero_padding() {
    for size in [1,4096,512*4096,512*4096+1] {
        let image=vec![0x5a;size];let r=gsp::Radix::new(size).unwrap();let base=0x100000u64;let mut out=vec![0xff;r.total_bytes];
        r.encode(&mut out,base,&image).unwrap();assert_eq!(get(&out,0),base+4096);
        for page in 0..size.div_ceil(4096) {
            let middle=(get(&out,0)-base) as usize;
            let leaf=(get(&out,middle+page/512*8)-base) as usize;
            assert_eq!(get(&out,leaf+page%512*8),base+(r.data_offset+page*4096) as u64);
        }
        assert_eq!(&out[r.data_offset..r.data_offset+size],&image);assert!(out[r.data_offset+size..].iter().all(|v|*v==0));
        for bad in [0,1,(1u64<<40)-4096] {let mut out=vec![0x55;r.total_bytes];assert!(r.encode(&mut out,bad,&image).is_err());assert!(out.iter().all(|v|*v==0x55));}
    }
}
#[test]
fn nvidia_gsp_wpr_metadata_stays_in_prescrubbed_vram() {
    let fb=6138u64<<20;let layout=gsp::Layout::ga106(6138,fb-0x200000,24576,0x3c99000).unwrap();
    assert!(layout.non_wpr>=fb-0x10000000);assert_eq!(layout.wpr-layout.non_wpr,0x100000);
    let b=loader();let loader=gsp::Bootloader::parse(&b).unwrap();
    let metadata=layout.metadata(0x100000,0x3c99000,0x200000,&loader,0x300000).unwrap();
    assert_eq!(get(&metadata,0),0xdc3aae21371a60b3);assert_eq!(get(&metadata,16),0x100000);
    assert_eq!(get(&metadata,112),layout.wpr);assert_eq!(get(&metadata,152),fb-0x200000);
    assert_eq!(get(&metadata,248),0);assert_eq!(metadata[241],1);
    assert!(gsp::Layout::ga106(6138,255<<20,24576,0x3c99000).is_err());
    assert!(gsp::Layout::ga106(6138,u64::MAX & !0x1ffff,24576,0x3c99000).is_err());
    assert!(gsp::Layout::ga106(6138,fb-0x200000,usize::MAX,0x3c99000).is_err());
}

#[test]
fn nvidia_gsp_r615_shared_queue_maps_all_pages_without_owning_status() {
    let base=0x100000;
    let mut bytes=vec![0xcc;init::SHARED_BYTES];
    init::initialize_shared(&mut bytes,base).unwrap();
    for page in 0..129 {assert_eq!(get(&bytes,page*8),base+(page*4096) as u64);}
    assert_eq!(&bytes[init::COMMAND..init::COMMAND+20], &[
        2,0,0,0, 0,0,4,0, 0,16,0,0, 63,0,0,0, 0,16,0,0]);
    assert!(bytes[init::COMMAND+20..].iter().all(|v|*v==0));
    for address in [0,1,(1u64<<40)-4096,u64::MAX-4095] {
        let mut bytes=vec![0xcc;init::SHARED_BYTES];
        assert!(init::initialize_shared(&mut bytes,address).is_err());
        assert!(bytes.iter().all(|v|*v==0xcc));
    }
}

#[test]
fn nvidia_gsp_r615_rejects_bad_geometry_and_handles_counter_wrap() {
    let mut bytes=vec![0;init::SHARED_BYTES];init::initialize_shared(&mut bytes,0x100000).unwrap();
    let header=&bytes[init::COMMAND..init::COMMAND+32];
    init::validate_status_header(header).unwrap();
    for offset in [0,4,8,12,16] {
        let mut bad=header.to_vec();w(&mut bad,offset,u32::MAX);
        assert!(init::validate_status_header(&bad).is_err());
    }
    let mut newer_minor=header.to_vec();newer_minor[2]=1;
    init::validate_status_header(&newer_minor).unwrap();
    assert!(init::validate_status_header(&header[..31]).is_err());
    for consumer in [0,61,u32::MAX-31,u32::MAX] {
        for count in 0..=init::SLOTS {
            assert_eq!(init::occupied(consumer.wrapping_add(count),consumer),Ok(count));
        }
        assert!(init::occupied(consumer.wrapping_add(64),consumer).is_err());
        assert!(init::occupied(consumer.wrapping_sub(1),consumer).is_err());
    }
}

#[test]
fn nvidia_gsp_r615_arguments_supply_separate_ucodes_and_monitor() {
    let args=init::rm_arguments(0x100000,0x200000,0x300000,58215936).unwrap();
    assert_eq!(&args[..8], &[b'G',b'S',b'P',b' ',184,0,0,0]);
    assert_eq!(get(&args,8),2);assert_eq!(get(&args,16),0);
    assert_eq!(get(&args,24),0x100000);assert_eq!(get(&args,32),init::COMMAND as u64);
    assert_eq!(get(&args,40),init::STATUS as u64);
    assert_eq!(get(&args,136),0x200000);assert_eq!(get(&args,144),4096);
    assert_eq!(get(&args,152),0x300000);assert_eq!(get(&args,160),58215936);
    assert!(args[72..136].iter().all(|v|*v==0));
    assert!(args[168..].iter().all(|v|*v==0));
    assert!(init::rm_arguments(1,0x200000,0x300000,4096).is_err());
    assert!(init::rm_arguments(0x100000,0,0x300000,4096).is_err());
    assert!(init::rm_arguments(0x100000,0x200000,0x300001,4096).is_err());
    assert!(init::rm_arguments(0x100000,0x200000,0x300000,0).is_err());
    assert!(init::rm_arguments(0x100000,0x200000,0x300000,usize::MAX).is_err());
}

#[test]
fn nvidia_gsp_libos3_logs_and_terminated_argument_regions() {
    let mut log=vec![0xff;init::LOG_BYTES];
    init::initialize_log(&mut log,0x100000).unwrap();
    assert_eq!(get(&log,0),0);assert_eq!(get(&log,8),0x100000);
    assert!(log[16..].iter().all(|v|*v==0));
    let addresses=core::array::from_fn(|i|0x100000+(i as u64)*0x10000);
    let args=init::libos_arguments(0x200000,addresses).unwrap();
    assert_eq!(get(&args,0),0x4c4f47494e4954); // LOGINIT, big-endian name packed in LE u64
    for i in 0..init::LOG_COUNT {
        assert_eq!(get(&args,i*32+8),addresses[i]);
        assert_eq!(get(&args,i*32+16),init::LOG_BYTES as u64);
        assert_eq!(&args[i*32+24..i*32+32],&[1,1,0,0,0,0,0,0]);
    }
    assert_eq!(get(&args,256),0x524d41524753);
    assert_eq!(get(&args,264),0x200000);assert_eq!(get(&args,272),4096);
    assert!(args[288..].iter().all(|v|*v==0));
    let mut bad=addresses;bad[7]=u64::MAX & !4095;
    assert!(init::libos_arguments(0x200000,bad).is_err());
    assert!(init::initialize_log(&mut log[..4096],0x100000).is_err());
}

#[test]
fn nvidia_gsp_init_request_is_native_nvkv_with_bounded_response() {
    let p=init::init_request(0x253110de,0x151d10de,0xa1,0x100);
    let r=|o|u32::from_le_bytes(p[o..o+4].try_into().unwrap());
    assert_eq!((r(0),r(4),r(8),r(12)),(0x4d435450,288,0xc0000001,0x2610de7e));
    assert_eq!((r(16),r(24),r(28),get(&p,32),r(40)),(264,0x10001,224,1,49152));
    assert_eq!(get(&p,64),0x253110de00000001);
    assert_eq!(get(&p,112),0x71); // HOST_OS_TYPE_OTHER
    assert_eq!(get(&p,128),0x1_20001020);assert_eq!(get(&p,136),0x100);
    assert_eq!(get(&p,144),0x1_20001000);assert_eq!(get(&p,152),2);
    assert_eq!(get(&p,160),0x1_20001001);assert_eq!(get(&p,168),2);
    assert_eq!(get(&p,176),0x1_20001032);assert_eq!(get(&p,184),0x7fff_ffff_ffff);
    assert_eq!(get(&p,192),0x3_00000040);
    let mut at=200;
    for name in [&b"RMSecBusResetEnable\0"[..],&b"RMForcePcieConfigSave\0"[..]] {
        let instruction=get(&p,at);assert_eq!(instruction as u32,0x30003070);
        let count=(instruction>>32) as usize;assert_eq!(count,name.len());at+=8;
        assert_eq!(&p[at..at+count],name);
        assert!(p[at+count..at+count.next_multiple_of(8)].iter().all(|v|*v==0));
        at+=count.next_multiple_of(8);assert_eq!(get(&p,at),0x1_00003071);at+=8;
    }
    assert_eq!(at,280);assert_eq!(get(&p,at),0x1_00001110);at+=8;
    assert!(p[at..].iter().all(|v|*v==0));
}

#[test]
fn nvidia_gsp_bootloader_preserves_app_version_for_falcon_os() {
    let mut bytes = loader();
    for version in [0, 1, 0x12345678, u32::MAX] {
        w(&mut bytes, 24 + 28, version);
        assert_eq!(gsp::Bootloader::parse(&bytes).unwrap().app_version, version);
    }
}

#[test]
fn nvidia_gsp_validates_response_before_exposing_status_or_payload() {
    // Independently specified empty INVALID_STATE reply observed from R615.
    let words: [u32; 16] = [0x4d435450, 64, 0xc0000001, 0x2610de7e,
        40, 0, 0x01010001, 0, 1, 0, 0x40, 0, 0, 0, 0, 0];
    let mut bytes = Vec::new();
    for word in words { bytes.extend_from_slice(&word.to_le_bytes()); }
    let parsed = init::response(&bytes, 0x10001, 1).unwrap();
    assert_eq!(parsed.status, 0x40);
    assert!(parsed.payload.is_empty());
    for n in 0..64 { assert!(init::response(&bytes[..n], 0x10001, 1).is_err()); }
    for offset in [0, 4, 8, 12, 16, 20, 24, 28, 44, 48, 52, 56, 60] {
        let mut bad = bytes.clone();
        let value = u32::from_le_bytes(bad[offset..offset+4].try_into().unwrap());
        w(&mut bad, offset, value ^ 1);
        assert!(init::response(&bad, 0x10001, 1).is_err(), "offset {offset}");
    }
    assert_eq!(init::response(&bytes, 0x10001, 2), Err(init::Error::Sequence));
    assert!(init::response(&bytes, 0x10002, 1).is_err());
    bytes.extend_from_slice(&[1, 2, 3, 4]);
    w(&mut bytes, 4, 68); w(&mut bytes, 16, 44); w(&mut bytes, 28, 4);
    w(&mut bytes, 40, 0);
    bytes.extend_from_slice(&[0xcc; 16]); // queue padding is not payload
    let parsed = init::response(&bytes, 0x10001, 1).unwrap();
    assert_eq!(parsed.status, 0);
    assert_eq!(parsed.payload, &[1, 2, 3, 4]);
}

#[test]
fn nvidia_gsp_direct_root_port_does_not_claim_intervening_bridge() {
    let packet = init::init_request(0x253110de, 0x151d10de, 0xa1, 0x100);
    // NVGMC GPU_BEHIND_BRIDGE means root port != immediate upstream port.
    // The admitted Q35 topology attaches A2000 directly to its root port.
    assert_eq!(get(&packet, 144), (1u64 << 32) | (2 << 28) | 0x1000);
    assert_eq!(get(&packet, 152), 2); // only FLR_SUPPORTED
}

#[test]
fn nvidia_gsp_waits_for_complete_status_geometry_with_two_deadline_bounds() {
    let mut shared=vec![0;init::SHARED_BYTES];
    init::initialize_shared(&mut shared,0x100000).unwrap();
    let ready:[u8;32]=shared[init::COMMAND..init::COMMAND+32].try_into().unwrap();
    let mut reads=0;
    init::wait_status_header(|| {
        reads+=1;
        let mut header=ready;
        if reads<3 {header[4..8].fill(0);}
        Ok(header)
    },||0,100,3).unwrap();
    assert_eq!(reads,3);
    let mut reads=0;
    assert_eq!(init::wait_status_header(||{reads+=1;Ok([0;32])},||0,100,4),Err(init::Error::Timeout));
    assert_eq!(reads,4);
    let mut clock=0;
    assert_eq!(init::wait_status_header(||Ok([0;32]),||{clock+=10;clock},20,100),Err(init::Error::Timeout));
    let mut clock=100;
    assert_eq!(init::wait_status_header(||Ok([0;32]),||{clock-=1;clock},20,100),Err(init::Error::Clock));
    assert_eq!(init::wait_status_header(||Err(init::Error::Bounds),||0,20,100),Err(init::Error::Bounds));
}

#[test]
fn nvidia_gsp_hs_callback_bounds_vram_local_memory_and_signature() {
    let words: [u32;36] = [0x4d435450,144,0xc0000001,0x2610de7e,120,0,0x10003,80,
        0,0x80000000,0,0,0,0,0,0,0x75b44000,1,0x75b48100,1,0,0,0,0,
        0x100,0,0x4000,0xffffffff,0,0x2400,0x1f10,0x400,1,0,0,0];
    let bytes: Vec<u8> = words.iter().flat_map(|v| v.to_le_bytes()).collect();
    let limit=0x175d00000;
    let h=init::hs_binary(&bytes,limit).unwrap();
    assert_eq!((h.imem,h.dmem,h.code_va,h.data_bytes),(0x175b44000,0x175b48100,256,0x2400));
    for size in 0..144 { assert!(init::hs_binary(&bytes[..size],limit).is_err()); }
    for (offset,value) in [(4,145),(24,0x1010003),(36,0),(40,1),(64,1),(68,u32::MAX),
        (80,1),(96,1),(100,65536),(104,0),(108,0),(112,65536),(116,0),
        (120,0x2300),(124,1),(128,0),(128,17),(132,1)] {
        let mut bad=bytes.clone();w(&mut bad,offset,value);
        assert!(init::hs_binary(&bad,limit).is_err(),"offset {offset}");
    }
    assert!(init::hs_binary(&bytes,h.dmem+u64::from(h.data_bytes)-1).is_err());
    assert!(init::response(&bytes,0x10001,1).is_err());
}

#[test]
fn nvidia_gsp_resume_retains_only_validated_queue_position() {
    assert_eq!(init::resumed_producer(0,1,1,true),Ok(1));
    assert_eq!(init::resumed_producer(0,2,1,true),Ok(2));
    assert_eq!(init::resumed_producer(2,1,1,true),Ok(2));
    assert_eq!(init::resumed_producer(0,1,1,false),Err(init::Error::Counter));
    assert_eq!(init::resumed_producer(100,1,1,true),Err(init::Error::Counter));
    assert_eq!(init::resumed_producer(0,100,1,true),Err(init::Error::Counter));
    assert_eq!(init::resumed_producer(0,u32::MAX,u32::MAX,true),Ok(0));
}

#[test]
fn nvidia_gsp_normal_suspend_is_no_reply_and_no_pm_transition() {
    let bytes=init::suspend_request(2).unwrap();
    let words:[u32;18]=[0x4d435450,72,0xc0000001,0x2610de7e,48,0,0x10004,8,2,0,0,0,0,0,0,0,0,0];
    let expected:Vec<u8>=words.iter().flat_map(|v|v.to_le_bytes()).collect();
    assert_eq!(&bytes[..72],&expected);
    assert!(bytes[72..].iter().all(|v|*v==0));
    for sequence in [0,1<<63,u64::MAX] {assert_eq!(init::suspend_request(sequence),Err(init::Error::Sequence));}
}

#[test]
fn nvidia_rm_object_packets_bound_payload_and_match_reply_identity() {
    let p=init::rm_alloc(2,0xc1000001,0,0xc1000001,0,&[0;120]).unwrap();
    let r=|o|u32::from_le_bytes(p[o..o+4].try_into().unwrap());
    assert_eq!((r(4),r(12),r(16),r(24),r(28),r(32)),(208,0x2510de7e,184,0x03000000,0x43505256,184));
    assert_eq!((r(36),r(40),r(44),r(48)),(103,u32::MAX,u32::MAX,2));
    assert_eq!((r(56),r(60),r(64),r(68),r(72),r(76),r(80)),(0xc1000001,0,0xc1000001,0,0,120,0));
    let mut reply=p;w(&mut reply,40,0);w(&mut reply,44,0);
    assert_eq!(init::rm_response(&reply,103,2).unwrap().payload.len(),152);
    for offset in [0,4,8,12,16,20,24,28,32,36,48,52] {
        let mut bad=reply;bad[offset]^=1;
        assert!(init::rm_response(&bad,103,2).is_err(),"offset {offset}");
    }
    for size in 0..208 {assert!(init::rm_response(&reply[..size],103,2).is_err());}
    assert!(init::rm_alloc(1,1,0,1,0,&vec![0;4009]).is_err());
    let free=init::rm_free(3,0xc1000001,0,0xc1000001).unwrap();
    assert_eq!(&free[56..72],&[1,0,0,0xc1,0,0,0,0,1,0,0,0xc1,0,0,0,0]);
}

#[test]
fn nvidia_rm_reply_requires_object_identity_and_preserves_remote_errors() {
    let request=init::rm_alloc(4,1,2,3,0x40,&[0;128]).unwrap();
    let mut reply=request;w(&mut reply,40,0);w(&mut reply,44,0);
    assert_eq!(init::rm_object_response(&reply,&request).unwrap().status,0);
    for offset in [56,60,64,68,76] {
        let mut bad=reply;bad[offset]^=1;
        assert!(init::rm_object_response(&bad,&request).is_err());
    }
    w(&mut reply,72,0x22);
    assert_eq!(init::rm_object_response(&reply,&request).unwrap().status,0x22);
    w(&mut reply,40,0x33);
    assert_eq!(init::rm_object_response(&reply,&request).unwrap().status,0x33);
    let request=init::rm_free(5,1,2,3).unwrap();let mut reply=request;w(&mut reply,40,0);
    w(&mut reply,68,0x33);
    assert_eq!(init::rm_object_response(&reply,&request).unwrap().status,0x33);
}

#[test]
fn nvidia_vram_request_checks_size_alignment_and_local_ownership_flags() {
    for (bytes,alignment) in [(4096,4096),(65536,65536),(3*65536,1<<20)] {
        let p=init::vram_request(bytes,alignment).unwrap();
        assert_eq!(u32::from_le_bytes(p[8..12].try_into().unwrap()),0x100);
        assert_eq!(u32::from_le_bytes(p[24..28].try_into().unwrap()),2<<27);
        assert_eq!(u64::from_le_bytes(p[64..72].try_into().unwrap()),bytes);
        assert_eq!(u64::from_le_bytes(p[72..80].try_into().unwrap()),alignment);
        assert!(p[80..].iter().all(|b|*b==0));
    }
    for (bytes,alignment) in [(0,4096),(4095,4096),(4096,0),(4096,2048),(4096,12288),(1<<41,4096),(4096,1<<41)] {
        assert!(init::vram_request(bytes,alignment).is_err());
    }
}

#[test]
fn nvidia_render_memory_validates_indices_units_and_heap_accounting() {
    let mut p=init::render_memory_request();
    for (i,value) in [6*1024*1024,5*1024*1024,4*1024*1024,256*1024].into_iter().enumerate() {w(&mut p,8+i*8,value);}
    let parsed=init::render_memory(&p).unwrap();
    assert_eq!((parsed.physical,parsed.heap,parsed.free,parsed.mappable),(6<<30,5<<30,4<<30,256<<20));
    for len in [0,4,1027] {assert!(init::render_memory(&p[..len]).is_err());}
    for (offset,value) in [(0,3),(4,8),(8,0),(16,0),(16,7*1024*1024),(24,6*1024*1024),(32,7*1024*1024)] {
        let mut bad=p;w(&mut bad,offset,value);assert!(init::render_memory(&bad).is_err());
    }
    w(&mut p,24,0);w(&mut p,32,0);
    assert_eq!(init::render_memory(&p).unwrap().free,0);
    w(&mut p,8,u32::MAX);w(&mut p,16,u32::MAX);
    assert_eq!(init::render_memory(&p).unwrap().heap,u64::from(u32::MAX)*1024);
}

#[test]
fn nvidia_vram_requires_contiguous_local_bounded_owned_extent() {
    let mut p=[0;128];w(&mut p,24,2<<27);q(&mut p,64,65536);q(&mut p,80,0x172da0000);
    let limit=0x175d00000;
    assert_eq!(init::vram_extent(&p,limit,65536),Ok((0x172da0000,65536)));
    for size in 0..128 {assert!(init::vram_extent(&p[..size],limit,65536).is_err());}
    for attr in [0,1<<27,3<<27,(2<<27)|(1<<25)] {
        let mut bad=p;w(&mut bad,24,attr);assert!(init::vram_extent(&bad,limit,65536).is_err());
    }
    for offset in [0,1,0x172da0001,limit,u64::MAX-4095] {
        let mut bad=p;q(&mut bad,80,offset);assert!(init::vram_extent(&bad,limit,65536).is_err());
    }
    for size in [0,65535,u64::MAX] {
        let mut bad=p;q(&mut bad,64,size);assert!(init::vram_extent(&bad,limit,65536).is_err());
    }
}

#[test]
fn nvidia_rm_control_preserves_header_only_errors_and_bounds_parameters() {
    let control=init::rm_control(4,3,4,0x801813,&[0;32]).unwrap();
    assert_eq!(get(&control,64) as u32,0x801813);
    assert_eq!(get(&control,72),32);
    let mut reply=control;w(&mut reply,40,0);
    assert_eq!(init::rm_object_response(&reply,&control).unwrap().payload.len(),72);
    w(&mut reply,72,33);assert!(init::rm_object_response(&reply,&control).is_err());
    w(&mut reply,4,56);w(&mut reply,16,32);w(&mut reply,32,32);w(&mut reply,40,0x2a);
    let error=init::rm_object_response(&reply,&control).unwrap();
    assert_eq!(error.status,0x2a);assert!(error.payload.is_empty());
    w(&mut reply,40,0);assert!(init::rm_object_response(&reply,&control).is_err());
}

#[test]
fn nvidia_channel_bounds_backing_and_matches_response() {
    let request=init::rm_channel(19,1,2,3,4,0x10000,0x30000,0x40000,8192).unwrap();
    let p=&request[88..464];
    assert_eq!(get(p,8),0x220000);
    // Independent SDK descriptor layout: instance and RAMFC alias in VRAM;
    // USERD is a separate VRAM page; method-save backing is coherent RAM.
    for (o,base,size,space) in [(152,0x10000,4096,2),(200,0x10000,512,2),
        (176,0x30000,512,2),(224,0x40000,8192,1)] {
        assert_eq!((get(p,o),get(p,o+8)),(base,size));
        assert_eq!(u32::from_le_bytes(p[o+16..o+20].try_into().unwrap()),space);
    }
    let mut reply=request;w(&mut reply,40,0);
    assert!(init::rm_object_response(&reply,&request).is_ok());
    for o in [36,48,56,60,64,68,76] {
        let mut bad=reply;bad[o]^=1;
        assert!(init::rm_object_response(&bad,&request).is_err(),"offset {o}");
    }
    w(&mut reply,40,0x22);assert_eq!(init::rm_object_response(&reply,&request).unwrap().status,0x22);
    assert_eq!(u32::from_le_bytes(p[20..24].try_into().unwrap()),0x2001a0);
    assert_eq!(u32::from_le_bytes(p[252..256].try_into().unwrap()),0x16);
    for (inst,userd,methods,size) in [(0,0x30000,0x40000,4096),
        (1<<37,0x30000,0x40000,4096),(0x10000,1,0x40000,4096),
        (0x10000,1<<37,0x40000,4096),(0x10000,0x10000,0x40000,4096),
        (0x10000,0x30000,0x40000,0),(0x10000,0x30000,0x40000,2<<20),
        (0x10000,0x30000,(1<<40)-4096,8192)] {
        assert!(init::rm_channel(1,1,2,3,4,inst,userd,methods,size).is_err());
    }
    assert!(init::rm_channel(1,1,2,3,4,(1<<37)-4096,0x30000,(1<<40)-4096,4096).is_ok());
}

#[test]
fn nvidia_class_query_rejects_truncation_and_ignores_unused_entries() {
    let mut params=[0;804];w(&mut params,0,2);w(&mut params,4,0xc56f);w(&mut params,8,0xc7b5);
    assert!(init::class_supported(&params,0xc7b5).unwrap());
    assert!(!init::class_supported(&params,0xc6b5).unwrap());
    w(&mut params,12,0xc6b5);assert!(!init::class_supported(&params,0xc6b5).unwrap());
    for n in 0..804 {assert!(init::class_supported(&params[..n],0xc7b5).is_err());}
    w(&mut params,0,201);assert!(init::class_supported(&params,0xc7b5).is_err());
    w(&mut params,0,u32::MAX);assert!(init::class_supported(&params,0xc7b5).is_err());
}

#[test]
fn nvidia_gsp_notification_vector_requires_unique_engine_and_matching_subtree() {
    let mut b=[0u8;2112];w(&mut b,0,2);
    w(&mut b,4,15);w(&mut b,16,5);
    w(&mut b,20,17);w(&mut b,32,7);q(&mut b,2072,1);
    assert_eq!(init::notification_vector(&b,17),Ok(7));
    w(&mut b,32,255);q(&mut b,2072,8);
    assert_eq!(init::notification_vector(&b,17),Ok(255));
    for case in 0..7 {
        let mut bad=b;
        match case {
            0=>w(&mut bad,0,129),
            1=>w(&mut bad,4,17), // ambiguous duplicate
            2=>w(&mut bad,20,16), // missing engine
            3=>w(&mut bad,32,256),
            4=>w(&mut bad,32,u32::MAX), // firmware's absent-vector sentinel
            5=>q(&mut bad,2072,1), // wrong notification subtree
            6=>q(&mut bad,2072,24), // nonexistent subtree
            _=>unreachable!(),
        }
        assert!(init::notification_vector(&bad,17).is_err(),"case {case}");
    }
    assert!(init::notification_vector(&b[..2111],17).is_err());
}

#[test]
fn nvidia_gsp_mmu_event_checks_framing_direction_and_empty_payload() {
    let mut event=[0u8;4096];
    for (offset,value) in [(0,0x4d435450),(4,64),(8,0xc0000001),(12,0x2610de7e),
        (16,40),(24,0x40001),(32,1),(36,0x80000000)] {w(&mut event,offset,value);}
    assert_eq!(init::mmu_fault_queued(&event),Ok(true));
    for (offset,value) in [(0,0),(4,65),(8,1),(16,41),(20,1),(24,0x40002),
        (28,1),(36,0),(40,1),(44,1),(60,1)] {
        let mut bad=event;w(&mut bad,offset,value);
        assert!(init::mmu_fault_queued(&bad).is_err(),"offset {offset}");
    }
    assert!(init::mmu_fault_queued(&event[..63]).is_err());
    let ordinary=init::rm_request(76,1,&[]).unwrap();
    assert_eq!(init::mmu_fault_queued(&ordinary),Ok(false));
}

#[test]
fn display_ram_import_uses_owned_page_number_and_memory_list_class() {
    let request=init::rm_display_memory(19,0xc1000001,0xc1000080,0xc100003e,0x12345000,4096).unwrap();
    let body=&request[56..120];
    assert_eq!(&body[..16], &[1,0,0,193,128,0,0,193,62,0,0,193,129,0,0,0]);
    assert_eq!(u32::from_le_bytes(body[16..20].try_into().unwrap()),0x101000);
    assert_eq!(get(body,32),4096);assert_eq!(get(body,56),0x12345);
    assert_eq!(u32::from_le_bytes(body[40..44].try_into().unwrap()),1);
    assert_eq!(u32::from_le_bytes(body[48..52].try_into().unwrap()),1<<16);
    for (address,size) in [(0,4096),(0x12345001,4096),(0x12345000,0),(0x12345000,4097),((1<<40)-4096,8192),(0x12345000,69632)] {
        assert!(init::rm_display_memory(19,1,2,3,address,size).is_err());
    }
    let mut reply=request;w(&mut reply,40,0);w(&mut reply,4,56);w(&mut reply,16,32);w(&mut reply,32,32);
    assert_eq!(init::rm_object_response(&reply,&request).unwrap().status,0);
    for offset in [36,48] {
        let mut bad=reply;bad[offset]^=1;
        assert!(init::rm_object_response(&bad,&request).is_err());
    }
    w(&mut reply,40,0x56);
    assert_eq!(init::rm_object_response(&reply,&request).unwrap().status,0x56);
}

#[test]
fn display_vram_registration_preserves_host_ownership() {
    let request=init::rm_scanout_memory(20,1,2,3,0x1900000,0x970000).unwrap();
    let body=&request[56..120];
    assert_eq!(u32::from_le_bytes(body[12..16].try_into().unwrap()),0x82);
    assert_eq!(u32::from_le_bytes(body[16..20].try_into().unwrap()),0x10200);
    assert_eq!(get(body,32),0x970000);assert_eq!(get(body,56),0x1900);
    assert_eq!(u32::from_le_bytes(body[40..44].try_into().unwrap()),1);
    assert_eq!(u32::from_le_bytes(body[48..52].try_into().unwrap()),1<<16);
    for (base,size) in [(1,65536),(65536,0),(65536,4096),((1<<40)-65536,131072),(u64::MAX,65536)] {
        assert!(init::rm_scanout_memory(20,1,2,3,base,size).is_err());
    }
    let mut reply=request;w(&mut reply,40,0);w(&mut reply,4,56);w(&mut reply,16,32);w(&mut reply,32,32);
    assert_eq!(init::rm_object_response(&reply,&request).unwrap().status,0);
}

#[test]
fn nvidia_gsp_slot_transfer_obeys_length_and_does_not_consume_stale_tail() {
    let short=init::rm_control(7,1,2,0x20800a9a,&[2,0,0,0,2,0,0,0]).unwrap();
    for length in [56,57,104,4095,4096] {
        let mut source=short;w(&mut source,4,length);
        let mut slot=[0xa5;4096];let mut writes=0;
        init::write_packet(&source,|at,word| {slot[at..at+2].copy_from_slice(&word.to_le_bytes());writes+=1;Ok::<_,()>(())}).unwrap();
        let bytes=(length as usize).div_ceil(2)*2;
        assert_eq!(writes,bytes/2);
        assert_eq!(&slot[..bytes],&source[..bytes]);
        assert!(slot[bytes..].iter().all(|b|*b==0xa5));
        let mut reads=0;
        let received=init::read_packet(|at| {reads+=1;assert!(at<bytes);Ok::<_,()>(u16::from_le_bytes(slot[at..at+2].try_into().unwrap()))}).unwrap();
        assert_eq!(reads,bytes/2);assert_eq!(&received[..bytes],&source[..bytes]);
        assert!(received[bytes..].iter().all(|b|*b==0));
    }
    // Reusing a slot previously occupied by a full page must not expose its
    // stale payload as part of a shorter validated RPC reply.
    let mut reply=short;w(&mut reply,40,0);w(&mut reply,44,0);
    let received=init::read_packet(|at|Ok::<_,()>(u16::from_le_bytes(reply[at..at+2].try_into().unwrap()))).unwrap();
    assert!(init::rm_object_response(&received,&short).is_ok());
}

#[test]
fn nvidia_gsp_slot_transfer_rejects_bad_length_before_payload_access() {
    for length in [0,55,4097,u32::MAX] {
        let mut packet=[0;4096];w(&mut packet,4,length);
        assert_eq!(init::write_packet(&packet,|_,_|->Result<(),()>{panic!("invalid packet published")}),Err(init::TransferError::Wire(init::Error::Bounds)));
        let mut reads=0;
        assert_eq!(init::read_packet(|at| {reads+=1;assert!(at<8);Ok::<_,()>(u16::from_le_bytes(packet[at..at+2].try_into().unwrap()))}),Err(init::TransferError::Wire(init::Error::Bounds)));
        assert_eq!(reads,4);
    }
    let packet=init::rm_control(7,1,2,0x20800a9a,&[0;8]).unwrap();
    assert_eq!(init::write_packet(&packet,|_,_|Err(7)),Err(init::TransferError::Access(7)));
    assert_eq!(init::read_packet(|_|Err(9)),Err(init::TransferError::Access(9)));
}

#[test]
fn nvidia_display_vector_accepts_firmware_shared_stall_subtree() {
    let mut b=[0u8;2112];w(&mut b,0,2);
    w(&mut b,4,2);w(&mut b,12,154);w(&mut b,16,7);
    w(&mut b,20,17);w(&mut b,32,7);q(&mut b,2064,8);q(&mut b,2072,1);q(&mut b,2096,2);q(&mut b,2104,4);
    assert_eq!(init::display_interrupt_vector(&b),Ok(154));
    assert_eq!(init::notification_vector(&b,17),Ok(7));
    for case in 0..7 {
        let mut bad=b;
        match case {
            0=>w(&mut bad,0,129),1=>w(&mut bad,20,2),2=>w(&mut bad,4,3),
            3=>w(&mut bad,12,256),4=>w(&mut bad,12,u32::MAX),
            5=>q(&mut bad,2104,0),6=>q(&mut bad,2104,20),_=>unreachable!(),
        }
        assert!(init::display_interrupt_vector(&bad).is_err(),"case {case}");
    }
    assert!(init::display_interrupt_vector(&b[..2111]).is_err());
}

#[test]
fn nvidia_graphics_channel_selects_gr_without_changing_owned_backing() {
    let copy=init::rm_channel(19,1,2,3,4,0x10000,0x30000,0x40000,8192).unwrap();
    let mut graphics=init::rm_engine_channel(19,1,2,3,4,init::ChannelEngine::Graphics,
        0x10000,0x30000,0x40000,8192).unwrap();
    assert_eq!(u32::from_le_bytes(graphics[224..228].try_into().unwrap()),1);
    graphics[224..228].copy_from_slice(&11u32.to_le_bytes());
    assert_eq!(graphics,copy);
}

#[test]
fn nvidia_control_continuations_round_trip_boundaries_and_reject_bad_records() {
    for size in [0,1,4000,4001,5136,init::CONTROL_MAX_PARAMETERS] {
        let params:Vec<u8>=(0..size).map(|i|(i*37) as u8).collect();
        let count=init::control_records(size).unwrap();
        let mut output=vec![0;size];
        let mut reply=init::ControlReply::new(70,1,2,0x20801219,size).unwrap();
        for i in 0..count {
            let mut record=init::control_record(70,1,2,0x20801219,&params,i).unwrap();
            if count==1 {assert_eq!(record,init::rm_control(70,1,2,0x20801219,&params).unwrap());}
            assert_eq!(u32::from_le_bytes(record[36..40].try_into().unwrap()),if i==0 {76}else{71});
            w(&mut record,40,0);
            assert_eq!(reply.accept(&record,&mut output).unwrap(),
                if i+1==count {init::ControlProgress::Complete}else{init::ControlProgress::More});
        }
        assert_eq!(output,params);
        assert!(reply.accept(&[0;4096],&mut output).is_err());
        assert!(init::control_record(70,1,2,3,&params,count).is_err());
    }
    let params=vec![0xab;5136];
    let mut first=init::control_record(70,1,2,3,&params,0).unwrap();w(&mut first,40,0);
    let second=init::control_record(70,1,2,3,&params,1).unwrap();
    for offset in [0,4,12,16,24,28,32,36,48,52] {
        let mut output=vec![0;params.len()];
        let mut reply=init::ControlReply::new(70,1,2,3,params.len()).unwrap();
        assert_eq!(reply.accept(&first,&mut output).unwrap(),init::ControlProgress::More);
        let before=output.clone();let mut bad=second;bad[offset]^=1;
        assert!(reply.accept(&bad,&mut output).is_err(),"offset {offset}");
        assert_eq!(output,before);
        assert!(reply.accept(&second,&mut output).is_err(),"invalid exchange must stay terminal");
    }
    let mut reply=init::ControlReply::new(70,1,2,3,params.len()).unwrap();
    let mut output=vec![0;params.len()];w(&mut first,68,0x22);
    assert_eq!(reply.accept(&first,&mut output).unwrap(),init::ControlProgress::Rejected(0x22));
    assert_eq!(output,vec![0;params.len()]);
    assert!(init::control_records(init::CONTROL_MAX_PARAMETERS+1).is_err());
    assert!(init::ControlReply::new(u32::MAX,1,2,3,0).is_err());
}

#[test]
fn render_topology_uses_enabled_masks_and_rejects_malformed_replies() {
    let mut name=[0u8;68];name[4..13].copy_from_slice(b"Test GPU\0");
    let mut info=init::render_info_request();
    for (i,value) in [0x806,2,48].iter().enumerate() {w(&mut info,8+i*8,*value);}
    let mut gpc=[0u8;24];w(&mut gpc,16,0b10101);
    let gpcs=init::render_gpc_mask(&gpc).unwrap();
    let mut masks=[0;32];
    for (id,mask) in [(0,0b110111),(2,0b1111),(4,0b11011)] {
        let mut reply=[0;24];w(&mut reply,16,id);w(&mut reply,20,mask);
        masks[id as usize]=init::render_tpc_mask(id,&reply).unwrap();
        assert!(init::render_tpc_mask(id+1,&reply).is_err());
    }
    let parsed=init::render_info(&name,&info,gpcs,&masks).unwrap();
    assert_eq!((parsed.sm,parsed.tpc_count,parsed.mp_per_tpc,parsed.max_warps_per_mp,parsed.gpc_count),(86,13,2,48,3));
    w(&mut info,8,0x809);assert_eq!(init::render_info(&name,&info,gpcs,&masks).unwrap().sm,89);
    for (offset,value) in [(0,4),(4,7),(8,0x850),(8,0x10000),(16,0),(16,256),(24,256)] {
        let mut bad=info;w(&mut bad,offset,value);assert!(init::render_info(&name,&bad,gpcs,&masks).is_err());
    }
    for len in [0,4,527] {assert!(init::render_info(&name,&info[..len],gpcs,&masks).is_err());}
    for wrong in [0,gpcs|2,gpcs&!1] {assert!(init::render_info(&name,&info,wrong,&masks).is_err());}
    let mut bad=gpc;w(&mut bad,16,0);assert!(init::render_gpc_mask(&bad).is_err());
    bad=gpc;w(&mut bad,0,1);assert!(init::render_gpc_mask(&bad).is_err());
    assert!(init::render_gpc_mask(&gpc[..20]).is_err());
    assert!(init::render_tpc_mask(0,&[0;24]).is_err());
    let mut bad=name;bad[4..].fill(b'x');assert!(init::render_info(&bad,&info,gpcs,&masks).is_err());
    bad=name;bad[4]=0;assert!(init::render_info(&bad,&info,gpcs,&masks).is_err());
    bad=name;bad[5]=255;assert!(init::render_info(&bad,&info,gpcs,&masks).is_err());
}

#[test]
fn render_identity_selects_advertised_engine_classes_and_preserves_pci_location() {
    let mut classes=[0u8;804];
    let supported=[0x40,0x90f1,0xc597,0xc797,0xc7c0,0xc56f,0xc6b5,0x902d,0xa140,0xc640,0xff97,0xffc0,0xff6f,0xffb5,0xff2d,0x100c797];
    w(&mut classes,0,supported.len() as u32);
    for (i,value) in supported.into_iter().enumerate() {w(&mut classes,4+i*4,value);}
    let id=init::render_identity(0x176000a1,0x253110de,0xa1,[0x1234,7,3,2],&classes).unwrap();
    assert_eq!((id.chipset,id.device_id,id.revision,id.domain,id.bus,id.device,id.function),(0x176,0x2531,0xa1,0x1234,7,3,2));
    assert_eq!(id.classes,[0xc6b5,0x902d,0xc797,0xa140,0xc7c0,0xc56f]);
    let mut reverse=classes;
    for (i,value) in supported.into_iter().rev().enumerate() {w(&mut reverse,4+i*4,value);}
    assert_eq!(init::render_identity(0x176000a1,0x253110de,0xa1,[0x1234,7,3,2],&reverse).unwrap(),id);
    for (boot,pci,rev,address) in [(0,0x253110de,1,[0,1,0,0]),(0x1ff00000,0x253110de,1,[0,1,0,0]),
        (0x176000a1,0x25311234,1,[0,1,0,0]),(0x176000a1,0x253110de,256,[0,1,0,0]),
        (0x176000a1,0x253110de,1,[0,256,0,0]),(0x176000a1,0x253110de,1,[0,1,32,0]),
        (0x176000a1,0x253110de,1,[0,1,0,8])] {
        assert!(init::render_identity(boot,pci,rev,address,&classes).is_err());
    }
    w(&mut classes,0,201);assert!(init::render_identity(0x176000a1,0x253110de,1,[0,1,0,0],&classes).is_err());
    w(&mut classes,0,1);assert!(init::render_identity(0x176000a1,0x253110de,1,[0,1,0,0],&classes).is_err());
    assert!(init::render_identity(0x176000a1,0x253110de,1,[0,1,0,0],&classes[..800]).is_err());
}

#[test]
fn gr_copy_partner_uses_authenticated_channel_and_sparse_engine_ordinals() {
    let request=init::gr_copy_partner_request(0xc56f);
    assert_eq!(&request[..12], &[1,0,0,0,0x6f,0xc5,0,0,0,0,0,0]);
    assert_eq!(init::gr_copy_partner(0xc56f,&request).unwrap(),None);
    let mut reply=request;w(&mut reply,12,5);
    for (i,engine) in [0x35,1,19,0x33,10].into_iter().enumerate() {w(&mut reply,16+i*4,engine);}
    assert_eq!(init::gr_copy_partner(0xc56f,&reply).unwrap(),Some(10));
    w(&mut reply,32,0x34);assert_eq!(init::gr_copy_partner(0xc56f,&reply).unwrap(),Some(0x34));
    for (offset,value) in [(0,11),(4,0xc36f),(8,1),(12,33)] {
        let mut bad=reply;w(&mut bad,offset,value);assert!(init::gr_copy_partner(0xc56f,&bad).is_err());
    }
    assert!(init::gr_copy_partner(0xc56f,&reply[..140]).is_err());
}

#[test]
fn nvidia_video_channel_owns_a_distinct_ring_in_shared_vm() {
    let packet=init::rm_engine_channel_at(19,1,2,3,4,init::ChannelEngine::VideoDecode(0),
        0x10000,0x11000,0x40000,8192,0x12345000).unwrap();
    let p=&packet[88..464];
    assert_eq!(get(p,8),0x12345000);
    assert_eq!(u32::from_le_bytes(p[136..140].try_into().unwrap()),0x13);
    assert_eq!(init::video_allocation(0).unwrap(),[12,0,0,0,0,0,0,0,0,0,0,0]);
    assert!(init::video_allocation(8).is_err());
    for (engine,fifo) in [(init::ChannelEngine::VideoDecode(8),0x12345000),
        (init::ChannelEngine::VideoDecode(0),0), (init::ChannelEngine::VideoDecode(0),0x12345001)] {
        assert!(init::rm_engine_channel_at(19,1,2,3,4,engine,0x10000,0x11000,0x40000,8192,fifo).is_err());
    }
}

#[test]
fn nvidia_memsys_policy_decodes_pinned_abi_without_inventing_compression_support() {
    assert_eq!(init::MEMSYS_STATIC_CONFIG_COMMAND,0x20800a1c);
    assert_eq!(init::MEMSYS_STATIC_CONFIG_BYTES,40);
    assert_eq!(core::mem::size_of::<init::RenderCompression>(),40);
    assert_eq!(core::mem::offset_of!(init::RenderCompression,l2_cache_bytes),32);
    let mut p=[0u8;40];p[2]=1;p[3]=1;p[4]=1;p[5]=1;p[6]=1;p[16]=1;
    p[8..16].copy_from_slice(&3145728u64.to_le_bytes());
    w(&mut p,20,65536);w(&mut p,24,16);w(&mut p,28,7);w(&mut p,32,3);w(&mut p,36,2);
    for (index,mode) in [(0,1),(1,2),(2,4)] {
        let mut q=p;q[..3].fill(0);q[index]=1;
        let c=init::render_compression(&q).unwrap();
        assert_eq!((c.mode,c.flags,c.page_size,c.page_shift),(mode,31,65536,16));
        assert_eq!((c.ltc_count,c.lts_per_ltc,c.ram_type,c.reserved,c.l2_cache_bytes),(3,2,7,0,3145728));
    }
    assert_eq!(init::render_compression(&[0;40]).unwrap(),init::RenderCompression::default());
    for size in [0,1,39] {assert!(init::render_compression(&p[..size]).is_err());}
    assert!(init::render_compression(&[0;41]).is_err());
    for index in [0,1,2,3,4,5,6,16] {
        let mut bad=p;bad[index]=2;assert!(init::render_compression(&bad).is_err());
    }
    let mut combined=p;combined[0]=1;assert_eq!(init::render_compression(&combined).unwrap().mode,5);
    for (offset,value) in [(20,0),(20,65535),(24,0),(24,31),(24,17),(32,0),(36,0),(32,257),(36,257)] {
        let mut bad=p;w(&mut bad,offset,value);assert!(init::render_compression(&bad).is_err());
    }
    // ABI padding is not configuration; firmware need not initialize it.
    let mut padded=p;for offset in [7,17,18,19] {padded[offset]=0xaa;}
    assert_eq!(init::render_compression(&padded),init::render_compression(&p));
}

#[test]
fn compressed_vram_registration_carries_kind_without_changing_owned_extent() {
    let plain=init::rm_scanout_memory(20,1,2,3,0x1900000,0x30000).unwrap();
    for kind in [8,10,11,12,13,14] {
        let mut request=init::rm_vram_memory(20,1,2,3,0x1900000,0x30000,kind).unwrap();
        assert_eq!(u32::from_le_bytes(request[80..84].try_into().unwrap()),u32::from(kind));
        request[80..84].fill(0);
        assert_eq!(request,plain);
    }
    for kind in [1,6,7,9,15,255] {assert!(init::rm_vram_memory(20,1,2,3,0x1900000,0x30000,kind).is_err());}
}

#[test]
fn compressed_layout_admits_nil_2d_and_3d_but_rejects_reserved_fields() {
    for kind in [8,10,11,12,13,14] {
        for mode in [0,0x10,0x50,0x100,0x510,0x550] {assert!(init::compressed_layout(kind,mode));}
        for mode in [1,0x60,0x80,0x600,0x800,0x1000,0xffff] {assert!(!init::compressed_layout(kind,mode));}
    }
    for kind in [0,6,7,9,15,255] {assert!(!init::compressed_layout(kind,0));}
}

#[test]
fn nvidia_bar1_root_decodes_nvkv_sequences_and_skips_arrays() {
    let mut data=vec![0;56];
    q(&mut data,0,(37u64<<32)|0x0050); // unrelated immediate
    q(&mut data,8,(3u64<<32)|(3<<28)|0x2000); // byte array plus padding
    data[16..19].copy_from_slice(b"GPU");
    q(&mut data,24,(2u64<<32)|(2<<28)|0x101f); // BAR1 at second sequential key
    q(&mut data,32,0xdeadbeef);q(&mut data,40,0x3000);
    q(&mut data,48,(99u64<<32)|0x0010);
    assert_eq!(init::bar1_root(&data,0x10000),Ok(Some(0x3000)));
    assert_eq!(init::bar1_root(&data[..24],0x10000),Ok(None));
    for n in 25..48 {assert!(init::bar1_root(&data[..n],0x10000).is_err());}
}
#[test]
fn nvidia_bar1_root_rejects_ambiguous_or_out_of_bounds_config() {
    let mut data=vec![0;16];q(&mut data,0,(1u64<<32)|(2<<28)|0x1020);q(&mut data,8,0x3000);
    let mut duplicate=data.clone();duplicate.extend_from_slice(&data);
    assert!(init::bar1_root(&duplicate,0x10000).is_err());
    for root in [0,1,0x3001,0x10000,u64::MAX&!4095] {
        q(&mut data,8,root);assert!(init::bar1_root(&data,0x10000).is_err());
    }
    q(&mut data,8,0x3000);
    for header in [(1u64<<32)|(2<<28)|(1<<16)|0x1020,(1u64<<32)|(5<<28)|0x1020,
        (1u64<<32)|(7<<28)|0x0050,(2u64<<32)|(2<<28)|0xffff,(2<<28)|0x0050] {
        q(&mut data,0,header);assert!(init::bar1_root(&data,0x10000).is_err());
    }
}

#[test]
fn only_owned_kernel_copy_channel_allows_physical_initialization() {
    let ordinary=init::rm_channel(19,1,2,3,4,0x10000,0x30000,0x40000,8192).unwrap();
    let physical=init::rm_owned_copy_channel(19,1,2,3,4,0x10000,0x30000,0x40000,8192).unwrap();
    for offset in 0..ordinary.len() {
        if offset==108 {assert_eq!(ordinary[offset]^physical[offset],128);}
        else {assert_eq!(ordinary[offset],physical[offset],"wire offset {offset}");}
    }
    for engine in [init::ChannelEngine::Graphics,init::ChannelEngine::VideoDecode(0),init::ChannelEngine::Copy2] {
        let packet=init::rm_engine_channel(19,1,2,3,4,engine,0x10000,0x30000,0x40000,8192).unwrap();
        assert_ne!(u32::from_le_bytes(packet[108..112].try_into().unwrap())&128,0);
    }
    assert_eq!(u32::from_le_bytes(physical[340..344].try_into().unwrap()),0x16);
    assert!(init::rm_owned_copy_channel(19,1,2,3,4,0x10001,0x30000,0x40000,8192).is_err());
}
