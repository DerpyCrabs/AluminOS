use aluminos_desktop::Desktop;
use aluminos_scene::{Color,Frame,Image,Point,Rect};
fn image(w:u32,h:u32,c:[u8;4])->Image {
    let mut f=Frame::new(w,h,w as usize*4).unwrap();
    for p in f.bytes_mut().chunks_exact_mut(4) {p.copy_from_slice(&c);}
    f.freeze().unwrap()
}
fn pixel(f:&Frame,x:usize,y:usize)->[u8;4] {
    f.bytes()[y*f.stride()+x*4..y*f.stride()+x*4+4].try_into().unwrap()
}
#[test]
fn delayed_shell_raster_cannot_restore_compositor_geometry() {
    let mut desktop=Desktop::new(400,240).unwrap();
    let old=Rect{x:10,y:40,width:100,height:100};
    let new=Rect{x:200,..old};
    let w=desktop.add_window(old,Color::rgba(0,0,0,255)).unwrap();
    desktop.set_content(w,image(100,64,[10,20,30,255])).unwrap();
    desktop.set_shell_interactive_regions(vec![Rect{x:0,y:0,width:400,height:30}]).unwrap();
    let initial=desktop.capture_shell_frame().unwrap();
    desktop.publish_shell_frame(initial,image(400,240,[40,50,60,255])).unwrap();
    let delayed=desktop.capture_shell_frame().unwrap();
    desktop.set_decoration(w,7,4,image(100,100,[90,80,70,255]),vec![(100,Rect{x:0,y:0,width:100,height:36})]).unwrap();
    desktop.set_bounds(w,new).unwrap();
    let mut output=Frame::new(400,240,1600).unwrap();
    desktop.render_pending(&mut output).unwrap();
    assert_eq!(desktop.input_bounds(w),Some(new));
    assert_eq!(pixel(&output,210,90),[10,20,30,255]);
    assert_eq!(pixel(&output,210,50),[90,80,70,255]);
    assert_eq!(pixel(&output,20,90),[40,50,60,255]);
    assert_eq!(desktop.decoration_hit(Point{x:210,y:50}),Some((w,7,100,Point{x:10,y:10})));
    assert_eq!(desktop.decoration_hit(Point{x:20,y:50}),None);
    desktop.publish_shell_frame(delayed,image(400,240,[100,110,120,255])).unwrap();
    desktop.render_pending(&mut output).unwrap();
    assert_eq!(desktop.input_bounds(w),Some(new));
    assert_eq!(pixel(&output,210,90),[10,20,30,255]);
    assert_eq!(pixel(&output,210,50),[90,80,70,255]);
    assert_eq!(pixel(&output,20,90),[100,110,120,255]);
}
#[test]
fn capture_does_not_pin_producer_buffers() {
    use aluminos_scene::surface::SurfacePool;
    let mut desktop=Desktop::new(200,140).unwrap();
    let w=desktop.add_window(Rect{x:10,y:10,width:100,height:100},Color::rgba(0,0,0,255)).unwrap();
    let mut pool=SurfacePool::new(1);
    let surface=pool.create(100,64,400,aluminos_scene::PixelFormat::Rgba8Premultiplied).unwrap();
    desktop.set_content(w,pool.image(surface).unwrap()).unwrap();
    let _cached_display_list=desktop.capture_shell_frame().unwrap();
    desktop.set_content(w,image(100,64,[1,2,3,255])).unwrap();
    assert!(pool.begin_write(surface).is_ok(),"layout captures must not retain an old front buffer");
}

