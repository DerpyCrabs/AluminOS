#[path="../../../kernel/src/nvidia/nvidia_video.rs"]
mod video;

#[test]
fn video_notification_is_ordered_after_the_exact_released_value() {
    for value in [1,37,u32::MAX] {
        let address=0x12_34567800;
        let words=video::completion(0xc7b0,address,value).unwrap();
        assert_eq!(&words[..8],&video::release(0xc7b0,address,value).unwrap());
        // C56F host acquire compares the same 40-bit address and value, then
        // NON_STALL_INTERRUPT follows. Neither command releases CPU ownership.
        assert_eq!(&words[8..],&[0x20040004,0x12,0x34567800,value,1,0x20010008,0]);
    }
    for address in [0,1,1<<40,u64::MAX] {assert!(video::completion(0xc7b0,address,1).is_err());}
    assert!(video::completion(0xc7b0,(1<<40)-4,1).is_ok());
    assert!(video::completion(0xc7b0,4096,0).is_err());
    assert!(video::completion(0xc7b5,4096,1).is_err());
}

#[test]
fn video_release_waits_for_decoder_channel_idle() {
    let words=video::release(0xc7b0,0x12_34567800,0x12345678).unwrap();
    assert_eq!(words,[0x20018000,0xc7b0,0x20058017,0x34567800,0x12,0x12345678,0,0x100001]);
    for address in [0,1,0x1_0000000000,u64::MAX] {assert!(video::release(0xc7b0,address,1).is_err());}
    assert!(video::release(0xc7b0,(1<<40)-4,1).is_ok());
    assert!(video::release(0xc7b5,4096,1).is_err());
    assert!(video::release((31<<16)|0xc7b0,4096,1).is_err());
}

fn put(bytes:&mut [u8],offset:usize,value:u32) {bytes[offset..offset+4].copy_from_slice(&value.to_le_bytes());}
#[test]
fn firmware_context_selection_is_engine_specific_and_bounded() {
    let mut table=[0u8;3340];put(&mut table,4,2);
    put(&mut table,12,0x1111);put(&mut table,20,1);
    put(&mut table,116,0x2345);put(&mut table,124,0x1d);
    assert_eq!(video::engine_descriptor(&table,0,0x1d).unwrap(),(Some(0x2345),None));
    table[8]=1;
    assert_eq!(video::engine_descriptor(&table,0,0x1d).unwrap().1,Some(2));
    assert!(video::engine_descriptor(&table,1,0x1d).is_err());
    put(&mut table,20,0x1d);
    assert!(video::engine_descriptor(&table,0,0x1d).is_err());
    put(&mut table,4,33);
    assert!(video::engine_descriptor(&table,0,0x1d).is_err());
    let mut falcons=[0u8;1284];put(&mut falcons,0,2);
    put(&mut falcons,4,0x1111);put(&mut falcons,12,4096);put(&mut falcons,16,1);
    put(&mut falcons,24,0x2345);put(&mut falcons,32,98304);put(&mut falcons,36,1);
    assert_eq!(video::context_bytes(&falcons,0x2345).unwrap(),98304);
    assert!(video::context_bytes(&falcons,0x9999).is_err());
    for invalid in [0,4,5,u32::MAX] {
        put(&mut falcons,36,invalid);assert!(video::context_bytes(&falcons,0x2345).is_err());
    }
    put(&mut falcons,36,1);put(&mut falcons,32,0);
    assert!(video::context_bytes(&falcons,0x2345).is_err());
    put(&mut falcons,0,65);
    assert!(video::context_bytes(&falcons,0x2345).is_err());
}
#[test]
fn falcon_promotion_binds_owned_mapped_context() {
    let packet=video::promote(0x101,0x202,0,0x50000,98304).unwrap();
    assert_eq!(u32::from_le_bytes(packet[..4].try_into().unwrap()),0x13);
    assert_eq!(u32::from_le_bytes(packet[16..20].try_into().unwrap()),0x202);
    assert_eq!(u64::from_le_bytes(packet[24..32].try_into().unwrap()),0x50000);
    assert_eq!(u64::from_le_bytes(packet[32..40].try_into().unwrap()),98304);
    assert!(packet[40..].iter().all(|b|*b==0));
    for (va,size) in [(0,4096),(1,4096),(0x50000,0),((1<<40)-4096,8192)] {
        assert!(video::promote(1,2,0,va,size).is_err());
    }
    assert!(video::promote(1,2,8,0x50000,4096).is_err());
}
