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
#[test]
fn opaque_shell_canvas_is_masked_around_visible_browser_bodies() {
 let mut d=Desktop::new(128,96).unwrap();
 let w=d.add_window(Rect{x:10,y:10,width:100,height:80},Color::rgba(10,200,30,255)).unwrap();
 let mut overlay=Frame::new(128,96,512).unwrap();
 for (i,p) in overlay.bytes_mut().chunks_exact_mut(4).enumerate(){
  let (x,y)=(i%128,i/128);
  let _=(x,y);p.copy_from_slice(&[80,40,120,255]);
 }
 d.set_shell_content(overlay.freeze().unwrap()).unwrap();
 d.focus_window(w).unwrap(); // native title is independent of the root shell
 let mut f=Frame::new(128,96,512).unwrap();d.render_pending(&mut f).unwrap();
 assert_eq!(&f.bytes()[20*512+20*4..20*512+20*4+4],&[60,86,140,255]);
 assert_eq!(&f.bytes()[60*512+20*4..60*512+20*4+4],&[10,200,30,255]);
 assert_eq!(d.direct_body(w),None,"overlay requires retained composition");
 assert!(d.render_pending(&mut f).unwrap().is_empty());
}
#[test]
fn shell_mask_keeps_upper_title_over_lower_body_and_tracks_focus() {
 let mut d=Desktop::new(160,140).unwrap();
 let low=d.add_window(Rect{x:0,y:0,width:140,height:130},Color::rgba(10,200,30,255)).unwrap();
 d.add_window(Rect{x:40,y:50,width:100,height:80},Color::rgba(30,40,210,255)).unwrap();
 let mut shell=Frame::new(160,140,640).unwrap();
 for p in shell.bytes_mut().chunks_exact_mut(4){p.copy_from_slice(&[80,40,120,255]);}
 d.set_shell_content(shell.freeze().unwrap()).unwrap();
 let mut f=Frame::new(160,140,640).unwrap();d.render(&mut f);
 let px=|f:&Frame,x:usize,y:usize|{let i=y*f.stride()+x*4;f.bytes()[i..i+4].to_vec()};
 assert_eq!(px(&f,20,60),[10,200,30,255]);
 assert_eq!(px(&f,50,60),[60,86,140,255],"upper native title covers lower body");
 assert_eq!(px(&f,50,100),[30,40,210,255]);
 d.focus_window(low).unwrap();d.render(&mut f);
 assert_eq!(px(&f,50,60),[10,200,30,255],"new top body excludes old shell title");
}
#[test]
fn native_bgra_shell_regions_preserve_channel_order_and_promoted_popup() {
 use aluminos_scene::PixelFormat;
 let mut d=Desktop::new(160,140).unwrap();
 d.add_window(Rect{x:0,y:0,width:140,height:130},Color::rgba(10,200,30,255)).unwrap();
 let mut shell=Frame::new_with_format(160,140,652,PixelFormat::Bgra8Premultiplied).unwrap();
 for y in 0..140 {for x in 0..160 {let i=y*652+x*4;shell.bytes_mut()[i..i+4].copy_from_slice(&[120,40,80,255]);}}
 d.set_shell_content(shell.freeze().unwrap()).unwrap();
 d.set_shell_interactive_regions(vec![Rect{x:20,y:50,width:80,height:50}]).unwrap();
 let mut f=Frame::new(160,140,640).unwrap();d.render_pending(&mut f).unwrap();
 let p=|x:usize,y:usize|{let i=y*f.stride()+x*4;&f.bytes()[i..i+4]};
 assert_eq!(p(10,10),[60,86,140,255]);assert_eq!(p(30,60),[80,40,120,255]);
 assert_eq!(p(110,60),[10,200,30,255]);
}
#[test]
fn shell_input_regions_are_memory_backed_and_keep_coordinate_validation() {
 let mut d=Desktop::new(320,240).unwrap();
 let regions=(0..130).map(|i|Rect{x:(i%65)*4,y:40+(i/65)*4,width:3,height:3}).collect::<Vec<_>>();
 d.set_shell_interactive_regions(regions.clone()).unwrap();
 for r in &regions {assert!(d.shell_interactive_hit(aluminos_scene::Point{x:r.x,y:r.y}));}
 assert!(!d.shell_interactive_hit(aluminos_scene::Point{x:319,y:239}));
 assert!(d.set_shell_interactive_regions(vec![Rect{x:319,y:239,width:2,height:1}]).is_err());
 for r in &regions {assert!(d.shell_interactive_hit(aluminos_scene::Point{x:r.x,y:r.y}));}
}
#[test]
fn body_attestation_rejects_white_and_unregistered_occlusion_without_palette_assumptions() {
 let mut d=Desktop::new(160,140).unwrap();
 let w=d.add_window(Rect{x:10,y:10,width:140,height:120},Color::rgba(255,255,255,255)).unwrap();
 let mut body=Frame::new(140,84,560).unwrap();
 for y in 0..84 {for x in 0..140 {let i=y*560+x*4;body.bytes_mut()[i..i+4].copy_from_slice(if x<70{&[49,134,255,255]}else{&[252,65,61,255]});}}
 d.set_content(w,body.freeze().unwrap()).unwrap();let mut frame=Frame::new(160,140,640).unwrap();d.render_pending(&mut frame).unwrap();
 let p=d.body_proof(w,&frame).unwrap();assert!(p.nonuniform);assert_eq!(p.source,p.output);
 let mut white=Frame::new(160,140,640).unwrap();for p in white.bytes_mut().chunks_exact_mut(4){p.copy_from_slice(&[255;4]);}
 let p=d.body_proof(w,&white).unwrap();assert_ne!(p.source,p.output,"blank output cannot pass because title/DOM is ready");
 let n=46*640+10*4;frame.bytes_mut()[n..n+4].copy_from_slice(&[0,0,0,255]);let p=d.body_proof(w,&frame).unwrap();assert_ne!(p.source,p.output,"unregistered occlusion changes a sampled source pixel");
 d.set_shell_interactive_regions(vec![Rect{x:10,y:46,width:20,height:20}]).unwrap();d.invalidate_all();d.render_pending(&mut frame).unwrap();
 let p=d.body_proof(w,&frame).unwrap();assert_eq!(p.source,p.output,"registered UI region is excluded from browser proof");
}
#[test]
fn shell_retains_cropped_oversized_backing_store_after_mode_shrink() {
 let mut d=Desktop::new(80,64).unwrap();
 let mut padded=Frame::new(128,96,512).unwrap();
 for y in 0..96 {for x in 0..128 {let i=y*512+x*4;padded.bytes_mut()[i..i+4].copy_from_slice(&[x as u8,y as u8,120,255]);}}
 d.set_shell_content(padded.freeze().unwrap()).expect("Ladybird keeps padded stores during live resize");
 let mut f=Frame::new(80,64,320).unwrap();d.render_pending(&mut f).unwrap();
 assert_eq!(&f.bytes()[63*320+79*4..63*320+79*4+4],&[79,63,120,255]);
 assert!(d.set_shell_content(Frame::new(79,64,316).unwrap().freeze().unwrap()).is_err());
}