extern crate alloc;
#[path="../../../kernel/src/shell_frames.rs"]
mod submissions;
#[test]
fn raster_capture_retains_exact_layout_and_configure_until_last_reader() {
    let desktop=Desktop::new(200,140).unwrap();
    let mut frames=submissions::Frames::new();
    let old_layout=frames.submit(desktop.capture_shell_frame().unwrap());
    let old=frames.capture_regions(2,0,(200,140),Vec::new());
    frames.retain(old);
    let new_layout=frames.submit(desktop.capture_shell_frame().unwrap());
    assert_ne!(old_layout,new_layout);
    let new=frames.capture_regions(2,0,(200,140),Vec::new());
    assert_eq!(frames.get(old).unwrap().layout.as_ref().unwrap().0,old_layout);
    assert_eq!(frames.get(new).unwrap().layout.as_ref().unwrap().0,new_layout);
    frames.release(old);assert!(frames.get(old).is_some());
    frames.release(old);assert!(frames.get(old).is_none());
    let body=frames.capture_regions(19,123,(80,64),Vec::new());
    let capture=frames.get(body).unwrap();
    assert_eq!((capture.view,capture.configure,capture.viewport),(19,123,(80,64)));
    assert!(capture.layout.is_none(),"body work must not retain unrelated shell metadata");
    frames.release(body);frames.release(new);
    assert!(frames.get(body).is_none() && frames.get(new).is_none());
}

#[test]
fn ready_rasters_keep_their_capture_when_another_view_retires() {
    let mut frames = submissions::Frames::new();
    let region = Rect { x: 2, y: 1, width: 3, height: 4 };
    for view in [17, 18] {
        let id = frames.capture_regions(view, 8, (10, 10), vec![(3, region)]);
        let ready = submissions::Ready {
            capture: frames.get(id).unwrap(),
            image: image(10, 10, [view as u8, 0, 0, 255]),
            revision: view + 20,
        };
        assert!(frames.publish(ready).is_none());
        frames.release(id);
    }
    let retired = frames.retire(|view| view == 17);
    let live = frames.take_ready();
    assert!(frames.take_ready().is_empty());
    for (frames, view) in [(retired, 18), (live, 17)] {
        assert_eq!(frames.len(), 1);
        let frame = &frames[0];
        assert_eq!(frame.capture.view, view);
        assert_eq!(frame.capture.regions, [(3, region)]);
        assert_eq!(frame.image.bytes()[0], view as u8);
        assert_eq!(frame.revision, view + 20);
    }
}

#[test]
fn rejected_dom_commit_invalidates_only_future_recordings() {
    let desktop=Desktop::new(200,140).unwrap();
    let mut frames=submissions::Frames::new();
    let layout=frames.submit(desktop.capture_shell_frame().unwrap());
    let queued=frames.capture_regions(2,0,(200,140),Vec::new());
    frames.invalidate_layout();
    let uncommitted=frames.capture_regions(2,0,(200,140),Vec::new());
    assert_eq!(frames.get(queued).unwrap().layout.as_ref().unwrap().0,layout);
    assert!(frames.get(uncommitted).unwrap().layout.is_none());
    frames.release(queued);frames.release(uncommitted);
}

#[test]
fn closed_window_retains_owned_pixels_until_atomic_removal() {
    use aluminos_scene::surface::SurfacePool;
    let mut desktop=Desktop::new(200,140).unwrap();
    let bounds=Rect{x:10,y:10,width:100,height:100};
    let w=desktop.add_window(bounds,Color::rgba(0,0,0,255)).unwrap();
    let mut pool=SurfacePool::new(1);
    let surface=pool.create(100,64,400,aluminos_scene::PixelFormat::Rgba8Premultiplied).unwrap();
    desktop.set_content(w,pool.image(surface).unwrap()).unwrap();
    let frame=desktop.capture_shell_frame().unwrap();
    desktop.publish_shell_frame(frame,image(200,140,[1,2,3,255])).unwrap();
    desktop.remove_window(w).unwrap();
    assert!(pool.begin_write(surface).is_ok(),"retirement releases producer storage even while old UI is visible");
    assert_eq!(desktop.input_bounds(w),None);
    let frame=desktop.capture_shell_frame().unwrap();
    desktop.publish_shell_frame(frame,image(200,140,[4,5,6,255])).unwrap();
    assert_eq!(desktop.input_bounds(w),None);
}

