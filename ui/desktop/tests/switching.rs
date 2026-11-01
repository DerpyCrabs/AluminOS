use aluminos_desktop::{Desktop, WindowId, shell::{Registry, AppWindowId, WindowRole}, switching::{WindowSwitch, SHIFT}};
use aluminos_input::{Event, Key, KeyState, Axis, Button};
use aluminos_scene::{Color, Rect, Frame};

fn fixture(count:usize)->(Desktop,Registry,Vec<AppWindowId>) {
    let mut d=Desktop::new(640,480).unwrap();let mut r=Registry::new(1);let mut apps=Vec::new();
    for index in 0..count {apps.push(r.create(&mut d,WindowRole::Browser,Rect{x:40,y:60,width:400,height:300},Color::rgba(20+index as u8,30,40,255)).unwrap());}
    (d,r,apps)
}
fn key(s:&mut WindowSwitch,r:&mut Registry,d:&mut Desktop,key:Key,state:KeyState)->aluminos_desktop::switching::Outcome {
    s.event(r,d,Event::Key{key,state})
}
fn press(s:&mut WindowSwitch,r:&mut Registry,d:&mut Desktop,k:Key)->aluminos_desktop::switching::Outcome {key(s,r,d,k,KeyState::Pressed)}
fn release(s:&mut WindowSwitch,r:&mut Registry,d:&mut Desktop,k:Key)->aluminos_desktop::switching::Outcome {key(s,r,d,k,KeyState::Released)}

#[test]
fn held_cycle_uses_one_mru_snapshot_despite_actual_native_raises() {
    let (mut d,mut r,a)=fixture(3);let ids:Vec<WindowId>=a.iter().map(|&a|r.window(a).unwrap()).collect();let mut s=WindowSwitch::new();
    assert!(!press(&mut s,&mut r,&mut d,Key::LeftAlt).consumed);
    let first=press(&mut s,&mut r,&mut d,Key::Tab);assert!(first.capture_started&&first.consumed);assert_eq!(first.focus,Some(ids[1]));
    let second=key(&mut s,&mut r,&mut d,Key::Tab,KeyState::Repeat);assert!(!second.capture_started);assert_eq!(second.focus,Some(ids[0]));
    assert_eq!(key(&mut s,&mut r,&mut d,Key::Tab,KeyState::Repeat).focus,Some(ids[2]));
    assert!(release(&mut s,&mut r,&mut d,Key::Tab).consumed);
    assert!(release(&mut s,&mut r,&mut d,Key::LeftAlt).consumed);assert!(!s.capturing());
    assert_eq!(d.ordered_window_ids().collect::<Vec<_>>(),vec![ids[0],ids[1],ids[2]]);
    assert_eq!(r.window(a[0]),Some(ids[0]),"focus does not recreate native windows");
    let mut frame=Frame::new(640,480,2560).unwrap();d.render_pending(&mut frame).unwrap();
    let pixel=(120*640+120)*4;assert_eq!(&frame.bytes()[pixel..pixel+4],&[22,30,40,255]);
}

#[test]
fn shift_reverses_mid_gesture_and_last_alt_restores_only_still_held_shift() {
    let (mut d,mut r,a)=fixture(3);let mut s=WindowSwitch::new();
    press(&mut s,&mut r,&mut d,Key::LeftAlt);press(&mut s,&mut r,&mut d,Key::RightAlt);
    assert_eq!(press(&mut s,&mut r,&mut d,Key::Tab).focus,r.window(a[1]));
    assert!(press(&mut s,&mut r,&mut d,Key::LeftShift).consumed);
    assert_eq!(key(&mut s,&mut r,&mut d,Key::Tab,KeyState::Repeat).focus,r.window(a[2]));
    assert_eq!(release(&mut s,&mut r,&mut d,Key::LeftAlt).restore_modifiers,0);assert!(s.capturing());
    assert_eq!(release(&mut s,&mut r,&mut d,Key::RightAlt).restore_modifiers,SHIFT&1);assert!(!s.capturing());
    assert!(!release(&mut s,&mut r,&mut d,Key::LeftShift).consumed);
    assert!(release(&mut s,&mut r,&mut d,Key::Tab).consumed,"late owned Tab release is never sent to the new view");
    press(&mut s,&mut r,&mut d,Key::LeftShift);press(&mut s,&mut r,&mut d,Key::LeftAlt);
    // Previews have not changed committed native MRU.
    assert_eq!(press(&mut s,&mut r,&mut d,Key::Tab).focus,r.window(a[0]));
}

