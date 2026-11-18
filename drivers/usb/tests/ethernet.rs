use aluminos_usb::{configuration::Configuration,ethernet::{self,Interface,Mode,rndis},Error};
use aluminos_net::FrameRef;
#[path="support/ethernet_config.rs"]
mod ethernet_config;
use ethernet_config::config;
#[test]fn cdc_and_rndis_bind_control_data_and_real_alternate(){
    for cdc in [false,true]{let b=config(cdc);let i=Interface::parse(&Configuration::parse(&b).unwrap(),3).unwrap();
        assert_eq!((i.control,i.data,i.alternate,i.notification.address,i.input.address,i.output.address),(3,7,u8::from(cdc),0x85,0x86,6));
        assert_eq!(i.mode,if cdc{Mode::Cdc{mac_string:4,max_segment:1514}}else{Mode::Rndis});
        if cdc{assert_eq!(i.packet_filter(0x0c).unwrap(),[0x21,0x43,12,0,3,0,0,0]);}else{assert!(i.packet_filter(0).is_err());}
        assert!(i.packet_filter(0x20).is_err());
    }
}
#[test]fn malformed_network_topology_is_rejected_before_class_admission(){
    for cdc in [false,true]{
        let b=config(cdc);
        for (at,value) in [(22,0),(26,4),(27,3),(27,99)]{
            let mut bad=b.clone();bad[at]=value;assert!(Configuration::parse(&bad).and_then(|c|Interface::parse(&c,3)).is_err(),"{cdc} {at}");
        }
        for n in 0..b.len(){assert!(Configuration::parse(&b[..n]).and_then(|c|Interface::parse(&c,3)).is_err());}
        for (at,length) in if cdc{vec![(18,5),(23,5),(28,13)]}else{vec![(18,5),(23,5),(28,5),(33,4)]}{
            let mut bad=b.clone();let duplicate=bad[at..at+length].to_vec();bad.splice(at..at,duplicate);let size=bad.len() as u16;bad[2..4].copy_from_slice(&size.to_le_bytes());
            assert!(Configuration::parse(&bad).and_then(|c|Interface::parse(&c,3)).is_err());
        }
        if !cdc{let mut bad=b.clone();bad[32]=8;assert!(Configuration::parse(&bad).and_then(|c|Interface::parse(&c,3)).is_err());}
        let mut bad=b.clone();let last=bad.len();bad[last-5]=0x87; // two OUT/IN endpoints still require both directions
        // Reassign the OUT endpoint to IN, preserving globally distinct addresses.
        bad[last-12]=0x88;assert!(Configuration::parse(&bad).and_then(|c|Interface::parse(&c,3)).is_err());
        if cdc{for (at,value) in [(31,0),(36,0),(37,0)]{let mut bad=b.clone();bad[at]=value;assert!(Configuration::parse(&bad).and_then(|c|Interface::parse(&c,3)).is_err());}}
    }
}
fn mac_string(s:&[u8])->Vec<u8>{let mut b=vec![26,3];for c in s{b.extend([*c,0]);}b}
#[test]fn mac_and_notifications_validate_exact_lengths_and_reserved_fields(){
    let b=mac_string(b"525400aBcD01");assert_eq!(ethernet::mac_string(&b).unwrap().0,[0x52,0x54,0,0xab,0xcd,1]);
    for s in [b"000000000000",b"FFFFFFFFFFFF",b"535400ABCDEF",b"525400ABCDEG"]{assert!(ethernet::mac_string(&mac_string(s)).is_err());}
    for n in 0..b.len(){assert!(ethernet::mac_string(&b[..n]).is_err());}
    for n in (3..b.len()).step_by(2){let mut bad=b.clone();bad[n]=1;assert!(ethernet::mac_string(&bad).is_err());}
    let b=[0xa1,0,1,0,7,0,0,0];assert_eq!(ethernet::notification(&b).unwrap(),ethernet::Notification::Connection{interface:7,up:true});
    for n in 0..8{assert!(ethernet::notification(&b[..n]).is_err());}
    let mut bad=b;bad[2]=2;assert!(ethernet::notification(&bad).is_err());
    let mut speed=vec![0xa1,0x2a,0,0,3,0,8,0];speed.extend(12_000_000u32.to_le_bytes());speed.extend(24_000_000u32.to_le_bytes());
    assert_eq!(ethernet::notification(&speed).unwrap(),ethernet::Notification::Speed{interface:3,downstream:12_000_000,upstream:24_000_000});
    speed.push(0);assert!(ethernet::notification(&speed).is_err());
}
fn set(b:&mut[u8],at:usize,n:u32){b[at..at+4].copy_from_slice(&n.to_le_bytes());}
fn reply(kind:u32,len:usize)->Vec<u8>{let mut b=vec![0;len];set(&mut b,0,kind|0x80000000);set(&mut b,4,len as u32);set(&mut b,8,17);b}
#[test]fn rndis_commands_and_response_identities_are_not_interchangeable(){
    assert_eq!(rndis::initialize(17).unwrap(),[2,0,0,0,24,0,0,0,17,0,0,0,1,0,0,0,0,0,0,0,0x16,6,0,0]);
    assert!(rndis::initialize(0).is_err());assert_eq!(rndis::query(17,rndis::CURRENT_ADDRESS).unwrap().len(),28);
    let filter=rndis::filter(17,13).unwrap();assert_eq!(&filter[28..],&13u32.to_le_bytes());assert!(rndis::filter(17,0x10).is_err());
    let mut init=reply(2,52);for (at,n) in [(16,1),(24,1),(32,1),(36,1558)]{set(&mut init,at,n);}
    assert_eq!(rndis::initialized(&init,17).unwrap().max_transfer,1558);
    for at in [0,4,8,12,16,20,24,28,32,36,40,44,48]{let mut bad=init.clone();set(&mut bad,at,if [12,20,28,40,44,48].contains(&at){1}else{0});assert!(rndis::initialized(&bad,17).is_err(),"{at}");}
    for n in 0..init.len(){assert!(rndis::initialized(&init[..n],17).is_err());}
    assert!(rndis::initialized(&init,18).is_err());assert!(rndis::filtered(&init,17).is_err());
    assert!(rndis::filtered(&reply(5,16),17).is_ok());assert!(rndis::alive(&reply(8,16),17).is_ok());
    assert_eq!(rndis::halt(17).unwrap().len(),12);assert_eq!(rndis::keepalive(17).unwrap().len(),12);
    assert!(rndis::response_available(&[1,0,0,0,0,0,0,0]).is_ok());assert!(rndis::response_available(&[0;8]).is_err());
}
#[test]fn rndis_query_offsets_are_relative_to_byte_eight_and_bounded(){
    let mut b=reply(4,30);set(&mut b,16,6);set(&mut b,20,16);b[24..].copy_from_slice(&[0x52,0x54,0,1,2,3]);
    assert_eq!(rndis::queried(&b,17).unwrap(),&b[24..]);
    for (at,value) in [(4,29),(8,18),(12,1),(16,u32::MAX),(16,7),(20,15),(20,u32::MAX)]{let mut bad=b.clone();set(&mut bad,at,value);assert!(rndis::queried(&bad,17).is_err());}
    let mut empty=reply(4,24);assert!(rndis::queried(&empty,17).unwrap().is_empty());set(&mut empty,20,u32::MAX);assert!(rndis::queried(&empty,17).is_err());
}
#[test]fn rndis_frames_round_trip_without_unchecked_offsets_or_partial_payloads(){
    for len in [14,60,64,512,1514]{
        let frame:Vec<_>=(0..len).map(|i|i as u8).collect();let b=rndis::encode(FrameRef::new(&frame).unwrap());
        let (decoded,n)=rndis::decode(&b).unwrap();assert_eq!(decoded.bytes(),frame);assert_eq!(n,b.len());
        for size in 0..b.len(){assert!(rndis::decode(&b[..size]).is_err());}
        for (at,value) in [(0,2),(4,43),(4,u32::MAX),(8,35),(8,u32::MAX),(12,13),(12,1515),(12,u32::MAX),(16,1),(20,1),(24,1),(28,1),(32,1),(36,1),(40,1)]{
            let mut bad=b.clone();set(&mut bad,at,value);assert!(rndis::decode(&bad).is_err(),"len={len} at={at}");
        }
        let mut two=b.clone();two.extend_from_slice(&b);let (_,n)=rndis::decode(&two).unwrap();assert_eq!(rndis::decode(&two[n..]).unwrap().0.bytes(),frame);
    }
    assert_eq!(rndis::decode(&[0;44]),Err(Error::Completion));
}

