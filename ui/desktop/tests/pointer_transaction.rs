//! Native pointer batches survive allocation rejection without partial publication.
use aluminos_desktop::Desktop;
use aluminos_scene::{Color,Frame,PixelFormat,Rect,SurfaceError,SurfacePool};
use std::{alloc::{GlobalAlloc,Layout,System},cell::Cell,process::Command};
thread_local! {
    static ACTIVE:Cell<bool>=const{Cell::new(false)};
    static FAIL_AT:Cell<usize>=const{Cell::new(0)};
    static CALLS:Cell<usize>=const{Cell::new(0)};
}
struct Allocator;
fn reject()->bool {
    if !ACTIVE.try_with(Cell::get).unwrap_or(false) {return false;}
    CALLS.with(|v|v.set(v.get()+1));FAIL_AT.with(|v|{let n=v.get();if n==0 {false} else {v.set(n-1);n==1}})
}
// SAFETY: exact System forwarding; the chosen allocation alone returns null.
unsafe impl GlobalAlloc for Allocator {
    unsafe fn alloc(&self,l:Layout)->*mut u8 {if reject(){core::ptr::null_mut()}else{unsafe{System.alloc(l)}}}
    unsafe fn realloc(&self,p:*mut u8,l:Layout,n:usize)->*mut u8 {if reject(){core::ptr::null_mut()}else{unsafe{System.realloc(p,l,n)}}}
    unsafe fn dealloc(&self,p:*mut u8,l:Layout){unsafe{System.dealloc(p,l)}}
}
#[global_allocator] static ALLOCATOR:Allocator=Allocator;
fn surface(pool:&mut SurfacePool,w:u32,h:u32,pixel:[u8;4])->(aluminos_scene::SurfaceId,*const u8) {
    let id=pool.create(w,h,w as usize*4,PixelFormat::Rgba8Premultiplied).unwrap();let frame=pool.begin_write(id).unwrap();let ptr=frame.bytes().as_ptr();
    for p in frame.bytes_mut().chunks_exact_mut(4){p.copy_from_slice(&pixel);}pool.finish_write(id).unwrap();(id,ptr)
}
fn motion(x:u32,y:u32)->[aluminos_input::Event;2] {
    use aluminos_input::{Axis,Event};[Event::Absolute{axis:Axis::X,position:((x*65535+159)/319) as u16},Event::Absolute{axis:Axis::Y,position:((y*65535+119)/239) as u16}]
}
fn case(ordinal:usize,mode:&str)->usize {
    use aluminos_input::{Button,Event,InputSink};
    let mut d=Desktop::new(320,240).unwrap();let mut pool=SurfacePool::new(3);
    let a=d.add_window(Rect{x:0,y:40,width:320,height:200},Color::rgba(20,30,40,255)).unwrap();let b=d.add_window(Rect{x:160,y:60,width:150,height:170},Color::rgba(40,50,60,255)).unwrap();
    let (body,body_ptr)=surface(&mut pool,320,164,[10,200,30,255]);let (upper,upper_ptr)=surface(&mut pool,150,134,[200,20,30,255]);let (shell,shell_ptr)=surface(&mut pool,320,240,[80,40,120,255]);
    d.set_content(a,pool.image(body).unwrap()).unwrap();d.set_content(b,pool.image(upper).unwrap()).unwrap();d.focus_window(b).unwrap();d.set_shell_content(pool.image(shell).unwrap()).unwrap();d.set_shell_interactive_regions(vec![Rect{x:120,y:100,width:40,height:40}]).unwrap();
    let down=Event::Button{button:Button::Primary,pressed:true};let up=Event::Button{button:Button::Primary,pressed:false};
    let captured=matches!(mode,"move"|"resize"|"release"|"resync"|"plane");
    if mode=="resize" {d.set_resizable(b,true).unwrap();d.batch(&motion(308,228));}
    else if captured {d.batch(&motion(220,70));}else{d.batch(&motion(50,50));}
    if captured {d.batch(&[down]);assert_eq!(d.pointer_capture(),Some(b));}
    if mode=="plane" {d.set_cursor_plane(true).unwrap();}
    let mut frame=Frame::new(320,240,1280).unwrap();d.render_pending(&mut frame).unwrap();let before=frame.bytes().to_vec();
    let order:Vec<_>=d.ordered_window_ids().collect();let bounds:Vec<_>=order.iter().map(|id|(*id,d.bounds(*id))).collect();let focus=d.focused();let capture=d.pointer_capture();let pointer=d.pointer();
    let full=mode!="resync"&&mode!="plain";if full {d.invalidate_all();}
    let events=match mode {
        "press"=>vec![down],"resync"=>vec![Event::Resynchronize],"resize"=>motion(319,239).to_vec(),"plain"=>motion(90,60).to_vec(),
        "release"=>{let mut v=motion(240,90).to_vec();v.push(up);v},_=>motion(240,90).to_vec(),
    };
    FAIL_AT.with(|v|v.set(ordinal));CALLS.with(|v|v.set(0));ACTIVE.with(|v|v.set(true));let result=std::panic::catch_unwind(std::panic::AssertUnwindSafe(||d.batch(&events)));ACTIVE.with(|v|v.set(false));let calls=CALLS.with(Cell::get);let failed=ordinal!=0&&ordinal<=calls;
    let after_bounds:Vec<_>=order.iter().map(|id|(*id,d.bounds(*id))).collect();let after_focus=d.focused();let after_capture=d.pointer_capture();let after_pointer=d.pointer();let after_order:Vec<_>=d.ordered_window_ids().collect();
    let mut actual=Frame::new(320,240,1280).unwrap();d.render(&mut actual);
    let artifact_root=std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().parent().unwrap().join("target/pointer-transaction");
    let detail=format!("mode={mode} ordinal={ordinal} calls={calls} unwound={} oldbounds={bounds:?} newbounds={after_bounds:?} oldfocus={focus:?} newfocus={after_focus:?} oldcapture={capture:?} newcapture={after_capture:?} oldpointer={pointer:?} newpointer={after_pointer:?} oldorder={order:?} neworder={after_order:?} pixels_same={}",result.is_err(),actual.bytes()==before);
    if result.is_err()||failed {eprintln!("{detail}");}
    if (result.is_err()||failed)&&std::env::current_dir().unwrap().starts_with(&artifact_root) {std::fs::write("before.rgba",&before).unwrap();std::fs::write("after-event.rgba",actual.bytes()).unwrap();std::fs::write("state.txt",&detail).unwrap();}
    assert!(result.is_ok(),"native pointer event panicked: {detail}");
    if failed&&mode!="resync" {
        assert_eq!(after_bounds,bounds);assert_eq!(after_order,order);assert_eq!(after_focus,focus);assert_eq!(after_pointer,pointer);assert_eq!(after_capture,if mode=="release" {None}else{capture});assert!(actual.bytes()==before,"declined event changed pixels");
        let damage=d.render_pending(&mut frame).unwrap();assert_eq!(damage,if full {vec![Rect{x:0,y:0,width:320,height:240}]}else{Vec::new()});assert!(frame.bytes()==before);
        if mode=="press" {d.batch(&[down]);assert_eq!(d.focused(),focus);d.batch(&[up,down]);assert_eq!(d.focused(),Some(a));assert_eq!(d.pointer_capture(),Some(a));}
        else if mode=="release" {d.batch(&[down]);assert_eq!(d.pointer_capture(),Some(b));d.batch(&motion(240,90));}
        else {d.batch(&events);}
    }
    if failed&&mode=="resync" {
        use aluminos_desktop::Error;
        FAIL_AT.with(|v|v.set(1));ACTIVE.with(|v|v.set(true));let retry=d.render_pending(&mut frame);ACTIVE.with(|v|v.set(false));assert_eq!(retry,Err(Error::NoSpace));assert!(frame.bytes()==before);
        FAIL_AT.with(|v|v.set(1));ACTIVE.with(|v|v.set(true));d.batch(&[Event::Resynchronize]);ACTIVE.with(|v|v.set(false));
        FAIL_AT.with(|v|v.set(1));ACTIVE.with(|v|v.set(true));d.batch(&motion(220,70));ACTIVE.with(|v|v.set(false));assert_eq!(d.pointer(),None);assert_eq!(d.pointer_capture(),None);
        assert_eq!(d.render_pending(&mut frame).unwrap(),vec![Rect{x:220,y:70,width:16,height:24}]);
    }
    if mode=="resync" {
        assert_eq!(after_bounds,bounds);assert_eq!(after_order,order);assert_eq!(after_focus,focus);assert_eq!(after_pointer,None);assert_eq!(after_capture,None);
    }
    d.render_pending(&mut frame).unwrap();d.set_bounds(a,d.bounds(a).unwrap()).unwrap();let mut fresh=Frame::new(320,240,1280).unwrap();d.render(&mut fresh);assert!(frame==fresh,"pending pointer damage disagrees with full mask/raster");
    if std::env::current_dir().unwrap().starts_with(&artifact_root) {std::fs::write("accepted.rgba",frame.bytes()).unwrap();}
    if mode=="resync" {let points=motion(220,70);d.batch(&points[..1]);assert_eq!(d.pointer(),None);d.batch(&[points[1],down]);assert_eq!(d.pointer_capture(),Some(b));}
    d.batch(&[up]);assert_eq!(d.pointer_capture(),None);
    for surface in [body,upper,shell] {assert_eq!(pool.begin_write(surface).unwrap_err(),SurfaceError::RetainedReaders);}
    d.clear_shell_content().unwrap();assert_eq!(pool.begin_write(shell).unwrap().bytes().as_ptr(),shell_ptr);pool.finish_write(shell).unwrap();d.remove_window(a).unwrap();d.remove_window(b).unwrap();assert_eq!(pool.begin_write(body).unwrap().bytes().as_ptr(),body_ptr);assert_eq!(pool.begin_write(upper).unwrap().bytes().as_ptr(),upper_ptr);calls
}
#[test]
fn pointer_failure_child() {if let Ok(ordinal)=std::env::var("ALUMINOS_POINTER_FAIL_AT") {case(ordinal.parse().unwrap(),&std::env::var("ALUMINOS_POINTER_MODE").unwrap());}}
#[test]
fn every_pointer_preparation_failure_is_balanced_and_keeps_published_pixels() {
    let root=std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().parent().unwrap();
    for mode in ["move","resize","release","press","resync","plain","plane"] {
        let calls=case(0,mode);eprintln!("pointer preparation mode={mode} allocations={calls}");
        for ordinal in 1..=calls+1 {
            let out=root.join("target/pointer-transaction").join(format!("{}-{}-{mode}-{ordinal}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));std::fs::create_dir_all(&out).unwrap();
            let output=Command::new(std::env::current_exe().unwrap()).args(["--exact","pointer_failure_child","--nocapture"]).env("ALUMINOS_POINTER_FAIL_AT",ordinal.to_string()).env("ALUMINOS_POINTER_MODE",mode).current_dir(&out).output().unwrap();std::fs::write(out.join("stdout.log"),&output.stdout).unwrap();std::fs::write(out.join("stderr.log"),&output.stderr).unwrap();assert!(output.status.success(),"mode={mode} ordinal={ordinal}/{calls} raw={} status={} stderr={}",out.display(),output.status,String::from_utf8_lossy(&output.stderr));
        }
    }
}
#[test]
fn cursor_plane_rejection_preserves_pixels_pointer_and_direct_body_admission() {
    use aluminos_desktop::Error;
    use aluminos_input::{Axis,Event,InputSink};
    let mut d=Desktop::new(200,160).unwrap();let window=d.add_window(Rect{x:0,y:0,width:200,height:160},Color::rgba(20,200,30,255)).unwrap();
    d.batch(&[Event::Absolute{axis:Axis::X,position:32768},Event::Absolute{axis:Axis::Y,position:32768}]);
    let mut frame=Frame::new(200,160,800).unwrap();d.render_pending(&mut frame).unwrap();let before=frame.bytes().to_vec();let pointer=d.pointer();assert_eq!(d.direct_body(window),None);
    FAIL_AT.with(|v|v.set(1));ACTIVE.with(|v|v.set(true));let result=d.set_cursor_plane(true);ACTIVE.with(|v|v.set(false));assert_eq!(result,Err(Error::NoSpace));assert_eq!(d.pointer(),pointer);assert_eq!(d.direct_body(window),None);assert!(d.render_pending(&mut frame).unwrap().is_empty());assert!(frame.bytes()==before);
    d.set_cursor_plane(true).unwrap();d.render_pending(&mut frame).unwrap();assert!(d.direct_body(window).is_some());let before=frame.bytes().to_vec();
    FAIL_AT.with(|v|v.set(1));ACTIVE.with(|v|v.set(true));let result=d.set_cursor_plane(false);ACTIVE.with(|v|v.set(false));assert_eq!(result,Err(Error::NoSpace));assert_eq!(d.pointer(),pointer);assert!(d.direct_body(window).is_some());assert!(d.render_pending(&mut frame).unwrap().is_empty());assert!(frame.bytes()==before);
    d.set_cursor_plane(false).unwrap();d.render_pending(&mut frame).unwrap();assert_eq!(d.direct_body(window),None);let mut full=Frame::new(200,160,800).unwrap();d.render(&mut full);assert!(frame==full);
}
