use aluminos_desktop::Desktop;
use aluminos_scene::{Color,Error,GpuImageDomain,PixelFormat,Rect};
use aluminos_scene::composition::Source;

#[test]
fn gpu_window_damage_motion_replacement_and_close_preserve_leases() {
    let mut domain=GpuImageDomain::default();
    let (image,retired)=domain.publish(100,68,PixelFormat::Rgba8Premultiplied).unwrap();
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
    let (replacement,replacement_retired)=domain.publish(100,68,PixelFormat::Rgba8Premultiplied).unwrap();
    desktop.set_configured_gpu_content(window,replacement.clone(),2,Some(&[Rect{x:-5,y:3,width:9,height:2}])).unwrap();
    let (_,damage)=desktop.compose_pending::<_,Error>(|_,_|Ok(())).unwrap();
    assert_eq!(damage,vec![Rect{x:10,y:75,width:4,height:2}]);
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

#[test]
fn gpu_damage_is_relative_to_the_last_adopted_publication() {
    let mut domain = GpuImageDomain::default();
    let mut desktop = Desktop::new(400, 240).unwrap();
    let bounds = Rect { x: 10, y: 40, width: 100, height: 100 };
    let window = desktop.add_window(bounds, Color::rgba(0, 0, 0, 255)).unwrap();
    let dirty = Rect { x: 3, y: 2, width: 5, height: 4 };
    let mut publish = |previous, serial, rect| {
        let (image, _) = domain.publish(100, 68, PixelFormat::Rgba8Premultiplied).unwrap();
        desktop.publish_gpu_damage(window, image, 1, previous, serial, rect).unwrap();
        desktop.compose_pending::<_, Error>(|_, _| Ok(())).unwrap().1
    };
    publish(0, 1, dirty);
    assert_eq!(publish(1, 2, dirty), vec![Rect { x: 13, y: 74, ..dirty }]);
    assert_eq!(publish(3, 4, dirty), vec![Rect { x: 10, y: 72, width: 100, height: 68 }]);
    assert!(publish(4, 5, Rect { width: 0, height: 0, ..dirty }).is_empty());
}

#[test]
fn opaque_fullscreen_swapchain_covers_background_without_hiding_overlays() {
    let (image,_) = GpuImageDomain::default().publish(400,240,PixelFormat::Bgra8Premultiplied).unwrap();
    let mut desktop = Desktop::new(400,240).unwrap();
    let bounds = Rect{x:0,y:0,width:400,height:240};
    let window = desktop.add_window(bounds,Color::rgba(0,0,0,255)).unwrap();
    desktop.set_fullscreen(window,true).unwrap();
    desktop.set_configured_gpu_content(window,image.clone(),1,None).unwrap();
    let blended = desktop.capture_output(bounds).unwrap();
    assert!(blended.direct_scanout_image().is_none());
    assert!(blended.draws().len() > 1);
    desktop.set_configured_gpu_content(window,image.with_opaque_alpha(),2,None).unwrap();
    let opaque = desktop.capture_output(bounds).unwrap();
    assert!(opaque.direct_scanout_image().is_some());
    assert_eq!(opaque.draws().len(),1);
    desktop.add_window(Rect{x:15,y:25,width:120,height:100},Color::rgba(0,0,0,255)).unwrap();
    let covered = desktop.capture_output(bounds).unwrap();
    assert!(covered.direct_scanout_image().is_none());
    assert!(covered.draws().len() > 1);
}

#[test]
fn gpu_subsurface_tracks_parent_geometry_and_releases_on_remove() {
    let mut domain = GpuImageDomain::default();
    let (body, _) = domain.publish(200, 140, PixelFormat::Rgba8Premultiplied).unwrap();
    let (sub, sub_retired) = domain.publish(120, 80, PixelFormat::Rgba8Premultiplied).unwrap();
    let mut desktop = Desktop::new(400, 240).unwrap();
    let bounds = Rect { x: 20, y: 30, width: 200, height: 140 };
    let window = desktop.add_window(bounds, Color::rgba(0, 0, 0, 255)).unwrap();
    desktop.set_client_decorated(window, true).unwrap();
    desktop.set_configured_gpu_content(window, body.clone(), 1, None).unwrap();
    let sub_rect = Rect { x: 10, y: 40, width: 120, height: 80 };
    desktop.set_subsurface_gpu_content(window, 77, sub_rect, sub.clone(), None).unwrap();
    let (frame, _) = desktop.compose_pending::<_, Error>(|s, _| s.capture_composition(400, 240)).unwrap();
    let draws: Vec<_> = frame.draws().collect();
    let body_pos = draws.iter().position(|d| matches!(d.source, Source::GpuImage { image, .. } if image == &body)).unwrap();
    let sub_pos = draws.iter().position(|d| matches!(d.source, Source::GpuImage { image, .. } if image == &sub)).unwrap();
    assert!(sub_pos > body_pos, "subsurface must composite above parent window body");
    assert_eq!(
        (draws[sub_pos].destination.x, draws[sub_pos].destination.y, draws[sub_pos].destination.width, draws[sub_pos].destination.height),
        (30, 70, 120, 80)
    );
    drop(frame);
    desktop.set_bounds(window, Rect { x: 60, y: 50, width: 200, height: 140 }).unwrap();
    let (moved, _) = desktop.compose_pending::<_, Error>(|s, _| s.capture_composition(400, 240)).unwrap();
    assert!(moved.draws().any(|d| matches!(d.source, Source::GpuImage { image, .. } if image == &sub)
        && (d.destination.x, d.destination.y, d.destination.width, d.destination.height) == (70, 90, 120, 80)));
    drop(moved);
    desktop.remove_subsurface(window, 77).unwrap();
    drop(sub);
    assert!(sub_retired.retired(), "removing subsurface must release its GPU lease");
}

#[test]
fn quiet_swapchain_retire_releases_gpu_lease_without_damage_or_black_flash() {
    use aluminos_scene::Frame;
    let mut domain = GpuImageDomain::default();
    let (body, body_retired) = domain.publish(200, 140, PixelFormat::Bgra8Premultiplied).unwrap();
    let (sub, sub_retired) = domain.publish(120, 80, PixelFormat::Bgra8Premultiplied).unwrap();
    let mut desktop = Desktop::new(400, 240).unwrap();
    let bounds = Rect { x: 20, y: 30, width: 200, height: 140 };
    let window = desktop.add_window(bounds, Color::rgba(0, 0, 0, 255)).unwrap();
    desktop.set_client_decorated(window, true).unwrap();
    desktop.set_configured_gpu_content(window, body.clone(), 1, None).unwrap();
    let sub_rect = Rect { x: 10, y: 40, width: 120, height: 80 };
    desktop.set_subsurface_gpu_content(window, 77, sub_rect, sub.clone(), None).unwrap();
    let _ = desktop.compose_pending::<_, Error>(|s, _| s.capture_composition(400, 240)).unwrap();
    assert!(!desktop.has_damage());

    let body_snap = Frame::from_bgrx(200, 140, vec![0x44; 200 * 140 * 4]).unwrap();
    let sub_snap = Frame::from_bgrx(120, 80, vec![0x77; 120 * 80 * 4]).unwrap();
    desktop.replace_content_quiet(window, Some(body_snap)).unwrap();
    desktop.replace_subsurface_quiet(window, 77, Some(sub_snap)).unwrap();
    drop(body);
    drop(sub);

    assert!(body_retired.retired(), "quiet window retire must immediately release GPU lease");
    assert!(sub_retired.retired(), "quiet subsurface retire must immediately release GPU lease");
    assert!(!desktop.has_damage(), "quiet retire must not schedule a black fallback repaint");

    let frame = desktop.capture_output(Rect { x: 0, y: 0, width: 400, height: 240 }).unwrap();
    let image_draws = frame.draws().filter(|d| matches!(d.source, Source::Image { .. })).count();
    assert!(image_draws >= 2, "frozen snapshots must cover window and subsurface until replacement swapchain presents");
}