#[test]fn rndis_media_indications_reject_payloads_truncation_and_unrelated_messages(){
    for (status,up) in [(0x4001000b,true),(0x4001000c,false)]{
        let mut bytes=vec![0;20];set(&mut bytes,0,7);set(&mut bytes,4,20);set(&mut bytes,8,status);assert_eq!(rndis::indication(&bytes),Ok(up));
        for n in 0..20{assert!(rndis::indication(&bytes[..n]).is_err());}
        for at in [0,4,8,12,16]{let mut bad=bytes.clone();set(&mut bad,at,1);assert!(rndis::indication(&bad).is_err());}
        bytes.push(0);assert!(rndis::indication(&bytes).is_err());
    }
}

#[test]fn empty_rndis_query_uses_zero_offset_for_qemu_bounds_check(){
    let bytes=rndis::query(17,rndis::CURRENT_ADDRESS).unwrap();
    assert_eq!(bytes,[4,0,0,0,28,0,0,0,17,0,0,0,2,1,1,1,0,0,0,0,0,0,0,0,0,0,0,0]);
    let offset=u32::from_le_bytes(bytes[20..24].try_into().unwrap()) as usize+8;
    let length=u32::from_le_bytes(bytes[16..20].try_into().unwrap()) as usize;
    assert!(offset<bytes.len() && offset+length<=bytes.len());
}

#[test]fn runtime_network_selection_requires_exact_versioned_payload(){
    use aluminos_usb::ethernet::Selection;
    for (bytes,selection) in [(b"auto\n".as_slice(),Selection::Auto),(b"cdc\n",Selection::Cdc),(b"rndis\n",Selection::Rndis)]{assert_eq!(Selection::parse(bytes),Ok(selection));}
    for bytes in [b"".as_slice(),b"rndis",b"RNDIS\n",b"rndis\ncdc\n",b"rndis\0\n",b"rndis\r\n"]{assert!(Selection::parse(bytes).is_err());}
}

#[test]
fn rtl8153b_superspeed_configuration_exposes_ecm() {
    let config = Configuration::parse(include_bytes!("fixtures/rtl8153b-ecm-super.bin")).unwrap();
    let nic = Interface::parse(&config, 0).unwrap();
    assert_eq!(nic.mode, Mode::Cdc { mac_string: 3, max_segment: 1514 });
    assert_eq!((nic.data, nic.alternate), (1, 1));
    assert_eq!((nic.notification.address, nic.input.address, nic.output.address), (0x83, 0x81, 2));
}
