extern crate alloc;

pub mod derpl_bridge {
    pub mod input_router {
        include!(concat!(env!("OUT_DIR"), "/router.rs"));
    }
}

const _: () = assert!(aluminos_desktop::shell::TITLE_HEIGHT == 32);

#[cfg(test)]
#[path="../../../kernel/src/desktop_input.rs"]
mod routing;
#[cfg(test)]
mod tests {
    use super::routing::*;
    use alloc::collections::VecDeque;
    use aluminos_input::{Axis,Button,Event,Key,KeyState};
    use aluminos_scene::{Rect,Color};
    fn desktop()->(aluminos_desktop::Desktop,aluminos_desktop::WindowId) {
        let mut d=aluminos_desktop::Desktop::new(1024,768).unwrap();
        let w=d.add_window(Rect{x:32,y:32,width:960,height:704},Color::rgba(255,255,255,255)).unwrap();(d,w)
    }
    fn point(x:u16,y:u16)->[Event;2] {[
        Event::Absolute{axis:Axis::X,position:((u32::from(x)*65535+511)/1023)as u16},
        Event::Absolute{axis:Axis::Y,position:((u32::from(y)*65535+383)/767)as u16}]}
    #[test]
    fn default_seat_waits_for_focus_while_new_starts_focused() {
        let (mut d, w) = desktop();
        let mut q = VecDeque::new();
        let event = Event::Key { key: Key::Us('w'), state: KeyState::Pressed };
        let mut seat = Seat::default();
        seat.batch(&mut d, w, &[event], &mut q).unwrap();
        assert!(q.is_empty());
        seat.enable_shell();
        seat.focus_view(None, w, &mut q);
        assert_eq!(q.pop_front(), Some(Command::ViewFocus { window: None, active: true }));
        let mut seat = Seat::new();
        seat.batch(&mut d, w, &[event], &mut q).unwrap();
        assert_eq!(q.pop_front(), Some(Command::Key { key: Key::Us('w'), state: KeyState::Pressed, modifiers: 0 }));
    }

