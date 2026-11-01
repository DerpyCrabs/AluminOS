//! Actual focus/order/capture publication under allocation failure.
use aluminos_desktop::{Desktop,Error};
use aluminos_scene::{Color,Frame,PixelFormat,Point,Rect,SurfaceError,SurfacePool};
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
fn case(ordinal:usize,mode:&str)->usize {
    let mut d=Desktop::new(320,240).unwrap();let mut pool=SurfacePool::new(3);
    let a=d.add_window(Rect{x:0,y:40,width:320,height:200},Color::rgba(20,30,40,255)).unwrap();
    let b=d.add_window(Rect{x:160,y:60,width:150,height:170},Color::rgba(40,50,60,255)).unwrap();
    let (body,body_ptr)=surface(&mut pool,320,164,[10,200,30,255]);let (upper,upper_ptr)=surface(&mut pool,150,134,[200,20,30,255]);let (shell,shell_ptr)=surface(&mut pool,320,240,[80,40,120,255]);
    d.set_content(a,pool.image(body).unwrap()).unwrap();d.set_content(b,pool.image(upper).unwrap()).unwrap();d.focus_window(b).unwrap();
    if mode!="bare" {d.set_shell_content(pool.image(shell).unwrap()).unwrap();}
    let popup=Rect{x:120,y:100,width:40,height:40};d.set_shell_interactive_regions(vec![popup]).unwrap();
    if mode=="captured" {
        use aluminos_input::{Axis,Button,Event,InputSink};
        d.batch(&[Event::Absolute{axis:Axis::X,position:((220*65535+159)/319) as u16},Event::Absolute{axis:Axis::Y,position:((70*65535+119)/239) as u16},Event::Button{button:Button::Primary,pressed:true}]);assert_eq!(d.pointer_capture(),Some(b));
    }
    let mut frame=Frame::new(320,240,1280).unwrap();d.render_pending(&mut frame).unwrap();let before=frame.bytes().to_vec();
    let target=a;
    let old_bounds=d.bounds(target);let order:Vec<_>=d.ordered_window_ids().collect();let focus=d.focused();let capture=d.pointer_capture();let pointer=d.pointer();let visible=d.visible_body_regions(target).unwrap();
    let mut hits=Vec::new();for y in 0..240 {for x in 0..320 {hits.push(u8::from(d.shell_interactive_hit(Point{x,y})));}}
    let damage=if mode=="pending" {let r=Rect{x:270,y:200,width:10,height:10};d.invalidate(r);vec![r]}else if mode=="full" {d.invalidate_all();vec![Rect{x:0,y:0,width:320,height:240}]}else{Vec::new()};
    FAIL_AT.with(|v|v.set(ordinal));CALLS.with(|v|v.set(0));ACTIVE.with(|v|v.set(true));let result=d.focus_window(target);ACTIVE.with(|v|v.set(false));let calls=CALLS.with(Cell::get);
    if ordinal!=0&&ordinal<=calls {
        assert_eq!(result,Err(Error::NoSpace));
        let after_bounds=d.bounds(target);let after_order:Vec<_>=d.ordered_window_ids().collect();let after_focus=d.focused();let after_capture=d.pointer_capture();let after_pointer=d.pointer();let after_visible=d.visible_body_regions(target).unwrap();
        let mut actual=Frame::new(320,240,1280).unwrap();d.render(&mut actual);
        let mut after_hits=Vec::new();for y in 0..240 {for x in 0..320 {after_hits.push(u8::from(d.shell_interactive_hit(Point{x,y})));}}
        assert_eq!(pool.begin_write(body).unwrap_err(),SurfaceError::RetainedReaders);assert_eq!(pool.begin_write(upper).unwrap_err(),SurfaceError::RetainedReaders);
        if mode!="bare" {assert_eq!(pool.begin_write(shell).unwrap_err(),SurfaceError::RetainedReaders);}
        let pending=d.render_pending(&mut frame).unwrap();let mut current=Frame::new(320,240,1280).unwrap();d.render(&mut current);
        let detail=format!("mode={mode} ordinal={ordinal} result={result:?} old_bounds={old_bounds:?} after_bounds={after_bounds:?} pixels_same={} hits_same={} visible_same={} order_same={} focus_same={} capture_same={} pointer_same={} pending={pending:?} expected_damage={damage:?} pending_matches_full={} cwd={:?}",actual.bytes()==before,hits==after_hits,visible==after_visible,order==after_order,focus==after_focus,capture==after_capture,pointer==after_pointer,frame==current,std::env::current_dir().unwrap());
        eprintln!("{detail} oldorder={order:?} neworder={after_order:?} oldfocus={focus:?} newfocus={after_focus:?} oldcapture={capture:?} newcapture={after_capture:?}");
        if after_bounds!=old_bounds||actual.bytes()!=before||hits!=after_hits||pending!=damage {
            std::fs::write("before.rgba",&before).unwrap();std::fs::write("after-error.rgba",actual.bytes()).unwrap();std::fs::write("after-retry.rgba",frame.bytes()).unwrap();std::fs::write("before.hits",&hits).unwrap();std::fs::write("after-error.hits",&after_hits).unwrap();std::fs::write("state.txt",detail).unwrap();
        }
        assert_eq!(after_bounds,old_bounds);assert!(actual.bytes()==before,"pixels changed on NoSpace");assert_eq!(hits,after_hits);assert_eq!(visible,after_visible);assert_eq!(order,after_order);assert_eq!(focus,after_focus);assert_eq!(capture,after_capture);assert_eq!(pointer,after_pointer);assert_eq!(pending,damage);assert!(frame.bytes()==before,"pending pixels changed on NoSpace");
        d.focus_window(target).unwrap();
    }else{result.unwrap();}
    assert_eq!(d.bounds(target),old_bounds);assert_eq!(d.focused(),Some(target));assert_eq!(d.pointer_capture(),None);assert_eq!(d.ordered_window_ids().collect::<Vec<_>>(),vec![b,a]);
    d.render_pending(&mut frame).unwrap();
    // Compare the accepted damage raster to a freshly prepared mask based on
    // actual committed geometry, including a moved upper window's occlusion.
    if mode!="bare" {d.set_shell_content(pool.image(shell).unwrap()).unwrap();}
    let mut full=Frame::new(320,240,1280).unwrap();d.render(&mut full);assert!(frame==full,"accepted damage/mask differs from fresh full raster");
    // Child working directories are ignored root-target artifacts, never the
    // source tree. Retain the exact accepted raster for rendered inspection.
    let artifact_root=std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().parent().unwrap().join("target/focus-transaction");
    if std::env::current_dir().unwrap().starts_with(artifact_root) {std::fs::write("accepted.rgba",frame.bytes()).unwrap();}
    d.clear_shell_content().unwrap();assert_eq!(pool.begin_write(shell).unwrap().bytes().as_ptr(),shell_ptr);pool.finish_write(shell).unwrap();
    d.remove_window(a).unwrap();d.remove_window(b).unwrap();assert_eq!(pool.begin_write(body).unwrap().bytes().as_ptr(),body_ptr);assert_eq!(pool.begin_write(upper).unwrap().bytes().as_ptr(),upper_ptr);
    calls
}
#[test]
fn focus_failure_child() {if let Ok(ordinal)=std::env::var("ALUMINOS_FOCUS_FAIL_AT") {case(ordinal.parse().unwrap(),&std::env::var("ALUMINOS_FOCUS_MODE").unwrap());}}
#[test]
fn all_focus_preparation_failures_preserve_geometry_pixels_hits_and_owners() {
    let root=std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().parent().unwrap();
    for mode in ["captured","empty","pending","full","bare"] {
        let calls=case(0,mode);eprintln!("focus preparation mode={mode} allocations={calls}");
        for ordinal in 1..=calls+1 {
            let out=root.join("target/focus-transaction").join(format!("{}-{}-{mode}-{ordinal}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));std::fs::create_dir_all(&out).unwrap();
            let output=Command::new(std::env::current_exe().unwrap()).args(["--exact","focus_failure_child","--nocapture"]).env("ALUMINOS_FOCUS_FAIL_AT",ordinal.to_string()).env("ALUMINOS_FOCUS_MODE",mode).current_dir(&out).output().unwrap();
            std::fs::write(out.join("stdout.log"),&output.stdout).unwrap();std::fs::write(out.join("stderr.log"),&output.stderr).unwrap();
            std::fs::write(out.join("invocation.txt"),format!("body=focus_failure_child mode={mode} ordinal={ordinal}/{calls} status={}\n",output.status)).unwrap();
            assert!(output.status.success(),"mode={mode} ordinal={ordinal}/{calls} raw={} status={} stdout={} stderr={}",out.display(),output.status,String::from_utf8_lossy(&output.stdout),String::from_utf8_lossy(&output.stderr));
        }
    }
}
