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
