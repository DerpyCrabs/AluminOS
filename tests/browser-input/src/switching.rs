//! Actual native Registry + production Seat command-queue regressions.
use super::routing::{Seat,Command};
use alloc::collections::VecDeque;
use aluminos_desktop::{Desktop,WindowId,shell::{Registry,WindowRole}};
use aluminos_input::{Event,Key,KeyState};
use aluminos_scene::{Rect,Color};

fn fixture()->(Desktop,Registry,Seat,VecDeque<Command>,[WindowId;3]) {
    let mut d=Desktop::new(640,480).unwrap();let mut r=Registry::new(1);
    let ids=core::array::from_fn(|_|{
        let a=r.create(&mut d,WindowRole::Browser,Rect{x:10,y:50,width:400,height:300},Color::rgba(1,2,3,255)).unwrap();
        r.window(a).unwrap()
    });
    let mut s=Seat::new();s.enable_shell();let mut q=VecDeque::new();s.focus_view(Some(ids[2]),ids[0],&mut q);q.clear();
    (d,r,s,q,ids)
}
fn key(s:&mut Seat,d:&mut Desktop,r:&mut Registry,q:&mut VecDeque<Command>,primary:WindowId,k:Key,state:KeyState)->bool {
    s.batch_registered(d,r,primary,&[Event::Key{key:k,state}],q).unwrap()
}
fn edge(w:WindowId,k:Key,state:KeyState,modifiers:u32)->Command {Command::ViewKey{window:Some(w),key:k,state,modifiers}}
fn focus(w:WindowId,active:bool)->Command {Command::ViewFocus{window:Some(w),active}}
#[test]
fn native_alt_tab_balances_before_focus_and_commits_mru_only_once() {
    let (mut d,mut r,mut s,mut q,w)=fixture();
    key(&mut s,&mut d,&mut r,&mut q,w[0],Key::LeftAlt,KeyState::Pressed);
    assert_eq!(q.pop_front(),Some(edge(w[2],Key::LeftAlt,KeyState::Pressed,8)));
    key(&mut s,&mut d,&mut r,&mut q,w[0],Key::Tab,KeyState::Pressed);
    assert_eq!(d.focused(),Some(w[1]));
    assert_eq!(q.drain(..).collect::<Vec<_>>(),vec![edge(w[2],Key::LeftAlt,KeyState::Released,0),focus(w[2],false),focus(w[1],true)]);
    key(&mut s,&mut d,&mut r,&mut q,w[0],Key::Tab,KeyState::Repeat);
    assert_eq!(q.drain(..).collect::<Vec<_>>(),vec![focus(w[1],false),focus(w[0],true)]);
    key(&mut s,&mut d,&mut r,&mut q,w[0],Key::Tab,KeyState::Released);
    key(&mut s,&mut d,&mut r,&mut q,w[0],Key::LeftAlt,KeyState::Released);
    assert!(q.is_empty());
    key(&mut s,&mut d,&mut r,&mut q,w[0],Key::LeftAlt,KeyState::Pressed);q.clear();
    key(&mut s,&mut d,&mut r,&mut q,w[0],Key::Tab,KeyState::Pressed);
    assert_eq!(d.focused(),Some(w[2]));
}

