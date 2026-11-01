//! Production no-work composition cost and overlay-cache correctness.
use aluminos_desktop::Desktop;
use aluminos_scene::{Color,Frame,Image,Rect};
use std::{alloc::{GlobalAlloc,Layout,System},cell::Cell};
thread_local! {
    static CHECK:Cell<usize>=const{Cell::new(0)};
    static ACTIVE:Cell<bool>=const{Cell::new(false)};
    static REJECT:Cell<bool>=const{Cell::new(false)};
    static CALLS:Cell<usize>=const{Cell::new(0)};
    static BYTES:Cell<usize>=const{Cell::new(0)};
}
struct Allocator;
fn reject(size:usize)->bool {
    if !ACTIVE.try_with(Cell::get).unwrap_or(false) {return false;}
    CALLS.with(|v|v.set(v.get()+1));BYTES.with(|v|v.set(v.get()+size));REJECT.with(Cell::get)
}
// SAFETY: exact System forwarding; rejection returns null with unchanged layout.
unsafe impl GlobalAlloc for Allocator {
    unsafe fn alloc(&self,l:Layout)->*mut u8 {if reject(l.size()){core::ptr::null_mut()}else{unsafe{System.alloc(l)}}}
    unsafe fn realloc(&self,p:*mut u8,l:Layout,n:usize)->*mut u8 {if reject(n){core::ptr::null_mut()}else{unsafe{System.realloc(p,l,n)}}}
    unsafe fn dealloc(&self,p:*mut u8,l:Layout){unsafe{System.dealloc(p,l)}}
}
#[global_allocator] static ALLOCATOR:Allocator=Allocator;
fn arm(reject:bool) {CALLS.with(|v|v.set(0));BYTES.with(|v|v.set(0));REJECT.with(|v|v.set(reject));ACTIVE.with(|v|v.set(true));}
fn disarm()->(usize,usize) {ACTIVE.with(|v|v.set(false));(CALLS.with(Cell::get),BYTES.with(Cell::get))}
fn image(width:u32,height:u32,pixel:[u8;4])->Image {
    let mut frame=Frame::new(width,height,width as usize*4).unwrap();
    for p in frame.bytes_mut().chunks_exact_mut(4) {p.copy_from_slice(&pixel);}
    frame.freeze().unwrap()
}
fn populated()->(Desktop,Frame) {
    let mut d=Desktop::new(320,240).unwrap();
    let a=d.add_window(Rect{x:0,y:40,width:200,height:190},Color::rgba(20,200,30,255)).unwrap();
    let b=d.add_window(Rect{x:100,y:60,width:210,height:180},Color::rgba(200,20,30,255)).unwrap();
    d.set_content(a,image(200,154,[20,200,30,255])).unwrap();
    d.set_content(b,image(210,144,[200,20,30,255])).unwrap();
    d.set_shell_content(image(320,240,[80,40,120,255])).unwrap();
    d.set_shell_interactive_regions(vec![Rect{x:120,y:100,width:40,height:40}]).unwrap();
    let mut output=Frame::new(320,240,1280).unwrap();d.render_pending(&mut output).unwrap();(d,output)
}
#[test]
fn clean_flush_does_not_rebuild_overlay_metadata() {
    let (mut d,mut frame)=populated();let before=frame.bytes().to_vec();
    arm(false);let result=d.render_pending(&mut frame);let (calls,bytes)=disarm();
    eprintln!("clean overlay flush allocations={calls} requested_bytes={bytes}");
    assert!(result.unwrap().is_empty());assert_eq!(frame.bytes(),before);
    assert_eq!((calls,bytes),(0,0),"no geometry/damage changed since successful publication");
}
#[test]
fn clean_flush_succeeds_when_metadata_allocator_is_exhausted() {
    let (mut d,mut frame)=populated();let before=frame.bytes().to_vec();
    arm(true);let result=d.render_pending(&mut frame);let counts=disarm();
    assert!(result.is_ok(),"no-work composition failed: {result:?}, allocations={counts:?}");
    assert!(result.unwrap().is_empty());assert_eq!(counts,(0,0));assert_eq!(frame.bytes(),before);
}