    #[test]
    fn usb_chords_require_both_modifiers_and_a_fresh_press() {
        let checks: [fn(Command) -> bool; 5] = [
            requests_usb_diagnostic, requests_usb_watch, requests_usb_reconnect,
            requests_usb_write_watch, requests_usb_timeout_probe,
        ];
        for n in 7..=13 {
            let key = Key::Function(n);
            for state in [KeyState::Pressed, KeyState::Released, KeyState::Repeat] {
                for modifiers in [0, 4, 8, 12, 13] {
                    for command in [
                        Command::Key { key, state, modifiers },
                        Command::ViewKey { window: None, key, state, modifiers },
                        Command::SurfaceKey { view: 9, key, state, modifiers },
                    ] {
                        for (index, check) in checks.iter().enumerate() {
                            let expected = n == 8 + index as u8 && state == KeyState::Pressed && matches!(modifiers, 12 | 13);
                            assert_eq!(check(command), expected, "{command:?}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn key_payloads_survive_routing_and_suspension() {
        use aluminos_input::MediaKey;
        let (mut d, w) = desktop();
        let mut seat = Seat::new();
        let mut q = VecDeque::new();
        for key in [Key::Media(MediaKey::BrightnessDown), Key::Media(MediaKey::VolumeUp),
                    Key::Us('ß'), Key::Function(255), Key::Sleep, Key::Wake, Key::Power] {
            for state in [KeyState::Pressed, KeyState::Repeat, KeyState::Released] {
                seat.batch(&mut d, w, &[Event::Key { key, state }], &mut q).unwrap();
                assert_eq!(q.pop_front(), Some(Command::Key { key, state, modifiers: 0 }));
            }
        }
        seat.batch(&mut d, w, &[Event::Key { key: Key::RightControl, state: KeyState::Pressed }], &mut q).unwrap();
        seat.suspend_output(&mut q);
        assert_eq!(q, [Command::Key { key: Key::RightControl, state: KeyState::Released, modifiers: 0 }]);
    }

    #[test]
    fn timed_motion_uses_the_oldest_nonempty_observation() {
        use aluminos_input::InputSink;
        let mut pending = Batches::default();
        pending.batch_at(&[], 1);
        assert_eq!(pending.oldest_observation(), None);
        pending.batch_at(&point(16, 20), 90);
        pending.batch_at(&point(30, 40), 20);
        pending.device_boundary();
        pending.batch_at(&point(32, 44), 40);
        assert_eq!(pending.oldest_observation(), Some(20));
        assert_eq!(pending.0.iter().map(Vec::len).collect::<Vec<_>>(), [0, 4, 2]);
    }

    #[test]
    fn fullscreen_pointer_and_wheel_use_content_origin_without_chrome() {
        for shell in [false,true] {
            let (mut d,w)=desktop();let original=d.bounds(w).unwrap();
            let mut seat=Seat::new();let mut q=VecDeque::new();
            if shell {seat.enable_shell();seat.focus_view(Some(w),w,&mut q);}
            d.set_fullscreen(w,true).unwrap();q.clear();
            seat.batch(&mut d,w,&point(10,10),&mut q).unwrap();
            seat.batch(&mut d,w,&[Event::Button{button:Button::Primary,pressed:true},Event::Button{button:Button::Primary,pressed:false},Event::Scroll{axis:Axis::Y,steps:1}],&mut q).unwrap();
            assert_eq!(d.pointer_capture(),None);
            if shell {
                assert!(q.iter().any(|c|matches!(c,Command::ViewPointer{window:Some(id),kind:0,x:10,y:10,..} if *id==w)));
                assert!(q.iter().any(|c|matches!(c,Command::ViewPointer{window:Some(id),kind:4,x:10,y:10,dy:120,..} if *id==w)));
            } else {
                assert!(q.iter().any(|c|matches!(c,Command::Pointer{kind:0,x:10,y:10,..})));
                assert!(q.iter().any(|c|matches!(c,Command::Wheel{x:10,y:10,dy:120,..})));
            }
            d.set_fullscreen(w,false).unwrap();q.clear();
            seat.batch(&mut d,w,&point((original.x+10) as u16,(original.y+42) as u16),&mut q).unwrap();
            assert!(q.iter().any(|c|matches!(c,Command::ViewPointer{kind:2,x:10,y:10,..}|Command::Pointer{kind:2,x:10,y:10,..})));
        }
    }
    #[test]
    fn pending_motion_preserves_drag_endpoint_release_and_final_pixels() {
        use aluminos_input::InputSink;
        let reports=alloc::vec![point(52,42).to_vec(),
            alloc::vec![Event::Button{button:Button::Primary,pressed:true}],
            point(60,42).to_vec(),point(70,42).to_vec(),
            alloc::vec![Event::Button{button:Button::Primary,pressed:false}],
            point(90,42).to_vec()];
        let run=|reports:&[alloc::vec::Vec<Event>]| {
            let (mut d,w)=desktop();let mut seat=Seat::new();let mut q=VecDeque::new();
            for report in reports {seat.batch(&mut d,w,report,&mut q).unwrap();}
            assert_eq!(d.bounds(w).unwrap().x,50);
            assert_eq!(d.pointer_capture(),None);
            assert_eq!(d.pointer().unwrap().x,90);
            let mut frame=aluminos_scene::Frame::new(1024,768,4096).unwrap();
            d.render(&mut frame);frame
        };
        let mut pending=Batches::default();
        for report in &reports {pending.batch(report);}
        assert_eq!(pending.0.len(),reports.len()-1);
        assert_eq!(run(&reports),run(&pending.0));
    }
    #[test]
    fn launch_chord_releases_follow_current_view_after_new_focus() {
        for reopen in [true,false] {
            let (mut desktop,old)=desktop();let mut seat=Seat::new();let mut commands=VecDeque::new();
            seat.enable_shell();desktop.focus_window(old).unwrap();seat.focus_view(Some(old),old,&mut commands);commands.clear();
            let trigger=if reopen{Key::Us('t')}else{Key::Us('n')};
            let mut down=alloc::vec![Event::Key{key:Key::LeftControl,state:KeyState::Pressed}];
            if reopen{down.push(Event::Key{key:Key::LeftShift,state:KeyState::Pressed});}
            down.push(Event::Key{key:trigger,state:KeyState::Pressed});seat.batch(&mut desktop,old,&down,&mut commands).unwrap();
            assert!(commands.iter().all(|command|matches!(command,Command::ViewKey{window:Some(window),state:KeyState::Pressed,..}if *window==old)));commands.clear();
            // The real native factory/owner can focus its new window after the
            // trigger down callback, before the host sends existing releases.
            let new=desktop.add_window(Rect{x:48,y:88,width:720,height:520},Color::rgba(24,24,24,255)).unwrap();
            desktop.focus_window(new).unwrap();seat.focus_view(Some(new),old,&mut commands);commands.clear();
            let mut up=alloc::vec![Event::Key{key:trigger,state:KeyState::Released}];
            if reopen{up.push(Event::Key{key:Key::LeftShift,state:KeyState::Released});}
            up.push(Event::Key{key:Key::LeftControl,state:KeyState::Released});seat.batch(&mut desktop,old,&up,&mut commands).unwrap();
            assert_eq!(commands.len(),up.len());
            for command in &commands {let Command::ViewKey{window,state:KeyState::Released,..}=command else{panic!("release command differs")};assert_eq!(*window,Some(new),"release owner");}
        }
    }
    #[test]
    fn mode_change_releases_delivered_buttons_and_waits_for_fresh_pointer() {
        let (mut d,w)=desktop();let mut seat=Seat::new();let mut q=VecDeque::new();
        seat.batch(&mut d,w,&point(200,200),&mut q).unwrap();
        seat.batch(&mut d,w,&[Event::Button{button:Button::Primary,pressed:true}],&mut q).unwrap();q.clear();
        d.resize_output(640,480).unwrap();seat.output_changed(&mut q);
        assert!(q.iter().any(|c|matches!(c,Command::Pointer{kind:1,button:1,buttons:0,..})));
        assert_eq!(d.pointer(),None);
        assert!(matches!(q.back(),Some(Command::Pointer{kind:3,..})));
        q.clear();seat.output_changed(&mut q);assert!(q.is_empty());
    }
    #[test]
    fn clicking_the_visible_address_field_focuses_it_without_dragging_the_window() {
        let (mut d,w)=desktop();
        d.set_title_content(w,aluminos_scene::Frame::new(864,24,3456).unwrap().freeze().unwrap()).unwrap();
        let before=d.bounds(w);
        let mut seat=Seat::new();let mut q=VecDeque::new();
        seat.batch(&mut d,w,&point(180,50),&mut q).unwrap();q.clear();
        seat.batch(&mut d,w,&[Event::Button{button:Button::Primary,pressed:true}],&mut q).unwrap();

        assert_eq!(d.pointer_capture(),None,"the editor is not a title-drag surface");
        seat.batch(&mut d,w,&point(220,55),&mut q).unwrap();
        assert_eq!(d.bounds(w),before);
        seat.batch(&mut d,w,&[Event::Button{button:Button::Primary,pressed:false},
            Event::Key{key:Key::Us('x'),state:KeyState::Pressed}],&mut q).unwrap();
        assert!(q.iter().any(|c|matches!(c,Command::Key{key:Key::Us('x'),state:KeyState::Pressed,..})));
    }
    #[test] fn wheel_routes_at_pointer_without_shell_redraw() {
        let (mut d,w)=desktop();let mut seat=Seat::new();let mut q=VecDeque::new();
        let scroll=Event::Scroll{axis:Axis::Y,steps:1};
        seat.batch(&mut d,w,&[scroll],&mut q).unwrap();assert!(q.is_empty());
        seat.batch(&mut d,w,&point(200,450),&mut q).unwrap();q.clear();
        seat.batch(&mut d,w,&[scroll],&mut q).unwrap();
        assert_eq!(q.pop_front(),Some(Command::Wheel{precise:false,x:168,y:386,dx:0,dy:120,buttons:0,modifiers:0}));
        assert!(!shell_redraw(&[scroll]));
        seat.batch(&mut d,w,&point(200,40),&mut q).unwrap();q.clear();
        seat.batch(&mut d,w,&[scroll],&mut q).unwrap();assert!(q.is_empty());
    }
    #[test] fn address_chord_reaches_frontend_with_modifier_edges() {
        let (mut d,w)=desktop();let mut seat=Seat::new();let mut q=VecDeque::new();
        for (key,state) in [(Key::LeftControl,KeyState::Pressed),(Key::Us('l'),KeyState::Pressed),(Key::Us('l'),KeyState::Released),(Key::LeftControl,KeyState::Released)] {
            seat.batch(&mut d,w,&[Event::Key{key,state}],&mut q).unwrap();
        }
        assert!(matches!(q.pop_front(),Some(Command::Key{key:Key::LeftControl,..})));
        assert!(matches!(q.pop_front(),Some(Command::Key{key:Key::Us('l'),state:KeyState::Pressed,..})));
        assert!(matches!(q.pop_front(),Some(Command::Key{key:Key::Us('l'),state:KeyState::Released,..})));
        assert!(matches!(q.pop_front(),Some(Command::Key{modifiers:0,..})));
    }
    #[test] fn key_batches_do_not_repaint_unchanged_shell() {
        let (mut d,w)=desktop(); let mut seat=Seat::new();let mut out=VecDeque::new();
        let events=[Event::Key{key:Key::Us('n'),state:KeyState::Pressed},Event::Key{key:Key::Us('n'),state:KeyState::Released}];
        let mut before=aluminos_scene::Frame::new(1024,768,4096).unwrap();
        d.render(&mut before);
        seat.batch(&mut d,w,&events,&mut out).unwrap();
        let mut after=aluminos_scene::Frame::new(1024,768,4096).unwrap();d.render(&mut after);
        assert_eq!(before.bytes(),after.bytes());assert_eq!(out.len(),2);
        assert!(!shell_redraw(&events));
        assert!(shell_redraw(&point(100,330)));
        assert!(shell_redraw(&[Event::Button{button:Button::Primary,pressed:true}]));
        assert!(shell_redraw(&[Event::Resynchronize]));
    }
    #[test] fn bounded_delivery_preserves_order_busy_and_rejected_commands() {
        use core::cell::RefCell;
        let queue=RefCell::new((0..12).map(|width|Command::Resize{width,height:1}).collect::<VecDeque<_>>());
        let count=core::cell::Cell::new(0);
        drain_commands(||queue.borrow().front().copied(),|command| {
            assert_eq!(command,Command::Resize{width:count.get(),height:1});
            count.set(count.get()+1);Ok(Dispatch::Rejected(13))
        },|_|{queue.borrow_mut().pop_front();}).unwrap();
        assert_eq!(count.get(),8);assert_eq!(queue.borrow().len(),4);
        drain_commands(||queue.borrow().front().copied(),|_|Ok(Dispatch::Busy),|_|panic!("BUSY retired")).unwrap();
        assert_eq!(queue.borrow().len(),4);
        assert_eq!(drain_commands(||queue.borrow().front().copied(),|_|Err(15),|_|panic!("error retired")),Err(15));
        assert_eq!(queue.borrow().len(),4);
        drain_commands(||queue.borrow().front().copied(),|_|Ok(Dispatch::Completed),|_|{queue.borrow_mut().pop_front();}).unwrap();
        assert!(queue.borrow().is_empty());
    }
    #[test] fn one_delivery_survives_nested_poll_and_retries_after_retirement() {
        let mut delivery=Delivery::default();
        let mut pending=VecDeque::from([12u32,0]);
        assert!(!delivery.reserve(false));
        assert!(delivery.reserve(!pending.is_empty()));
        assert!(!delivery.reserve(true)); // queued, then running callback
        assert_eq!(disposition(*pending.front().unwrap()),Ok(Dispatch::Busy));
        assert!(!delivery.reserve(true)); // nested native poll cannot reenter
        assert!(delivery.retire());
        assert!(!delivery.retire()); // duplicate release is an invariant failure
        assert!(delivery.reserve(true));
        pending.pop_front();
        assert!(delivery.retire());
        assert!(delivery.reserve(true));
        assert_eq!(disposition(*pending.front().unwrap()),Ok(Dispatch::Completed));
        pending.pop_front();
        assert!(delivery.retire());
        assert!(!delivery.reserve(!pending.is_empty()));
    }
    #[test] fn normal_rejection_consumes_once_and_next_edit_remains_live() {
        for rejected in [1,4,13] {
            let mut pending=VecDeque::from([rejected,0]);
            assert_eq!(disposition(*pending.front().unwrap()),Ok(Dispatch::Rejected(rejected)));
            pending.pop_front(); // caller consumes; never legacy fallback/retry
            assert_eq!(disposition(*pending.front().unwrap()),Ok(Dispatch::Completed));
        }
        assert_eq!(disposition(12),Ok(Dispatch::Busy));
        assert_eq!(disposition(15),Err(15));
        assert_eq!(disposition(3),Err(3));
    }
    #[test] fn complete_pointer_report_and_outside_release() {
        let (mut d,w)=desktop();let mut seat=Seat::new();let mut q=VecDeque::new();
        seat.batch(&mut d,w,&point(100,320),&mut q).unwrap();
        assert_eq!(q.pop_front(),Some(Command::Pointer{kind:2,x:68,y:256,button:0,buttons:0,modifiers:0}));
        seat.batch(&mut d,w,&[Event::Button{button:Button::Primary,pressed:true}],&mut q).unwrap();
        assert!(matches!(q.pop_front(),Some(Command::Pointer{kind:0,buttons:1,..})));
        seat.batch(&mut d,w,&point(0,0),&mut q).unwrap();
        assert!(matches!(q.pop_front(),Some(Command::Pointer{kind:2,x:-32,y:-64,buttons:1,..})));
        seat.batch(&mut d,w,&[Event::Button{button:Button::Primary,pressed:false}],&mut q).unwrap();
        assert!(matches!(q.pop_front(),Some(Command::Pointer{kind:1,buttons:0,..})));
    }
    #[test] fn independent_modifiers_and_system_labels() {
        let (mut d,w)=desktop();let mut seat=Seat::new();let mut q=VecDeque::new();
        for (key,state) in [(Key::LeftControl,KeyState::Pressed),(Key::RightControl,KeyState::Pressed),(Key::LeftControl,KeyState::Released),(Key::Us('c'),KeyState::Pressed)] {
            seat.batch(&mut d,w,&[Event::Key{key,state}],&mut q).unwrap();
        }
        assert!(matches!(q.back(),Some(Command::Key{modifiers:4,..})));
        assert_eq!(browser_modifiers(4),2);assert_eq!(browser_modifiers(8),1);assert_eq!(browser_modifiers(1),4);
        assert_eq!(system_key(Key::Us('\'')),(1,39));
        assert_eq!(browser_key(Key::Us('a')),0x41);
    }
    #[test] fn title_drag_is_system_owned() {
        let (mut d,w)=desktop();let mut seat=Seat::new();let mut q=VecDeque::new();
        seat.batch(&mut d,w,&point(100,40),&mut q).unwrap();
        seat.batch(&mut d,w,&[Event::Button{button:Button::Primary,pressed:true}],&mut q).unwrap();
        seat.batch(&mut d,w,&point(120,60),&mut q).unwrap();
        seat.batch(&mut d,w,&[Event::Button{button:Button::Primary,pressed:false}],&mut q).unwrap();
        assert!(q.iter().all(|c|!matches!(c,Command::Pointer{kind:0|1,..})));
        assert_eq!(d.position(w).unwrap().y,52);
    }
    #[test] fn event_loss_never_becomes_successful_input() {
        let (mut d,w)=desktop();let mut seat=Seat::new();let mut q=VecDeque::new();
        assert_eq!(seat.batch(&mut d,w,&[Event::Resynchronize],&mut q),Err(()));assert!(q.is_empty());
    }
    #[test] fn corner_resize_is_system_owned_and_updates_viewport_before_pointer() {
        let (mut d,w)=desktop();d.set_resizable(w,true).unwrap();
        let mut seat=Seat::new();let mut q=VecDeque::new();
        seat.batch(&mut d,w,&point(988,732),&mut q).unwrap();q.clear();
        seat.batch(&mut d,w,&[Event::Button{button:Button::Primary,pressed:true}],&mut q).unwrap();
        seat.batch(&mut d,w,&point(868,632),&mut q).unwrap();
        seat.batch(&mut d,w,&[Event::Button{button:Button::Primary,pressed:false}],&mut q).unwrap();
        assert!(q.contains(&Command::Resize{width:840,height:572}));
        assert!(q.iter().all(|c|!matches!(c,Command::Pointer{kind:0|1,..})),"shell capture leaked to DOM");
        assert_eq!(d.bounds(w),Some(Rect{x:32,y:32,width:840,height:604}));
        q.clear();seat.batch(&mut d,w,&point(100,320),&mut q).unwrap();q.clear();
        seat.batch(&mut d,w,&point(900,600),&mut q).unwrap();
        assert!(matches!(q.front(),Some(Command::Pointer{kind:3,..})),"old fixed viewport retained");
    }

}