#[test]
fn unchanged_transaction_does_not_repaint_output() {
    let mut desktop=Desktop::new(400,240).unwrap();
    let w=desktop.add_window(Rect{x:10,y:10,width:100,height:100},Color::rgba(0,0,0,255)).unwrap();
    desktop.set_content(w,image(100,64,[10,20,30,255])).unwrap();
    let pixels=image(400,240,[40,50,60,255]);
    let first=desktop.capture_shell_frame().unwrap();
    desktop.publish_shell_frame(first,pixels.clone()).unwrap();
    let mut output=Frame::new(400,240,1600).unwrap();
    desktop.render_pending(&mut output).unwrap();
    let second=desktop.capture_shell_frame().unwrap();
    desktop.publish_shell_frame(second,pixels).unwrap();
    assert!(desktop.render_pending(&mut output).unwrap().is_empty());
}

#[test]
fn resize_input_uses_the_configuration_of_visible_content() {
    let mut desktop=Desktop::new(400,240).unwrap();
    let old=Rect{x:10,y:10,width:100,height:100};
    let w=desktop.add_window(old,Color::rgba(0,0,0,255)).unwrap();
    desktop.set_configured_content(w,image(100,64,[1,2,3,255]),11).unwrap();
    let frame=desktop.capture_shell_frame().unwrap();
    desktop.publish_shell_frame(frame,image(400,240,[40,50,60,255])).unwrap();
    desktop.set_bounds(w,Rect{width:120,..old}).unwrap();
    desktop.set_configured_content(w,image(120,64,[4,5,6,255]),12).unwrap();
    assert_eq!(desktop.input_configure(w),Some(12));
    assert_eq!(desktop.input_bounds(w).unwrap().width,120);
    let frame=desktop.capture_shell_frame().unwrap();
    desktop.publish_shell_frame(frame,image(400,240,[70,80,90,255])).unwrap();
    assert_eq!(desktop.input_configure(w),Some(12));
    assert_eq!(desktop.input_bounds(w).unwrap().width,120);
}

#[test]
fn output_reflow_waits_for_each_body_and_preserves_preferred_geometry() {
    use aluminos_desktop::shell::{Registry,WindowRole};
    let mut desktop=Desktop::new(800,600).unwrap();
    let mut registry=Registry::new(3);
    let original=Rect{x:100,y:100,width:600,height:450};
    let app=registry.create(&mut desktop,WindowRole::Browser,original,Color::rgba(0,0,0,255)).unwrap();
    let window=registry.window(app).unwrap();
    desktop.set_configured_content(window,image(600,414,[1,2,3,255]),1).unwrap();
    let frame=desktop.capture_shell_frame().unwrap();
    desktop.publish_shell_frame(frame,image(800,600,[40,50,60,255])).unwrap();
    let requested=registry.reflow_output(&mut desktop,500,400).unwrap()[0].1;
    assert_eq!(requested,Rect{x:0,y:0,width:500,height:368});
    assert_eq!(desktop.bounds(window),Some(original));
    // A fresh shell frame at the smaller output still carries the old complete
    // window. It cannot join new decorations to the old unresized body.
    let frame=desktop.capture_shell_frame().unwrap();
    desktop.publish_shell_frame(frame,image(500,400,[50,60,70,255])).unwrap();
    assert_eq!(desktop.input_bounds(window),Some(original));
    assert_eq!(desktop.input_configure(window),Some(1));
    let second=registry.reflow_output(&mut desktop,400,300).unwrap()[0].1;
    assert!(registry.complete_reflow(&mut desktop,app,requested).is_err());
    registry.complete_reflow(&mut desktop,app,second).unwrap();
    desktop.set_configured_content(window,image(second.width,second.height-36,[4,5,6,255]),3).unwrap();
    assert_eq!(desktop.input_bounds(window),Some(second));
    let frame=desktop.capture_shell_frame().unwrap();
    desktop.publish_shell_frame(frame,image(400,300,[70,80,90,255])).unwrap();
    assert_eq!(desktop.input_bounds(window),Some(second));
    assert_eq!(desktop.input_configure(window),Some(3));
    assert_eq!(registry.reflow_output(&mut desktop,800,600).unwrap()[0].1,original);
}

