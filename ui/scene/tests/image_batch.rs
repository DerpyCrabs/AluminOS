use aluminos_scene::{Color,Content,CpuRenderer,Frame,Image,Node,NodeId,PixelFormat,Point,Rect,Scene,SurfacePool,SurfaceError};
use std::{alloc::{GlobalAlloc,Layout,System},cell::Cell};
thread_local! {static ACTIVE:Cell<bool>=const{Cell::new(false)};static FAIL:Cell<bool>=const{Cell::new(false)};static CALLS:Cell<usize>=const{Cell::new(0)};}
struct Allocator;
fn reject()->bool {if !ACTIVE.try_with(Cell::get).unwrap_or(false){return false;}CALLS.with(|v|v.set(v.get()+1));FAIL.with(Cell::get)}
// SAFETY: unchanged System layouts/pointers, except an armed allocation returns null.
unsafe impl GlobalAlloc for Allocator {
    unsafe fn alloc(&self,l:Layout)->*mut u8 {if reject(){core::ptr::null_mut()}else{unsafe{System.alloc(l)}}}
    unsafe fn realloc(&self,p:*mut u8,l:Layout,n:usize)->*mut u8 {if reject(){core::ptr::null_mut()}else{unsafe{System.realloc(p,l,n)}}}
    unsafe fn dealloc(&self,p:*mut u8,l:Layout){unsafe{System.dealloc(p,l)}}
}
#[global_allocator] static ALLOCATOR:Allocator=Allocator;
fn commit(scene:&mut Scene,id:NodeId,node:Node,fail:bool) {
    CALLS.with(|v|v.set(0));FAIL.with(|v|v.set(fail));ACTIVE.with(|v|v.set(true));
    let result=scene.update(id,node);ACTIVE.with(|v|v.set(false));
    assert!(result.is_ok());assert_eq!(CALLS.with(Cell::get),0,"prepared batch commit allocated");
}
fn image(format:PixelFormat,alpha:u8)->Image {
    let mut frame=Frame::new_with_format(8,7,40,format).unwrap();
    for y in 0..7 {for x in 0..8 {
        let mut pixel=[40+x as u8,20+y as u8,10,alpha];if format==PixelFormat::Bgra8Premultiplied {pixel.swap(0,2);}
        let i=y*40+x*4;frame.bytes_mut()[i..i+4].copy_from_slice(&pixel);
    }}
    frame.freeze().unwrap()
}
fn parent(content:Content)->Node {Node{position:Point{x:2,y:-1},clip:Some(Rect{x:1,y:2,width:13,height:12}),content}}
fn scene(images:&[(Point,Image)],batch:bool)->(Scene,NodeId,Vec<NodeId>) {
    let mut scene=Scene::new();scene.insert(None,Node{position:Point{x:0,y:0},clip:None,content:Content::Solid{width:27,height:19,color:Color::rgba(12,24,36,255)}}).unwrap();
    let group=scene.insert(None,parent(if batch {Content::Images(images.to_vec())} else {Content::Group})).unwrap();
    let mut children=Vec::new();if !batch {for (position,image) in images {children.push(scene.insert(Some(group),Node{position:*position,clip:None,content:Content::Image(image.clone())}).unwrap());}}
    scene.insert(Some(group),Node{position:Point{x:5,y:7},clip:None,content:Content::Solid{width:2,height:2,color:Color::rgba(240,20,50,255)}}).unwrap();
    scene.insert(None,Node{position:Point{x:10,y:9},clip:None,content:Content::Solid{width:4,height:3,color:Color::rgba(20,230,50,128)}}).unwrap();
    (scene,group,children)
}
fn frame(format:PixelFormat)->Frame {let mut frame=Frame::new_with_format(27,19,128,format).unwrap();frame.bytes_mut().fill(0xa5);frame}
#[test]
fn batch_matches_child_draw_order_clips_alpha_formats_and_partial_damage() {
    for output in [PixelFormat::Rgba8Premultiplied,PixelFormat::Bgra8Premultiplied] {
    for a in [PixelFormat::Rgba8Premultiplied,PixelFormat::Bgra8Premultiplied] {
    for b in [PixelFormat::Rgba8Premultiplied,PixelFormat::Bgra8Premultiplied] {
        let mut images=vec![(Point{x:-4,y:3},image(a,128)),(Point{x:2,y:-2},image(b,255)),(Point{x:8,y:5},image(a,128))];
        let (mut legacy,_,children)=scene(&images,false);let (mut batch,id,_)=scene(&images,true);
        let mut expected=frame(output);let mut actual=frame(output);let full_damage=[Rect{x:0,y:0,width:27,height:19}];CpuRenderer.render_damage(&legacy,&mut expected,&full_damage).unwrap();CpuRenderer.render_damage(&batch,&mut actual,&full_damage).unwrap();assert_eq!(actual,expected);
        // Fully clipped left pixels remain background; a later child paints
        // above the image batch, while later roots retain ordinary source-over.
        let pixel=|frame:&Frame,x:usize,y:usize|->Vec<u8>{frame.bytes()[y*128+x*4..y*128+x*4+4].to_vec()};
        let bg=if output==PixelFormat::Rgba8Premultiplied {vec![12,24,36,255]}else{vec![36,24,12,255]};
        assert_eq!(pixel(&actual,2,4),bg);
        let top=if output==PixelFormat::Rgba8Premultiplied {vec![240,20,50,255]}else{vec![50,20,240,255]};
        assert_eq!(pixel(&actual,7,6),top);
        let mut reversed=images.clone();reversed.reverse();let (wrong,_,_)=scene(&reversed,true);
        let mut wrong_frame=frame(output);CpuRenderer.render_damage(&wrong,&mut wrong_frame,&full_damage).unwrap();assert_ne!(wrong_frame,expected,"draw-order negative must differ");
        images[0].0=Point{x:-2,y:4};legacy.update(children[0],Node{position:images[0].0,clip:None,content:Content::Image(images[0].1.clone())}).unwrap();
        commit(&mut batch,id,parent(Content::Images(images)),false);
        let damage=[Rect{x:0,y:0,width:12,height:16},Rect{x:8,y:3,width:12,height:12}];
        CpuRenderer.render_damage(&legacy,&mut expected,&damage).unwrap();CpuRenderer.render_damage(&batch,&mut actual,&damage).unwrap();assert_eq!(actual,expected);
        let mut full=frame(output);CpuRenderer.render_damage(&legacy,&mut full,&full_damage).unwrap();assert_eq!(actual,full,"partial damage changed unrelated pixels/double-blended overlap");
    }}}
}
#[test]
fn commit_rejects_all_allocations_and_clear_releases_every_cropped_lease() {
    let mut pool=SurfacePool::new(1);let surface=pool.create(20,16,80,PixelFormat::Rgba8Premultiplied).unwrap();
    let pointer=pool.begin_write(surface).unwrap().bytes().as_ptr();pool.finish_write(surface).unwrap();
    let mut scene=Scene::new();let id=scene.insert(None,Node::group()).unwrap();
    let image=pool.image(surface).unwrap();let entries=vec![(Point{x:1,y:2},image.region(0,0,8,8).unwrap()),(Point{x:3,y:4},image.region(5,4,10,9).unwrap())];drop(image);
    let mut node=Node::group();node.content=Content::Images(entries);commit(&mut scene,id,node,true);
    assert_eq!(pool.begin_write(surface).unwrap_err(),SurfaceError::RetainedReaders);
    // Repeat under an allocator rejecting every request; clear drops the
    // prepared region vector without allocating, including all strong leases.
    commit(&mut scene,id,Node::group(),true);
    assert_eq!(pool.begin_write(surface).unwrap().bytes().as_ptr(),pointer);
}
