use aluminos_desktop::Desktop;
use aluminos_input::{Axis,Button,Event,InputSink};
use aluminos_scene::{Color,Frame,Rect};
fn motion(d:&mut Desktop,x:u32,y:u32) {
 d.batch(&[Event::Absolute{axis:Axis::X,position:((x*65535+255)/511) as u16},Event::Absolute{axis:Axis::Y,position:((y*65535+191)/383) as u16}]);
}
fn press(d:&mut Desktop,pressed:bool){d.batch(&[Event::Button{button:Button::Primary,pressed}]);}
fn pixel(f:&Frame,x:usize,y:usize)->[u8;4]{let i=y*f.stride()+x*4;f.bytes()[i..i+4].try_into().unwrap()}
#[test]
fn corner_capture_shrinks_and_grows_with_bounded_geometry() {
 let mut d=Desktop::new(512,384).unwrap();
 let w=d.add_window(Rect{x:40,y:50,width:200,height:180},Color::rgba(200,0,0,255)).unwrap();
 d.set_resizable(w,true).unwrap();
 motion(&mut d,236,226);press(&mut d,true);motion(&mut d,176,186);press(&mut d,false);
 assert_eq!(d.bounds(w),Some(Rect{x:40,y:50,width:140,height:140}));
 assert_eq!(d.focused(),Some(w));
 motion(&mut d,176,186);press(&mut d,true);motion(&mut d,511,383);press(&mut d,false);
 assert_eq!(d.bounds(w),Some(Rect{x:40,y:50,width:472,height:334}));
 motion(&mut d,508,380);press(&mut d,true);motion(&mut d,0,0);press(&mut d,false);
 assert_eq!(d.bounds(w),Some(Rect{x:40,y:50,width:64,height:64}));
}
#[test]
fn resized_title_body_and_application_image_share_new_clip() {
 let mut d=Desktop::new(512,384).unwrap();
 let w=d.add_window(Rect{x:40,y:50,width:200,height:180},Color::rgba(200,0,0,255)).unwrap();
 let mut image=Frame::new(250,250,1000).unwrap();for p in image.bytes_mut().chunks_exact_mut(4){p.copy_from_slice(&[0,200,0,255]);}
 d.set_content(w,image.freeze().unwrap()).unwrap();d.set_resizable(w,true).unwrap();
 motion(&mut d,236,226);press(&mut d,true);motion(&mut d,176,186);press(&mut d,false);motion(&mut d,0,0);
 let mut f=Frame::new(512,384,2048).unwrap();d.render(&mut f);
 assert_eq!(pixel(&f,179,70),[60,86,140,255]);
 assert_eq!(pixel(&f,180,70),[24,28,38,255]);
 assert_eq!(pixel(&f,179,170),[0,200,0,255]);
 assert_eq!(pixel(&f,180,170),[24,28,38,255]);
 assert_eq!(pixel(&f,100,189),[0,200,0,255]);
 assert_eq!(pixel(&f,100,190),[24,28,38,255]);
 assert_eq!(pixel(&f,171,181),[60,86,140,255]);
}
#[test]
fn disabled_loss_and_removal_cancel_resize_capture() {
 let mut d=Desktop::new(512,384).unwrap();let original=Rect{x:40,y:50,width:200,height:180};
 let w=d.add_window(original,Color::rgba(200,0,0,255)).unwrap();
 motion(&mut d,236,226);press(&mut d,true);motion(&mut d,176,186);press(&mut d,false);
 assert_eq!(d.bounds(w),Some(original));
 d.set_resizable(w,true).unwrap();motion(&mut d,236,226);press(&mut d,true);
 d.set_resizable(w,false).unwrap();motion(&mut d,100,100);press(&mut d,false);assert_eq!(d.bounds(w),Some(original));
 d.set_resizable(w,true).unwrap();motion(&mut d,236,226);press(&mut d,true);d.batch(&[Event::Resynchronize]);
 motion(&mut d,100,100);assert_eq!(d.bounds(w),Some(original));
 motion(&mut d,236,226);press(&mut d,true);d.remove_window(w).unwrap();motion(&mut d,100,100);
 assert_eq!(d.bounds(w),None);assert_eq!(d.focused(),None);
}

#[test]
fn resize_handle_stays_reachable_after_title_drag() {
 let mut d=Desktop::new(512,384).unwrap();
 let w=d.add_window(Rect{x:40,y:50,width:200,height:180},Color::rgba(200,0,0,255)).unwrap();
 d.set_resizable(w,true).unwrap();motion(&mut d,60,60);press(&mut d,true);motion(&mut d,511,383);press(&mut d,false);
 assert_eq!(d.bounds(w),Some(Rect{x:312,y:204,width:200,height:180}));
 let clipped=d.add_window(Rect{x:500,y:370,width:100,height:100},Color::rgba(0,0,0,255)).unwrap();
 assert!(d.set_resizable(clipped,true).is_err());
}

