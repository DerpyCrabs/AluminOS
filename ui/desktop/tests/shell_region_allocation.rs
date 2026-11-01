//! Production Desktop allocation/ownership regression, with an isolated OOM child.
use aluminos_desktop::Desktop;
use aluminos_scene::{Color,Frame,PixelFormat,Point,Rect,SurfaceError,SurfacePool};
use std::{alloc::{GlobalAlloc,Layout,System},cell::Cell,process::Command};
const OLD_REGIONS:usize=512;
const CLONE_BYTES:usize=OLD_REGIONS*core::mem::size_of::<Rect>();
thread_local! {
    static ARMED:Cell<bool>=const{Cell::new(false)};
    static REJECT:Cell<bool>=const{Cell::new(false)};
    static CALLS:Cell<usize>=const{Cell::new(0)};
    static BYTES:Cell<usize>=const{Cell::new(0)};
    static CLONES:Cell<usize>=const{Cell::new(0)};
}
struct Allocator;
fn allocation(size:usize,align:usize)->bool {
    if !ARMED.try_with(Cell::get).unwrap_or(false) {return false;}
    CALLS.with(|v|v.set(v.get()+1));BYTES.with(|v|v.set(v.get()+size));
    if size==CLONE_BYTES && align==core::mem::align_of::<Rect>() {
        CLONES.with(|v|v.set(v.get()+1));return REJECT.with(Cell::get);
    }
    false
}
// SAFETY: forwards unchanged layouts/pointers to System, except one selected
// allocation class returns null. Thread-local counters allocate no storage.
unsafe impl GlobalAlloc for Allocator {
    unsafe fn alloc(&self,layout:Layout)->*mut u8 {
        if allocation(layout.size(),layout.align()) {core::ptr::null_mut()} else {unsafe {System.alloc(layout)}}
    }
    unsafe fn realloc(&self,p:*mut u8,layout:Layout,size:usize)->*mut u8 {
        if allocation(size,layout.align()) {core::ptr::null_mut()} else {unsafe {System.realloc(p,layout,size)}}
    }
    unsafe fn dealloc(&self,p:*mut u8,layout:Layout) {unsafe {System.dealloc(p,layout)}}
}
#[global_allocator]
static ALLOCATOR:Allocator=Allocator;
#[derive(Debug)]
struct Counts {calls:usize,bytes:usize,clone_sized:usize}
fn arm(reject:bool) {
    CALLS.with(|v|v.set(0));BYTES.with(|v|v.set(0));CLONES.with(|v|v.set(0));REJECT.with(|v|v.set(reject));ARMED.with(|v|v.set(true));
}
fn disarm()->Counts {
    ARMED.with(|v|v.set(false));
    Counts{calls:CALLS.with(Cell::get),bytes:BYTES.with(Cell::get),clone_sized:CLONES.with(Cell::get)}
}
fn surface(pool:&mut SurfacePool,width:u32,height:u32,color:[u8;4])->(aluminos_scene::SurfaceId,*const u8) {
    let id=pool.create(width,height,width as usize*4,PixelFormat::Rgba8Premultiplied).unwrap();
    let frame=pool.begin_write(id).unwrap();let pointer=frame.bytes().as_ptr();
    for pixel in frame.bytes_mut().chunks_exact_mut(4) {pixel.copy_from_slice(&color);}
    pool.finish_write(id).unwrap();(id,pointer)
}
fn update(reject:bool)->Counts {
    let mut desktop=Desktop::new(320,240).unwrap();let mut pool=SurfacePool::new(2);
    let window=desktop.add_window(Rect{x:0,y:40,width:320,height:200},Color::rgba(10,200,30,255)).unwrap();
    let (body,body_pointer)=surface(&mut pool,320,164,[10,200,30,255]);
    let (shell,shell_pointer)=surface(&mut pool,320,240,[80,40,120,255]);
    desktop.set_content(window,pool.image(body).unwrap()).unwrap();desktop.set_shell_content(pool.image(shell).unwrap()).unwrap();
    let old=Rect{x:20,y:100,width:40,height:40};let new=Rect{x:120,y:100,width:40,height:40};
    desktop.set_shell_interactive_regions(vec![old;OLD_REGIONS]).unwrap();
    let mut frame=Frame::new(320,240,1280).unwrap();desktop.render_pending(&mut frame).unwrap();
    assert!(desktop.shell_interactive_hit(Point{x:25,y:105}));assert!(!desktop.shell_interactive_hit(Point{x:125,y:105}));
    assert_eq!(pool.begin_write(body).unwrap_err(),SurfaceError::RetainedReaders);
    assert_eq!(pool.begin_write(shell).unwrap_err(),SurfaceError::RetainedReaders);
    let incoming=vec![new]; // Caller-owned input exists before measured publication.
    arm(reject);let result=desktop.set_shell_interactive_regions(incoming);let counts=disarm();result.unwrap();
    let damage=desktop.render_pending(&mut frame).unwrap();assert_eq!(damage,vec![old,new]);
    // Full rendered oracle verifies old popup erasure/new popup promotion and
    // all unchanged pixels, including native title and browser body storage.
    for y in 0..240 {for x in 0..320 {
        let hit=(120..160).contains(&x)&&(100..140).contains(&y);
        assert_eq!(desktop.shell_interactive_hit(Point{x:x as i32,y:y as i32}),hit,"hit {x},{y}");
        let expected=if y<40 || hit {[80,40,120,255]} else if y<76 {[60,86,140,255]} else {[10,200,30,255]};
        let offset=y*1280+x*4;assert_eq!(&frame.bytes()[offset..offset+4],&expected,"pixel {x},{y}");
    }}
    assert!(!desktop.shell_interactive_hit(Point{x:25,y:105}));assert!(desktop.shell_interactive_hit(Point{x:125,y:105}));
    assert_eq!(pool.begin_write(body).unwrap_err(),SurfaceError::RetainedReaders);
    assert_eq!(pool.begin_write(shell).unwrap_err(),SurfaceError::RetainedReaders);
    desktop.clear_shell_content().unwrap();assert_eq!(pool.begin_write(shell).unwrap().bytes().as_ptr(),shell_pointer);
    desktop.remove_window(window).unwrap();assert_eq!(pool.begin_write(body).unwrap().bytes().as_ptr(),body_pointer);
    counts
}
#[test]
fn changing_shell_hits_does_not_allocate_a_copy_of_the_old_list() {
    let counts=update(false);
    eprintln!("shell hit update old_regions={OLD_REGIONS} clone_bytes={CLONE_BYTES} allocations={} requested_bytes={} clone_sized={}",counts.calls,counts.bytes,counts.clone_sized);
    assert_eq!(counts.clone_sized,0,"old hit list must be read in place, not cloned");
}
#[test]
fn allocation_rejection_child() {
    if std::env::var_os("ALUMINOS_REGION_ALLOC_CHILD").is_none() {return;}
    let counts=update(true);assert_eq!(counts.clone_sized,0);
}
#[test]
fn rejecting_the_obsolete_clone_cannot_abort_a_valid_shell_update() {
    let root=std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().parent().unwrap();
    let artifacts=root.join("target/shell-region-allocation").join(format!("reject-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    std::fs::create_dir_all(&artifacts).unwrap();
    let output=Command::new(std::env::current_exe().unwrap()).current_dir(artifacts).args(["--exact","allocation_rejection_child","--nocapture"])
        .env("ALUMINOS_REGION_ALLOC_CHILD","1").output().unwrap();
    assert!(output.status.success(),"child failed: status={} stderr={}",output.status,String::from_utf8_lossy(&output.stderr));
}