#[test]
fn zero_one_and_closing_windows_do_not_invent_another_target() {
    for count in 0..=1 {
        let (mut d,mut r,_)=fixture(count);let before=d.focused();let mut s=WindowSwitch::new();
        press(&mut s,&mut r,&mut d,Key::LeftAlt);let outcome=press(&mut s,&mut r,&mut d,Key::Tab);
        assert!(outcome.consumed);assert_eq!(d.focused(),before);
        release(&mut s,&mut r,&mut d,Key::LeftAlt);
    }
    let (mut d,mut r,a)=fixture(3);r.begin_close(a[1]).unwrap();
    r.create(&mut d,WindowRole::Shell,Rect{x:0,y:40,width:640,height:440},Color::rgba(0,0,0,0)).unwrap();
    let mut s=WindowSwitch::new();press(&mut s,&mut r,&mut d,Key::LeftAlt);
    assert_eq!(press(&mut s,&mut r,&mut d,Key::Tab).focus,r.window(a[2]),"shell and closing entries are excluded");
}

#[test]
fn retired_reopened_and_new_windows_cannot_enter_an_existing_snapshot() {
    let (mut d,mut r,a)=fixture(3);let mut s=WindowSwitch::new();press(&mut s,&mut r,&mut d,Key::LeftAlt);
    press(&mut s,&mut r,&mut d,Key::Tab);
    let old=r.window(a[0]);let token=r.begin_close(a[0]).unwrap();r.finish_close(&mut d,token,true).unwrap();r.reopen(&mut d,a[0]).unwrap();assert_ne!(old,r.window(a[0]));
    r.begin_close(a[2]).unwrap();
    let new=r.create(&mut d,WindowRole::Application,Rect{x:20,y:50,width:300,height:200},Color::rgba(1,2,3,255)).unwrap();
    assert_eq!(key(&mut s,&mut r,&mut d,Key::Tab,KeyState::Repeat).focus,r.window(new));
    assert_eq!(d.focused(),r.window(new),"new asynchronous activation cancels the old snapshot");
    release(&mut s,&mut r,&mut d,Key::LeftAlt);release(&mut s,&mut r,&mut d,Key::Tab);
    press(&mut s,&mut r,&mut d,Key::LeftAlt);
    assert_eq!(press(&mut s,&mut r,&mut d,Key::Tab).focus,r.window(a[0]),"fresh gesture discovers reopened ID in current native order");
}

#[test]
fn escape_restores_live_origin_and_owns_its_release() {
    let (mut d,mut r,a)=fixture(3);let original=r.window(a[2]);let mut s=WindowSwitch::new();
    press(&mut s,&mut r,&mut d,Key::LeftAlt);press(&mut s,&mut r,&mut d,Key::Tab);
    let cancel=press(&mut s,&mut r,&mut d,Key::Escape);assert!(cancel.consumed);assert_eq!(cancel.focus,original);
    assert!(!s.active());assert!(s.capturing());
    assert!(release(&mut s,&mut r,&mut d,Key::LeftAlt).consumed);
    assert!(release(&mut s,&mut r,&mut d,Key::Escape).consumed);
    assert!(release(&mut s,&mut r,&mut d,Key::Tab).consumed);
    assert!(!press(&mut s,&mut r,&mut d,Key::Tab).consumed);
}

#[test]
fn cancel_does_not_restore_a_closing_origin() {
    let (mut d,mut r,a)=fixture(2);let mut s=WindowSwitch::new();press(&mut s,&mut r,&mut d,Key::LeftAlt);press(&mut s,&mut r,&mut d,Key::Tab);
    r.begin_close(a[1]).unwrap();assert_eq!(press(&mut s,&mut r,&mut d,Key::Escape).focus,r.window(a[0]));assert_eq!(d.focused(),r.window(a[0]));
}

#[test]
fn pointer_cancel_and_reset_never_forward_captured_modifier_releases() {
    for event in [Event::Absolute{axis:Axis::X,position:100},Event::Button{button:Button::Primary,pressed:true},Event::Scroll{axis:Axis::Y,steps:1}] {
        let (mut d,mut r,_)=fixture(2);let mut s=WindowSwitch::new();press(&mut s,&mut r,&mut d,Key::LeftAlt);press(&mut s,&mut r,&mut d,Key::Tab);
        assert!(!s.event(&mut r,&mut d,event).consumed);assert!(!s.active());assert!(s.capturing());
        assert!(release(&mut s,&mut r,&mut d,Key::LeftAlt).consumed);
        assert!(release(&mut s,&mut r,&mut d,Key::Tab).consumed);
    }
    let (mut d,mut r,_)=fixture(2);let mut s=WindowSwitch::new();press(&mut s,&mut r,&mut d,Key::LeftAlt);press(&mut s,&mut r,&mut d,Key::Tab);
    s.reset();assert!(!s.capturing());assert!(!s.active());
    assert!(key(&mut s,&mut r,&mut d,Key::LeftAlt,KeyState::Repeat).consumed);
    assert!(release(&mut s,&mut r,&mut d,Key::LeftAlt).consumed);
    assert!(release(&mut s,&mut r,&mut d,Key::Tab).consumed);
    assert!(!press(&mut s,&mut r,&mut d,Key::LeftAlt).consumed);
}

