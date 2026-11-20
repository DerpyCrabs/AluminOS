//! Multi-interface discovery must preserve wire identities and validate every
//! candidate before the controller can publish any endpoint ownership.
use aluminos_usb::{Error,descriptors::{hid_interface,hid_interfaces}};
fn interface(number:u8,alternate:u8,protocol:u8,endpoint:u8,report:u16)->Vec<u8>{
    let [low,high]=report.to_le_bytes();
    vec![9,4,number,alternate,1,3,u8::from(protocol!=0),protocol,0,
         9,0x21,0x11,1,0,1,0x22,low,high,7,5,endpoint,3,8,0,10]
}
fn config(parts:&[Vec<u8>],count:u8)->Vec<u8>{
    let mut bytes=vec![9,2,0,0,count,7,0,0x80,50];
    for part in parts{bytes.extend_from_slice(part);}
    let len=(bytes.len() as u16).to_le_bytes();bytes[2..4].copy_from_slice(&len);bytes
}
#[test]fn composite_keyboard_mouse_tablet_preserve_nonsequential_interface_and_endpoint_ids(){
    for order in [[(9,1,0x84,63),(2,2,0x81,52),(17,0,0x8f,74)],[(17,0,0x8f,74),(9,1,0x84,63),(2,2,0x81,52)]]{
        let parts:Vec<_>=order.iter().map(|&(n,p,e,r)|interface(n,0,p,e,r)).collect();
        let bytes=config(&parts,3);let channels=hid_interfaces(&bytes).unwrap();assert_eq!(channels.len(),3);
        for (channel,(number,protocol,endpoint,report)) in channels.iter().zip(order){
            assert_eq!((channel.configuration,channel.interface,channel.protocol,channel.endpoint,channel.report_bytes),(7,number,protocol,endpoint,report));
            assert_eq!(channel.boot,protocol!=0);
        }
        assert_eq!(hid_interface(&bytes),Err(Error::Unsupported));
        for length in 0..bytes.len(){assert!(hid_interfaces(&bytes[..length]).is_err());}
    }
}
#[test]fn inactive_alternate_is_not_an_extra_hid_channel(){
    let bytes=config(&[interface(3,0,1,0x81,63),interface(3,1,1,0x81,63),interface(8,0,2,0x82,52)],2);
    let channels=hid_interfaces(&bytes).unwrap();assert_eq!(channels.iter().map(|i|i.interface).collect::<Vec<_>>(),vec![3,8]);
}
#[test]fn malformed_second_hid_cannot_hide_behind_a_valid_first_interface(){
    let first=interface(0,0,1,0x81,63);
    for mutation in 0..6{
        let mut second=interface(1,0,2,0x82,52);
        match mutation{
            0=>second[16..18].fill(0), // zero report length
            1=>second[16..18].copy_from_slice(&1025u16.to_le_bytes()),
            2=>second[20]=0x81, // endpoint collision with first interface
            3=>second[21]=2, // bulk endpoint in a HID channel
            4=>second[11]=0, // invalid HID descriptor header content length below
            _=>second[14]=0, // no subordinate descriptors
        }
        // Mutation 4 makes the descriptor itself too short rather than merely
        // changing the advisory HID version, which is not admission authority.
        if mutation==4{second[9]=8;}
        assert!(hid_interfaces(&config(&[first.clone(),second],2)).is_err(),"mutation {mutation}");
    }
}
#[test]fn unrelated_interfaces_do_not_shift_hid_identity_or_claim_endpoints(){
    let unrelated=vec![9,4,4,0,0,0xff,0,0,0];
    let bytes=config(&[unrelated,interface(12,0,1,0x83,63)],2);
    let parsed=hid_interfaces(&bytes).unwrap();assert_eq!(parsed.len(),1);assert_eq!(parsed[0].interface,12);
    assert_eq!(hid_interface(&bytes).unwrap(),parsed[0]);
    assert_eq!(hid_interfaces(&config(&[vec![9,4,4,0,0,0xff,0,0,0]],1)),Err(Error::Unsupported));
}

#[test]
fn bidirectional_hid_claims_only_interrupt_in() {
    let keyboard = interface(0, 0, 1, 0x81, 65);
    let mut vendor = interface(2, 0, 0, 0x83, 34);
    vendor[4] = 2;
    vendor.extend_from_slice(&[7, 5, 3, 3, 32, 0, 1]);
    let channels = hid_interfaces(&config(&[keyboard, vendor], 2)).unwrap();
    assert_eq!(channels.iter().map(|i| i.endpoint).collect::<Vec<_>>(), [0x81, 0x83]);
}

#[test]
fn control_only_interface_preserves_sibling_input_endpoint() {
    let bytes = include_bytes!("fixtures/xplay-audio-config.bin");
    let interfaces = aluminos_usb::descriptors::hid_interfaces(bytes).unwrap();
    assert_eq!(interfaces.len(), 1);
    assert_eq!((interfaces[0].interface, interfaces[0].endpoint), (3, 0x81));
}
