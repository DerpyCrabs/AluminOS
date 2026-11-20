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
    assert_eq!(descriptors::interval(5,4),Ok(3));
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

#[test]
fn receiver_decodes_wheel_before_signed_16_bit_motion() {
    let mut pointer = Pointer::parse(include_bytes!("fixtures/gwolves-pointer-report.bin")).unwrap();
    let mut sink = Sink::default();
    pointer.report(&[0, 1, 0, 1, 0, 255, 0, 0], &mut sink).unwrap();
    assert_eq!(sink.0, vec![
        Event::Scroll { axis: Axis::Y, steps: -1 },
        Event::Relative { axis: Axis::X, delta: 256 },
        Event::Relative { axis: Axis::Y, delta: -256 },
    ]);
}

#[test]
fn touchpad_mouse_report_shares_endpoint_with_shorter_system_reports() {
    let mut pointer=Pointer::parse(include_bytes!("fixtures/xplay-input-report.bin")).unwrap();
    let mut sink=Sink::default();
    pointer.report(&[7,1], &mut sink).unwrap();
    pointer.report(&[1,0,4,0xff,1,0xfe], &mut sink).unwrap();
    assert_eq!(sink.0, vec![Event::Key {key:Key::Power,state:KeyState::Pressed}, Event::Relative{axis:Axis::X,delta:4},
                           Event::Relative{axis:Axis::Y,delta:-1},
                           Event::Scroll{axis:Axis::Y,steps:-1},
                           Event::Scroll{axis:Axis::X,steps:-2}]);
}

#[test]
fn consumer_buttons_emit_edges_in_descriptor_order() {
    use aluminos_usb::hid::ConsumerButtons;
    let mut buttons = ConsumerButtons::parse(include_bytes!("fixtures/xplay-media-report.bin")).unwrap();
    let mut edges = Vec::new();
    for report in [0x11, 0x11, 0x10, 0] {
        buttons.report(&[report], |usage, down| edges.push((usage, down))).unwrap();
    }
    assert_eq!(edges, [(0xe9,true),(0xe2,true),(0xe9,false),(0xe2,false)]);
    assert!(buttons.report(&[], |_,_| unreachable!()).is_err());
}

#[test]
fn unplugging_media_keys_releases_only_held_keys() {
    use aluminos_input::MediaKey;
    use aluminos_usb::hid::ConsumerButtons;
    let mut keys = ConsumerButtons::parse(include_bytes!("fixtures/xplay-media-report.bin")).unwrap();
    let mut sink = Sink::default();
    keys.input(&[2], &mut sink).unwrap();
    keys.disconnect(&mut sink);
    keys.disconnect(&mut sink);
    assert_eq!(sink.0, [
        Event::Key { key: Key::Media(MediaKey::VolumeDown), state: KeyState::Pressed },
        Event::Key { key: Key::Media(MediaKey::VolumeDown), state: KeyState::Released },
    ]);
}

#[test]
fn composite_pointer_routes_consumer_selectors_and_releases_on_disconnect() {
    use aluminos_input::MediaKey::{Mute, VolumeUp};
    let mut device = Pointer::parse(include_bytes!("fixtures/xplay-input-report.bin")).unwrap();
    let mut sink = Sink::default();
    for packet in [[8, 0xe9, 0], [8, 0xe9, 0], [9, 0xe2, 0], [8, 0, 0]] {
        device.report(&packet, &mut sink).unwrap();
    }
    device.disconnect(&mut sink);
    assert_eq!(sink.0, [
        Event::Key {key:Key::Media(VolumeUp),state:KeyState::Pressed},
        Event::Key {key:Key::Media(Mute),state:KeyState::Pressed},
        Event::Key {key:Key::Media(VolumeUp),state:KeyState::Released},
        Event::Key {key:Key::Media(Mute),state:KeyState::Released},
    ]);
}

#[test]
fn shared_media_key_stays_down_until_its_last_report_releases_it() {
    use aluminos_input::MediaKey::VolumeUp;
    let mut pointer = Pointer::parse(include_bytes!("fixtures/xplay-input-report.bin")).unwrap();
    let mut sink = Sink::default();
    for report in [[8, 0xe9, 0], [9, 0xe9, 0], [8, 0, 0]] {
        pointer.report(&report, &mut sink).unwrap();
    }
    assert_eq!(sink.0, [Event::Key { key: Key::Media(VolumeUp), state: KeyState::Pressed }]);
    pointer.disconnect(&mut sink);
    assert_eq!(sink.0[1..], [Event::Key { key: Key::Media(VolumeUp), state: KeyState::Released }]);
}

#[test]
fn composite_system_buttons_keep_independent_edges() {
    let mut pointer = Pointer::parse(include_bytes!("fixtures/xplay-input-report.bin")).unwrap();
    let mut sink = Sink::default();
    pointer.report(&[7, 3], &mut sink).unwrap();
    assert!(pointer.report(&[7], &mut sink).is_err());
    pointer.report(&[7, 3], &mut sink).unwrap();
    pointer.report(&[7, 4], &mut sink).unwrap();
    pointer.disconnect(&mut sink);
    use KeyState::{Pressed, Released};
    let expected = [(Key::Power, Pressed), (Key::Sleep, Pressed), (Key::Power, Released),
                    (Key::Sleep, Released), (Key::Wake, Pressed), (Key::Wake, Released)];
    assert_eq!(sink.0, expected.map(|(key, state)| Event::Key {key, state}));
}

