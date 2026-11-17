use aluminos_usb::{configuration::{Configuration,Transfer},Error};

fn config(count:u8,descriptors:&[&[u8]])->Vec<u8> {
    let mut b=vec![9,2,0,0,count,1,0,0x80,50];
    for d in descriptors {b.extend_from_slice(d);}
    let n=(b.len() as u16).to_le_bytes();b[2..4].copy_from_slice(&n);b
}
const STORAGE:&[u8]=&[9,4,0,0,2,8,6,0x50,0];
const OUT:&[u8]=&[7,5,2,2,0,2,0];
const IN:&[u8]=&[7,5,0x81,2,0,2,0];

#[test]
fn bulk_endpoints_keep_direction_packet_and_context_identity() {
    let bytes=config(1,&[STORAGE,OUT,IN]);let c=Configuration::parse(&bytes).unwrap();
    let i=c.interface(0,0).unwrap();assert_eq!((i.class,i.subclass,i.protocol),(8,6,0x50));
    assert_eq!(i.endpoints[0].context_index(),4);assert_eq!(i.endpoints[1].context_index(),3);
    assert!(!i.endpoints[0].incoming());assert!(i.endpoints[1].incoming());
    assert_eq!(i.endpoints[1].packet,512);assert_eq!(i.endpoints[1].transfer,Transfer::Bulk);
}
#[test]
fn cdc_association_preserves_class_descriptors_and_separate_interfaces() {
    let functional=&[5,0x24,0,0x10,1];
    let bytes=config(2,&[&[8,11,0,2,2,6,0,0],&[9,4,0,0,1,2,6,0,0],functional,
        &[7,5,0x83,3,16,0,8],&[9,4,1,0,2,10,0,0,0],OUT,IN]);
    let c=Configuration::parse(&bytes).unwrap();assert_eq!(c.associations[0].count,2);
    assert_eq!(c.interface(0,0).unwrap().extra,[functional.as_slice()]);
    assert_eq!(c.interface(1,0).unwrap().endpoints.len(),2);
}
#[test]
fn audio_zero_bandwidth_and_streaming_alternates_are_distinct() {
    let bytes=config(1,&[&[9,4,0,0,0,1,2,0,0],&[9,4,0,1,1,1,2,0,0],
        &[9,5,1,9,192,0,1,0,0],&[7,0x25,1,1,1,0,0],
        &[9,4,0,2,1,1,2,0,0],&[9,5,1,9,128,0,1,0,0]]);
    let c=Configuration::parse(&bytes).unwrap();assert!(c.interface(0,0).unwrap().endpoints.is_empty());
    assert_eq!(c.interface(0,1).unwrap().endpoints[0].transfer,Transfer::Isochronous);
    assert_eq!(c.interface(0,2).unwrap().endpoints[0].packet,128);
}
#[test]
fn superspeed_streams_and_periodic_burst_capacity_are_validated() {
    let bytes=config(1,&[STORAGE,OUT,&[6,48,15,16,0,0],IN,&[6,48,0,0,0,0]]);
    assert_eq!(Configuration::parse(&bytes).unwrap().interfaces[0].endpoints[0].companion.unwrap().attributes,16);
    for companion in [&[6,48,16,0,0,0][..],&[6,48,0,17,0,0],&[6,48,0,0,1,0]] {
        assert!(Configuration::parse(&config(1,&[STORAGE,OUT,companion,IN])).is_err());
    }
    let iface=&[9,4,0,0,1,1,2,0,0];let ep=&[7,5,1,1,0,4,1];
    assert!(Configuration::parse(&config(1,&[iface,ep,&[6,48,1,2,0,24]])).is_ok());
    assert!(Configuration::parse(&config(1,&[iface,ep,&[6,48,1,2,1,24]])).is_err());
    assert!(Configuration::parse(&config(1,&[iface,ep,&[6,48,1,3,0,24]])).is_err());
}
#[test]
fn companions_cannot_be_orphaned_duplicated_or_detached_from_endpoint() {
    for descriptors in [vec![STORAGE,&[6,48,0,0,0,0],OUT,IN],
        vec![STORAGE,OUT,&[6,48,0,0,0,0],&[6,48,0,0,0,0],IN],
        vec![STORAGE,OUT,&[3,0x24,0],&[6,48,0,0,0,0],IN]] {
        assert!(Configuration::parse(&config(1,&descriptors)).is_err());
    }
}
#[test]
fn endpoint_ownership_is_exclusive_across_independent_interfaces() {
    let one=&[9,4,0,0,1,8,6,0x50,0];let two=&[9,4,1,0,1,8,6,0x50,0];
    assert!(Configuration::parse(&config(2,&[one,IN,two,IN])).is_err());
    assert!(Configuration::parse(&config(1,&[STORAGE,IN,IN])).is_err());
    assert!(Configuration::parse(&config(2,&[one,IN,two,OUT])).is_ok());
}
#[test]
fn declared_interface_and_endpoint_counts_must_match() {
    for bytes in [config(1,&[STORAGE,IN]),config(1,&[STORAGE,IN,OUT,OUT]),
        config(2,&[STORAGE,IN,OUT]),config(1,&[&[9,4,0,1,2,8,6,0x50,0],IN,OUT]),
        config(1,&[STORAGE,IN,OUT,STORAGE,IN,OUT]),config(1,&[IN,STORAGE,IN,OUT])] {
        assert!(Configuration::parse(&bytes).is_err());
    }
}
#[test]
fn associations_cannot_claim_absent_or_overlapping_interfaces() {
    for a in [&[8,11,1,1,2,6,0,0][..],&[8,11,0,0,2,6,0,0],&[8,11,255,2,2,6,0,0]] {
        assert!(Configuration::parse(&config(1,&[a,STORAGE,IN,OUT])).is_err());
    }
    let a=&[8,11,0,1,2,6,0,0];
    assert!(Configuration::parse(&config(1,&[a,a,STORAGE,IN,OUT])).is_err());
}
#[test]
fn packet_and_address_reserved_bits_and_periodic_intervals_are_rejected() {
    let iface=&[9,4,0,0,1,3,1,2,0];
    for ep in [&[7,5,0x80,3,8,0,1][..],&[7,5,0x91,3,8,0,1],&[7,5,0x81,3,0,0,1],
        &[7,5,0x81,3,8,0x18,1],&[7,5,0x81,3,8,0x20,1],&[7,5,0x81,3,8,0,0],&[7,5,0x81,2,8,8,0]] {
        assert_eq!(Configuration::parse(&config(1,&[iface,ep])).unwrap_err(),Error::Descriptor);
    }
}
#[test]
fn truncations_and_hostile_descriptor_lengths_never_escape_bounds() {
    let good=config(1,&[STORAGE,OUT,IN]);
    for n in 0..good.len() {assert!(Configuration::parse(&good[..n]).is_err());}
    for at in [0,9,18,25] {for length in [0,1,255] {
        let mut bytes=good.clone();bytes[at]=length;assert!(Configuration::parse(&bytes).is_err());
    }}
    // Deterministic mutation sweep: accepted variants must still obey the
    // public topology invariants, and rejected variants must never panic.
    for at in 0..good.len() {for value in 0..=255u8 {
        let mut bytes=good.clone();bytes[at]=value;
        if let Ok(c)=Configuration::parse(&bytes) {
            for i in &c.interfaces {assert!(c.interface(i.number,0).is_some());
                for e in &i.endpoints {assert!((1..=1024).contains(&e.packet));assert!(e.address&15!=0);}
            }
        }
    }}
}