#[cfg(test)]
mod delivery_timing {
    use super::routing::{Delivery,Dispatch};
    #[test]
    fn callbacks_stop_at_busy_or_the_eighth_command() {
        let mut delivery = Delivery::default();
        assert!(delivery.reserve(true));
        assert!(delivery.observe(Dispatch::Busy));
        assert!(!delivery.observe(Dispatch::Completed));
        assert_eq!(delivery.retry_delay_ms(), 1);
        assert!(delivery.retire());
        assert!(delivery.reserve(true));
        for _ in 0..8 { assert!(delivery.observe(Dispatch::Completed)); }
        assert!(!delivery.observe(Dispatch::Busy));
        assert_eq!(delivery.retry_delay_ms(), 0);
        assert!(delivery.retire());
    }
    #[test]
    fn fresh_delivery_is_ready_but_busy_retry_stays_delayed() {
        let mut delivery=Delivery::default();
        assert!(!delivery.observe(Dispatch::Busy));
        assert!(delivery.reserve(true));assert_eq!(delivery.retry_delay_ms(),0);
        assert!(delivery.observe(Dispatch::Busy));
        assert!(!delivery.reserve(true));assert!(delivery.retire());
        assert!(delivery.reserve(true));assert_eq!(delivery.retry_delay_ms(),1);
        assert!(delivery.observe(Dispatch::Completed));assert!(delivery.retire());
        assert!(delivery.reserve(true));assert_eq!(delivery.retry_delay_ms(),0);
        assert!(delivery.observe(Dispatch::Rejected(13)));assert!(delivery.retire());
        assert!(delivery.reserve(true));assert_eq!(delivery.retry_delay_ms(),0);
    }
}

