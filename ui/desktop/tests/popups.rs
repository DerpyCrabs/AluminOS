use aluminos_desktop::{Desktop,PopupParent};
use aluminos_scene::{Color,Frame,Point,Rect};
fn rect(x:i32,y:i32,width:u32,height:u32)->Rect {Rect{x,y,width,height}}
fn image(w:u32,h:u32)->aluminos_scene::Image {let mut f=Frame::new(w,h,w as usize*4).unwrap();for p in f.bytes_mut().chunks_exact_mut(4) {p.copy_from_slice(&[9,19,229,255]);}f.freeze().unwrap()}
#[test]
fn publication_moves_pixels_and_input_without_repainting_and_escapes_parent_clip() {
 let mut d=Desktop::new(800,600).unwrap();let w=d.add_window(rect(100,100,200,180),Color::rgba(0,0,0,255)).unwrap();
 d.open_popup(30,PopupParent::Window(w),rect(180,70,0,0),200,90,7).unwrap();
 assert_eq!(d.popup_capture_configure(30),Some(u64::MAX));
 assert!(!d.publish_popup(30,7,image(200,90)).unwrap(),"blank frame before DOM is not a menu");
 d.ready_popup(30);assert_eq!(d.popup_capture_configure(30),Some(7));
 assert!(!d.publish_popup(30,u64::MAX,image(200,90)).unwrap(),"late blank frame retains its capture token");
 assert_eq!(d.popup_hit(Point{x:400,y:200}),None,"no input before pixels");
 assert!(!d.publish_popup(30,6,image(200,90)).unwrap());
 assert!(!d.publish_popup(30,7,image(199,90)).unwrap());
 assert!(d.publish_popup(30,7,image(200,90)).unwrap());
 assert_eq!(d.popup_hit(Point{x:400,y:200}),Some(30));
 let mut f=Frame::new(800,600,3200).unwrap();d.render_pending(&mut f).unwrap();
 assert_eq!(&f.bytes()[200*3200+400*4..200*3200+400*4+4],&[9,19,229,255]);
 d.set_bounds(w,rect(200,200,200,180)).unwrap();d.render_pending(&mut f).unwrap();
 assert_eq!(d.popup_bounds(30),Some(rect(380,270,200,90)));
 assert_eq!(d.popup_hit(Point{x:400,y:200}),None);
 assert_eq!(d.popup_hit(Point{x:500,y:300}),Some(30));
 assert_eq!(&f.bytes()[300*3200+500*4..300*3200+500*4+4],&[9,19,229,255]);
 d.remove_window(w).unwrap();assert_eq!(d.active_popup(),None);
 assert!(!d.publish_popup(30,7,image(200,90)).unwrap(),"late frame cannot resurrect a retired menu");
}
#[test]
fn children_dismissal_edge_constraints_and_replacement() {
 let mut d=Desktop::new(800,600).unwrap();let w=d.add_window(rect(600,400,190,180),Color::rgba(0,0,0,255)).unwrap();
 d.open_popup(20,PopupParent::Window(w),rect(180,150,0,0),200,160,1).unwrap();d.ready_popup(20);
 assert_eq!(d.popup_bounds(20),Some(rect(580,390,200,160)));
 d.publish_popup(20,1,image(200,160)).unwrap();
 d.open_popup(21,PopupParent::Surface(20),rect(200,10,0,0),200,80,1).unwrap();d.ready_popup(21);
 d.publish_popup(21,1,image(200,80)).unwrap();
 assert_eq!(d.active_popup(),Some(21));d.dismiss_popup(21).unwrap();assert_eq!(d.active_popup(),Some(20));
 d.open_popup(22,PopupParent::Window(w),rect(0,0,0,0),100,80,1).unwrap();d.ready_popup(22);
 assert_eq!(d.popup_views().collect::<Vec<_>>(),vec![22]);
 d.publish_popup(22,1,image(100,80)).unwrap();d.resize_output(640,480).unwrap();
 let b=d.popup_bounds(22).unwrap();assert!(b.x>=0 && b.y>=0 && b.x+b.width as i32<=640 && b.y+b.height as i32<=480);
 let other=d.add_window(rect(10,10,100,100),Color::rgba(0,0,0,255)).unwrap();d.focus_window(other).unwrap();assert_eq!(d.active_popup(),None);
}

#[test]
fn desktop_menu_and_focus_retirement_repaint_outside_window_bounds() {
 let mut d=Desktop::new(800,600).unwrap();
 let w=d.add_window(rect(10,10,100,100),Color::rgba(0,0,0,255)).unwrap();
 d.open_popup(50,PopupParent::Desktop,rect(500,400,0,0),200,100,1).unwrap();d.ready_popup(50);
 d.publish_popup(50,1,image(200,100)).unwrap();
 let mut f=Frame::new(800,600,3200).unwrap();d.render_pending(&mut f).unwrap();
 assert_eq!(&f.bytes()[450*3200+550*4..450*3200+550*4+4],&[9,19,229,255]);
 d.focus_window(w).unwrap();d.render_pending(&mut f).unwrap();
 assert_ne!(&f.bytes()[450*3200+550*4..450*3200+550*4+4],&[9,19,229,255]);
 d.open_popup(51,PopupParent::Desktop,rect(0,0,0,0),700,100,1).unwrap();d.ready_popup(51);
 d.publish_popup(51,1,image(700,100)).unwrap();d.resize_output(640,480).unwrap();
 assert_eq!(d.active_popup(),None,"retire a viewport which no longer fits");
}

