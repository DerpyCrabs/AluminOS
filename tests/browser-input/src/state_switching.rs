use alloc::collections::VecDeque;
use aluminos_desktop::{Desktop,WindowId,shell::{Registry,WindowRole}};
use aluminos_input::{Event,Key,KeyState};
use aluminos_scene::{Color,Rect};
use crate::browser_input::{Seat,Command};
struct Display {independent_cursor:bool,moves:usize}
impl Display {
    fn cursor_plane(&self)->bool {self.independent_cursor}
    fn move_cursor(&mut self,_:Option<(u32,u32)>)->Result<(),()> {self.moves+=1;Ok(())}
}
struct State {
    desktop:Desktop,window_registry:Registry,window:WindowId,shell_view:Option<u64>,
    display:Display,shell_revision:u64,preedit:Option<()>,refreshes:usize,invalidations:usize,
}
impl State {
    fn invalidate_preedit(&mut self) {self.invalidations+=1;}
    fn refresh_chrome(&mut self)->Result<(),()> {self.refreshes+=1;Ok(())}
}
include!(concat!(env!("OUT_DIR"),"/route_input.rs"));
fn fixture(count:usize,cursor:bool)->(State,Seat,VecDeque<Command>) {
    let mut desktop=Desktop::new(640,480).unwrap();let mut registry=Registry::new(1);
    for _ in 0..count {registry.create(&mut desktop,WindowRole::Browser,Rect{x:10,y:40,width:400,height:300},Color::rgba(1,2,3,255)).unwrap();}
    let window=desktop.focused().unwrap();let mut seat=Seat::new();seat.enable_shell();let mut q=VecDeque::new();seat.focus_view(Some(window),window,&mut q);q.clear();
    (State{desktop,window_registry:registry,window,shell_view:Some(2),display:Display{independent_cursor:cursor,moves:0},shell_revision:1,preedit:Some(()),refreshes:0,invalidations:0},seat,q)
}
fn key(key:Key)->Event {Event::Key{key,state:KeyState::Pressed}}
#[test]
fn actual_route_focus_change_revises_clears_preedit_and_redraws_with_cursor_plane() {
    for cursor in [false,true] {
        let (mut state,mut seat,mut q)=fixture(2,cursor);let original=state.desktop.focused();
        assert!(state.route_input(&mut seat,&[key(Key::LeftAlt),key(Key::Tab)],&mut q).unwrap());
        assert_ne!(state.desktop.focused(),original);assert_eq!(state.shell_revision,2);
        assert_eq!(state.preedit,None);assert_eq!((state.refreshes,state.invalidations),(1,1));
        assert_eq!(state.display.moves,usize::from(cursor));
    }
}
#[test]
fn actual_route_marks_round_trip_gesture_damage_despite_unchanged_final_focus() {
    let (mut state,mut seat,mut q)=fixture(2,true);let original=state.desktop.focused();
    assert!(state.route_input(&mut seat,&[key(Key::LeftAlt),key(Key::Tab),Event::Key{key:Key::Tab,state:KeyState::Repeat}],&mut q).unwrap());
    assert_eq!(state.desktop.focused(),original);assert_eq!(state.shell_revision,2);assert_eq!(state.refreshes,1);
}
#[test]
fn actual_route_ordinary_keys_preserve_revision_preedit_and_no_redraw() {
    let (mut state,mut seat,mut q)=fixture(1,true);
    assert!(!state.route_input(&mut seat,&[key(Key::Us('x'))],&mut q).unwrap());
    assert_eq!(state.shell_revision,1);assert!(state.preedit.is_some());assert_eq!(state.refreshes,0);
}

#[test]
fn actual_route_switch_damage_bypasses_single_body_cursor_fastpath() {
    let (mut state,mut seat,mut q)=fixture(1,true);
    assert!(state.desktop.direct_body(state.window).is_some());
    assert!(state.route_input(&mut seat,&[key(Key::LeftAlt),key(Key::Tab)],&mut q).unwrap());
    assert_eq!(state.shell_revision,2);assert_eq!(state.preedit,None);
}
