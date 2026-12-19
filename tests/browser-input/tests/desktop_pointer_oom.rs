//! Compose actual Seat routing with a real allocation-rejected Desktop press.
extern crate alloc;
use aluminos_browser_input_tests::derpl_bridge;
#[allow(dead_code)]
#[path="../../../kernel/src/desktop_input.rs"]
mod routing;
#[path="../../../ui/desktop/tests/support/fault_allocator.rs"]
mod allocator;
use allocator::{ACTIVE,FAIL_AT,CALLS};
use aluminos_desktop::Desktop;
use aluminos_input::{Axis,Button,Event};
use aluminos_scene::{Color,Frame,Rect};
use routing::{Command,Seat};
use std::collections::VecDeque;
#[test]
fn actual_desktop_oom_press_cannot_publish_seat_focus_or_an_unpaired_click() {
    let mut d=Desktop::new(320,240).unwrap();
    let a=d.add_window(Rect{x:0,y:40,width:200,height:190},Color::rgba(10,200,30,255)).unwrap();
    let b=d.add_window(Rect{x:100,y:60,width:210,height:180},Color::rgba(200,20,30,255)).unwrap();
    let mut shell=Frame::new(320,240,1280).unwrap();for p in shell.bytes_mut().chunks_exact_mut(4){p.copy_from_slice(&[80,40,120,255]);}
    d.set_shell_content(shell.freeze().unwrap()).unwrap();d.set_shell_interactive_regions(vec![Rect{x:120,y:100,width:40,height:40}]).unwrap();d.focus_window(b).unwrap();
    let mut seat=Seat::new();seat.enable_shell();let mut commands=VecDeque::with_capacity(64);seat.focus_view(Some(b),a,&mut commands);
    let point=[Event::Absolute{axis:Axis::X,position:((50*65535+159)/319) as u16},Event::Absolute{axis:Axis::Y,position:((150*65535+119)/239) as u16}];
    seat.batch(&mut d,a,&point,&mut commands).unwrap();commands.clear();
    let mut output=Frame::new(320,240,1280).unwrap();d.render_pending(&mut output).unwrap();let before=output.bytes().to_vec();let order:Vec<_>=d.ordered_window_ids().collect();
    let down=Event::Button{button:Button::Primary,pressed:true};let up=Event::Button{button:Button::Primary,pressed:false};
    // The native command queue is pre-reserved. The first real allocation is
    // Desktop's prospective shell-mask reserve inside the lower-body press.
    FAIL_AT.with(|v|v.set(1));CALLS.with(|v|v.set(0));ACTIVE.with(|v|v.set(true));
    let result=seat.batch(&mut d,a,&[down],&mut commands);ACTIVE.with(|v|v.set(false));
    assert!(result.is_ok());assert_eq!(CALLS.with(|v|v.get()),1,"fault must reach actual Desktop preparation, not command-queue admission");
    eprintln!("actual Desktop press reserve rejected: allocations=1 desktop_focus={:?} seat_focus={:?} commands={commands:?}",d.focused(),seat.active_view());
    assert_eq!(d.focused(),Some(b));assert_eq!(d.ordered_window_ids().collect::<Vec<_>>(),order);assert_eq!(d.pointer_capture(),None);
    assert!(commands.is_empty(),"Seat published commands for a Desktop-rejected click: {commands:?}");assert_eq!(seat.active_view(),Some(Some(b)));
    assert!(d.render_pending(&mut output).unwrap().is_empty());assert!(output.bytes()==before);
    // No Down reached a frontend, so its physical Up must not invent one.
    seat.batch(&mut d,a,&[up],&mut commands).unwrap();assert!(commands.is_empty());
    // Fresh admission succeeds and delivers a complete pair. The Up still
    // belongs to A after an independent real Desktop focus raise back to B.
    seat.batch(&mut d,a,&[down],&mut commands).unwrap();assert_eq!(d.focused(),Some(a));assert_eq!(seat.active_view(),Some(Some(a)));
    assert_eq!(commands.iter().filter(|c|matches!(c,Command::ViewPointer{window:Some(id),kind:0,button:1,buttons:1,..}if *id==a)).count(),1);
    assert!(commands.iter().any(|c|matches!(c,Command::ViewFocus{window:Some(id),active:true}if *id==a)));commands.clear();
    d.focus_window(b).unwrap();seat.batch(&mut d,a,&[up],&mut commands).unwrap();
    assert_eq!(commands.iter().filter(|c|matches!(c,Command::ViewPointer{window:Some(id),kind:1,button:1,buttons:0,..}if *id==a)).count(),1);
    assert!(commands.iter().all(|c|!matches!(c,Command::ViewPointer{kind:0,..})),"release created a phantom Down");
}
