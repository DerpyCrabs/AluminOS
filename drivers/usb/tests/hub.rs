use aluminos_usb::{Error,hub::{self,Descriptor,Interface,PortStatus},topology::Route};
#[test]fn qemu_short_power_mask_is_an_explicit_quirk_not_general_acceptance() {
    let bytes=[10,0x29,8,0x0a,0,1,0,0,0,255];
    assert_eq!(Descriptor::parse(&bytes),Err(Error::Descriptor));
    assert_eq!(Descriptor::qemu_length(&bytes[..7]),Ok(10));
    let d=Descriptor::parse_qemu(&bytes).unwrap();assert_eq!((d.ports,d.bitmap_bytes()),(8,2));
    for n in 0..10 {assert!(Descriptor::parse_qemu(&bytes[..n]).is_err());}
    let mut bad=bytes;bad[2]=7;assert!(Descriptor::parse_qemu(&bad).is_err());
}
#[test]fn qemu_eight_port_descriptor_and_interrupt_bitmaps() {
    let d=Descriptor::parse(&[11,0x29,8,0x0a,0,1,0,0,0,255,255]).unwrap();
    assert_eq!((d.ports,d.power_good_ns,d.bitmap_bytes()),(8,2_000_000,2));
    for port in 0..=8 {let bits=1u16<<port;assert_eq!(d.changes(&bits.to_le_bytes()),Ok(bits));}
    assert_eq!(d.changes(&[0,2]),Err(Error::Descriptor));
    assert_eq!(d.changes(&[0]),Err(Error::Descriptor));
    assert_eq!(d.changes(&[0,0,1]),Err(Error::Descriptor));
}
#[test]fn descriptor_length_depends_on_port_count_and_rejects_reserved_values() {
    for ports in 1..=15 {
        let n=7+2*(usize::from(ports)+1).div_ceil(8);
        let mut bytes=vec![0;n];bytes[0]=n as u8;bytes[1]=0x29;bytes[2]=ports;
        assert!(Descriptor::parse(&bytes).is_ok());
        for len in 0..n {assert!(Descriptor::parse(&bytes[..len]).is_err());}
        bytes.push(0);assert!(Descriptor::parse(&bytes).is_err());bytes.pop();
        for flags in [3,0x18,0x100,0x8000] {
            bytes[3..5].copy_from_slice(&u16::to_le_bytes(flags));assert_eq!(Descriptor::parse(&bytes),Err(Error::Descriptor));
        }
    }
    assert_eq!(Descriptor::length(&[9,0x29,0,0,0,0,0]),Err(Error::Unsupported));
    assert_eq!(Descriptor::length(&[11,0x29,16,0,0,0,0]),Err(Error::Unsupported));
}
#[test]fn class_requests_acknowledge_only_reported_changes() {
    assert_eq!(hub::descriptor(7),[0xa0,6,0,0x29,0,0,7,0]);
    assert_eq!(hub::status(8).unwrap(),[0xa3,0,0,0,8,0,4,0]);
    assert_eq!(hub::power(2).unwrap(),[0x23,3,8,0,2,0,0,0]);
    assert_eq!(hub::reset(2).unwrap(),[0x23,3,4,0,2,0,0,0]);
    for mask in 0..32u16 {
        let status=PortStatus::parse(&[3,1,mask as u8,0]).unwrap();
        assert!(status.ready());
        let requests=status.clear_requests(3).unwrap();assert_eq!(requests.len(),mask.count_ones() as usize);
        for r in requests {assert_eq!((r[0],r[1],r[4]),(0x23,1,3));assert_ne!(mask&(1<<(r[2]-16)),0);}
    }
    for port in [0,16,255] {assert!(hub::status(port).is_err());assert!(hub::reset(port).is_err());assert!(hub::power(port).is_err());}
}
#[test]fn connection_speed_and_reset_readiness_are_independent() {
    for (flags,speed) in [(0,1),(0x200,2),(0x400,3)] {
        let raw=0x103u16|flags;let [lo,hi]=raw.to_le_bytes();
        let s=PortStatus::parse(&[lo,hi,0,0]).unwrap();assert_eq!(s.speed(),Ok(speed));assert!(s.ready());
        for bit in [2,3,4] {let [lo,hi]=(raw|(1<<bit)).to_le_bytes();assert!(!PortStatus::parse(&[lo,hi,0,0]).unwrap().ready());}
    }
    assert_eq!(PortStatus::parse(&[0,1,1,0]).unwrap().speed(),Err(Error::Disconnected));
    for raw in [[3,7,0,0],[3,0x80,0,0],[3,1,0x20,0]] {assert!(PortStatus::parse(&raw).is_err());}
}
#[test]fn hub_configuration_requires_interrupt_in_and_single_interface() {
    let mut c=[9,2,25,0,1,1,0,0xe0,0,9,4,0,0,1,9,0,0,0,7,5,0x81,3,2,0,255];
    let i=Interface::parse(&c).unwrap();assert_eq!((i.configuration,i.endpoint,i.packet,i.interval),(1,0x81,2,255));
    c[20]=1;assert_eq!(Interface::parse(&c),Err(Error::Unsupported));
    c[20]=0x81;c[21]=2;assert_eq!(Interface::parse(&c),Err(Error::Unsupported));
}
#[test]fn route_strings_keep_root_port_separate_and_bound_nesting() {
    let root=Route::root(6).unwrap();let mut route=root;
    for (port,bits) in [(2,0x2),(8,0x82),(1,0x182),(15,0xf182),(3,0x3f182)] {
        route=route.child(port).unwrap();assert_eq!(route.string(),bits);assert_eq!(route.port(),port);
        assert_eq!(route.root_port(),6);assert!(route.below(root));
    }
    assert_eq!(route.depth(),5);assert_eq!(route.child(1),Err(Error::Bounds));
    for _ in 0..5 {let parent=route.parent().unwrap();assert!(route.below(parent));assert!(!parent.below(route));route=parent;}
    assert_eq!(route,root);assert_eq!(route.string(),0);assert_eq!(route.parent(),None);
    assert!(Route::root(0).is_err());assert!(root.child(0).is_err());assert!(root.child(16).is_err());
}
#[test]fn sibling_branches_and_other_root_ports_are_not_descendants() {
    let root=Route::root(1).unwrap();
    for a in 1..=15 {for b in 1..=15 {
        let parent=root.child(a).unwrap();let node=parent.child(b).unwrap();
        assert!(node.below(parent));assert!(!node.below(node));
        assert!(!node.below(Route::root(2).unwrap()));
        for c in 1..=15 {assert_eq!(node.below(root.child(c).unwrap()),a==c);}
    }}
}