#[cfg(test)]
mod shell_routing_tests {
 use super::routing::*;
 use alloc::collections::VecDeque;
 use aluminos_input::{Axis,Button,Event,Key,KeyState};
 use aluminos_scene::{Rect,Color};
 fn motion(x:u32,y:u32)->[Event;2] {[
  Event::Absolute{axis:Axis::X,position:((x*65535+511)/1023)as u16},
  Event::Absolute{axis:Axis::Y,position:((y*65535+383)/767)as u16}]}
 #[test]
 fn motion_burst_keeps_front_and_latest_without_delaying_button_edges() {
  let mut d=aluminos_desktop::Desktop::new(1024,768).unwrap();let w=d.add_window(Rect{x:32,y:72,width:960,height:640},Color::rgba(255,255,255,255)).unwrap();
  let mut seat=Seat::new();seat.enable_shell();let mut q=VecDeque::new();
  seat.batch(&mut d,w,&motion(200,200),&mut q).unwrap();let front=q.front().copied();
  for i in 0..2000 {seat.batch(&mut d,w,&motion(201+i%100,220),&mut q).unwrap();}
  assert_eq!(q.front().copied(),front,"the front can be inside a reentrant foreign dispatch");
  assert_eq!(q.len(),2,"undelivered motion must not accumulate behind the front");
  assert!(matches!(q.back(),Some(Command::ViewPointer{kind:2,x:268,y:116,..})));
  seat.batch(&mut d,w,&[Event::Button{button:Button::Primary,pressed:true}],&mut q).unwrap();
  for i in 0..2000 {seat.batch(&mut d,w,&motion(210+i%100,230),&mut q).unwrap();}
  seat.batch(&mut d,w,&[Event::Button{button:Button::Primary,pressed:false}],&mut q).unwrap();
  let edges:Vec<_>=q.iter().filter_map(|c|if let Command::ViewPointer{kind,buttons,..}=c {(*kind<2).then_some((*kind,*buttons))}else{None}).collect();
  assert_eq!(edges,[(0,1),(1,0)]);assert!(q.len()<10);
 }
 #[test]
 fn motion_compaction_preserves_wheels_keys_and_target_transitions() {
  let mut d=aluminos_desktop::Desktop::new(1024,768).unwrap();let w=d.add_window(Rect{x:32,y:72,width:960,height:640},Color::rgba(255,255,255,255)).unwrap();
  let mut seat=Seat::new();seat.enable_shell();let mut q=VecDeque::new();
  seat.batch(&mut d,w,&motion(200,200),&mut q).unwrap();
  seat.batch(&mut d,w,&[Event::Scroll{axis:Axis::Y,steps:1},Event::ScrollPrecise{axis:Axis::Y,units:7},Event::Key{key:Key::LeftControl,state:KeyState::Pressed}],&mut q).unwrap();
  seat.batch(&mut d,w,&motion(220,220),&mut q).unwrap();
  seat.batch(&mut d,w,&motion(10,10),&mut q).unwrap();
  assert_eq!(q.iter().filter_map(|c|match c { Command::ViewPointer{kind:kind @ (4|6),dy,..}=>Some((*kind,*dy)), _=>None }).collect::<Vec<_>>(), [(4,120),(6,7)]);
  assert!(q.iter().any(|c|matches!(c,Command::ViewKey{key:Key::LeftControl,..})));
  assert!(q.iter().any(|c|matches!(c,Command::ViewPointer{window:Some(id),kind:2,modifiers:2,..} if *id==w)));
  assert!(q.iter().any(|c|matches!(c,Command::ViewPointer{window:Some(id),kind:3,..} if *id==w)));
  assert!(matches!(q.back(),Some(Command::ViewPointer{window:None,kind:2,..})));
 }
 #[test]
 fn promoted_ui_input_and_wheel_are_single_report_native_commands() {
  let mut d=aluminos_desktop::Desktop::new(1024,768).unwrap();let w=d.add_window(Rect{x:32,y:72,width:960,height:640},Color::rgba(255,255,255,255)).unwrap();
  d.set_shell_interactive_regions(vec![Rect{x:0,y:0,width:1024,height:40},Rect{x:14,y:53,width:340,height:500}]).unwrap();
  let mut seat=Seat::new();seat.enable_shell();let mut q=VecDeque::new();
  seat.batch(&mut d,w,&motion(100,150),&mut q).unwrap();
  assert_eq!(q.iter().filter(|c|matches!(c,Command::ViewPointer{kind:2,..})).count(),1);
  seat.batch(&mut d,w,&[Event::Button{button:Button::Primary,pressed:true},Event::Button{button:Button::Primary,pressed:false},Event::Scroll{axis:Axis::Y,steps:3}],&mut q).unwrap();
  assert!(q.iter().any(|c|matches!(c,Command::ViewPointer{window:None,kind:4,x:100,y:150,dy:360,..})));
  assert!(!q.iter().any(|c|matches!(c,Command::Pointer{..}|Command::Wheel{..})));
 }
 #[test]
 fn extra_window_body_gets_local_pointer_keyboard_and_capture() {
  let mut d=aluminos_desktop::Desktop::new(1024,768).unwrap();let w=d.add_window(Rect{x:0,y:40,width:900,height:700},Color::rgba(255,255,255,255)).unwrap();
  let extra=d.add_window(Rect{x:100,y:100,width:400,height:300},Color::rgba(255,255,255,255)).unwrap();
  let mut seat=Seat::new();seat.enable_shell();let mut q=VecDeque::new();
  seat.batch(&mut d,w,&motion(200,200),&mut q).unwrap();
  seat.batch(&mut d,w,&[Event::Button{button:Button::Primary,pressed:true}],&mut q).unwrap();
  seat.batch(&mut d,w,&motion(700,600),&mut q).unwrap();
  seat.batch(&mut d,w,&[Event::Button{button:Button::Primary,pressed:false},Event::Key{key:Key::Us('a'),state:KeyState::Pressed}],&mut q).unwrap();
  assert!(q.iter().any(|c|matches!(c,Command::ViewPointer{window:Some(id),kind:0,x:100,y:68,..} if *id==extra)));
  assert!(q.iter().any(|c|matches!(c,Command::ViewPointer{window:Some(id),kind:1,x:600,y:468,..} if *id==extra)));
  assert!(q.iter().any(|c|matches!(c,Command::ViewKey{window:Some(id),key:Key::Us('a'),..} if *id==extra)));
 }
 #[test]
 fn native_title_focus_redirects_keys_without_losing_shell_pointer_capture() {
  let mut d=aluminos_desktop::Desktop::new(1024,768).unwrap();let w=d.add_window(Rect{x:32,y:72,width:960,height:640},Color::rgba(255,255,255,255)).unwrap();
  d.set_shell_interactive_regions(vec![Rect{x:32,y:72,width:960,height:36}]).unwrap();
  let mut seat=Seat::new();seat.enable_shell();let mut q=VecDeque::new();
  seat.batch(&mut d,w,&motion(50,90),&mut q).unwrap();
  seat.batch(&mut d,w,&[Event::Button{button:Button::Primary,pressed:true}],&mut q).unwrap();
  d.focus_window(w).unwrap();seat.focus_view(Some(w),w,&mut q);q.clear();
  seat.batch(&mut d,w,&motion(200,200),&mut q).unwrap();
  seat.batch(&mut d,w,&[Event::Key{key:Key::Us('a'),state:KeyState::Pressed}],&mut q).unwrap();
  assert!(q.iter().any(|c|matches!(c,Command::ViewPointer{window:None,kind:2,..})),"DOM drag keeps its shell capture");
  assert!(q.iter().any(|c|matches!(c,Command::ViewKey{window:Some(id),..} if *id==w)),"native focus changes keyboard delivery");
 }
 #[test]
 fn generic_view_busy_retains_the_exact_key_and_resize_cannot_silently_reject() {
  use core::cell::RefCell;
  let mut d=aluminos_desktop::Desktop::new(1024,768).unwrap();let w=d.add_window(Rect{x:32,y:72,width:960,height:640},Color::rgba(255,255,255,255)).unwrap();
  let key=Command::ViewKey{window:Some(w),key:Key::Us('a'),state:KeyState::Pressed,modifiers:0};
  let q=RefCell::new(VecDeque::from([key]));
  drain_commands(||q.borrow().front().copied(),|c|view_disposition(c,12),|_|{q.borrow_mut().pop_front();}).unwrap();
  assert_eq!(q.borrow().front(),Some(&key),"Busy cannot consume a physical key");
  drain_commands(||q.borrow().front().copied(),|c|view_disposition(c,0),|_|{q.borrow_mut().pop_front();}).unwrap();
  assert!(q.borrow().is_empty());
  let resize=Command::ViewResize{window:w,generation:0,width:640,height:444};
  assert_eq!(view_disposition(resize,12),Ok(Dispatch::Busy));
  assert_eq!(view_disposition(resize,1),Err(1));
 }
}