// Force existing geometry preparation with unchanged bounds *after* capturing
// pending output. Keep the current producer image, including its old extent
// while output growth awaits a fresh producer frame.
fn check_fresh_mask(d:&mut Desktop,frame:&mut Frame) {
    d.render_pending(frame).unwrap();
    let id=d.ordered_window_ids().next().unwrap();
    d.set_bounds(id,d.bounds(id).unwrap()).unwrap();
    let mut fresh=Frame::new(frame.width(),frame.height(),frame.stride()).unwrap();d.render(&mut fresh);
    let stage=CHECK.with(|v|{v.set(v.get()+1);v.get()});
    if let Some(i)=frame.bytes().iter().zip(fresh.bytes()).position(|(a,b)|a!=b) {panic!("fresh mask stage={stage} first difference x={} y={} actual={} expected={}",(i%frame.stride())/4,i/frame.stride(),frame.bytes()[i],fresh.bytes()[i]);}
    d.render_pending(frame).unwrap();
}
#[test]
fn geometry_popup_content_and_pointer_changes_match_fresh_masks() {
    use aluminos_input::{Axis,Button,Event,InputSink};
    let (mut d,mut frame)=populated();let ids:Vec<_>=d.ordered_window_ids().collect();
    d.set_bounds(ids[0],Rect{x:10,y:42,width:180,height:170}).unwrap();check_fresh_mask(&mut d,&mut frame);
    d.focus_window(ids[0]).unwrap();check_fresh_mask(&mut d,&mut frame);
    d.set_shell_interactive_regions(Vec::new()).unwrap();check_fresh_mask(&mut d,&mut frame);
    d.set_shell_interactive_regions(vec![Rect{x:80,y:110,width:70,height:40}]).unwrap();check_fresh_mask(&mut d,&mut frame);
    d.set_content(ids[1],image(210,144,[30,180,200,255])).unwrap();check_fresh_mask(&mut d,&mut frame);
    let shell=image(320,240,[90,60,140,255]);d.set_shell_content(shell.clone()).unwrap();check_fresh_mask(&mut d,&mut frame);
    let third=d.add_window(Rect{x:210,y:35,width:100,height:100},Color::rgba(180,90,30,255)).unwrap();check_fresh_mask(&mut d,&mut frame);
    d.remove_window(third).unwrap();check_fresh_mask(&mut d,&mut frame);
    // Actual native button/axis path: body focus, title capture, drag, release.
    let point=|x:u32,y:u32| [Event::Absolute{axis:Axis::X,position:((x*65535+159)/319) as u16},Event::Absolute{axis:Axis::Y,position:((y*65535+119)/239) as u16}];
    for events in [point(50,50).to_vec(),vec![Event::Button{button:Button::Primary,pressed:true}],point(70,60).to_vec(),vec![Event::Button{button:Button::Primary,pressed:false}],vec![Event::Resynchronize]] {
        d.batch(&events);check_fresh_mask(&mut d,&mut frame);
    }
    d.resize_output(280,210).unwrap();frame=Frame::new(280,210,1120).unwrap();check_fresh_mask(&mut d,&mut frame);
    d.resize_output(320,240).unwrap();frame=Frame::new(320,240,1280).unwrap();check_fresh_mask(&mut d,&mut frame);
    d.clear_shell_content().unwrap();d.render_pending(&mut frame).unwrap();
    arm(true);let empty=d.render_pending(&mut frame);let counts=disarm();assert!(empty.unwrap().is_empty());assert_eq!(counts,(0,0));
    d.set_shell_content(shell.clone()).unwrap();check_fresh_mask(&mut d,&mut frame);
}
#[test]
fn failed_geometry_refresh_remains_dirty_until_successful_retry() {
    use aluminos_desktop::Error;
    let (mut d,mut frame)=populated();let id=d.ordered_window_ids().next().unwrap();
    // The geometry mutator already has a non-transactional error boundary.
    // Keep full damage pending to isolate cache retry, not change that policy.
    d.invalidate_all();
    arm(true);let changed=d.set_bounds(id,Rect{x:10,y:42,width:180,height:170});disarm();assert_eq!(changed,Err(Error::NoSpace));
    arm(true);let retry=d.render_pending(&mut frame);let counts=disarm();assert_eq!(retry,Err(Error::NoSpace));assert_eq!(counts,(1,16),"dirty preparation was silently skipped");
    check_fresh_mask(&mut d,&mut frame);
    arm(true);let clean=d.render_pending(&mut frame);let counts=disarm();assert!(clean.unwrap().is_empty());assert_eq!(counts,(0,0));
}
#[test]
fn clean_and_pixel_only_flushes_preserve_surface_storage_and_reader_ownership() {
    use aluminos_scene::{PixelFormat,SurfaceError,SurfacePool};
    let mut d=Desktop::new(320,240).unwrap();let mut pool=SurfacePool::new(2);
    let window=d.add_window(Rect{x:0,y:40,width:320,height:200},Color::rgba(20,200,30,255)).unwrap();
    let body=pool.create(320,164,1280,PixelFormat::Rgba8Premultiplied).unwrap();
    let body_pointer=pool.begin_write(body).unwrap().bytes().as_ptr();pool.finish_write(body).unwrap();
    let shell=pool.create(320,240,1280,PixelFormat::Rgba8Premultiplied).unwrap();
    let frame=pool.begin_write(shell).unwrap();let shell_pointer=frame.bytes().as_ptr();for p in frame.bytes_mut().chunks_exact_mut(4) {p.copy_from_slice(&[80,40,120,255]);}pool.finish_write(shell).unwrap();
    d.set_content(window,pool.image(body).unwrap()).unwrap();d.set_shell_content(pool.image(shell).unwrap()).unwrap();
    d.set_shell_interactive_regions(vec![Rect{x:120,y:100,width:40,height:40}]).unwrap();
    let mut output=Frame::new(320,240,1280).unwrap();d.render_pending(&mut output).unwrap();let before=output.bytes().to_vec();
    for _ in 0..3 {arm(true);let empty=d.render_pending(&mut output);let counts=disarm();assert!(empty.unwrap().is_empty());assert_eq!(counts,(0,0));}
    let area=Rect{x:120,y:100,width:4,height:4};d.invalidate(area);
    arm(false);let damage=d.render_pending(&mut output);let counts=disarm();assert_eq!(damage.unwrap(),vec![area]);
    eprintln!("pixel-only overlay composition allocations={} requested_bytes={}",counts.0,counts.1);
    assert_eq!(output.bytes(),before);assert_eq!(pool.begin_write(body).unwrap_err(),SurfaceError::RetainedReaders);assert_eq!(pool.begin_write(shell).unwrap_err(),SurfaceError::RetainedReaders);
    d.clear_shell_content().unwrap();assert_eq!(pool.begin_write(shell).unwrap().bytes().as_ptr(),shell_pointer);pool.finish_write(shell).unwrap();
    d.remove_window(window).unwrap();assert_eq!(pool.begin_write(body).unwrap().bytes().as_ptr(),body_pointer);
}
#[test]
fn pixel_only_composition_keeps_exact_damage_and_pixels() {
    let (mut d,mut output)=populated();let before=output.bytes().to_vec();
    let area=Rect{x:120,y:100,width:4,height:4};d.invalidate(area);
    arm(false);let damage=d.render_pending(&mut output);let counts=disarm();
    eprintln!("two-view pixel-only composition allocations={} requested_bytes={}",counts.0,counts.1);
    assert_eq!(damage.unwrap(),vec![area]);assert_eq!(output.bytes(),before);
}