#[test]
fn superspeed_hub_has_a_fixed_length_descriptor() {
    let bytes = [12, 0x2a, 4, 0, 0, 0, 72, 4, 94, 1, 0, 0];
    let hub = Descriptor::parse(&bytes).unwrap();
    assert_eq!(hub.ports, 4);
    assert_eq!(hub.bitmap_bytes(), 1);
    assert_eq!(hub.changes(&[2, 0]), Ok(2));
    assert_eq!(hub.changes(&[2, 1]), Err(Error::Descriptor));
    assert!(Descriptor::parse(&bytes[..11]).is_err());
}

#[test]
fn superspeed_port_power_link_and_change_selectors() {
    let connected = PortStatus::parse_superspeed(&[3,2,0xe1,0]).unwrap();
    assert!(connected.ready());
    assert_eq!(connected.speed(), Ok(4));
    let selectors:Vec<_> = connected.clear_requests(1).unwrap().into_iter().map(|s|s[2]).collect();
    assert_eq!(selectors, [16,29,25,26]);
    let empty = PortStatus::parse_superspeed(&[0xa0,2,0,0]).unwrap();
    assert!(!empty.connected());
    assert!(!empty.ready());
}

#[test]
fn bluetooth_idle_isochronous_interface_allows_zero_bandwidth() {
    use aluminos_usb::configuration::Configuration;
    let mut config = [9,2,25,0,1,1,0,0x80,50, 9,4,0,0,1,0xe0,1,1,0, 7,5,0x83,1,0,0,1];
    assert_eq!(Configuration::parse(&config).unwrap().interfaces[0].endpoints[0].packet, 0);
    config[21] = 2;
    assert!(Configuration::parse(&config).is_err());
}