#[test]
fn ui_view_key_modifiers_are_engine_encoded_and_text_preserves_shift_caps() {
 use aluminos_input::{Key,KeyState};use routing::view_key_event;
 assert_eq!(view_key_event(Key::Us('a'),KeyState::Pressed,4),(1,65,2,0,0),"Ctrl modifiers survive translation and suppress printable insertion");
 assert_eq!(view_key_event(Key::Us(';'),KeyState::Pressed,1),(1,0,4,':' as u32,0));
 assert_eq!(view_key_event(Key::Us('q'),KeyState::Repeat,2),(1,81,0,'Q' as u32,1));
 assert_eq!(view_key_event(Key::Us('q'),KeyState::Released,3),(0,81,4,'q' as u32,0));
 assert_eq!(view_key_event(Key::Us('q'),KeyState::Pressed,8),(1,81,1,0,0));
 assert_eq!(view_key_event(Key::Us('q'),KeyState::Pressed,16),(1,81,8,0,0));
}

#[test]
fn shell_bounds_admit_only_supported_nonempty_browser_viewports() {
 use routing::{view_content_size, view_content_size_with_title};
 assert_eq!(view_content_size_with_title(640, 50, 50), None);
 assert_eq!(view_content_size_with_title(640, 50, 49), Some((640, 1)));
 for (width,height) in [(0,100),(100,0),(100,31),(100,32),(u32::MAX,100),(100,u32::MAX)] {
  assert_eq!(view_content_size(width,height),None,"unsupported bounds {width}x{height}");
 }
 assert_eq!(view_content_size(1,33),Some((1,1)));
 assert_eq!(view_content_size(8192,8224),Some((8192,8192)));
 assert_eq!(view_content_size(16384,16416),Some((16384,16384)));
}
#[test]
fn preedit_size_preserves_positive_font_api_sizes_without_clamping() {
 for size in [1,7,8,48,49,256,u16::MAX as i32] {assert_eq!(routing::preedit_font_size(size),Some(size as u16));}
 for size in [i32::MIN,-1,0,u16::MAX as i32+1,i32::MAX] {assert_eq!(routing::preedit_font_size(size),None);}
}