#[test]
fn reverse_two_alts_restore_only_still_physical_shift_in_strict_order() {
    let (mut d,mut r,mut s,mut q,w)=fixture();
    for k in [Key::LeftShift,Key::LeftAlt,Key::RightAlt] {key(&mut s,&mut d,&mut r,&mut q,w[0],k,KeyState::Pressed);}
    q.clear();
    assert!(key(&mut s,&mut d,&mut r,&mut q,w[0],Key::Tab,KeyState::Pressed));
    assert_eq!(d.focused(),Some(w[0]));
    assert_eq!(q.drain(..).collect::<Vec<_>>(),vec![
        edge(w[2],Key::LeftShift,KeyState::Released,8),
        edge(w[2],Key::LeftAlt,KeyState::Released,8),
        edge(w[2],Key::RightAlt,KeyState::Released,0),focus(w[2],false),focus(w[0],true)]);
    for (k,state) in [(Key::LeftShift,KeyState::Released),(Key::RightShift,KeyState::Pressed),
        (Key::LeftAlt,KeyState::Released),(Key::Tab,KeyState::Released)] {
        key(&mut s,&mut d,&mut r,&mut q,w[0],k,state);
    }
    assert!(q.is_empty(),"one Alt remains held; all shortcut edges are owned");
    key(&mut s,&mut d,&mut r,&mut q,w[0],Key::RightAlt,KeyState::Released);
    assert_eq!(q.pop_front(),Some(edge(w[0],Key::RightShift,KeyState::Pressed,1)));
    key(&mut s,&mut d,&mut r,&mut q,w[0],Key::RightShift,KeyState::Released);
    assert_eq!(q.pop_front(),Some(edge(w[0],Key::RightShift,KeyState::Released,0)));
    assert!(q.is_empty());
}

#[test]
fn escape_restores_origin_and_drops_all_owned_late_releases() {
    let (mut d,mut r,mut s,mut q,w)=fixture();
    for k in [Key::LeftAlt,Key::Tab] {key(&mut s,&mut d,&mut r,&mut q,w[0],k,KeyState::Pressed);}
    q.clear();key(&mut s,&mut d,&mut r,&mut q,w[0],Key::Escape,KeyState::Pressed);
    assert_eq!(q.drain(..).collect::<Vec<_>>(),vec![focus(w[1],false),focus(w[2],true)]);
    for k in [Key::LeftAlt,Key::Escape,Key::Tab] {key(&mut s,&mut d,&mut r,&mut q,w[0],k,KeyState::Released);}
    assert!(q.is_empty());
    key(&mut s,&mut d,&mut r,&mut q,w[0],Key::Tab,KeyState::Pressed);
    key(&mut s,&mut d,&mut r,&mut q,w[0],Key::Tab,KeyState::Released);
    assert_eq!(q.drain(..).collect::<Vec<_>>(),vec![edge(w[2],Key::Tab,KeyState::Pressed,0),edge(w[2],Key::Tab,KeyState::Released,0)]);
}

#[test]
fn async_composition_focus_cancels_without_stealing_shell_editor_focus() {
    let (mut d,mut r,mut s,mut q,w)=fixture();
    for k in [Key::LeftAlt,Key::Tab] {key(&mut s,&mut d,&mut r,&mut q,w[0],k,KeyState::Pressed);}
    q.clear();s.composition_focus(None,w[0],&mut q);
    assert_eq!(q.drain(..).collect::<Vec<_>>(),vec![focus(w[1],false),Command::ViewFocus{window:None,active:true}]);
    assert!(key(&mut s,&mut d,&mut r,&mut q,w[0],Key::Tab,KeyState::Repeat));
    assert_eq!(s.active_view(),Some(None));assert!(q.is_empty());
    for k in [Key::Tab,Key::LeftAlt] {key(&mut s,&mut d,&mut r,&mut q,w[0],k,KeyState::Released);}
    key(&mut s,&mut d,&mut r,&mut q,w[0],Key::Us('x'),KeyState::Pressed);
    assert_eq!(q.pop_front(),Some(Command::ViewKey{window:None,key:Key::Us('x'),state:KeyState::Pressed,modifiers:0}));
    assert_eq!(d.focused(),Some(w[1]));
}

