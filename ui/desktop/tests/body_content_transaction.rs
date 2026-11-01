//! Fault production body publication without losing old pixels or reader leases.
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
// SAFETY: exact System forwarding, except the selected request returns null.
unsafe impl GlobalAlloc for Allocator {
    unsafe fn alloc(&self,l:Layout)->*mut u8 {if reject(){core::ptr::null_mut()}else{unsafe{System.alloc(l)}}}
    unsafe fn realloc(&self,p:*mut u8,l:Layout,n:usize)->*mut u8 {if reject(){core::ptr::null_mut()}else{unsafe{System.realloc(p,l,n)}}}
    unsafe fn dealloc(&self,p:*mut u8,l:Layout){unsafe{System.dealloc(p,l)}}
}
#[global_allocator] static ALLOCATOR:Allocator=Allocator;
fn surface(pool:&mut SurfacePool,w:u32,h:u32,pixel:[u8;4])->(aluminos_scene::SurfaceId,*const u8) {
    let id=pool.create(w,h,w as usize*4,PixelFormat::Rgba8Premultiplied).unwrap();let frame=pool.begin_write(id).unwrap();let pointer=frame.bytes().as_ptr();
    for p in frame.bytes_mut().chunks_exact_mut(4){p.copy_from_slice(&pixel);}pool.finish_write(id).unwrap();(id,pointer)
}
fn check_new(d:&mut Desktop,frame:&mut Frame,small:bool,same:bool) {
    d.render_pending(frame).unwrap();
    for y in 0..240usize {for x in 0..320usize {
        let popup=(120..160).contains(&x)&&(100..140).contains(&y);
        assert_eq!(d.shell_interactive_hit(Point{x:x as i32,y:y as i32}),popup);
        let expected=if y<40||popup {[80,40,120,255]} else if y<76 {[60,86,140,255]} else if !small||(x<160&&y<156) {
            if same {[10,200,30,255]} else {[60,90,180,255]}
        } else {[20,30,40,255]};
        let i=y*1280+x*4;assert_eq!(&frame.bytes()[i..i+4],&expected,"pixel {x},{y}");
    }}
}
fn case(ordinal:usize,mode:&str)->usize {
    let mut d=Desktop::new(320,240).unwrap();let mut pool=SurfacePool::new(3);
    let window=d.add_window(Rect{x:0,y:40,width:320,height:200},Color::rgba(20,30,40,255)).unwrap();
    let outside=mode=="outside-only";let first=mode=="first";
    let (old,old_pointer)=surface(&mut pool,if outside {400}else{320},if outside {220}else{164},[10,200,30,255]);let (shell,shell_pointer)=surface(&mut pool,320,240,[80,40,120,255]);
    if !first {d.set_content(window,pool.image(old).unwrap()).unwrap();}d.set_shell_content(pool.image(shell).unwrap()).unwrap();
    d.set_shell_interactive_regions(vec![Rect{x:120,y:100,width:40,height:40}]).unwrap();
    let mut frame=Frame::new(320,240,1280).unwrap();d.render_pending(&mut frame).unwrap();let before=frame.bytes().to_vec();
    let damage=if mode=="pending" {let r=Rect{x:270,y:200,width:10,height:10};d.invalidate(r);vec![r]} else if mode=="full" {d.invalidate_all();vec![Rect{x:0,y:0,width:320,height:240}]} else {Vec::new()};
    let small=mode=="smaller";let same=mode=="identical"||outside;
    let (candidate,pointer)=surface(&mut pool,if small {160}else if outside {400}else{320},if small {80}else if outside {220}else{164},if same {[10,200,30,255]}else{[60,90,180,255]});
    if outside {let f=pool.begin_write(candidate).unwrap();let i=200*f.stride()+380*4;f.bytes_mut()[i..i+4].copy_from_slice(&[60,90,180,255]);pool.finish_write(candidate).unwrap();}
    let incoming=pool.image(candidate).unwrap();FAIL_AT.with(|v|v.set(ordinal));CALLS.with(|v|v.set(0));ACTIVE.with(|v|v.set(true));
    let result=d.set_content(window,incoming);ACTIVE.with(|v|v.set(false));let calls=CALLS.with(Cell::get);
    if ordinal!=0&&ordinal<=calls {
        assert_eq!(result,Err(Error::NoSpace));let mut actual=Frame::new(320,240,1280).unwrap();d.render(&mut actual);assert_eq!(actual.bytes(),before);
        if first {assert_eq!(pool.begin_write(old).unwrap().bytes().as_ptr(),old_pointer);pool.finish_write(old).unwrap();}
        else {assert_eq!(pool.begin_write(old).unwrap_err(),SurfaceError::RetainedReaders);}
        assert_eq!(pool.begin_write(candidate).unwrap().bytes().as_ptr(),pointer,"rejected body retained");pool.finish_write(candidate).unwrap();
        assert_eq!(d.render_pending(&mut frame).unwrap(),damage);assert_eq!(frame.bytes(),before);
        // Rejecting a prepared update must not poison the next producer retry.
        d.set_content(window,pool.image(candidate).unwrap()).unwrap();
    } else {result.unwrap();}
    check_new(&mut d,&mut frame,small,same);
    assert_eq!(pool.begin_write(old).unwrap().bytes().as_ptr(),old_pointer);pool.finish_write(old).unwrap();
    assert_eq!(pool.begin_write(candidate).unwrap_err(),SurfaceError::RetainedReaders);assert_eq!(pool.begin_write(shell).unwrap_err(),SurfaceError::RetainedReaders);
    d.clear_shell_content().unwrap();assert_eq!(pool.begin_write(shell).unwrap().bytes().as_ptr(),shell_pointer);pool.finish_write(shell).unwrap();
    d.remove_window(window).unwrap();assert_eq!(pool.begin_write(candidate).unwrap().bytes().as_ptr(),pointer);
    calls
}
#[test]
fn body_failure_child() {if let Ok(ordinal)=std::env::var("ALUMINOS_BODY_FAIL_AT") {case(ordinal.parse().unwrap(),&std::env::var("ALUMINOS_BODY_MODE").unwrap());}}
#[test]
fn every_body_preparation_failure_preserves_pixels_damage_and_ownership() {
    for mode in ["changed","pending","full","smaller","identical","outside-only","first"] {
        let calls=case(0,mode);eprintln!("body publication mode={mode} allocations={calls}");
        let root=std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().parent().unwrap();
        for ordinal in 1..=calls+1 {
            let out=root.join("target/body-content-transaction").join(format!("{}-{}-{ordinal}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));std::fs::create_dir_all(&out).unwrap();
            let output=Command::new(std::env::current_exe().unwrap()).args(["--exact","body_failure_child","--nocapture"]).env("ALUMINOS_BODY_FAIL_AT",ordinal.to_string()).env("ALUMINOS_BODY_MODE",mode).current_dir(out).output().unwrap();
            assert!(output.status.success(),"mode={mode} ordinal={ordinal}/{calls}: status={} stdout={} stderr={}",output.status,String::from_utf8_lossy(&output.stdout),String::from_utf8_lossy(&output.stderr));
        }
    }
}
#[test]
fn extent_changes_do_not_allocate_unused_tile_damage() {
    for mode in ["smaller","first"] {
        let calls=case(0,mode);eprintln!("body extent-change mode={mode} allocations={calls}");
        assert!(calls<=1,"extent change needs only prepared full-body damage, not an unused tile vector");
    }
}