#[test]
fn suspension_cancels_native_drag_without_changing_retained_geometry() {
 use aluminos_input::{Axis,Button,Event,InputSink};
 let mut d=Desktop::new(640,480).unwrap();
 let w=d.add_window(Rect{x:20,y:60,width:400,height:300},Color::rgba(1,2,3,255)).unwrap();
 let at=|x:u32,y:u32|[Event::Absolute{axis:Axis::X,position:(x*65535/639) as u16},Event::Absolute{axis:Axis::Y,position:(y*65535/479) as u16}];
 d.batch(&at(100,75));d.batch(&[Event::Button{button:Button::Primary,pressed:true}]);
 assert_eq!(d.pointer_capture(),Some(w));let bounds=d.bounds(w);let focus=d.focused();
 d.reset_pointer().unwrap();assert_eq!(d.pointer(),None);assert_eq!(d.pointer_capture(),None);
 d.batch(&[Event::Absolute{axis:Axis::X,position:65535}]);assert_eq!(d.pointer(),None);
 d.batch(&[Event::Absolute{axis:Axis::Y,position:65535}]);
 d.batch(&[Event::Button{button:Button::Primary,pressed:false}]);
 assert_eq!(d.bounds(w),bounds);assert_eq!(d.focused(),focus);
 let mut frame=Frame::new(640,480,2560).unwrap();d.render_pending(&mut frame).unwrap();
}
