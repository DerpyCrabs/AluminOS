//! Existing title-image replacement prepares damage before publishing readers.
use aluminos_desktop::{Desktop,Error};
use aluminos_scene::{Color,Frame,PixelFormat,Rect,SurfaceError,SurfacePool};
#[path="support/fault_allocator.rs"] mod allocator;
use allocator::{ACTIVE,FAIL_AT,CALLS};
fn surface(pool:&mut SurfacePool,width:u32,height:u32,pixel:[u8;4])->(aluminos_scene::SurfaceId,*const u8) {
    let id=pool.create(width,height,width as usize*4,PixelFormat::Rgba8Premultiplied).unwrap();let frame=pool.begin_write(id).unwrap();let pointer=frame.bytes().as_ptr();for p in frame.bytes_mut().chunks_exact_mut(4){p.copy_from_slice(&pixel);}pool.finish_write(id).unwrap();(id,pointer)
}
fn replace(ordinal:usize,pending:bool)->usize {
    let mut d=Desktop::new(320,240).unwrap();let mut pool=SurfacePool::new(2);let window=d.add_window(Rect{x:20,y:40,width:200,height:160},Color::rgba(34,45,56,255)).unwrap();
    let (old,oldptr)=surface(&mut pool,80,20,[10,200,30,255]);let (new,newptr)=surface(&mut pool,20,10,[30,40,200,255]);d.set_title_content(window,pool.image(old).unwrap()).unwrap();
    let mut frame=Frame::new(320,240,1280).unwrap();d.render_pending(&mut frame).unwrap();let before=frame.bytes().to_vec();let bounds=d.title_content_bounds(window);let focus=d.focused();let pointer=d.pointer();let capture=d.pointer_capture();
    let pending_rect=Rect{x:0,y:0,width:5,height:5};if pending{d.invalidate(pending_rect);}
    let image=pool.image(new).unwrap();FAIL_AT.with(|v|v.set(ordinal));CALLS.with(|v|v.set(0));ACTIVE.with(|v|v.set(true));let result=d.set_title_content(window,image);ACTIVE.with(|v|v.set(false));let calls=CALLS.with(|v|v.get());
    if ordinal!=0&&ordinal<=calls {
        assert_eq!(result,Err(Error::NoSpace));assert_eq!(d.title_content_bounds(window),bounds);assert_eq!(d.focused(),focus);assert_eq!(d.pointer(),pointer);assert_eq!(d.pointer_capture(),capture);
        let mut full=Frame::new(320,240,1280).unwrap();d.render(&mut full);assert!(full.bytes()==before);
        assert_eq!(pool.begin_write(old).unwrap_err(),SurfaceError::RetainedReaders);assert_eq!(pool.begin_write(new).unwrap().bytes().as_ptr(),newptr);pool.finish_write(new).unwrap();
        assert_eq!(d.render_pending(&mut frame).unwrap(),if pending{vec![pending_rect]}else{Vec::new()});assert!(frame.bytes()==before);d.set_title_content(window,pool.image(new).unwrap()).unwrap();
    }else{result.unwrap();}
    assert_eq!(d.title_content_bounds(window),Some(Rect{x:68,y:46,width:20,height:10}));d.render_pending(&mut frame).unwrap();
    for y in 0..240usize{for x in 0..320usize{
        let color=if (68..88).contains(&x)&&(46..56).contains(&y){[30,40,200,255]}else if (20..220).contains(&x)&&(40..76).contains(&y){[60,86,140,255]}else if (20..220).contains(&x)&&(76..200).contains(&y){[34,45,56,255]}else{[24,28,38,255]};let i=y*1280+x*4;assert_eq!(&frame.bytes()[i..i+4],&color,"pixel {x},{y}");
    }}
    if ordinal==0 {
        let root=std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().parent().unwrap().join("target/title-transaction");let out=root.join(format!("render-{}-{}-{pending}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));std::fs::create_dir_all(&out).unwrap();std::fs::write(out.join("before.rgba"),&before).unwrap();std::fs::write(out.join("after.rgba"),frame.bytes()).unwrap();
    }
    assert_eq!(pool.begin_write(old).unwrap().bytes().as_ptr(),oldptr);pool.finish_write(old).unwrap();assert_eq!(pool.begin_write(new).unwrap_err(),SurfaceError::RetainedReaders);d.remove_window(window).unwrap();assert_eq!(pool.begin_write(new).unwrap().bytes().as_ptr(),newptr);calls
}
#[test]
fn title_failure_child(){if let Ok(ordinal)=std::env::var("ALUMINOS_TITLE_FAIL_AT"){replace(ordinal.parse().unwrap(),std::env::var("ALUMINOS_TITLE_PENDING").unwrap()=="1");}}
#[test]
fn replacement_failure_preserves_title_pixels_bounds_damage_and_readers(){
    let root=std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().parent().unwrap();
    for pending in [false,true]{let calls=replace(0,pending);eprintln!("title replacement pending={pending} allocations={calls}");for ordinal in 1..=calls+1{
        let out=root.join("target/title-transaction").join(format!("{}-{}-{pending}-{ordinal}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));std::fs::create_dir_all(&out).unwrap();let output=std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact","title_failure_child","--nocapture"]).env("ALUMINOS_TITLE_FAIL_AT",ordinal.to_string()).env("ALUMINOS_TITLE_PENDING",if pending{"1"}else{"0"}).current_dir(&out).output().unwrap();std::fs::write(out.join("stderr.log"),&output.stderr).unwrap();assert!(output.status.success(),"pending={pending} ordinal={ordinal}/{calls} raw={} status={} stderr={}",out.display(),output.status,String::from_utf8_lossy(&output.stderr));
    }}
}
#[test]
fn pending_title_update_reuses_existing_damage_capacity(){assert_eq!(replace(0,true),0,"title publication must not clone queued damage when capacity is already available");}
#[test]
fn covered_title_update_needs_no_extra_damage_capacity(){
    let mut d=Desktop::new(320,240).unwrap();let w=d.add_window(Rect{x:20,y:40,width:200,height:160},Color::rgba(34,45,56,255)).unwrap();
    d.set_title_content(w,Frame::new(80,20,320).unwrap().freeze().unwrap()).unwrap();d.resize_output(300,220).unwrap();
    let image=Frame::new(20,10,80).unwrap().freeze().unwrap();FAIL_AT.with(|v|v.set(1));CALLS.with(|v|v.set(0));ACTIVE.with(|v|v.set(true));let result=d.set_title_content(w,image);ACTIVE.with(|v|v.set(false));assert_eq!(result,Ok(()));assert_eq!(CALLS.with(|v|v.get()),0);
    assert_eq!(d.title_content_bounds(w),Some(Rect{x:68,y:46,width:20,height:10}));let mut frame=Frame::new(300,220,1200).unwrap();assert_eq!(d.render_pending(&mut frame).unwrap(),vec![Rect{x:0,y:0,width:300,height:220}]);
}
