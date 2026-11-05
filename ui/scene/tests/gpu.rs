use aluminos_scene::{Content,CpuRenderer,Error,Frame,GpuImageDomain,Node,PixelFormat,Point,Rect,Scene};
use aluminos_scene::composition::{Source,ImageStorage};

#[test]
fn namespaces_and_republication_never_alias() {
    let mut a=GpuImageDomain::default();let mut b=GpuImageDomain::default();
    assert_eq!(a.publish(0,4,PixelFormat::Bgra8Premultiplied).unwrap_err(),Error::InvalidFrame);
    let (first,retired)=a.publish(8,4,PixelFormat::Bgra8Premultiplied).unwrap();
    let (foreign,_)=b.publish(8,4,PixelFormat::Bgra8Premultiplied).unwrap();
    assert_eq!(first.serial(),foreign.serial());
    assert!(a.owns(&first));assert!(!a.owns(&foreign));assert_ne!(first,foreign);
    let clone=first.clone();assert_eq!(first,clone);
    let serial=first.serial();drop(first);assert!(!retired.retired());drop(clone);assert!(retired.retired());
    let (next,_)=a.publish(8,4,PixelFormat::Bgra8Premultiplied).unwrap();
    assert!(next.serial()>serial);
}

#[test]
fn composition_retains_clipped_gpu_image_after_window_close() {
    let mut domain=GpuImageDomain::default();
    let (image,retired)=domain.publish(80,64,PixelFormat::Rgba8Premultiplied).unwrap();
    let mut scene=Scene::new();
    let id=scene.insert(None,Node {position:Point{x:-8,y:-4},clip:None,content:Content::GpuImage(image.clone())}).unwrap();
    let packet=scene.capture_composition(32,24).unwrap();
    assert_eq!(packet.image_info(aluminos_scene::composition::DrawId{node:id,slot:0}).unwrap().storage,ImageStorage::Gpu);
    let draw=packet.draws().next().unwrap();
    assert_eq!((draw.destination.x,draw.destination.y,draw.destination.width,draw.destination.height),(0,0,32,24));
    let Source::GpuImage {image:held,x,y}=draw.source else {panic!("GPU publication lost")};
    assert_eq!((x,y),(8,4));assert_eq!(held,&image);
    scene.remove(id).unwrap();drop(image);assert!(!retired.retired());
    drop(packet);assert!(retired.retired());
}

#[test]
fn replacement_resize_and_offscreen_lifetimes() {
    let mut domain=GpuImageDomain::default();
    let (old,old_retired)=domain.publish(8,4,PixelFormat::Rgba8Premultiplied).unwrap();
    let (new,new_retired)=domain.publish(16,12,PixelFormat::Rgba8Premultiplied).unwrap();
    let mut scene=Scene::new();
    let id=scene.insert(None,Node{content:Content::GpuImage(old),..Node::group()}).unwrap();
    let submitted=scene.capture_composition(32,24).unwrap();
    scene.update(id,Node{position:Point{x:100,y:100},content:Content::GpuImage(new),..Node::group()}).unwrap();
    let offscreen=scene.capture_composition(32,24).unwrap();
    assert_eq!(offscreen.draws().len(),0);
    assert_eq!(offscreen.image_info(aluminos_scene::composition::DrawId{node:id,slot:0}).unwrap().width,16);
    assert!(!old_retired.retired());assert!(!new_retired.retired());
    drop(submitted);assert!(old_retired.retired());
    scene.remove(id).unwrap();assert!(new_retired.retired());
}

#[test]
fn cpu_rendering_rejects_gpu_content_before_mutation() {
    let (image,_)=GpuImageDomain::default().publish(8,4,PixelFormat::Rgba8Premultiplied).unwrap();
    let mut scene=Scene::new();scene.insert(None,Node{content:Content::GpuImage(image),..Node::group()}).unwrap();
    let mut frame=Frame::new(8,4,32).unwrap();frame.bytes_mut().fill(99);
    let before=frame.bytes().to_vec();let damage=[Rect{x:0,y:0,width:8,height:4}];
    assert_eq!(CpuRenderer.render_damage(&scene,&mut frame,&damage),Err(Error::GpuImageRequiresBackend));
    assert_eq!(CpuRenderer.composite_damage(&scene,&mut frame,&damage),Err(Error::GpuImageRequiresBackend));
    assert_eq!(frame.bytes(),before);
}