#[test]
fn pending_ui_regions_cannot_leak_through_native_window_movement() {
    let mut desktop=Desktop::new(400,240).unwrap();
    let w=desktop.add_window(Rect{x:0,y:40,width:300,height:180},Color::rgba(1,2,3,255)).unwrap();
    let old=Rect{x:80,y:100,width:20,height:20};
    let new=Rect{x:160,..old};
    desktop.set_shell_interactive_regions(vec![old]).unwrap();
    let first=desktop.capture_shell_frame().unwrap();
    desktop.publish_shell_frame(first,image(400,240,[40,50,60,255])).unwrap();
    desktop.set_shell_interactive_regions(vec![new]).unwrap();
    let queued=desktop.capture_shell_frame().unwrap();
    desktop.set_bounds(w,Rect{x:10,y:40,width:300,height:180}).unwrap();
    let mut output=Frame::new(400,240,1600).unwrap();desktop.render_pending(&mut output).unwrap();
    assert!(desktop.shell_interactive_hit(Point{x:85,y:105}));
    assert!(!desktop.shell_interactive_hit(Point{x:165,y:105}));
    assert_eq!(pixel(&output,85,105),[40,50,60,255]);
    assert_eq!(pixel(&output,165,105),[1,2,3,255]);
    desktop.publish_shell_frame(queued,image(400,240,[70,80,90,255])).unwrap();
    desktop.render_pending(&mut output).unwrap();
    assert!(!desktop.shell_interactive_hit(Point{x:85,y:105}));
    assert!(desktop.shell_interactive_hit(Point{x:165,y:105}));
    assert_eq!(pixel(&output,85,105),[1,2,3,255]);
    assert_eq!(pixel(&output,165,105),[70,80,90,255]);
}

#[test]
fn independent_view_publications_share_one_damage_flush_without_losing_pixels() {
    fn compose(flush_each:bool)->Frame {
        let mut desktop=Desktop::new(240,180).unwrap();
        let window=desktop.add_window(Rect{x:20,y:40,width:120,height:110},Color::rgba(0,0,0,255)).unwrap();
        desktop.set_content(window,image(120,74,[10,20,30,255])).unwrap();
        desktop.set_shell_interactive_regions(vec![Rect{x:0,y:0,width:240,height:30}]).unwrap();
        let shell=desktop.capture_shell_frame().unwrap();
        desktop.publish_shell_frame(shell,image(240,180,[40,50,60,255])).unwrap();
        let mut output=Frame::new(240,180,960).unwrap();
        desktop.render_pending(&mut output).unwrap();
        for step in 0..3 {
            match step {
                0=>{let shell=desktop.capture_shell_frame().unwrap();desktop.publish_shell_frame(shell,image(240,180,[70,80,90,255])).unwrap();},
                1=>{desktop.set_decoration(window,7,4,image(120,110,[100,110,120,255]),vec![(100,Rect{x:0,y:0,width:120,height:36})]).unwrap();},
                _=>desktop.set_content(window,image(120,74,[130,140,150,255])).unwrap(),
            }
            if flush_each {desktop.render_pending(&mut output).unwrap();}
        }
        desktop.render_pending(&mut output).unwrap();
        let mut oracle=Frame::new(240,180,960).unwrap();desktop.render(&mut oracle);
        assert_eq!(output,oracle);
        assert_eq!(pixel(&output,10,10),[70,80,90,255]);
        assert_eq!(pixel(&output,30,50),[100,110,120,255]);
        assert_eq!(pixel(&output,30,90),[130,140,150,255]);
        assert!(desktop.render_pending(&mut output).unwrap().is_empty());
        output
    }
    assert_eq!(compose(false),compose(true));
}

