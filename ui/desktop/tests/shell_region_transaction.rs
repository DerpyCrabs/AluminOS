//! Fault each production shell-region preparation allocation, preserving old state.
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
    CALLS.with(|v|v.set(v.get()+1));
    FAIL_AT.with(|v|{let n=v.get();if n==0 {false} else {v.set(n-1);n==1}})
}
// SAFETY: exact System forwarding, except the selected allocation returns null;
// constant-initialized thread-local counters do not allocate or unwind.
unsafe impl GlobalAlloc for Allocator {
    unsafe fn alloc(&self,l:Layout)->*mut u8 {if reject(){core::ptr::null_mut()}else{unsafe{System.alloc(l)}}}
    unsafe fn realloc(&self,p:*mut u8,l:Layout,n:usize)->*mut u8 {if reject(){core::ptr::null_mut()}else{unsafe{System.realloc(p,l,n)}}}
    unsafe fn dealloc(&self,p:*mut u8,l:Layout){unsafe{System.dealloc(p,l)}}
}
#[global_allocator]
static ALLOCATOR:Allocator=Allocator;
fn surface(pool:&mut SurfacePool,w:u32,h:u32,pixel:[u8;4])->(aluminos_scene::SurfaceId,*const u8) {
    let id=pool.create(w,h,w as usize*4,PixelFormat::Rgba8Premultiplied).unwrap();
    let frame=pool.begin_write(id).unwrap();let pointer=frame.bytes().as_ptr();
    for p in frame.bytes_mut().chunks_exact_mut(4){p.copy_from_slice(&pixel);}
    pool.finish_write(id).unwrap();(id,pointer)
}
fn case(fail_at:usize,mode:&str)->usize {
    let mut d=Desktop::new(320,240).unwrap();let mut pool=SurfacePool::new(3);
    let w=d.add_window(Rect{x:0,y:40,width:320,height:200},Color::rgba(10,200,30,255)).unwrap();
    let (body,body_ptr)=surface(&mut pool,320,164,[10,200,30,255]);
    let (shell,shell_ptr)=surface(&mut pool,320,240,[80,40,120,255]);
    d.set_content(w,pool.image(body).unwrap()).unwrap();d.set_shell_content(pool.image(shell).unwrap()).unwrap();
    let old=Rect{x:20,y:100,width:40,height:40};
    d.set_shell_interactive_regions(vec![old]).unwrap();
    let mut before=Frame::new(320,240,1280).unwrap();d.render_pending(&mut before).unwrap();
    // Reserve/cover ordinary invalidation before arming, isolating refresh.
    if mode=="pending-damage" {d.invalidate(Rect{x:270,y:200,width:10,height:10});}
    else if mode!="empty-damage" {d.invalidate_all();}
    let expected_damage=if mode=="empty-damage" {Vec::new()} else if mode=="pending-damage" {vec![Rect{x:270,y:200,width:10,height:10}]} else {vec![Rect{x:0,y:0,width:320,height:240}]};
    let incoming=if mode=="same-mask" {vec![old,old]} else {vec![Rect{x:120,y:100,width:40,height:40},Rect{x:220,y:160,width:30,height:30}]};
    let candidate=if mode.ends_with("image") {Some(surface(&mut pool,320,240,if mode=="changed-image" {[140,60,200,255]} else {[80,40,120,255]}))} else {None};
    let mut image=candidate.map(|(id,_)|pool.image(id).unwrap());
    FAIL_AT.with(|v|v.set(fail_at));CALLS.with(|v|v.set(0));ACTIVE.with(|v|v.set(true));
    let result=if let Some(image)=image.take() {d.set_shell_content(image)} else {d.set_shell_interactive_regions(incoming)};
    ACTIVE.with(|v|v.set(false));let calls=CALLS.with(Cell::get);
    let failed=fail_at!=0 && fail_at<=calls;
    if failed {
        assert_eq!(result,Err(Error::NoSpace),"allocation {fail_at}");
        let mut actual=Frame::new(320,240,1280).unwrap();d.render(&mut actual);
        let body_held=pool.begin_write(body).unwrap_err()==SurfaceError::RetainedReaders;
        let shell_held=pool.begin_write(shell).unwrap_err()==SurfaceError::RetainedReaders;
        eprintln!("NoSpace ordinal={fail_at} old_hit={} new_hit={} old_pixels={} body_held={body_held} shell_held={shell_held}",d.shell_interactive_hit(Point{x:25,y:105}),d.shell_interactive_hit(Point{x:125,y:105}),actual==before);
        assert_eq!(actual,before,"old raster after allocation {fail_at}");assert!(body_held&&shell_held);
        assert_eq!(d.overlay_proof(&actual).unwrap().regions,vec![old],"old proof metadata allocation {fail_at}");
        assert!(d.shell_interactive_hit(Point{x:25,y:105}),"old hit removed after NoSpace allocation {fail_at}");
        assert!(!d.shell_interactive_hit(Point{x:125,y:105}),"new hit published after NoSpace allocation {fail_at}");
        for y in 0..240 {for x in 0..320 {
            assert_eq!(d.shell_interactive_hit(Point{x,y}),(20..60).contains(&x)&&(100..140).contains(&y),"old hit {x},{y} after allocation {fail_at}");
        }}
        assert_eq!(d.render_pending(&mut actual).unwrap(),expected_damage);assert_eq!(actual,before);
    } else {
        result.unwrap();
        let same=mode=="same-mask"||mode.ends_with("image");
        assert_eq!(d.shell_interactive_hit(Point{x:25,y:105}),same);assert_eq!(d.shell_interactive_hit(Point{x:125,y:105}),!same);
        let mut actual=Frame::new(320,240,1280).unwrap();actual.bytes_mut().copy_from_slice(before.bytes());d.render_pending(&mut actual).unwrap();
        for y in 0..240usize {for x in 0..320usize {
            let hit=if same {(20..60).contains(&x)&&(100..140).contains(&y)} else {((120..160).contains(&x)&&(100..140).contains(&y))||((220..250).contains(&x)&&(160..190).contains(&y))};
            assert_eq!(d.shell_interactive_hit(Point{x:x as i32,y:y as i32}),hit);
            let expected=if y<40||hit {if mode=="changed-image" {[140,60,200,255]} else {[80,40,120,255]}} else if y<76 {[60,86,140,255]} else {[10,200,30,255]};
            let index=y*1280+x*4;assert_eq!(&actual.bytes()[index..index+4],&expected);
        }}
    }
    assert_eq!(pool.begin_write(body).unwrap_err(),SurfaceError::RetainedReaders);
    if !mode.ends_with("image") || failed {assert_eq!(pool.begin_write(shell).unwrap_err(),SurfaceError::RetainedReaders);}
    else {assert_eq!(pool.begin_write(shell).unwrap().bytes().as_ptr(),shell_ptr);pool.finish_write(shell).unwrap();}
    if let Some((id,pointer))=candidate {
        if failed {assert_eq!(pool.begin_write(id).unwrap().bytes().as_ptr(),pointer,"rejected candidate retained after NoSpace");pool.finish_write(id).unwrap();}
        else {assert_eq!(pool.begin_write(id).unwrap_err(),SurfaceError::RetainedReaders);}
    }
    if failed {
        // The producer can retry after every rejected preparation, including
        // after reacquiring and releasing the rejected candidate above.
        if let Some((id,_))=candidate {d.set_shell_content(pool.image(id).unwrap()).unwrap();}
        else {d.set_shell_interactive_regions(if mode=="same-mask" {vec![old,old]} else {vec![Rect{x:120,y:100,width:40,height:40},Rect{x:220,y:160,width:30,height:30}]}).unwrap();}
        let mut pending=Frame::new(320,240,1280).unwrap();pending.bytes_mut().copy_from_slice(before.bytes());d.render_pending(&mut pending).unwrap();
        let mut full=Frame::new(320,240,1280).unwrap();d.render(&mut full);assert_eq!(pending,full,"retry damage after ordinal {fail_at}");
        let same=mode=="same-mask"||mode.ends_with("image");
        assert_eq!(d.shell_interactive_hit(Point{x:25,y:105}),same);assert_eq!(d.shell_interactive_hit(Point{x:125,y:105}),!same);
    }
    d.clear_shell_content().unwrap();assert_eq!(pool.begin_write(shell).unwrap().bytes().as_ptr(),shell_ptr);pool.finish_write(shell).unwrap();
    if let Some((id,pointer))=candidate {assert_eq!(pool.begin_write(id).unwrap().bytes().as_ptr(),pointer);pool.finish_write(id).unwrap();}
    d.remove_window(w).unwrap();assert_eq!(pool.begin_write(body).unwrap().bytes().as_ptr(),body_ptr);pool.finish_write(body).unwrap();
    calls
}
#[test]
fn preparation_failure_child() {
    if let Some(value)=std::env::var_os("ALUMINOS_SHELL_PREP_FAIL_AT") {case(value.to_str().unwrap().parse().unwrap(),&std::env::var("ALUMINOS_SHELL_PREP_MODE").unwrap());}
}
#[test]
fn every_preparation_failure_keeps_old_pixels_hits_damage_and_surface_owners() {
    for mode in ["full-damage","empty-damage","pending-damage","same-mask","same-pixels-image","changed-image"] {
    let count=case(0,mode);assert!(count>0);eprintln!("shell region preparation mode={mode} allocations={count}");
    let root=std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().parent().unwrap();
    for ordinal in 1..=count+1 {
        let dir=root.join("target/shell-region-transaction").join(format!("{}-{}-{ordinal}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir_all(&dir).unwrap();
        let output=Command::new(std::env::current_exe().unwrap()).args(["--exact","preparation_failure_child","--nocapture"])
            .env("ALUMINOS_SHELL_PREP_FAIL_AT",ordinal.to_string()).env("ALUMINOS_SHELL_PREP_MODE",mode).current_dir(dir).output().unwrap();
        assert!(output.status.success(),"mode={mode} allocation {ordinal}/{count}: status={} stdout={} stderr={}",output.status,String::from_utf8_lossy(&output.stdout),String::from_utf8_lossy(&output.stderr));
    }
    }
}
