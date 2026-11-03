use aluminos_desktop::{Desktop,WindowId};
use aluminos_scene::{Color,Frame,Image,Rect};
struct Overlay {view:u64,x:i32,y:i32,width:u32,frame:Image}
struct State {desktop:Desktop,preedit:Option<Overlay>,shell_view:Option<u64>,viewport:Option<(Rect,Option<WindowId>)>}
impl State {
    fn preedit_viewport(&self,_:u64)->Option<(Rect,Option<WindowId>)> {self.viewport}
}
include!(concat!(env!("OUT_DIR"),"/preedit_scene.rs"));
fn image(w:u32,h:u32,c:[u8;4])->Image {
    let mut f=Frame::new(w,h,w as usize*4).unwrap();for p in f.bytes_mut().chunks_exact_mut(4) {p.copy_from_slice(&c);}f.freeze().unwrap()
}
fn pixel(f:&Frame,x:usize,y:usize)->[u8;4] {f.bytes()[y*f.stride()+x*4..y*f.stride()+x*4+4].try_into().unwrap()}
#[test]
fn actual_preedit_publication_clips_to_unoccluded_body_and_clears_on_view_loss() {
    let mut desktop=Desktop::new(160,120).unwrap();let viewport=Rect{x:10,y:46,width:100,height:64};
    let w=desktop.add_window(Rect{x:10,y:10,width:100,height:100},Color::rgba(0,0,0,255)).unwrap();
    desktop.set_content(w,image(100,64,[10,20,30,255])).unwrap();
    desktop.add_window(Rect{x:25,y:40,width:80,height:70},Color::rgba(70,80,90,255)).unwrap();
    let mut s=State{desktop,preedit:Some(Overlay{view:1,x:0,y:0,width:30,frame:image(40,8,[0,0,0,255])}),shell_view:Some(2),viewport:Some((viewport,Some(w)))};
    s.refresh_preedit_scene().unwrap();let mut out=Frame::new(160,120,640).unwrap();s.desktop.render_pending(&mut out).unwrap();
    assert_eq!(pixel(&out,10,46),[0,0,0,255]);assert_ne!(pixel(&out,25,46),[0,0,0,255]);
    s.viewport=None;s.refresh_preedit_scene().unwrap();s.desktop.render_pending(&mut out).unwrap();assert_eq!(pixel(&out,10,46),[10,20,30,255]);
}
#[test]
fn actual_shell_preedit_uses_displayed_interactive_regions_and_crop_width() {
    let mut desktop=Desktop::new(160,120).unwrap();let viewport=Rect{x:0,y:0,width:160,height:120};
    desktop.set_shell_interactive_regions(vec![Rect{x:5,y:0,width:20,height:10}]).unwrap();
    let mut s=State{desktop,preedit:Some(Overlay{view:2,x:0,y:0,width:12,frame:image(30,8,[255,255,255,255])}),shell_view:Some(2),viewport:Some((viewport,None))};
    s.refresh_preedit_scene().unwrap();let mut out=Frame::new(160,120,640).unwrap();s.desktop.render_pending(&mut out).unwrap();
    assert_eq!(pixel(&out,4,2),[24,28,38,255]);assert_eq!(pixel(&out,5,2),[255,255,255,255]);assert_eq!(pixel(&out,12,2),[24,28,38,255]);
    s.preedit=None;s.refresh_preedit_scene().unwrap();s.desktop.render_pending(&mut out).unwrap();assert_eq!(pixel(&out,5,2),[24,28,38,255]);
}