#[test]
fn pending_user_keys_grow_past_1024_without_losing_edges() {
 use routing::*;use aluminos_input::{Event,Key,KeyState};use alloc::collections::VecDeque;
 let mut d=aluminos_desktop::Desktop::new(640,480).unwrap();
 let w=d.add_window(aluminos_scene::Rect{x:0,y:40,width:640,height:440},aluminos_scene::Color::rgba(1,2,3,255)).unwrap();
 let mut seat=Seat::new();seat.enable_shell();let mut q=VecDeque::new();seat.focus_view(Some(w),w,&mut q);q.clear();
 let events=(0..700).flat_map(|_|[Event::Key{key:Key::Us('a'),state:KeyState::Pressed},Event::Key{key:Key::Us('a'),state:KeyState::Released}]).collect::<alloc::vec::Vec<_>>();
 seat.batch(&mut d,w,&events,&mut q).unwrap();assert_eq!(q.len(),1400);
 for (index,command) in q.iter().enumerate() {
  assert_eq!(*command,Command::ViewKey{window:Some(w),key:Key::Us('a'),state:if index%2==0 {KeyState::Pressed}else{KeyState::Released},modifiers:0});
 }
}

#[test]
fn shell_focus_handoff_blurs_old_view_before_activating_new_and_skips_duplicates() {
 use routing::{Seat,Command};use alloc::collections::VecDeque;
 let mut desktop=aluminos_desktop::Desktop::new(1024,768).unwrap();
 let primary=desktop.add_window(aluminos_scene::Rect{x:20,y:60,width:400,height:300},aluminos_scene::Color::rgba(0,0,0,255)).unwrap();
 let other=desktop.add_window(aluminos_scene::Rect{x:50,y:100,width:400,height:300},aluminos_scene::Color::rgba(0,0,0,255)).unwrap();
 let mut seat=Seat::new();let mut queue=VecDeque::new();seat.enable_shell();
 seat.focus_view(Some(primary),primary,&mut queue);
 assert_eq!(queue.drain(..).collect::<alloc::vec::Vec<_>>(),[Command::ViewFocus{window:Some(primary),active:true}]);
 for (old,new) in [(Some(primary),None),(None,Some(other)),(Some(other),Some(primary))] {
  seat.focus_view(new,primary,&mut queue);seat.focus_view(new,primary,&mut queue);
  assert_eq!(queue.drain(..).collect::<alloc::vec::Vec<_>>(),[Command::ViewFocus{window:old,active:false},Command::ViewFocus{window:new,active:true}]);
  assert_eq!(seat.active_view(),Some(new));
 }
 seat.focus_view(None,primary,&mut queue);queue.clear();
 seat.composition_focus(Some(other),primary,&mut queue);
 assert!(queue.is_empty());assert_eq!(seat.active_view(),Some(None));
 seat.focus_view(Some(other),primary,&mut queue);queue.clear();
 seat.composition_focus(Some(primary),primary,&mut queue);
 assert_eq!(queue.into_iter().collect::<alloc::vec::Vec<_>>(),[Command::ViewFocus{window:Some(other),active:false},Command::ViewFocus{window:Some(primary),active:true}]);
}

#[test]
fn superseding_output_keeps_pending_keys_and_retries_every_current_viewport() {
 use routing::*;
 use aluminos_scene::{Color,Rect};
 use aluminos_input::{Key,KeyState};
 use alloc::collections::VecDeque;
 let mut d=aluminos_desktop::Desktop::new(1024,768).unwrap();
 let a=d.add_window(Rect{x:0,y:0,width:900,height:700},Color::rgba(1,2,3,255)).unwrap();
 let b=d.add_window(Rect{x:10,y:10,width:720,height:520},Color::rgba(1,2,3,255)).unwrap();
 let key=Command::ViewKey{window:Some(b),key:Key::Us('x'),state:KeyState::Pressed,modifiers:0};
 let focus=Command::Focus(true);
 let old=Command::ViewResize{window:b,generation:0,width:720,height:484};
 let new=[Command::ViewResize{window:a,generation:0,width:640,height:444},Command::ViewResize{window:b,generation:0,width:640,height:444}];
 let mut q=VecDeque::from([focus,key,old]);let mut seat=Seat::new();seat.enable_shell();
 seat.replace_output_commands(&mut q,new);
 assert_eq!(q,VecDeque::from([focus,key,new[0],new[1]]));
 q.pop_front();q.pop_front();
 drain_commands(||q.front().copied(),|c|view_disposition(c,12),|_|panic!("Busy resized producer retired")).unwrap();
 seat.replace_output_commands(&mut q,new);
 assert_eq!(q,VecDeque::from(new));
}

#[test]
fn mode_view_resize_busy_is_retryable_but_malformed_and_primary_resize_stay_strict() {
 use routing::*;use core::cell::RefCell;
 let mut d=aluminos_desktop::Desktop::new(640,480).unwrap();
 let w=d.add_window(aluminos_scene::Rect{x:0,y:0,width:640,height:480},aluminos_scene::Color::rgba(0,0,0,255)).unwrap();
 let resize=Command::ViewResize{window:w,generation:0,width:640,height:444};
 let q=RefCell::new(alloc::collections::VecDeque::from([resize]));
 drain_commands(||q.borrow().front().copied(),|c|view_disposition(c,12),|_|panic!("Busy resized producer retired")).unwrap();
 assert_eq!(q.borrow().front(),Some(&resize));
 drain_commands(||q.borrow().front().copied(),|c|view_disposition(c,0),|_|{q.borrow_mut().pop_front();}).unwrap();
 assert!(q.borrow().is_empty());
 for status in [1,2,7,13] {assert_eq!(view_disposition(resize,status),Err(status));}
 let early = Command::Pointer{kind:2,x:42,y:10,button:0,buttons:0,modifiers:0};
 let pending = core::cell::Cell::new(Some(early));
 drain_commands(||pending.get(),|cmd|view_disposition(cmd,7),|_|panic!("unadmitted input retired")).unwrap();
 drain_commands(||pending.get(),|cmd|view_disposition(cmd,0),|_|pending.set(None)).unwrap();
 assert!(pending.get().is_none());
 assert_eq!(view_disposition(Command::Resize{width:640,height:444},12),Err(12));
}

