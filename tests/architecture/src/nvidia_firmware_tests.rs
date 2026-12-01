#[path="../../../kernel/src/nvidia/nvidia_firmware.rs"]
mod firmware;
fn word(bytes:&mut [u8],offset:usize,value:u32) {bytes[offset..offset+4].copy_from_slice(&value.to_le_bytes());}
fn fixture()->Vec<u8> {
    let mut bytes=vec![0;888+1024];
    for (o,v) in [(0,0x10de),(4,1),(8,2048),(12,24),(16,888),(20,1024),
        (24,60),(28,768),(32,828),(36,832),(40,836),(44,12),(48,848),(52,852),(56,36),
        (828,528),(832,0),(836,1),(840,1),(844,3),(848,2),
        (852,0),(856,256),(860,512),(864,512),(868,1),(872,256),(876,256),(880,256),(884,0)] {
        word(&mut bytes,o,v);
    }
    bytes[60..444].fill(0x11);bytes[444..828].fill(0x22);bytes[888..].fill(0xa7);bytes
}
#[test]
fn nvidia_booter_parser_patches_selected_signature_and_preserves_code() {
    let input=fixture();let b=firmware::Booter::parse(&input).unwrap();
    assert_eq!((b.code_offset,b.code_bytes,b.data_offset,b.data_bytes,b.engine_mask,b.ucode_id),(256,256,512,512,1,3));
    for (fuse,value) in [(0,0x22),(1,0x11)] {
        let mut output=vec![0x55;4096];b.prepare(&mut output,fuse).unwrap();
        assert!(output[..528].iter().all(|v|*v==0xa7));
        assert!(output[528..912].iter().all(|v|*v==value));
        assert!(output[912..1024].iter().all(|v|*v==0xa7));
        assert!(output[1024..].iter().all(|v|*v==0));
    }
    let mut output=vec![0x55;4096];assert!(b.prepare(&mut output,3).is_err());
    assert!(output.iter().all(|v|*v==0x55));
    assert!(b.prepare(&mut [0;16],0).is_err());
    assert!(b.signature(u32::MAX).is_err());
}
#[test]
fn nvidia_booter_rejects_truncation_overlaps_bad_signatures_and_unsupported_layout() {
    let good=fixture();
    for size in [0,23,24,59,60,828,888,good.len()-1] {assert!(firmware::Booter::parse(&good[..size]).is_err());}
    for (offset,value) in [(0,0),(4,2),(8,4096),(12,28),(16,887),(20,u32::MAX),(24,61),(28,767),
        (32,824),(36,828),(40,832),(44,16),(48,844),(52,848),(56,40),(828,529),(828,256),(828,1024),
        (832,1),(840,2),(844,0),(848,3),(860,256),(864,511),(868,2),(872,0),(876,u32::MAX),(884,4)] {
        let mut input=good.clone();word(&mut input,offset,value);
        assert!(firmware::Booter::parse(&input).is_err(),"offset {offset} value {value}");
    }
}
