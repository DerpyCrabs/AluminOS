use aluminos_input::{Axis,Button,Event,InputSink};
use aluminos_usb::{Error,wacom::{Pen,Sample}};
#[derive(Default)]struct Sink(Vec<Event>);
impl InputSink for Sink {fn batch(&mut self,e:&[Event]){self.0.extend_from_slice(e);}}
#[test]fn qemu_ranges_contact_and_vendor_buttons() {
    let s=Sample::parse(&[2,0xb0,0x13,0xc4,0x0e,0x60,0]).unwrap();
    assert_eq!(s,Sample{x:65535,y:65535,pressure:32767,eraser:true,barrel:true});
    assert_eq!(Sample::parse(&[2,0,0,0,0,0,129]).unwrap(),Sample::default());
    let s=Sample::parse(&[2,0xd8,9,0x62,7,0,0]).unwrap();
    assert_eq!((s.x,s.y),(32767,32767));
}
#[test]fn position_and_pen_state_precede_button_edges_and_disconnect_releases() {
    let mut p=Pen::default();let mut s=Sink::default();
    p.report(&[2,0xb0,0x13,0,0,0x40,0],&mut s).unwrap();
    assert_eq!(s.0,vec![Event::Absolute{axis:Axis::X,position:65535},Event::Absolute{axis:Axis::Y,position:0},Event::Pen{pressure:32767,eraser:false},Event::Button{button:Button::Primary,pressed:true},Event::Button{button:Button::Secondary,pressed:true}]);
    s.0.clear();p.disconnect(&mut s);
    assert_eq!(s.0,vec![Event::Pen{pressure:0,eraser:false},Event::Button{button:Button::Primary,pressed:false},Event::Button{button:Button::Secondary,pressed:false}]);
}
#[test]fn malformed_packet_does_not_change_held_state_or_publish_partial_events() {
    let mut p=Pen::default();let mut s=Sink::default();
    p.report(&[2,0,0,0,0,0,0],&mut s).unwrap();s.0.clear();
    for bad in [[1,0,0,0,0,0,129],[2,0xb1,0x13,0,0,0,129],[2,0,0,0xc5,0x0e,0,129],[2,0,0,0,0,1,129],[2,0,0,0,0,0,128]] {
        assert_eq!(p.report(&bad,&mut s),Err(Error::Descriptor));assert!(s.0.is_empty());
    }
    for n in 0..7 {assert!(p.report(&[0;7][..n],&mut s).is_err());}
    assert!(p.report(&[2;8],&mut s).is_err());p.disconnect(&mut s);
    assert_eq!(s.0.last(),Some(&Event::Button{button:Button::Primary,pressed:false}));
}
#[test]fn vendor_contract_requires_known_device_revision() {
    let mut d=[0;18];d[8..14].copy_from_slice(&[0x6a,5,0,0,0x10,0x42]);
    assert!(Pen::matches(&d));d[12]=0;assert!(!Pen::matches(&d));assert!(!Pen::matches(&d[..13]));
}