#[test]
fn unsupported_output_drains_reports_releases_state_and_resumes_without_stale_input() {
 use routing::*;use aluminos_input::{Axis,Button,Event,Key,KeyState};
 use alloc::collections::VecDeque;
 let mut d=aluminos_desktop::Desktop::new(640,480).unwrap();
 let w=d.add_window(aluminos_scene::Rect{x:0,y:40,width:640,height:440},aluminos_scene::Color::rgba(1,2,3,255)).unwrap();
 let mut seat=Seat::new();seat.enable_shell();let mut q=VecDeque::new();
 seat.focus_view(Some(w),w,&mut q);
 seat.batch(&mut d,w,&[Event::Absolute{axis:Axis::X,position:16384},Event::Absolute{axis:Axis::Y,position:32768},
  Event::Key{key:Key::LeftControl,state:KeyState::Pressed},Event::Button{button:Button::Primary,pressed:true}],&mut q).unwrap();
 seat.focus_view(None,w,&mut q); // Native title moved focus after modifier press.
 // An accepted frontend task has already been removed from this owner queue;
 // only not-yet-adopted commands are disposable here.
 q.clear();q.push_back(Command::ViewKey{window:Some(w),key:Key::Us('z'),state:KeyState::Pressed,modifiers:4});
 seat.suspend_output(&mut q);d.reset_pointer().unwrap();
 assert!(!q.iter().any(|c|matches!(c,Command::ViewKey{key:Key::Us('z'),..})));
 assert!(q.iter().any(|c|matches!(c,Command::ViewPointer{window:Some(target),kind:1,buttons:0,..} if *target==w)));
 assert!(q.iter().any(|c|matches!(c,Command::ViewKey{window:Some(target),key:Key::LeftControl,state:KeyState::Released,modifiers:0} if *target==w)));
 let releases=q.clone();let bounds=d.bounds(w);
 seat.suspend_output(&mut q);assert_eq!(q,releases,"repeated suspension cannot discard undelivered releases");
 seat.batch(&mut d,w,&[Event::Absolute{axis:Axis::X,position:65535},Event::Absolute{axis:Axis::Y,position:65535},
  Event::Button{button:Button::Primary,pressed:false},Event::Key{key:Key::LeftShift,state:KeyState::Pressed},
  Event::Key{key:Key::Us('x'),state:KeyState::Pressed},Event::Resynchronize],&mut q).unwrap();
 assert_eq!(q,releases);assert_eq!(d.pointer(),None);assert_eq!(d.bounds(w),bounds);
 let resize=Command::ViewResize{window:w,generation:0,width:640,height:404};seat.replace_output_commands(&mut q,[resize]);
 assert!(q.iter().any(|c|matches!(c,Command::ViewPointer{kind:1,..})),"Busy release survives same-size resume");
 assert_eq!(q.back(),Some(&resize));q.clear();
 seat.batch(&mut d,w,&[Event::Key{key:Key::Us('a'),state:KeyState::Pressed}],&mut q).unwrap();
 assert_eq!(q.pop_front(),Some(Command::ViewKey{window:None,key:Key::Us('a'),state:KeyState::Pressed,modifiers:0}));
 seat.batch(&mut d,w,&[Event::Absolute{axis:Axis::X,position:32768}],&mut q).unwrap();assert_eq!(d.pointer(),None);
 seat.batch(&mut d,w,&[Event::Absolute{axis:Axis::Y,position:32768}],&mut q).unwrap();assert!(d.pointer().is_some());
 assert_eq!(d.pointer_capture(),None);assert_eq!(d.bounds(w),bounds);
}

#[test]
fn suspension_preserves_queued_releases_and_focus_already_reflected_in_seat_state() {
 use routing::*;use aluminos_input::{Axis,Button,Event,Key,KeyState};use alloc::collections::VecDeque;
 let mut d=aluminos_desktop::Desktop::new(640,480).unwrap();
 let w=d.add_window(aluminos_scene::Rect{x:0,y:40,width:640,height:440},aluminos_scene::Color::rgba(1,2,3,255)).unwrap();
 let mut seat=Seat::new();seat.enable_shell();let mut q=VecDeque::new();seat.focus_view(Some(w),w,&mut q);q.clear();
 seat.batch(&mut d,w,&[Event::Absolute{axis:Axis::X,position:16384},Event::Absolute{axis:Axis::Y,position:32768},
  Event::Key{key:Key::LeftControl,state:KeyState::Pressed},Event::Button{button:Button::Primary,pressed:true}],&mut q).unwrap();
 q.clear(); // Press commands were adopted; their physical releases are not yet.
 seat.batch(&mut d,w,&[Event::Key{key:Key::LeftControl,state:KeyState::Released},Event::Button{button:Button::Primary,pressed:false}],&mut q).unwrap();
 seat.focus_view(None,w,&mut q);
 let required=q.iter().copied().filter(|command|matches!(command,Command::ViewKey{state:KeyState::Released,..}|Command::ViewPointer{kind:1,..}|Command::ViewFocus{..})).collect::<alloc::vec::Vec<_>>();
 assert_eq!(required.len(),4);
 seat.suspend_output(&mut q);
 for command in required {assert!(q.contains(&command),"lost not-yet-delivered release/focus: {command:?}");}


}

#[cfg(test)]
mod switching;

#[cfg(test)]
use routing as browser_input;
#[cfg(test)]
mod state_switching;

#[test]
fn stale_resize_pointer_is_rejected_but_held_input_can_drain() {
    use routing::{Command,pointer_matches_configure};
    let command=Command::ViewPointer{window:None,configure:7,kind:0,x:1,y:2,button:1,buttons:1,modifiers:0,dx:0,dy:0};
    assert!(pointer_matches_configure(command,7));
    assert!(!pointer_matches_configure(command,8));
    for kind in [0,2,4,5,6] {
        let mut stale=command;
        if let Command::ViewPointer{kind:field,..}=&mut stale {*field=kind;}
        assert!(!pointer_matches_configure(stale,8));
    }
    for kind in [1,3] {
        let mut release=command;
        if let Command::ViewPointer{kind:field,..}=&mut release {*field=kind;}
        assert!(pointer_matches_configure(release,8));
    }
}

