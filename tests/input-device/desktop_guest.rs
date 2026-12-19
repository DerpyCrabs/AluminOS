#[path="../../kernel/src/input_guest.rs"] mod input_guest;
use aluminos_input::{Axis,Button,Event,InputSink,Key,KeyState};
fn motion(x:u32,y:u32)->[Event;2] {
 [Event::Absolute{axis:Axis::X,position:((x*65535+511)/1023) as u16},Event::Absolute{axis:Axis::Y,position:((y*65535+383)/767) as u16}]
}
fn button(pressed:bool)->Event{Event::Button{button:Button::Primary,pressed}}
fn key(c:char,state:KeyState)->Event{Event::Key{key:Key::Us(c),state}}
fn gesture(s:&mut input_guest::State){
 s.batch(&motion(500,255));s.batch(&[button(true)]);s.batch(&motion(620,335));s.batch(&[button(false)]);
 s.batch(&motion(984,616));s.batch(&[button(true)]);s.batch(&motion(864,536));s.batch(&[button(false)]);
 s.batch(&motion(620,335));
}
fn text(s:&mut input_guest::State){for c in ['a','b'] {s.batch(&[key(c,KeyState::Pressed),key(c,KeyState::Released)]);}}
#[test] fn actual_native_reports_update_final_scene_and_keyboard_evidence(){
 let mut s=input_guest::State::new().unwrap();assert!(!s.complete());gesture(&mut s);assert!(s.pointer_settled());assert!(!s.complete());text(&mut s);assert!(s.complete());
 let f=s.render();let p=|x:usize,y:usize|{let o=y*f.stride()+4*x;&f.bytes()[o..o+4]};
 assert_eq!(p(700,400),[238,241,246,255]);assert_eq!(p(620,335),[0,0,0,255]);assert_eq!(p(450,300),[225,231,240,255]);
 assert_eq!(p(900,400),[24,28,38,255]);assert_eq!(p(700,550),[24,28,38,255]);assert_eq!(p(859,531),[60,86,140,255]);
}
#[test] fn wrong_order_lost_reports_and_missing_releases_never_complete(){
 let mut s=input_guest::State::new().unwrap();text(&mut s);gesture(&mut s);assert!(!s.complete());
 let mut s=input_guest::State::new().unwrap();gesture(&mut s);s.batch(&[key('a',KeyState::Pressed),key('b',KeyState::Pressed)]);assert!(!s.complete());
 let mut s=input_guest::State::new().unwrap();gesture(&mut s);text(&mut s);s.batch(&[Event::Resynchronize]);assert!(!s.complete());
}
#[test] fn pointer_release_and_ordered_key_releases_are_required(){
 let mut s=input_guest::State::new().unwrap();
 s.batch(&motion(500,255));s.batch(&[button(true)]);s.batch(&motion(620,335));text(&mut s);
 assert!(!s.complete(),"pointer capture remains live");
 let mut s=input_guest::State::new().unwrap();gesture(&mut s);
 s.batch(&[key('a',KeyState::Pressed),key('b',KeyState::Pressed),key('b',KeyState::Released),key('a',KeyState::Released)]);
 assert!(!s.complete(),"reordered releases cannot satisfy acknowledged sequence");
}

#[test] fn original_drag_only_sequence_is_not_resize_evidence(){
 let mut s=input_guest::State::new().unwrap();
 s.batch(&motion(500,255));s.batch(&[button(true)]);s.batch(&motion(620,335));s.batch(&[button(false)]);text(&mut s);
 assert!(!s.complete());
}

#[test]
fn native_keys_close_to_previous_window_and_reopen_retained_geometry() {
 let mut s=input_guest::State::new().unwrap();gesture(&mut s);
 s.batch(&[key('a',KeyState::Pressed),key('a',KeyState::Released)]);
 let f=s.render();let n=400*f.stride()+700*4;
 assert_eq!(&f.bytes()[n..n+4],&[24,28,38,255],"closed window exposes desktop");
 s.batch(&[key('b',KeyState::Pressed),key('b',KeyState::Released)]);
 assert!(s.complete());
 let f=s.render();let n=400*f.stride()+700*4;
 assert_eq!(&f.bytes()[n..n+4],&[238,241,246,255],"reopened resized body");
}
