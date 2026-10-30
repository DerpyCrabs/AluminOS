use aluminos_desktop::Desktop;
use aluminos_scene::{Color,Frame,Rect};
#[test]
fn output_mode_change_reflows_windows_and_invalidates_new_viewport() {
 let mut d=Desktop::new(1024,768).unwrap();
 let w=d.add_window(Rect{x:600,y:500,width:400,height:250},Color::rgba(10,200,30,255)).unwrap();
 d.set_resizable(w,true).unwrap();d.focus_window(w).unwrap();
 let changed=d.resize_output(640,480).unwrap();
 assert_eq!(changed,vec![(w,Rect{x:240,y:230,width:400,height:250})]);
 assert_eq!(d.focused(),Some(w));
 let mut f=Frame::new(640,480,2560).unwrap();
 assert_eq!(d.render_pending(&mut f).unwrap(),vec![Rect{x:0,y:0,width:640,height:480}]);
 assert_eq!(&f.bytes()[0..4],&[24,28,38,255]);
 assert!(d.resize_output(640,480).unwrap().is_empty());
 assert!(d.render_pending(&mut f).unwrap().is_empty());
 d.resize_output(1280,720).unwrap();
 let mut f=Frame::new(1280,720,5120).unwrap();d.render_pending(&mut f).unwrap();
 let n=719*f.stride()+1279*4;assert_eq!(&f.bytes()[n..n+4],&[24,28,38,255]);
}
#[test]
fn shrinking_below_window_size_keeps_title_body_and_handle_consistent() {
 let mut d=Desktop::new(1024,768).unwrap();
 let w=d.add_window(Rect{x:80,y:40,width:900,height:700},Color::rgba(10,200,30,255)).unwrap();
 d.set_resizable(w,true).unwrap();d.resize_output(640,480).unwrap();
 assert_eq!(d.bounds(w),Some(Rect{x:0,y:0,width:640,height:480}));
 let mut f=Frame::new(640,480,2560).unwrap();d.render_pending(&mut f).unwrap();
 let p=|x:usize,y:usize|{let i=y*f.stride()+x*4;&f.bytes()[i..i+4]};
 assert_eq!(p(639,35),[60,86,140,255]);
 assert_eq!(p(639,36),[10,200,30,255]);assert_eq!(p(631,471),[60,86,140,255]);
 assert!(d.resize_output(0,480).is_err());assert_eq!(d.bounds(w).unwrap().width,640);
}