#[test]
fn output_reset_cancels_preview_and_requires_fresh_modifier_presses() {
    let (mut d,mut r,mut s,mut q,w)=fixture();
    for k in [Key::LeftAlt,Key::Tab] {key(&mut s,&mut d,&mut r,&mut q,w[0],k,KeyState::Pressed);}
    q.clear();s.output_changed(&mut q);d.reset_pointer().unwrap();
    s.output_changed(&mut q); // Idempotent reset must retain deferred restoration.
    assert!(s.batch_registered(&mut d,&mut r,w[0],&[],&mut q).unwrap());
    assert_eq!(q.drain(..).collect::<Vec<_>>(),vec![focus(w[1],false),focus(w[2],true)]);
    key(&mut s,&mut d,&mut r,&mut q,w[0],Key::LeftAlt,KeyState::Repeat);
    for k in [Key::LeftAlt,Key::Tab] {key(&mut s,&mut d,&mut r,&mut q,w[0],k,KeyState::Released);}
    assert!(q.is_empty());
    key(&mut s,&mut d,&mut r,&mut q,w[0],Key::Us('x'),KeyState::Pressed);
    assert_eq!(q.pop_front(),Some(edge(w[2],Key::Us('x'),KeyState::Pressed,0)));
}

#[test]
fn ordinary_output_change_preserves_delivered_modifiers_and_normal_pairs() {
    let (mut d,mut r,mut s,mut q,w)=fixture();
    key(&mut s,&mut d,&mut r,&mut q,w[0],Key::LeftAlt,KeyState::Pressed);
    s.output_changed(&mut q);
    key(&mut s,&mut d,&mut r,&mut q,w[0],Key::LeftAlt,KeyState::Released);
    assert_eq!(q.drain(..).collect::<Vec<_>>(),vec![edge(w[2],Key::LeftAlt,KeyState::Pressed,8),edge(w[2],Key::LeftAlt,KeyState::Released,0)]);
    key(&mut s,&mut d,&mut r,&mut q,w[0],Key::Tab,KeyState::Pressed);
    assert_eq!(q.pop_front(),Some(edge(w[2],Key::Tab,KeyState::Pressed,0)));
}

#[test]
fn preexisting_tab_escape_and_control_chords_keep_their_normal_edges() {
    for prefix in [vec![Key::Tab,Key::LeftAlt],vec![Key::Escape,Key::LeftAlt],vec![Key::LeftControl,Key::LeftAlt]] {
        let (mut d,mut r,mut s,mut q,w)=fixture();
        for &k in &prefix {key(&mut s,&mut d,&mut r,&mut q,w[0],k,KeyState::Pressed);}
        key(&mut s,&mut d,&mut r,&mut q,w[0],Key::Tab,KeyState::Repeat);
        key(&mut s,&mut d,&mut r,&mut q,w[0],Key::Tab,KeyState::Released);
        assert_eq!(d.focused(),Some(w[2]));
        assert!(q.iter().all(|c|matches!(c,Command::ViewKey{window:Some(target),..} if *target==w[2])));
        assert!(q.iter().any(|c|matches!(c,Command::ViewKey{key:Key::Tab,state:KeyState::Released,..})));
    }
}

#[test]
fn registered_route_does_not_change_non_shell_batch() {
    let (mut d,mut r,_,_,w)=fixture();let mut s=Seat::new();let mut q=VecDeque::new();
    let events=[Event::Key{key:Key::LeftAlt,state:KeyState::Pressed},Event::Key{key:Key::Tab,state:KeyState::Pressed}];
    assert!(!s.batch_registered(&mut d,&mut r,w[2],&events,&mut q).unwrap());
    assert_eq!(d.focused(),Some(w[2]));
    assert_eq!(q.drain(..).collect::<Vec<_>>(),vec![Command::Key{key:Key::LeftAlt,state:KeyState::Pressed,modifiers:8},Command::Key{key:Key::Tab,state:KeyState::Pressed,modifiers:8}]);
}