#[test]
fn composition_backend_failure_preserves_damage_without_cpu_frame() {
    let mut desktop = aluminos_desktop::Desktop::new(100, 80).unwrap();
    let mut submitted = Vec::new();
    let failed = desktop.compose_pending::<(), aluminos_scene::Error>(|scene, damage| {
        submitted = damage.to_vec();
        let mut draws = 0;
        scene.visit_draws(100, 80, |_| draws += 1);
        assert!(draws > 0);
        Err(aluminos_scene::Error::NoSpace)
    });
    assert_eq!(failed, Err(aluminos_scene::Error::NoSpace));
    // Each output can capture the prepared scene without accepting damage.
    for x in [0, 50] {
        let viewport = Rect { x, y: 0, width: 50, height: 80 };
        desktop.prepared_scene().capture_viewport(viewport).unwrap();
    }
    assert!(!submitted.is_empty());
    let (_, accepted) = desktop.compose_pending::<(), aluminos_scene::Error>(|_, damage| {
        assert_eq!(damage, submitted);
        Ok(())
    }).unwrap();
    assert_eq!(accepted, submitted);
    desktop.compose_pending::<(), aluminos_scene::Error>(|_, damage| {
        assert!(damage.is_empty());
        Ok(())
    }).unwrap();
}

#[test]
fn composition_capture_consumes_damage_and_keeps_independent_geometry() {
    use aluminos_scene::composition::Source;
    let mut desktop=Desktop::new(400,240).unwrap();
    let old=Rect{x:10,y:40,width:100,height:100};
    let window=desktop.add_window(old,Color::rgba(0,0,0,255)).unwrap();
    let pixels=image(100,64,[10,20,30,255]);
    desktop.set_content(window,pixels.clone()).unwrap();
    let (first,damage)=desktop.capture_composition().unwrap();
    assert!(!damage.is_empty());
    desktop.compose_pending::<_,aluminos_scene::Error>(|_,damage| {
        assert!(damage.is_empty()); Ok(())
    }).unwrap();
    desktop.set_bounds(window,Rect{x:200,..old}).unwrap();
    let (second,damage)=desktop.capture_composition().unwrap();
    assert!(!damage.is_empty());
    drop(desktop);
    let location=|packet:&aluminos_scene::composition::Composition| {
        packet.draws().find_map(|draw| match draw.source {
            Source::Image{image,..} if image.same_publication(&pixels)=>Some((draw.id,draw.destination)),
            _=>None,
        }).unwrap()
    };
    let (first_id,first_rect)=location(&first);
    let (second_id,second_rect)=location(&second);
    assert_eq!(first_id,second_id);
    assert_eq!(second_rect.x-first_rect.x,190);
    assert_eq!(first_rect.y,second_rect.y);
}

#[test]
fn transient_image_is_clipped_retained_and_removed_by_both_compositors() {
    use aluminos_scene::composition::Source;
    let mut d=Desktop::new(160,120).unwrap();
    let w=d.add_window(Rect{x:10,y:10,width:100,height:100},Color::rgba(0,0,0,255)).unwrap();
    d.set_content(w,image(100,64,[20,40,60,255])).unwrap();
    let glyph=image(20,10,[80,0,0,128]);
    let viewport=Rect{x:10,y:46,width:100,height:64};
    let clips=[Rect{x:10,y:46,width:15,height:10},Rect{x:15,y:46,width:15,height:10}];
    d.set_transient_image(Some((&glyph,Point{x:-5,y:0},viewport,&clips))).unwrap();
    let mut out=Frame::new(160,120,640).unwrap();d.render_pending(&mut out).unwrap();
    assert_eq!(pixel(&out,10,46),[90,20,30,255]);
    assert_eq!(pixel(&out,20,46),[90,20,30,255],"overlapping clips must not double blend");
    assert_eq!(pixel(&out,25,46),[20,40,60,255],"image and viewport clipping");
    let proof=d.body_proof(w,&out).unwrap();assert_eq!(proof.source,proof.output,"body proof excludes transient pixels");
    let (first,_)=d.capture_composition().unwrap();
    let retained:Vec<_>=first.draws().filter_map(|draw|match draw.source {Source::Image{image,..} if image.width()==15=>Some(image.clone()),_=>None}).collect();
    assert!(!retained.is_empty());
    d.set_transient_image(Some((&glyph,Point{x:-5,y:0},viewport,&clips))).unwrap();
    let (second,damage)=d.capture_composition().unwrap();assert!(damage.is_empty(),"unchanged publication has no damage");
    assert!(second.draws().any(|draw|matches!(draw.source,Source::Image{image,..} if retained.iter().any(|old|old.same_publication(image)))));
    d.set_transient_image(None).unwrap();let damage=d.render_pending(&mut out).unwrap();assert!(!damage.is_empty());
    assert_eq!(pixel(&out,10,46),[20,40,60,255]);
    // The already captured packet remains usable after the producer clears it.
    assert!(first.draws().any(|draw|matches!(draw.source,Source::Image{image,..} if image.width()==15)));
}