#[cfg(test)]
mod surface_tests {
    use super::routing::{Seat,Command};
    use alloc::collections::VecDeque;
    use aluminos_desktop::Desktop;
    use aluminos_input::{Axis,Button,Event,Key,KeyState};
    use aluminos_scene::{Color,Frame,Rect};
    fn point(x:u32,y:u32)->[Event;2] {[
        Event::Absolute{axis:Axis::X,position:((x*65535+511)/1023)as u16},
        Event::Absolute{axis:Axis::Y,position:((y*65535+383)/767)as u16}]}
    #[test]
    fn removing_a_captured_surface_releases_buttons_before_blur() {
        let mut d = Desktop::new(1024, 768).unwrap();
        let w = d.add_window(Rect { x: 100, y: 100, width: 400, height: 300 }, Color::rgba(0,0,0,255)).unwrap();
        d.set_decoration(w, 9, 17, Frame::new(400,300,1600).unwrap().freeze().unwrap(),
            vec![(104, Rect { x: 40, y: 0, width: 300, height: 36 })]).unwrap();
        let mut seat = Seat::new();
        seat.enable_shell();
        let mut q = VecDeque::new();
        seat.batch(&mut d, w, &point(160,115), &mut q).unwrap();
        seat.batch(&mut d, w, &[Event::Button { button: Button::Primary, pressed: true }], &mut q).unwrap();
        q.clear();
        seat.retain_surfaces(&[9], &mut q);
        assert!(q.is_empty());
        seat.retain_surfaces(&[], &mut q);
        assert!(matches!(q.pop_front(), Some(Command::SurfacePointer { view: 9, kind: 1, buttons: 0, .. })));
        assert!(matches!(q.pop_front(), Some(Command::SurfacePointer { view: 9, kind: 3, .. })));
        assert_eq!(q.pop_front(), Some(Command::SurfaceFocus { view: 9, active: false }));
        assert_eq!(seat.active_surface(), None);
        seat.retain_surfaces(&[], &mut q);
        assert!(q.is_empty());
    }
    #[test]
    fn decoration_input_is_local_generation_bound_and_balanced_on_output_loss() {
        let mut d=Desktop::new(1024,768).unwrap();
        let w=d.add_window(Rect{x:100,y:100,width:400,height:300},Color::rgba(0,0,0,255)).unwrap();
        d.set_decoration(w,9,17,Frame::new(400,300,1600).unwrap().freeze().unwrap(),
            vec![(100,Rect{x:0,y:0,width:400,height:36}),(104,Rect{x:40,y:0,width:300,height:36})]).unwrap();
        let mut seat=Seat::new();seat.enable_shell();let mut q=VecDeque::new();
        seat.batch(&mut d,w,&point(160,115),&mut q).unwrap();q.clear();
        seat.batch(&mut d,w,&[Event::Button{button:Button::Primary,pressed:true}],&mut q).unwrap();
        assert!(q.iter().any(|e|matches!(e,Command::SurfacePointer{view:9,configure:17,kind:0,x:60,y:15,..})));
        assert_eq!(d.pointer_capture(),None);
        assert_eq!(seat.active_surface(),Some(9));
        seat.composition_focus(Some(w),w,&mut q);
        assert_eq!(seat.active_surface(),Some(9),"metadata cannot steal an editor's keyboard focus");
        seat.batch(&mut d,w,&[Event::Key{key:Key::Us('a'),state:KeyState::Pressed}],&mut q).unwrap();
        assert!(matches!(q.back(),Some(Command::SurfaceKey{view:9,key:Key::Us('a'),..})));
        q.clear();seat.suspend_output(&mut q);
        assert_eq!(q.iter().filter(|e|matches!(e,Command::SurfacePointer{view:9,kind:1,button:1,buttons:0,..})).count(),1);
        q.clear();seat.suspend_output(&mut q);assert!(q.is_empty());
    }
    #[test]
    fn popup_grab_routes_local_input_and_consumes_dismissal_pairs() {
        use aluminos_desktop::PopupParent;
        let mut d=Desktop::new(1024,768).unwrap();
        let w=d.add_window(Rect{x:100,y:100,width:400,height:300},Color::rgba(0,0,0,255)).unwrap();
        let mut seat=Seat::new();seat.enable_shell();let mut q=VecDeque::new();
        seat.focus_view(Some(w),w,&mut q);
        let show=|d:&mut Desktop| {
            d.open_popup(40,PopupParent::Window(w),Rect{x:300,y:60,width:0,height:0},200,100,12).unwrap();
            d.ready_popup(40);d.publish_popup(40,12,Frame::new(200,100,800).unwrap().freeze().unwrap()).unwrap();
        };
        show(&mut d);seat.batch(&mut d,w,&point(450,180),&mut q).unwrap();q.clear();
        seat.batch(&mut d,w,&[Event::Button{button:Button::Primary,pressed:true},Event::Button{button:Button::Primary,pressed:false}],&mut q).unwrap();
        assert!(q.iter().any(|e|matches!(e,Command::SurfacePointer{view:40,configure:12,kind:0,x:50,y:20,..})));
        assert_eq!(d.pointer_capture(),None);assert_eq!(seat.active_surface(),Some(40));
        q.clear();seat.batch(&mut d,w,&[Event::Key{key:Key::Escape,state:KeyState::Pressed},Event::Key{key:Key::Escape,state:KeyState::Released}],&mut q).unwrap();
        assert_eq!(d.active_popup(), Some(40));
        assert_eq!(q.into_iter().collect::<Vec<_>>(), vec![
            Command::SurfaceKey { view: 40, key: Key::Escape, state: KeyState::Pressed, modifiers: 0 },
            Command::SurfaceKey { view: 40, key: Key::Escape, state: KeyState::Released, modifiers: 0 },
        ]);
        let mut q = VecDeque::new();
        d.dismiss_popup(40).unwrap();
        seat.batch(&mut d,w,&[],&mut q).unwrap();
        assert_eq!(seat.active_surface(), None);
        show(&mut d);seat.batch(&mut d,w,&point(150,180),&mut q).unwrap();q.clear();
        seat.batch(&mut d,w,&[Event::Button{button:Button::Secondary,pressed:true},Event::Button{button:Button::Secondary,pressed:false}],&mut q).unwrap();
        assert_eq!(d.active_popup(),None);
        assert!(!q.iter().any(|e|matches!(e,Command::SurfacePointer{kind:0,..}|Command::ViewPointer{kind:0,..})),"outside dismissal must not click through");
    }
    #[test]
    fn title_drag_moves_retained_surface_without_a_js_command() {
        let mut d=Desktop::new(1024,768).unwrap();
        let w=d.add_window(Rect{x:100,y:100,width:400,height:300},Color::rgba(0,0,0,255)).unwrap();
        d.set_decoration(w,9,17,Frame::new(400,300,1600).unwrap().freeze().unwrap(),
            vec![(100,Rect{x:0,y:0,width:400,height:36})]).unwrap();
        let mut seat=Seat::new();seat.enable_shell();let mut q=VecDeque::new();
        seat.batch(&mut d,w,&point(120,115),&mut q).unwrap();q.clear();
        seat.batch(&mut d,w,&[Event::Button{button:Button::Primary,pressed:true}],&mut q).unwrap();
        assert!(q.iter().all(|e| matches!(e, Command::ViewFocus { .. } | Command::SurfaceFocus { .. })));
        q.clear();
        seat.batch(&mut d,w,&point(200,170),&mut q).unwrap();
        assert_eq!(d.input_bounds(w),Some(Rect{x:180,y:155,width:400,height:300}));
        assert!(q.is_empty(),"native movement must not depend on dispatching JS");
    }
}