#[test]
fn shell_drag_can_cancel_or_snap_to_the_pointer_output() {
    let mut desktop = Desktop::new(512, 384).unwrap();
    let original = Rect { x: 40, y: 50, width: 200, height: 180 };
    let window = desktop.add_window(original, Color::rgba(200, 0, 0, 255)).unwrap();
    let strip = Frame::new(200, 180, 800).unwrap().freeze().unwrap();
    desktop.set_decoration(window, 7, 1, strip,
        vec![(105, Rect { x: 0, y: 0, width: 100, height: 30 })]).unwrap();
    motion(&mut desktop, 60, 60);
    press(&mut desktop, true);
    motion(&mut desktop, 510, 100);
    assert!(desktop.cancel_gesture().unwrap());
    desktop.snap_drag_at_release().unwrap();
    press(&mut desktop, false);
    assert_eq!(desktop.bounds(window), Some(original));

    motion(&mut desktop, 60, 60);
    press(&mut desktop, true);
    motion(&mut desktop, 510, 100);
    desktop.snap_drag_at_release().unwrap();
    press(&mut desktop, false);
    assert_eq!(desktop.bounds(window), Some(Rect { x: 260, y: 8, width: 244, height: 328 }));
}

#[test]
fn dropping_on_workspace_button_moves_group_and_preserves_floating_position() {
    let mut desktop = Desktop::new(512, 384).unwrap();
    let original = Rect { x: 40, y: 50, width: 200, height: 180 };
    let a = desktop.add_window(original, Color::rgba(200, 0, 0, 255)).unwrap();
    let b = desktop.add_window(original, Color::rgba(0, 100, 0, 255)).unwrap();
    desktop.merge_groups(b, a).unwrap();
    let button = Rect { x: 60, y: 350, width: 60, height: 32 };
    desktop.set_shell_interactive_regions(vec![button]).unwrap();
    let mut frame = desktop.capture_shell_frame().unwrap();
    frame.controls.push((0x10002, button));
    let image = Frame::new(512, 384, 2048).unwrap().freeze().unwrap();
    desktop.publish_shell_frame(frame, image).unwrap();
    motion(&mut desktop, 60, 60);
    press(&mut desktop, true);
    motion(&mut desktop, 85, 360);
    let mut preview = desktop.clone();
    assert!(!preview.update_workspace_hover(100).unwrap());
    assert!(!preview.update_workspace_hover(1_800_000_099).unwrap());
    assert!(preview.update_workspace_hover(1_800_000_100).unwrap());
    assert_eq!(preview.active_workspace(0), 2);
    assert_eq!(preview.pointer_capture(), Some(b));
    let mut cancelled = preview.clone();
    assert!(cancelled.cancel_gesture().unwrap());
    assert_eq!(cancelled.window_workspace(b), Some(1));
    preview.snap_drag_at_release().unwrap();
    press(&mut preview, false);
    assert_eq!(preview.input_bounds(b), Some(original));
    assert_eq!(preview.window_workspace(b), Some(2));
    desktop.snap_drag_at_release().unwrap();
    press(&mut desktop, false);
    assert_eq!(desktop.input_window_ids().count(), 0);
    desktop.switch_workspace(0, 2).unwrap();
    assert_eq!(desktop.input_bounds(b), Some(original));
    desktop.select_group_tab(a).unwrap();
    assert_eq!(desktop.input_bounds(a), Some(original));
}

#[test]
fn dragging_selected_tab_detaches_only_that_window_on_release() {
    let mut desktop = Desktop::new(512, 384).unwrap();
    let original = Rect { x: 40, y: 50, width: 180, height: 140 };
    let a = desktop.add_window(original, Color::rgba(100, 0, 0, 255)).unwrap();
    let b = desktop.add_window(original, Color::rgba(0, 100, 0, 255)).unwrap();
    desktop.merge_groups(b, a).unwrap();
    let strip = Frame::new(180, 140, 720).unwrap().freeze().unwrap();
    let tab = Rect { x: 0, y: 0, width: 100, height: 30 };
    desktop.set_decoration(b, 7, 1, strip, vec![(106, tab)]).unwrap();
    motion(&mut desktop, 60, 60);
    press(&mut desktop, true);
    motion(&mut desktop, 280, 160);
    assert_eq!(desktop.window_group(b).unwrap().tabs(), &[a, b]);
    desktop.snap_drag_at_release().unwrap();
    press(&mut desktop, false);
    assert_eq!(desktop.window_group(b).unwrap().tabs(), &[b]);
    assert_eq!(desktop.input_bounds(a), Some(original));
    assert_eq!(desktop.input_bounds(b), Some(Rect { x: 260, y: 150, ..original }));
}

#[test]
fn cancel_drag_from_inactive_tab_restores_selection_and_placement() {
    let mut desktop = Desktop::new(512, 384).unwrap();
    let bounds = Rect { x: 40, y: 50, width: 180, height: 140 };
    let a = desktop.add_window(bounds, Color::rgba(100, 0, 0, 255)).unwrap();
    let b = desktop.add_window(bounds, Color::rgba(0, 100, 0, 255)).unwrap();
    desktop.merge_groups(b, a).unwrap();
    let strip = Frame::new(180, 140, 720).unwrap().freeze().unwrap();
    desktop.set_decoration(b, 7, 1, strip, vec![(105, Rect { x: 0, y: 0, width: 80, height: 30 })]).unwrap();
    motion(&mut desktop, 60, 60);
    press(&mut desktop, true);
    assert_eq!(desktop.pointer_capture(), Some(a));
    motion(&mut desktop, 280, 160);
    assert!(desktop.cancel_gesture().unwrap());
    press(&mut desktop, false);
    assert_eq!(desktop.window_group(a).unwrap().tabs(), &[a, b]);
    assert_eq!(desktop.focused(), Some(b));
    assert_eq!(desktop.input_bounds(b), Some(bounds));
}