#[test]
fn transient_overlay_move_and_extreme_positions_preserve_pixels_and_damage() {
    let mut d=Desktop::new(100,100).unwrap();let glyph=image(8,8,[240,240,240,255]);
    let viewport=Rect{x:5,y:5,width:60,height:60};let clips=[viewport];
    let mut out=Frame::new(100,100,400).unwrap();
    d.set_transient_image(Some((&glyph,Point{x:0,y:0},viewport,&clips))).unwrap();d.render_pending(&mut out).unwrap();
    assert_eq!(pixel(&out,5,5),[240,240,240,255]);
    d.set_transient_image(Some((&glyph,Point{x:20,y:10},viewport,&clips))).unwrap();d.render_pending(&mut out).unwrap();
    assert_eq!(pixel(&out,5,5),[24,28,38,255]);assert_eq!(pixel(&out,25,15),[240,240,240,255]);
    for x in [i32::MIN,i32::MAX] {
        d.set_transient_image(Some((&glyph,Point{x,y:0},viewport,&clips))).unwrap();d.render_pending(&mut out).unwrap();
        assert_eq!(pixel(&out,25,15),[24,28,38,255]);
    }
}

#[test]
fn rounded_chrome_exposes_underlying_pixels_and_pointer_target() {
    let mut desktop = Desktop::new(220, 180).unwrap();
    let lower = desktop.add_window(Rect{x:0,y:0,width:190,height:160}, Color::rgba(100,0,0,255)).unwrap();
    desktop.set_content(lower,image(190,124,[100,0,0,255])).unwrap();
    let bounds = Rect{x:40,y:48,width:100,height:90};
    let upper = desktop.add_window(bounds,Color::rgba(0,100,0,255)).unwrap();
    desktop.set_decoration(upper,12,2,image(100,90,[0,100,0,255]),
        vec![(100,Rect{x:0,y:0,width:100,height:36})]).unwrap();
    let mut output = Frame::new(220,180,880).unwrap();
    desktop.render_pending(&mut output).unwrap();
    for (x,y,expected,color) in [(40,48,lower,[100,0,0,255]),(51,48,upper,[0,100,0,255])] {
        let point = Point{x,y};
        assert_eq!(desktop.window_at(point),Some(expected));
        assert_eq!(pixel(&output,x as usize,y as usize),color);
        assert_eq!(desktop.decoration_hit(point).is_some(),expected==upper);
    }
}

#[test]
fn returning_to_an_old_extent_does_not_restore_retired_title_controls() {
    let mut desktop = Desktop::new(400, 240).unwrap();
    let bounds = Rect { x: 10, y: 40, width: 100, height: 100 };
    let window = desktop.add_window(bounds, Color::rgba(0, 0, 0, 255)).unwrap();
    let controls = vec![(102, Rect { x: 0, y: 0, width: 60, height: 30 })];
    let point = Point { x: 30, y: 55 };
    let chrome = image(100, 100, [90, 80, 70, 255]);
    assert!(desktop.set_decoration(window, 7, 4, chrome.clone(), controls.clone()).unwrap());
    desktop.set_bounds(window, Rect { width: 140, ..bounds }).unwrap();
    desktop.set_bounds(window, bounds).unwrap();
    assert_eq!(desktop.decoration_hit(point), None);
    assert!(!desktop.set_decoration(window, 7, 4, chrome.clone(), controls.clone()).unwrap());
    assert!(desktop.set_decoration(window, 7, 6, chrome.clone(), vec![]).unwrap());
    assert!(!desktop.set_decoration(window, 7, 4, chrome, controls).unwrap());
    assert_eq!(desktop.decoration_hit(point), None);
}

