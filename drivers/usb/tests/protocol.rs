use aluminos_input::{Axis,Button,Event,InputSink,Key,KeyState};
use aluminos_usb::{Error,descriptors, hid::{Keyboard,Pointer},ring::{Producer,Consumer,Trb}};
#[derive(Default)]
struct Sink(Vec<Event>);
impl InputSink for Sink {fn batch(&mut self,e:&[Event]) {self.0.extend_from_slice(e);}}
// Deterministic standard HID mouse descriptor, consumed by parser tests.
const MOUSE:&[u8]=&[0x05,1,0x09,2,0xa1,1,0x09,1,0xa1,0,0x05,9,0x19,1,0x29,3,0x15,0,0x25,1,0x95,3,0x75,1,0x81,2,0x95,1,0x75,5,0x81,1,0x05,1,0x09,0x30,0x09,0x31,0x09,0x38,0x15,0x81,0x25,0x7f,0x75,8,0x95,3,0x81,6,0xc0,0xc0];
#[test]fn tablet_absolute_bounds_wheel_and_release_order() {
    let mut p=Pointer::parse(include_bytes!("fixtures/qemu-tablet-report.bin")).unwrap();
    assert!(p.absolute());let mut s=Sink::default();
    p.report(&[1,0xff,0x7f,0,0,0xff],&mut s).unwrap();
    assert_eq!(s.0,vec![Event::Absolute{axis:Axis::X,position:65535},Event::Absolute{axis:Axis::Y,position:0},Event::Scroll{axis:Axis::Y,steps:1},Event::Button{button:Button::Primary,pressed:true}]);
    s.0.clear();p.report(&[0,0,0,0xff,0xff,0],&mut s).unwrap();
    assert_eq!(s.0,vec![Event::Absolute{axis:Axis::X,position:0},Event::Absolute{axis:Axis::Y,position:65535},Event::Button{button:Button::Primary,pressed:false}]);
    for n in 0..6 {assert_eq!(p.report(&[0;6][..n],&mut s),Err(Error::Descriptor));}
}
#[test]fn duplicate_zero_length_report_descriptor_is_not_hidden_by_a_second_one() {
    let d=[9,2,37,0,1,1,0,0x80,50,9,4,0,0,1,3,0,0,0,12,0x21,0x11,1,0,2,0x22,0,0,0x22,74,0,7,5,0x81,3,8,0,10];
    assert_eq!(descriptors::hid_interface(&d),Err(Error::Descriptor));
}
#[test]
fn keyboard_edges_rollover_and_disconnect() {
    let mut k=Keyboard::default();let mut s=Sink::default();
    k.report(&[2,0,4,4,0,0,0,0],&mut s).unwrap();
    assert_eq!(s.0,vec![Event::Key{key:Key::LeftShift,state:KeyState::Pressed},Event::Key{key:Key::Us('a'),state:KeyState::Pressed}]);
    s.0.clear();k.report(&[0,0,1,1,1,1,1,1],&mut s).unwrap();assert!(s.0.is_empty());
    k.disconnect(&mut s);
    assert_eq!(s.0,vec![Event::Key{key:Key::LeftShift,state:KeyState::Released},Event::Key{key:Key::Us('a'),state:KeyState::Released}]);
    s.0.clear();k.disconnect(&mut s);assert!(s.0.is_empty());
}
#[test]
fn mouse_signed_motion_wheel_and_unplug_release() {
    let mut p=Pointer::parse(MOUSE).unwrap();let mut s=Sink::default();
    p.report(&[1,0xff,2,1],&mut s).unwrap();
    assert_eq!(s.0,vec![Event::Relative{axis:Axis::X,delta:-1},Event::Relative{axis:Axis::Y,delta:2},Event::Scroll{axis:Axis::Y,steps:-1},Event::Button{button:Button::Primary,pressed:true}]);
    s.0.clear();p.disconnect(&mut s);assert_eq!(s.0,vec![Event::Button{button:Button::Primary,pressed:false}]);
    assert!(p.report(&[0;3],&mut s).is_err());
}
#[test]
fn drag_release_follows_motion_in_the_same_report() {
    let mut p=Pointer::parse(MOUSE).unwrap();let mut s=Sink::default();
    p.report(&[1,0,0,0],&mut s).unwrap();s.0.clear();
    p.report(&[0,1,0,0],&mut s).unwrap();
    assert_eq!(s.0,vec![Event::Relative{axis:Axis::X,delta:1},Event::Button{button:Button::Primary,pressed:false}]);
}
#[test]
fn malformed_reports_are_bounded() {
    for n in 0..MOUSE.len() {assert!(Pointer::parse(&MOUSE[..n]).is_err());}
    assert!(Pointer::parse(&[0xfe,255,0]).is_err());
}
#[test]
fn configuration_requires_complete_valid_hid_endpoint() {
    let mut d=vec![9,2,34,0,1,1,0,0x80,50,9,4,0,0,1,3,1,2,0,9,0x21,0x11,1,0,1,0x22,52,0,7,5,0x81,3,4,0,10];
    let h=descriptors::hid_interface(&d).unwrap();assert_eq!((h.endpoint,h.packet,h.report_bytes),(0x81,4,52));
    for n in 0..d.len() {assert!(descriptors::hid_interface(&d[..n]).is_err());}
    d[9]=0;assert_eq!(descriptors::hid_interface(&d),Err(Error::Descriptor));
    assert_eq!(descriptors::interval(1,10),Ok(6));assert_eq!(descriptors::interval(3,4),Ok(3));
    assert!(descriptors::interval(3,17).is_err());
}
#[test]
fn producer_wraps_with_link_toggle_and_never_overwrites_live_entries() {
    let mut p=Producer::new(0x1000,16).unwrap();
    for i in 0..14 {let s=p.submit(Trb::new(9,0,0,0)).unwrap();assert_eq!(s.offset,i*16);assert_eq!(s.trb.control&1,1);}
    assert!(matches!(p.submit(Trb::default()),Err(Error::Busy)));
    p.complete(14).unwrap();let s=p.submit(Trb::new(9,0,0,0)).unwrap();
    let (offset,link)=s.link.unwrap();assert_eq!(offset,240);assert_eq!(link.parameter,0x1000);assert_eq!(link.control&3,3);
    p.complete(1).unwrap();assert_eq!(p.submit(Trb::new(9,0,0,0)).unwrap().trb.control&1,0);
    assert!(p.complete(2).is_err());
}
#[test]
fn event_ring_cycle_changes_only_after_full_lap() {
    let mut c=Consumer::new(16).unwrap();
    for i in 0..16 {assert_eq!(c.offset(),i*16);assert!(c.ready(1));assert!(!c.ready(0));c.advance();}
    assert_eq!(c.offset(),0);assert!(c.ready(0));assert!(!c.ready(1));
}