#[test]
fn touchpad_tracks_finger_motion_without_jumping_on_recontact() {
    let mut pointer=Pointer::parse(include_bytes!("fixtures/xplay-input-report.bin")).unwrap();
    assert_eq!(pointer.touchpad_resolution(),Some([19,20]));
    let mut sink=Sink::default();
    let mut packet=[0u8;30];
    packet[0]=4;
    for (tip,x,y) in [(3,200u16,300u16),(3,210,292),(0,0,0),(3,700,1200)] {
        packet[1]=tip;
        packet[2..4].copy_from_slice(&x.to_le_bytes());
        packet[4..6].copy_from_slice(&y.to_le_bytes());
        packet[28]=u8::from(tip!=0);
        pointer.report(&packet,&mut sink).unwrap();
    }
    assert_eq!(sink.0,[Event::Relative{axis:Axis::X,delta:10},Event::Relative{axis:Axis::Y,delta:-8}]);
}

#[test]
fn invalid_touchpad_sample_does_not_move_or_replace_the_last_contact() {
    let mut pointer=Pointer::parse(include_bytes!("fixtures/xplay-input-report.bin")).unwrap();
    let mut sink=Sink::default();
    let mut packet=[0u8;30];
    packet[0]=4;
    packet[1]=3;
    packet[28]=1;
    for x in [100u16,u16::MAX,103] {
        packet[2..4].copy_from_slice(&x.to_le_bytes());
        assert_eq!(pointer.report(&packet,&mut sink).is_ok(),x!=u16::MAX);
    }
    assert_eq!(sink.0,[Event::Relative{axis:Axis::X,delta:3}]);
}

#[test]
fn touchpad_tracks_a_signed_axis_across_zero() {
    let mut descriptor=include_bytes!("fixtures/xplay-input-report.bin").to_vec();
    let range=[0x05,0x01,0x15,0x00,0x26,0x00,0x0a];
    let start=descriptor.windows(range.len()).position(|bytes|bytes==range).unwrap();
    descriptor[start+3]=(-64i8) as u8; // HID Logical Minimum for the first contact's axes.
    let mut pointer=Pointer::parse(&descriptor).unwrap();
    let mut sink=Sink::default();
    let mut packet=[0u8;30];
    packet[0]=4;
    packet[1]=3;
    packet[28]=1;
    for x in [-2i16,1,-1] {
        packet[2..4].copy_from_slice(&x.to_le_bytes());
        pointer.report(&packet,&mut sink).unwrap();
    }
    assert_eq!(sink.0,[Event::Relative{axis:Axis::X,delta:3},Event::Relative{axis:Axis::X,delta:-2}]);
}

#[test]
fn touchpad_drops_unconfident_contacts_and_reanchors_on_finger_return() {
    let mut pointer=Pointer::parse(include_bytes!("fixtures/xplay-input-report.bin")).unwrap();
    let mut sink=Sink::default();
    let mut packet=[0u8;30];
    packet[0]=4;
    packet[28]=1;
    for (flags,x) in [(3,100u16),(3,103),(2,900),(3,1000),(3,1004)] {
        packet[1]=flags;
        packet[2..4].copy_from_slice(&x.to_le_bytes());
        pointer.report(&packet,&mut sink).unwrap();
    }
    assert_eq!(sink.0,[Event::Relative{axis:Axis::X,delta:3},Event::Relative{axis:Axis::X,delta:4}]);
}

#[test]
fn two_finger_scroll_accumulates_motion_across_slot_swaps_and_reanchors() {
    let mut pointer=Pointer::parse(include_bytes!("fixtures/xplay-input-report.bin")).unwrap();
    let mut sink=Sink::default();
    let mut send=|points:&[(u8,u16,u16)]| {
        let mut bytes=[0;30];
        bytes[0]=4;
        bytes[28]=points.len() as u8;
        for (index,(id,x,y)) in points.iter().enumerate() {
            let offset=1+5*index;
            bytes[offset]=3|(id<<4);
            bytes[offset+1..offset+3].copy_from_slice(&x.to_le_bytes());
            bytes[offset+3..offset+5].copy_from_slice(&y.to_le_bytes());
        }
        pointer.report(&bytes,&mut sink).unwrap();
    };
    send(&[(0,200,300)]);
    send(&[(0,200,300),(1,400,300)]);
    send(&[(1,360,345),(0,160,345)]);
    send(&[(0,105,400),(1,305,400)]);
    send(&[(1,305,400)]);
    send(&[(1,309,400)]);
    assert_eq!(sink.0,[Event::ScrollPrecise{axis:Axis::X,units:-50},Event::ScrollPrecise{axis:Axis::Y,units:54},
                       Event::ScrollPrecise{axis:Axis::X,units:-70},Event::ScrollPrecise{axis:Axis::Y,units:66},
                       Event::Relative{axis:Axis::X,delta:4}]);
}

#[test]
fn clickpad_latches_the_button_until_release_or_disconnect() {
    let mut pointer = Pointer::parse(include_bytes!("fixtures/xplay-input-report.bin")).unwrap();
    let mut sink = Sink::default();
    for (fingers, down) in [(2, true), (1, true), (0, false), (3, true)] {
        let mut packet = [0u8; 30];
        packet[0] = 4;
        packet[28] = fingers;
        packet[29] = u8::from(down);
        for index in 0..fingers {
            packet[1 + 5 * usize::from(index)] = 3 | index << 4;
        }
        pointer.report(&packet, &mut sink).unwrap();
    }
    pointer.disconnect(&mut sink);
    assert_eq!(sink.0, [
        Event::Button { button: Button::Secondary, pressed: true },
        Event::Button { button: Button::Secondary, pressed: false },
        Event::Button { button: Button::Middle, pressed: true },
        Event::Button { button: Button::Middle, pressed: false },
    ]);
}