#[test]
fn same_size_tab_switch_retires_the_previous_strip_capture() {
    let mut desktop = Desktop::new(400, 240).unwrap();
    let bounds = Rect { x: 10, y: 40, width: 100, height: 100 };
    let [a, b] = [(); 2].map(|_| desktop.add_window(bounds, Color::rgba(0, 0, 0, 255)).unwrap());
    desktop.merge_groups(b, a).unwrap();
    let chrome = image(100, 100, [90, 80, 70, 255]);
    let controls = vec![(102, Rect { x: 0, y: 0, width: 60, height: 30 })];
    assert!(desktop.set_decoration(b, 7, 4, chrome.clone(), controls.clone()).unwrap());
    desktop.select_group_tab(a).unwrap();
    desktop.select_group_tab(b).unwrap();
    assert_eq!(desktop.decoration_hit(Point { x: 30, y: 55 }), None);
    assert!(!desktop.set_decoration(b, 7, 4, chrome.clone(), controls.clone()).unwrap());
    assert!(desktop.set_decoration(b, 7, 5, chrome, controls).unwrap());
    assert!(desktop.decoration_hit(Point { x: 30, y: 55 }).is_some());
}

#[test]
fn first_in_flight_decoration_is_rejected_after_group_changes() {
    let mut desktop = Desktop::new(400, 240).unwrap();
    let bounds = Rect { x: 10, y: 40, width: 100, height: 100 };
    let [a, b] = [(); 2].map(|_| desktop.add_window(bounds, Color::rgba(0, 0, 0, 255)).unwrap());
    desktop.request_decoration(b, 7, 4, (100, 100)).unwrap();
    desktop.merge_groups(b, a).unwrap();
    let chrome = image(100, 100, [90, 80, 70, 255]);
    assert!(!desktop.set_decoration(b, 7, 4, chrome.clone(), vec![]).unwrap());
    desktop.request_decoration(b, 7, 5, (100, 100)).unwrap();
    assert!(desktop.set_decoration(b, 7, 5, chrome, vec![]).unwrap());
}

#[test]
fn resize_preserves_only_a_live_header_request_for_the_target_extent() {
    let mut desktop = Desktop::new(400, 240).unwrap();
    let bounds = Rect { x: 10, y: 40, width: 100, height: 100 };
    let [a, b] = [(); 2].map(|_| desktop.add_window(bounds, Color::rgba(0, 0, 0, 255)).unwrap());
    desktop.request_decoration(b, 7, 4, (120, 100)).unwrap();
    desktop.merge_groups(b, a).unwrap();
    desktop.set_bounds(b, Rect { width: 120, ..bounds }).unwrap();
    assert!(!desktop.set_decoration(b, 7, 4, image(120, 100, [35; 4]), vec![]).unwrap());

    desktop.request_decoration(b, 7, 5, (140, 100)).unwrap();
    desktop.set_bounds(b, Rect { width: 140, ..bounds }).unwrap();
    assert!(desktop.set_decoration(b, 7, 5, image(140, 100, [60; 4]), vec![]).unwrap());
}

#[test]
fn panel_click_does_not_duplicate_the_keyboard_launcher_request() {
    use aluminos_input::{Axis, Button, Event, InputSink};
    let mut desktop = Desktop::new(200, 140).unwrap();
    let panel = Rect { x: 0, y: 100, width: 200, height: 40 };
    desktop.set_shell_interactive_regions(vec![panel]).unwrap();
    let mut layout = desktop.capture_shell_frame().unwrap();
    let start = Rect { x: 4, y: 102, width: 32, height: 32 };
    layout.controls.push((1, start));
    let background = image(200, 140, [0; 4]);
    desktop.publish_shell_frame(layout, background.clone()).unwrap();
    desktop.batch(&[
        Event::Absolute { axis: Axis::X, position: 6553 },
        Event::Absolute { axis: Axis::Y, position: 55000 },
        Event::Button { button: Button::Primary, pressed: true },
        Event::Button { button: Button::Primary, pressed: false },
    ]);
    assert_eq!(desktop.take_launcher_anchor(), None);
    desktop.request_launcher();
    assert_eq!(desktop.take_launcher_anchor(), Some(Point { x: 0, y: 139 }));
    assert_eq!(desktop.take_launcher_anchor(), None);
    let no_start = desktop.capture_shell_frame().unwrap();
    desktop.publish_shell_frame(no_start, background).unwrap();
    desktop.batch(&[Event::Button { button: Button::Primary, pressed: true }]);
    assert_eq!(desktop.take_launcher_anchor(), None);
}