#[test]
fn cpu_chrome_damage_outside_gpu_body_remains_supported() {
    let (image,_)=GpuImageDomain::default().publish(4,4,PixelFormat::Rgba8Premultiplied).unwrap();
    let mut scene=Scene::new();
    scene.insert(None,Node{position:Point{x:4,y:0},content:Content::GpuImage(image),..Node::group()}).unwrap();
    let mut frame=Frame::new(8,4,32).unwrap();frame.bytes_mut().fill(99);
    CpuRenderer.render_damage(&scene,&mut frame,&[Rect{x:0,y:0,width:4,height:4}]).unwrap();
    for row in frame.bytes().chunks_exact(32) {assert_eq!(&row[..16],&[0;16]);assert_eq!(&row[16..],&[99;16]);}
    let previous=frame.bytes().to_vec();
    assert_eq!(CpuRenderer.render_damage(&scene,&mut frame,&[Rect{x:3,y:0,width:2,height:4}]),Err(Error::GpuImageRequiresBackend));
    assert_eq!(frame.bytes(),previous);
}

#[test]
fn gpu_regions_share_publication_but_keep_distinct_bounds_and_identity() {
    let mut domain=GpuImageDomain::default();
    let (whole,retired)=domain.publish(80,64,PixelFormat::Rgba8Premultiplied).unwrap();
    let region=whole.region(4,6,52,40).unwrap();
    let nested=region.region(3,2,25,20).unwrap();
    assert_eq!(nested.origin(),(7,8));assert_eq!((nested.width(),nested.height()),(25,20));
    assert!(domain.owns(&nested));assert_eq!(whole.serial(),nested.serial());assert_ne!(whole,region);
    assert_eq!(nested,whole.region(7,8,25,20).unwrap());
    assert_eq!(whole,whole.region(0,0,80,64).unwrap());
    for (x,y,w,h) in [(0,0,0,1),(0,0,1,0),(52,0,1,1),(0,40,1,1),(3,2,50,39),(u32::MAX,0,2,1),(1,1,u32::MAX,1)] {
        assert_eq!(region.region(x,y,w,h).unwrap_err(),Error::InvalidFrame);
    }
    let mut scene=Scene::new();
    let node=scene.insert(None,Node{position:Point{x:-5,y:-4},content:Content::GpuImage(nested),..Node::group()}).unwrap();
    let packet=scene.capture_composition(100,100).unwrap();
    let draw=packet.draws().next().unwrap();
    assert_eq!((draw.destination.width,draw.destination.height),(20,16));
    let Source::GpuImage{image,x,y}=draw.source else{panic!("GPU view lost")};
    assert_eq!((image.origin().0+x,image.origin().1+y),(12,12));
    scene.remove(node).unwrap();drop(whole);drop(region);assert!(!retired.retired());
    drop(packet);assert!(retired.retired());
}

#[test]
fn gpu_regions_at_u32_boundary_do_not_wrap() {
    let (image,_)=GpuImageDomain::default().publish(u32::MAX,u32::MAX,PixelFormat::Rgba8Premultiplied).unwrap();
    let last=image.region(u32::MAX-1,u32::MAX-1,1,1).unwrap();
    assert_eq!(last.region(0,0,1,1).unwrap().origin(),(u32::MAX-1,u32::MAX-1));
    assert_eq!(last.region(1,0,1,1).unwrap_err(),Error::InvalidFrame);
}

#[test]
fn gpu_batch_preserves_slots_clips_and_shared_lease() {
    let (image,retired)=GpuImageDomain::default().publish(16,16,PixelFormat::Rgba8Premultiplied).unwrap();
    let mut scene=Scene::new();
    let node=scene.insert(None,Node{content:Content::GpuImages(vec![
        (Point{x:-4,y:0},image.clone()),(Point{x:24,y:8},image.clone())]),..Node::group()}).unwrap();
    let packet=scene.capture_composition(32,24).unwrap();
    let draws:Vec<_>=packet.draws().collect();assert_eq!(draws.len(),2);
    assert_eq!(draws[0].destination,aluminos_scene::composition::DrawRect{x:0,y:0,width:12,height:16});
    assert_eq!(draws[1].destination,aluminos_scene::composition::DrawRect{x:24,y:8,width:8,height:16});
    for slot in 0..2 {
        assert_eq!(packet.image_info(aluminos_scene::composition::DrawId{node,slot}).unwrap().storage,ImageStorage::Gpu);
    }
    let mut frame=Frame::new(32,24,128).unwrap();frame.bytes_mut().fill(99);
    let before=frame.bytes().to_vec();
    assert_eq!(CpuRenderer.render_damage(&scene,&mut frame,&[Rect{x:24,y:8,width:1,height:1}]),Err(Error::GpuImageRequiresBackend));
    assert_eq!(frame.bytes(),before);
    scene.remove(node).unwrap();drop(image);assert!(!retired.retired());
    drop(draws);drop(packet);assert!(retired.retired());
}