#[path="support/fault_allocator.rs"]
mod allocator;
#[test]
fn refused_dismissal_preserves_published_pixels_and_input() {
 let mut d=Desktop::new(800,600).unwrap();
 d.open_popup(50,PopupParent::Desktop,rect(500,400,0,0),200,100,1).unwrap();d.ready_popup(50);
 d.publish_popup(50,1,image(200,100)).unwrap();
 let mut f=Frame::new(800,600,3200).unwrap();d.render_pending(&mut f).unwrap();let before=f.bytes().to_vec();
 allocator::CALLS.with(|v|v.set(0));allocator::FAIL_AT.with(|v|v.set(1));allocator::ACTIVE.with(|v|v.set(true));
 let result=d.dismiss_popups();allocator::ACTIVE.with(|v|v.set(false));
 assert_eq!(result,Err(aluminos_desktop::Error::NoSpace));
 assert_eq!(d.active_popup(),Some(50));assert_eq!(d.popup_hit(Point{x:550,y:450}),Some(50));
 assert!(d.render_pending(&mut f).unwrap().is_empty());assert_eq!(f.bytes(),before);
 d.dismiss_popups().unwrap();d.render_pending(&mut f).unwrap();assert_ne!(f.bytes(),before);
}

#[test]
fn noninteractive_osd_preserves_popup_grab_and_pointer_target() {
    let mut desktop = Desktop::new(800, 600).unwrap();
    let anchor = rect(20, 20, 0, 0);
    desktop.open_popup(10, PopupParent::Desktop, anchor, 80, 60, 1).unwrap();
    desktop.ready_popup(10);
    desktop.publish_popup(10, 1, image(80, 60)).unwrap();
    desktop.open_overlay(11, anchor, 120, 80, 1, false).unwrap();
    desktop.ready_popup(11);
    desktop.publish_popup(11, 1, image(120, 80)).unwrap();
    assert_eq!(desktop.active_popup(), Some(10));
    assert_eq!(desktop.popup_hit(Point { x: 21, y: 21 }), Some(10));
    assert_eq!(desktop.popup_hit(Point { x: 130, y: 21 }), None);
    desktop.dismiss_popup(11).unwrap();
    assert_eq!(desktop.active_popup(), Some(10));
}

#[test]
fn blackout_covers_only_its_display_and_releases_input_on_removal() {
    let mut desktop = Desktop::new(600, 240).unwrap();
    let left = rect(0, 0, 300, 240);
    let right = rect(300, 0, 300, 240);
    desktop.configure_outputs(&[left, right]).unwrap();
    desktop.open_blackout(81, 1).unwrap();
    assert!(desktop.open_blackout(82, 1).is_err());
    desktop.ready_popup(81);
    desktop.publish_popup(81, 1, image(300, 240)).unwrap();
    desktop.open_popup(83, PopupParent::Desktop, rect(310, 5, 0, 0), 40, 20, 1).unwrap();
    desktop.ready_popup(83);
    desktop.publish_popup(83, 1, image(40, 20)).unwrap();
    let covered = Point { x: 311, y: 6 };
    assert_eq!(desktop.popup_hit(covered), Some(81));
    assert_eq!(desktop.popup_hit(Point { x: 299, y: 6 }), None);
    desktop.dismiss_popup(81).unwrap();
    assert_eq!(desktop.popup_hit(covered), Some(83));
    desktop.open_blackout(84, 1).unwrap();
    desktop.configure_outputs(&[left]).unwrap();
    assert_eq!(desktop.popup_bounds(84), None);
}

#[test]
fn measured_menu_height_moves_the_grab_only_with_its_new_pixels() {
    let mut desktop = Desktop::new(400, 300).unwrap();
    desktop.open_popup(21, PopupParent::Desktop, rect(40, 280, 0, 0), 180, 160, 1).unwrap();
    desktop.ready_popup(21);
    desktop.publish_popup(21, 1, image(180, 160)).unwrap();
    desktop.request_popup_height(21, 60).unwrap();
    let old_point = Point { x: 60, y: 145 };
    assert_eq!(desktop.popup_hit(old_point), Some(21));
    assert_eq!(desktop.popup_configure(21), Some(1));
    assert!(!desktop.publish_popup(21, 1, image(180, 160)).unwrap());
    assert!(desktop.publish_popup(21, 2, image(180, 60)).unwrap());
    assert_eq!(desktop.popup_hit(old_point), None);
    assert_eq!(desktop.popup_bounds(21), Some(rect(40, 220, 180, 60)));
    assert_eq!(desktop.popup_configure(21), Some(2));
}

#[test]
fn popup_flips_at_the_anchor_output_edge_before_the_adjacent_monitor() {
    let mut desktop = Desktop::new(800, 360).unwrap();
    desktop.configure_outputs(&[rect(0, 0, 400, 300), rect(400, 60, 400, 300)]).unwrap();
    desktop.open_popup(21, PopupParent::Desktop, rect(380, 260, 0, 0), 180, 90, 1).unwrap();
    assert_eq!(desktop.popup_bounds(21), Some(rect(200, 170, 180, 90)));
    desktop.open_popup(22, PopupParent::Desktop, rect(780, 330, 0, 0), 180, 90, 1).unwrap();
    assert_eq!(desktop.popup_bounds(22), Some(rect(600, 240, 180, 90)));
}