#[test]
fn selecting_tab_keeps_previous_pixels_until_matching_strip_arrives() {
    let bounds = Rect { x: 10, y: 40, width: 100, height: 100 };
    let mut desktop = Desktop::new(240, 180).unwrap();
    let [a, b] = [(); 2].map(|_| desktop.add_window(bounds, Color::rgba(0, 0, 0, 255)).unwrap());
    desktop.merge_groups(b, a).unwrap();
    let red = [200, 0, 0, 255];
    let blue = [0, 0, 200, 255];
    let green = [0, 200, 0, 255];
    desktop.set_content(b, image(100, 68, red)).unwrap();
    desktop.set_content(a, image(100, 68, blue)).unwrap();
    desktop.set_decoration(b, 7, 1, image(100, 100, green), vec![]).unwrap();
    desktop.select_group_tab(a).unwrap();
    let mut frame = Frame::new(240, 180, 960).unwrap();
    desktop.render_pending(&mut frame).unwrap();
    assert_eq!(pixel(&frame, 50, 50), green);
    assert_eq!(pixel(&frame, 50, 100), red);
    assert!(desktop.waiting_for_group_frame(a));
    desktop.request_decoration(a, 8, 2, (100, 100)).unwrap();
    let controls = vec![(102, Rect { x: 0, y: 0, width: 60, height: 30 })];
    assert!(!desktop.set_decoration(a, 8, 1, image(100, 100, red), controls.clone()).unwrap());
    assert_eq!(desktop.decoration_hit(Point { x: 50, y: 50 }), None);
    assert!(desktop.set_decoration(a, 8, 2, image(100, 100, red), controls).unwrap());
    desktop.render_pending(&mut frame).unwrap();
    assert_eq!(pixel(&frame, 50, 50), red);
    assert_eq!(pixel(&frame, 50, 100), blue);
    assert!(!desktop.waiting_for_group_frame(a));
    assert!(desktop.decoration_hit(Point { x: 50, y: 50 }).is_some());
}

#[test]
fn closing_tab_retires_gpu_frame_after_successor_and_last_compositor_reader() {
    use aluminos_scene::{GpuImageDomain, PixelFormat};
    let bounds = Rect { x: 10, y: 40, width: 100, height: 100 };
    let mut desktop = Desktop::new(240, 180).unwrap();
    let [a, b] = [(); 2].map(|_| desktop.add_window(bounds, Color::rgba(0, 0, 0, 255)).unwrap());
    desktop.merge_groups(b, a).unwrap();
    let (body, retirement) = GpuImageDomain::default()
        .publish(100, 64, PixelFormat::Rgba8Premultiplied).unwrap();
    desktop.set_configured_gpu_content(b, body, 1, None).unwrap();
    desktop.set_decoration(b, 7, 1, image(100, 100, [30; 4]), vec![]).unwrap();
    desktop.select_group_tab(a).unwrap();
    desktop.select_group_tab(b).unwrap();
    desktop.remove_window(b).unwrap();
    assert!(desktop.waiting_for_group_frame(a));
    let (reader, _) = desktop.capture_composition().unwrap();
    desktop.request_decoration(a, 8, 2, (100, 100)).unwrap();
    assert!(desktop.set_decoration(a, 8, 2, image(100, 100, [60; 4]), vec![]).unwrap());
    assert!(!desktop.waiting_for_group_frame(a));
    assert!(!retirement.retired());
    drop(reader);
    assert!(retirement.retired());
}