#[test]
fn unrelated_shortcuts_and_previously_forwarded_tab_keep_complete_key_pairs() {
    let (mut d,mut r,_)=fixture(2);let mut s=WindowSwitch::new();
    assert!(!press(&mut s,&mut r,&mut d,Key::Tab).consumed);press(&mut s,&mut r,&mut d,Key::LeftAlt);
    assert!(!key(&mut s,&mut r,&mut d,Key::Tab,KeyState::Repeat).consumed);
    assert!(!release(&mut s,&mut r,&mut d,Key::Tab).consumed);
    press(&mut s,&mut r,&mut d,Key::LeftControl);
    assert!(!press(&mut s,&mut r,&mut d,Key::Tab).consumed);assert!(!release(&mut s,&mut r,&mut d,Key::Tab).consumed);
    release(&mut s,&mut r,&mut d,Key::LeftControl);
    press(&mut s,&mut r,&mut d,Key::Tab);
    let cancel=press(&mut s,&mut r,&mut d,Key::LeftMeta);assert!(!cancel.consumed);assert_eq!(cancel.restore_modifiers,16);assert!(!s.capturing());
    assert!(release(&mut s,&mut r,&mut d,Key::Tab).consumed);
    assert!(!release(&mut s,&mut r,&mut d,Key::LeftAlt).consumed);
}

#[test]
fn two_gestures_use_committed_focus_not_intermediate_previews() {
    let (mut d,mut r,a)=fixture(3);let mut s=WindowSwitch::new();
    press(&mut s,&mut r,&mut d,Key::LeftAlt);
    assert_eq!(press(&mut s,&mut r,&mut d,Key::Tab).focus,r.window(a[1]));
    assert_eq!(key(&mut s,&mut r,&mut d,Key::Tab,KeyState::Repeat).focus,r.window(a[0]));
    release(&mut s,&mut r,&mut d,Key::Tab);release(&mut s,&mut r,&mut d,Key::LeftAlt);
    press(&mut s,&mut r,&mut d,Key::LeftAlt);
    assert_eq!(press(&mut s,&mut r,&mut d,Key::Tab).focus,r.window(a[2]),"return to last committed focus, never the intermediate preview");
}

#[test]
fn escape_restores_order_and_async_focus_is_authoritative() {
    let (mut d,mut r,a)=fixture(4);let mut s=WindowSwitch::new();
    press(&mut s,&mut r,&mut d,Key::LeftAlt);press(&mut s,&mut r,&mut d,Key::Tab);
    key(&mut s,&mut r,&mut d,Key::Tab,KeyState::Repeat);
    press(&mut s,&mut r,&mut d,Key::Escape);
    release(&mut s,&mut r,&mut d,Key::Escape);release(&mut s,&mut r,&mut d,Key::Tab);release(&mut s,&mut r,&mut d,Key::LeftAlt);
    press(&mut s,&mut r,&mut d,Key::LeftAlt);
    assert_eq!(press(&mut s,&mut r,&mut d,Key::Tab).focus,r.window(a[2]));
    r.focus(&mut d,a[0]).unwrap();
    assert_eq!(key(&mut s,&mut r,&mut d,Key::Tab,KeyState::Repeat).focus,r.window(a[0]));
    assert!(!s.active());
    release(&mut s,&mut r,&mut d,Key::Tab);release(&mut s,&mut r,&mut d,Key::LeftAlt);
    press(&mut s,&mut r,&mut d,Key::LeftAlt);
    assert_eq!(press(&mut s,&mut r,&mut d,Key::Tab).focus,r.window(a[3]));
}

#[test]
fn pointer_commits_one_preview_and_new_gesture_ignores_preview_history() {
    let (mut d,mut r,a)=fixture(3);let mut s=WindowSwitch::new();
    press(&mut s,&mut r,&mut d,Key::LeftAlt);press(&mut s,&mut r,&mut d,Key::Tab);
    key(&mut s,&mut r,&mut d,Key::Tab,KeyState::Repeat);
    s.event(&mut r,&mut d,Event::Scroll{axis:Axis::Y,steps:1});
    assert_eq!(d.focused(),r.window(a[0]));
    assert!(key(&mut s,&mut r,&mut d,Key::Tab,KeyState::Repeat).consumed);
    assert_eq!(d.focused(),r.window(a[0]));
    release(&mut s,&mut r,&mut d,Key::Tab);release(&mut s,&mut r,&mut d,Key::LeftAlt);
    press(&mut s,&mut r,&mut d,Key::LeftAlt);
    assert_eq!(press(&mut s,&mut r,&mut d,Key::Tab).focus,r.window(a[2]));
}