#[test]
fn pointer_capture_is_balanced_before_switch_focus_and_cancel_prevents_recapture() {
    use aluminos_input::{Axis,Button};
    let (mut d,mut r,mut s,mut q,w)=fixture();
    let pointer=[Event::Absolute{axis:Axis::X,position:16384},Event::Absolute{axis:Axis::Y,position:32768},Event::Button{button:Button::Primary,pressed:true}];
    s.batch_registered(&mut d,&mut r,w[0],&pointer,&mut q).unwrap();
    key(&mut s,&mut d,&mut r,&mut q,w[0],Key::LeftAlt,KeyState::Pressed);q.clear();
    key(&mut s,&mut d,&mut r,&mut q,w[0],Key::Tab,KeyState::Pressed);
    assert!(matches!(q.pop_front(),Some(Command::ViewKey{window:Some(target),key:Key::LeftAlt,state:KeyState::Released,..}) if target==w[2]));
    assert!(matches!(q.pop_front(),Some(Command::ViewPointer{window:Some(target),kind:1,button:1,buttons:0,..}) if target==w[2]));
    assert!(matches!(q.pop_front(),Some(Command::ViewPointer{kind:3,..})));
    assert_eq!(q.pop_front(),Some(focus(w[2],false)));assert_eq!(q.pop_front(),Some(focus(w[1],true)));
    assert_eq!(d.pointer(),None);q.clear();
    s.batch_registered(&mut d,&mut r,w[0],&[Event::Scroll{axis:Axis::Y,steps:1}],&mut q).unwrap();
    key(&mut s,&mut d,&mut r,&mut q,w[0],Key::Tab,KeyState::Repeat);
    assert_eq!(d.focused(),Some(w[1]));assert!(q.is_empty());
    s.batch_registered(&mut d,&mut r,w[0],&[Event::Button{button:Button::Primary,pressed:false}],&mut q).unwrap();
    assert!(!q.iter().any(|c|matches!(c,Command::ViewPointer{kind:1,..})),"late release of balanced button cannot leak into new target");
}

#[test]
fn registered_report_loss_balances_then_cancels_and_mutes_late_shortcut_edges() {
    let (mut d,mut r,mut s,mut q,w)=fixture();
    for k in [Key::LeftAlt,Key::Tab] {key(&mut s,&mut d,&mut r,&mut q,w[0],k,KeyState::Pressed);}
    q.clear();assert!(s.batch_registered(&mut d,&mut r,w[0],&[Event::Resynchronize],&mut q).unwrap());
    assert_eq!(d.focused(),Some(w[2]));assert_eq!(q.drain(..).collect::<Vec<_>>(),vec![focus(w[1],false),focus(w[2],true)]);
    for k in [Key::Tab,Key::LeftAlt] {key(&mut s,&mut d,&mut r,&mut q,w[0],k,KeyState::Released);}
    assert!(q.is_empty());
}

#[test]
fn async_cancel_followed_by_output_loss_allows_a_fresh_gesture() {
    let (mut d,mut r,mut s,mut q,w)=fixture();
    for k in [Key::LeftAlt,Key::Tab] {key(&mut s,&mut d,&mut r,&mut q,w[0],k,KeyState::Pressed);}
    s.composition_focus(None,w[0],&mut q);s.output_changed(&mut q);
    for k in [Key::LeftAlt,Key::Tab] {key(&mut s,&mut d,&mut r,&mut q,w[0],k,KeyState::Released);}
    q.clear();key(&mut s,&mut d,&mut r,&mut q,w[0],Key::LeftAlt,KeyState::Pressed);
    assert!(key(&mut s,&mut d,&mut r,&mut q,w[0],Key::Tab,KeyState::Pressed));
    assert_eq!(d.focused(),Some(w[2]));assert_eq!(s.active_view(),Some(Some(w[2])));
}

#[test]
fn authoritative_shell_focus_after_output_reset_survives_deferred_restoration() {
    let (mut d,mut r,mut s,mut q,w)=fixture();
    for k in [Key::LeftAlt,Key::Tab] {key(&mut s,&mut d,&mut r,&mut q,w[0],k,KeyState::Pressed);}
    s.output_changed(&mut q);
    s.composition_focus(None,w[0],&mut q);
    assert_eq!(s.active_view(),Some(None));q.clear();
    s.batch_registered(&mut d,&mut r,w[0],&[],&mut q).unwrap();
    assert_eq!(s.active_view(),Some(None));
    assert!(q.is_empty(),"deferred stack restoration must not replace authoritative shell focus");
}
