use aluminos_desktop::Desktop;
use aluminos_scene::{Color,Error,GpuImageDomain,PixelFormat,Rect};
use aluminos_scene::composition::Source;

#[test]
fn gpu_window_damage_motion_replacement_and_close_preserve_leases() {
    let mut domain=GpuImageDomain::default();
    let (image,retired)=domain.publish(100,64,PixelFormat::Rgba8Premultiplied).unwrap();
    let mut desktop=Desktop::new(400,240).unwrap();
    let bounds=Rect{x:10,y:40,width:100,height:100};
    let window=desktop.add_window(bounds,Color::rgba(0,0,0,255)).unwrap();
    desktop.set_configured_gpu_content(window,image.clone(),1,None).unwrap();
    let (first,_)=desktop.compose_pending::<_,Error>(|s,_|s.capture_composition(400,240)).unwrap();
    assert!(first.draws().any(|d|matches!(d.source,Source::GpuImage{image:held,..} if held==&image)));
    assert_eq!(desktop.content_snapshot_bytes(window),Ok(0));
    desktop.snapshot_content(window).unwrap();
    let (preserved,damage)=desktop.compose_pending::<_,Error>(|s,_|s.capture_composition(400,240)).unwrap();
    assert!(damage.is_empty(),"retaining immutable GPU content must not repaint");
    assert!(preserved.draws().any(|d|matches!(d.source,Source::GpuImage{image:held,..} if held==&image)));
    drop(preserved);
    let (replacement,replacement_retired)=domain.publish(100,64,PixelFormat::Rgba8Premultiplied).unwrap();
    desktop.set_configured_gpu_content(window,replacement.clone(),2,Some(&[Rect{x:-5,y:3,width:9,height:2}])).unwrap();
    let (_,damage)=desktop.compose_pending::<_,Error>(|_,_|Ok(())).unwrap();
    assert_eq!(damage,vec![Rect{x:10,y:79,width:4,height:2}]);
    drop(image);assert!(!retired.retired());drop(first);assert!(retired.retired());
    desktop.set_bounds(window,Rect{x:150,..bounds}).unwrap();
    let (moved,_)=desktop.compose_pending::<_,Error>(|s,_|s.capture_composition(400,240)).unwrap();
    assert!(moved.draws().any(|d|matches!(d.source,Source::GpuImage{image:held,..} if held==&replacement)&&d.destination.x==150));
    desktop.remove_window(window).unwrap();drop(replacement);assert!(!replacement_retired.retired());
    drop(moved);assert!(replacement_retired.retired());
}

#[test]
fn oversized_gpu_backing_is_cropped_to_window_content_without_upload() {
    let (backing,retired)=GpuImageDomain::default().publish(256,128,PixelFormat::Rgba8Premultiplied).unwrap();
    let content=backing.region(4,6,100,64).unwrap();
    let mut desktop=Desktop::new(400,240).unwrap();
    let window=desktop.add_window(Rect{x:10,y:40,width:100,height:100},Color::rgba(0,0,0,255)).unwrap();
    desktop.set_configured_gpu_content(window,content.clone(),1,None).unwrap();
    let (frame,_)=desktop.compose_pending::<_,Error>(|s,_|s.capture_composition(400,240)).unwrap();
    let draw=frame.draws().find(|d|matches!(d.source,Source::GpuImage{..})).unwrap();
    assert_eq!((draw.destination.width,draw.destination.height),(100,64));
    let Source::GpuImage{image,x,y}=draw.source else{unreachable!()};
    assert_eq!((image.origin(),x,y),((4,6),0,0));
    assert_eq!(desktop.content_snapshot_bytes(window),Ok(0));
    desktop.remove_window(window).unwrap();drop(backing);drop(content);assert!(!retired.retired());
    drop(frame);assert!(retired.retired());
}

#[test]
fn delayed_gpu_shell_and_decoration_preserve_current_window_geometry() {
    let mut domain=GpuImageDomain::default();
    let (shell,_)=domain.publish(400,240,PixelFormat::Rgba8Premultiplied).unwrap();
    let (chrome,retired)=domain.publish(100,100,PixelFormat::Rgba8Premultiplied).unwrap();
    let mut desktop=Desktop::new(400,240).unwrap();
    let old=Rect{x:10,y:40,width:100,height:100};let new=Rect{x:200,..old};
    let window=desktop.add_window(old,Color::rgba(0,0,0,255)).unwrap();
    let captured=desktop.capture_shell_frame().unwrap();
    desktop.set_decoration(window,7,4,chrome.clone(),vec![(100,Rect{x:0,y:0,width:100,height:36})]).unwrap();
    desktop.set_bounds(window,new).unwrap();
    desktop.publish_gpu_shell_frame(captured,shell.clone()).unwrap();
    let (packet,_)=desktop.compose_pending::<_,Error>(|s,_|s.capture_composition(400,240)).unwrap();
    assert_eq!(desktop.input_bounds(window),Some(new));
    assert_eq!(desktop.decoration_hit(aluminos_scene::Point{x:210,y:50}),Some((window,7,100,aluminos_scene::Point{x:10,y:10})));
    assert!(packet.draws().any(|d|matches!(d.source,Source::GpuImage{image,..} if image.serial()==chrome.serial())&&d.destination.x==200));
    assert!(packet.draws().any(|d|matches!(d.source,Source::GpuImage{image,..} if image.serial()==shell.serial())));
    desktop.remove_window(window).unwrap();drop(chrome);assert!(!retired.retired());
    drop(packet);assert!(retired.retired());
}
