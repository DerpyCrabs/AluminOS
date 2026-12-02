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
    configures: alloc::collections::BTreeMap<u64, Configure>, next_configure:u64,
    display:Display,shell_revision:u64,preedit:Option<()>,invalidations:usize,
}
impl State {
    fn invalidate_preedit(&mut self) {self.invalidations+=1;}
}
include!(concat!(env!("OUT_DIR"),"/route_input.rs"));
fn fixture(count:usize,cursor:bool)->(State,Seat,VecDeque<Command>) {
    let mut desktop=Desktop::new(640,480).unwrap();let mut registry=Registry::new(1);
    for _ in 0..count {registry.create(&mut desktop,WindowRole::Browser,Rect{x:10,y:40,width:400,height:300},Color::rgba(1,2,3,255)).unwrap();}
    let window=desktop.focused().unwrap();let mut seat=Seat::new();seat.enable_shell();let mut q=VecDeque::new();seat.focus_view(Some(window),window,&mut q);q.clear();
    (State{desktop,window_registry:registry,window,shell_view:Some(2),configures:Default::default(),next_configure:0,display:Display{independent_cursor:cursor,moves:0},shell_revision:1,preedit:Some(()),invalidations:0},seat,q)
}
fn key(key:Key)->Event {Event::Key{key,state:KeyState::Pressed}}
#[test]
fn actual_route_focus_change_revises_clears_preedit_and_redraws_with_cursor_plane() {
    for cursor in [false,true] {
        let (mut state,mut seat,mut q)=fixture(2,cursor);let original=state.desktop.focused();
        assert!(state.route_input(&mut seat,&[key(Key::LeftAlt),key(Key::Tab)],&mut q).unwrap());
        assert_ne!(state.desktop.focused(),original);assert_eq!(state.shell_revision,2);
        assert_eq!(state.preedit,None);assert_eq!(state.invalidations,1);
        assert_eq!(state.display.moves,usize::from(cursor));
    }
}
#[test]
fn actual_route_marks_round_trip_gesture_damage_despite_unchanged_final_focus() {
    let (mut state,mut seat,mut q)=fixture(2,true);let original=state.desktop.focused();
    assert!(state.route_input(&mut seat,&[key(Key::LeftAlt),key(Key::Tab),Event::Key{key:Key::Tab,state:KeyState::Repeat}],&mut q).unwrap());
    assert_eq!(state.desktop.focused(),original);assert_eq!(state.shell_revision,2);
}
#[test]
fn actual_route_ordinary_keys_preserve_revision_preedit_and_no_redraw() {
    let (mut state,mut seat,mut q)=fixture(1,true);
    assert!(!state.route_input(&mut seat,&[key(Key::Us('x'))],&mut q).unwrap());
    assert_eq!(state.shell_revision,1);assert!(state.preedit.is_some());
}

#[test]
fn actual_route_switch_damage_bypasses_single_body_cursor_fastpath() {
    let (mut state,mut seat,mut q)=fixture(1,true);
    assert!(state.desktop.direct_body(state.window).is_some());
    assert!(state.route_input(&mut seat,&[key(Key::LeftAlt),key(Key::Tab)],&mut q).unwrap());
    assert_eq!(state.shell_revision,2);assert_eq!(state.preedit,None);
}

#[test]
fn workspace_chords_move_the_window_and_consume_the_digit_until_release() {
    let (mut state, mut seat, mut pending) = fixture(2, false);
    let window = state.window;
    let release = |key| Event::Key { key, state: KeyState::Released };
    let digit = Key::Us('3');
    let move_keys = [key(Key::LeftMeta), key(Key::RightShift), key(digit),
        release(Key::RightShift), release(Key::LeftMeta), release(digit)];
    state.route_input(&mut seat, &move_keys, &mut pending).unwrap();
    assert_eq!(state.desktop.window_workspace(window), Some(3));
    assert_eq!(state.desktop.active_workspace(0), 3);
    assert_eq!(state.desktop.focused(), Some(window));
    assert_eq!(state.desktop.input_window_ids().count(), 1);
    assert!(!pending.iter().any(|command| matches!(command,
        Command::ViewKey { key: Key::Us('3'), .. } | Command::SurfaceKey { key: Key::Us('3'), .. })));

    let return_keys = [key(Key::LeftMeta), key(Key::Us('1')), release(Key::Us('1')), release(Key::LeftMeta)];
    state.route_input(&mut seat, &return_keys, &mut pending).unwrap();
    assert_eq!(state.desktop.workspace_count(0), 3);
    assert_eq!(state.desktop.input_bounds(window), None);
    assert_ne!(state.desktop.focused(), Some(window));
}

#[test]
fn directional_focus_uses_distance_from_the_axis_and_consumes_arrow_release() {
    let (mut state, mut seat, mut pending) = fixture(1, false);
    let bounds = Rect { x: 420, y: 120, width: 120, height: 100 };
    let color = Color::rgba(1, 2, 3, 255);
    let chosen = state.window_registry.create(&mut state.desktop, WindowRole::Browser, bounds, color).unwrap();
    state.window_registry.create(&mut state.desktop, WindowRole::Browser, Rect { y: 330, ..bounds }, color).unwrap();
    state.desktop.focus_window(state.window).unwrap();
    let release = |key| Event::Key { key, state: KeyState::Released };
    state.route_input(&mut seat, &[key(Key::LeftMeta), key(Key::Right), release(Key::LeftMeta), release(Key::Right)], &mut pending).unwrap();
    assert_eq!(state.desktop.focused(), state.window_registry.window(chosen));
    assert!(!pending.iter().any(|cmd| matches!(cmd, Command::ViewKey { key: Key::Right, .. })));
}

#[test]
fn escape_redraws_restored_drag_geometry_without_waiting_for_more_pointer_input() {
    use aluminos_input::{Axis, Button};
    let (mut state, mut seat, mut pending) = fixture(1, true);
    let bounds = state.desktop.bounds(state.window).unwrap();
    let strip = aluminos_scene::Frame::new(bounds.width, bounds.height, bounds.width as usize * 4).unwrap().freeze().unwrap();
    state.desktop.set_decoration(state.window, 9, 1, strip, vec![(100, Rect {
        x: 0, y: 0, width: bounds.width, height: 36,
    })]).unwrap();
    let point = |x, y| [
        Event::Absolute { axis: Axis::X, position: x },
        Event::Absolute { axis: Axis::Y, position: y },
    ];
    let view = state.window_registry.live().next().unwrap().1.0;
    state.configures.insert(view, Configure { generation: 1, applied: 0, bounds,
        pending: true, reflow: false, maximize: None, fullscreen: None });
    state.route_input(&mut seat, &point(2048, 8192), &mut pending).unwrap();
    state.route_input(&mut seat, &[Event::Button { button: Button::Primary, pressed: true }], &mut pending).unwrap();
    state.route_input(&mut seat, &point(8192, 16384), &mut pending).unwrap();
    assert_ne!(state.desktop.bounds(state.window), Some(bounds));
    assert_eq!(Some(state.configures[&view].bounds), state.desktop.bounds(state.window));
    assert!(state.route_input(&mut seat, &[key(Key::Escape)], &mut pending).unwrap());
    assert_eq!(state.desktop.bounds(state.window), Some(bounds));
    assert_eq!(state.configures[&view].bounds, bounds);
}
