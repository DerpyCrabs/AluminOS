use aluminos_scene::{Color, Content, CpuRenderer, Frame, Image, Node, Point, Rect, Renderer, Scene};
use aluminos_scene::composition::Source;

fn image() -> Image {
    let mut frame = Frame::new(9, 7, 40).unwrap();
    for (i, p) in frame.bytes_mut().chunks_exact_mut(4).enumerate() {
        p.copy_from_slice(&[(i % 100) as u8, 10, 20, 128]);
    }
    frame.freeze().unwrap()
}

#[test]
fn clipped_draw_stream_matches_cpu_pixels_and_order() {
    let image = image();
    for offset in -12..12 {
        let mut scene = Scene::new();
        let root = scene.insert(None, Node {
            position: Point { x: offset, y: -2 },
            clip: Some(Rect { x: 1, y: 1, width: 13, height: 12 }),
            content: Content::Solid { width: 18, height: 16, color: Color::rgba(60, 30, 90, 190) },
        }).unwrap();
        scene.set_shadow(root, true).unwrap();
        scene.set_clip_radius(root, 4).unwrap();
        scene.insert(Some(root), Node {
            position: Point { x: -1, y: 3 }, clip: None,
            content: Content::Images(vec![
                (Point { x: 0, y: 0 }, image.clone()),
                (Point { x: 5, y: 2 }, image.region(2, 1, 4, 5).unwrap()),
            ]),
        }).unwrap();
        let mut reference = Frame::new(17, 15, 68).unwrap();
        CpuRenderer.render(&scene, &mut reference);
        let mut pixels = vec![0u8; 17 * 15 * 4];
        let packet = scene.capture_composition(17, 15).unwrap();
        drop(scene);
        packet.visit_draws(|draw| {
            let r = draw.destination;
            assert!(r.x + r.width <= 17 && r.y + r.height <= 15);
            for y in 0..r.height { for x in 0..r.width {
                let src = match draw.source {
                    Source::GpuImage { .. } => panic!("CPU fixture contains GPU image"),
                    Source::Solid(c) => [
                        ((c.r as u32 * c.a as u32 + 127) / 255) as u8,
                        ((c.g as u32 * c.a as u32 + 127) / 255) as u8,
                        ((c.b as u32 * c.a as u32 + 127) / 255) as u8, c.a],
                    Source::Image { image, x: sx, y: sy } => {
                        let at = (sy + y) as usize * image.stride() + (sx + x) as usize * 4;
                        image.bytes()[at..at + 4].try_into().unwrap()
                    },
                };
                let at = ((r.y + y) * 17 + r.x + x) as usize * 4;
                for c in 0..4 {
                    pixels[at + c] = (src[c] as u32 +
                        (pixels[at + c] as u32 * (255 - src[3] as u32) + 127) / 255) as u8;
                }
            }}
        });
        assert_eq!(pixels, reference.bytes(), "offset={offset}");
    }
}

#[test]
fn publication_identity_survives_motion_but_not_replacement_or_view_change() {
    let image = image();
    let mut scene = Scene::new();
    let id = scene.insert(None, Node { position: Point { x: 0, y: 0 }, clip: None,
        content: Content::Image(image.clone()) }).unwrap();
    let mut node = scene.get(id).unwrap().clone();
    node.position.x = 3;
    scene.update(id, node).unwrap();
    let mut count = 0;
    scene.visit_draws(20, 20, |draw| {
        if let Source::Image { image: retained, .. } = draw.source {
            assert!(retained.same_publication(&image));
            count += 1;
        }
    });
    assert_eq!(count, 1);
    let view = image.region(1, 1, 2, 2).unwrap();
    assert!(view.same_publication(&image.region(1, 1, 2, 2).unwrap()));
    assert!(!view.same_publication(&image));
    assert!(!view.same_publication(&image.region(2, 1, 2, 2).unwrap()));
    let mut replacement = Frame::new(9, 7, 40).unwrap();
    replacement.bytes_mut().copy_from_slice(image.bytes());
    assert!(!image.same_publication(&replacement.freeze().unwrap()));
}

#[test]
fn cached_publication_does_not_pin_producer_pixels_or_match_republication() {
    let original = image();
    let publication = original.publication();
    assert!(publication.matches(&original));
    assert!(publication.image().unwrap().same_publication(&original));
    let mut frame = original.try_into_frame().expect("cache metadata must not retain readers");
    assert!(publication.image().is_none());
    frame.bytes_mut()[0] = 42;
    let next = frame.freeze().unwrap();
    assert!(!publication.matches(&next));
    assert!(publication.image().is_none());
    let next_publication = next.publication();
    drop(next);
    assert!(next_publication.image().is_none());
}

#[test]
fn cached_region_recovers_exact_view_only_while_pixels_remain_owned() {
    let original = image();
    let view = original.region(2, 3, 4, 2).unwrap();
    let publication = view.publication();
    drop(view);
    let recovered = publication.image().unwrap();
    assert!(publication.matches(&recovered));
    assert!(recovered.same_publication(&original.region(2, 3, 4, 2).unwrap()));
    assert!(!publication.matches(&original));
    drop(recovered);
    let frame = original.try_into_frame().unwrap();
    assert!(publication.image().is_none());
    drop(frame);
}

#[test]
fn captured_draws_survive_producer_mutation_without_copying_pixels() {
    use aluminos_scene::composition::DrawId;
    let original = image();
    let address = original.bytes().as_ptr() as usize;
    let publication = original.publication();
    let mut scene = Scene::new();
    let id = scene.insert(None, Node { position: Point { x: -2, y: 3 }, clip: None,
        content: Content::Image(original) }).unwrap();
    let packet = scene.capture_composition(20, 20).unwrap();
    scene.remove(id).unwrap();
    // Send the independent input to another owner, after the producer closed
    // its node. Pixel storage must be exactly the same retained allocation.
    std::thread::spawn(move || {
        assert_eq!(packet.extent(), (20, 20));
        let info = packet.image_info(DrawId { node: id, slot: 0 }).unwrap();
        assert_eq!((info.width, info.height), (9, 7));
        let mut draws = 0;
        packet.visit_draws(|draw| {
            assert_eq!((draw.destination.x, draw.destination.y), (0, 3));
            let Source::Image { image, x, y } = draw.source else { panic!("image draw"); };
            assert_eq!((x, y), (2, 0));
            assert_eq!(image.bytes().as_ptr() as usize, address);
            draws += 1;
        });
        assert_eq!(draws, 1);
    }).join().unwrap();
    assert!(publication.image().is_none(), "packet drop releases producer readers");
    assert!(scene.capture_composition(20, 20).unwrap().image_info(DrawId { node: id, slot: 0 }).is_none());
}

#[test]
fn hidden_image_shapes_preserve_cache_identity_without_pinning_pixels() {
    use aluminos_scene::composition::DrawId;
    let original = image();
    let publication = original.publication();
    let mut scene = Scene::new();
    let id = scene.insert(None, Node { position: Point { x: 50, y: 0 }, clip: None,
        content: Content::Images(vec![
            (Point { x: 0, y: 0 }, original.clone()),
            (Point { x: 1, y: 0 }, original.region(1, 1, 2, 3).unwrap()),
        ]) }).unwrap();
    drop(original);
    let packet = scene.capture_composition(20, 20).unwrap();
    drop(scene);
    assert!(publication.image().is_none(), "offscreen metadata must not retain pixels");
    assert_eq!(packet.image_info(DrawId { node: id, slot: 0 }).unwrap().width, 9);
    assert_eq!(packet.image_info(DrawId { node: id, slot: 1 }).unwrap().height, 3);
    assert!(packet.image_info(DrawId { node: id, slot: 2 }).is_none());
    packet.visit_draws(|_| panic!("offscreen draw"));
}

#[test]
fn monitor_viewports_share_images_and_clip_straddling_windows() {
    let image=image();let mut scene=Scene::new();
    let node=scene.insert(None,Node {position:Point{x:-4,y:3},clip:None,content:Content::Image(image.clone())}).unwrap();
    let left=scene.capture_viewport(Rect{x:-8,y:0,width:8,height:12}).unwrap();
    let right=scene.capture_viewport(Rect{x:0,y:2,width:10,height:8}).unwrap();
    let l=left.draws().next().unwrap();let r=right.draws().next().unwrap();
    assert_eq!(l.id,r.id);assert_eq!(l.id.node,node);
    assert_eq!((l.destination.x,l.destination.y,l.destination.width,l.destination.height),(4,3,4,7));
    assert_eq!((r.destination.x,r.destination.y,r.destination.width,r.destination.height),(0,1,5,7));
    match (l.source,r.source) {
        (Source::Image{image:a,x:ax,y:ay},Source::Image{image:b,x:bx,y:by})=>{
            assert_eq!((ax,ay,bx,by),(0,0,4,0));
            assert_eq!(a.bytes().as_ptr(),image.bytes().as_ptr());
            assert_eq!(b.bytes().as_ptr(),image.bytes().as_ptr());
        },_=>panic!("expected shared image"),
    }
    let offscreen=scene.capture_viewport(Rect{x:100,y:0,width:10,height:10}).unwrap();
    assert_eq!(offscreen.draws().len(),0);
    assert_eq!(offscreen.image_info(l.id),left.image_info(l.id));
    assert!(scene.capture_viewport(Rect{x:0,y:0,width:0,height:10}).is_err());
}

#[test]
fn opaque_cover_discards_only_layers_hidden_on_this_output() {
    let mut scene = Scene::new();
    let background = scene.insert(None, Node {
        position: Point { x: 0, y: 0 }, clip: None, content: Content::Image(image()),
    }).unwrap();
    let insert = |scene: &mut Scene, x, width, alpha| scene.insert(None, Node {
        position: Point { x, y: 0 }, clip: None,
        content: Content::Solid { width, height: 7, color: Color::rgba(0, 0, 0, alpha) },
    }).unwrap();
    let translucent = insert(&mut scene, 0, 9, 254);
    let cover = insert(&mut scene, 4, 5, 255);
    let overlay = insert(&mut scene, 4, 1, 128);
    let visible = |x, width| scene.capture_viewport(Rect { x, y: 0, width, height: 7 })
        .unwrap().draws().map(|draw| draw.id.node).collect::<Vec<_>>();
    assert_eq!(visible(4, 5), [cover, overlay]);
    assert_eq!(visible(0, 9), [background, translucent, cover, overlay]);
}

#[test]
fn opaque_window_image_hides_covered_draws_but_keeps_the_desktop_and_cursor() {
    let mut scene = Scene::new();
    let mut insert = |x, content| scene.insert(None, Node {
        position: Point { x, y: 0 }, clip: None, content,
    }).unwrap();
    let background = insert(0, Content::Image(image()));
    let solid = |width| Content::Solid { width, height: 2, color: Color::rgba(8, 9, 10, 255) };
    let _hidden = insert(3, solid(2));
    let mut frame = Frame::new(5, 2, 20).unwrap();
    frame.bytes_mut().fill(255);
    let window = insert(2, Content::Image(frame.freeze().unwrap()));
    let cursor = insert(4, solid(1));
    let packet = scene.capture_composition(9, 7).unwrap();
    assert_eq!(packet.draws().map(|draw| draw.id.node).collect::<Vec<_>>(),
               [background, window, cursor]);
}

#[test]
fn rounded_parent_clips_every_child_at_the_same_output_seam() {
    let mut scene = Scene::new();
    let clip = Rect { x: 0, y: 0, width: 22, height: 22 };
    let root = scene.insert(None, Node { clip: Some(clip), ..Node::group() }).unwrap();
    scene.set_clip_radius(root, 11).unwrap();
    for (top, color) in [(0, Color::rgba(190, 0, 0, 255)), (11, Color::rgba(0, 190, 0, 255))] {
        scene.insert(Some(root), Node { position: Point { x: 0, y: top }, clip: None,
            content: Content::Solid { width: 22, height: 11, color } }).unwrap();
    }
    let mut frame = Frame::new(22, 22, 88).unwrap();
    CpuRenderer.render(&scene, &mut frame);
    let mut covered = [false; 22 * 22];
    for x in [0, 11] {
        let packet = scene.capture_viewport(Rect { x, width: 11, ..clip }).unwrap();
        for draw in packet.draws() {
            let r = draw.destination;
            for row in r.y..r.y + r.height {
                for col in r.x..r.x + r.width {
                    covered[(row * 22 + x as u32 + col) as usize] = true;
                }
            }
        }
    }
    for (i, &visible) in covered.iter().enumerate() {
        let dx = 2 * (i as i32 % 22) - 21;
        let dy = 2 * (i as i32 / 22) - 21;
        let inside = dx * dx + dy * dy <= 22 * 22;
        assert_eq!(visible, inside);
        assert_eq!(frame.bytes()[4 * i + 3] == 255, inside);
    }
}

#[test]
fn isolated_children_blend_once_across_a_partial_repaint() {
    let mut scene = Scene::new();
    let solid = |width, height, color| Content::Solid { width, height, color };
    scene.insert(None, Node { content: solid(12, 8, Color::rgba(0, 0, 255, 255)), ..Node::group() }).unwrap();
    let root = scene.insert(None, Node {
        position: Point { x: 2, y: 1 },
        clip: Some(Rect { x: 0, y: 0, width: 7, height: 5 }),
        content: solid(7, 5, Color::rgba(255, 0, 0, 255)),
    }).unwrap();
    scene.insert(Some(root), Node {
        position: Point { x: 2, y: 1 }, clip: None,
        content: solid(2, 2, Color::rgba(0, 255, 0, 255)),
    }).unwrap();
    let mut frame = Frame::new(12, 8, 48).unwrap();
    CpuRenderer.render(&scene, &mut frame);
    scene.set_root_opacity(root, 128).unwrap();
    CpuRenderer.render_damage(&scene, &mut frame, &[Rect { x: 3, y: 2, width: 3, height: 1 }]).unwrap();
    let row = &frame.bytes()[2 * 48..3 * 48];
    assert_eq!(&row[8..12], &[255, 0, 0, 255]);
    assert_eq!(&row[12..16], &[128, 0, 127, 255]);
    assert_eq!(&row[16..24], &[0, 128, 127, 255, 0, 128, 127, 255]);
    let packet = scene.capture_composition(12, 8).unwrap();
    let layers: Vec<_> = packet.draws().map(|d| d.isolation).collect();
    let isolation = Some(aluminos_scene::composition::Isolation { root, opacity: 128 });
    assert_eq!(layers, [None, isolation, isolation]);
}

#[test]
fn shadowed_opaque_window_culls_completely_covered_background_window() {
    let mut scene = Scene::new();
    let solid = |width, height, color| Content::Solid { width, height, color };
    let back = scene.insert(None, Node {
        position: Point { x: 20, y: 20 },
        clip: Some(Rect { x: 0, y: 0, width: 40, height: 30 }),
        content: solid(40, 30, Color::rgba(10, 20, 30, 255)),
    }).unwrap();
    let front = scene.insert(None, Node {
        position: Point { x: 10, y: 10 },
        clip: Some(Rect { x: 0, y: 0, width: 60, height: 50 }),
        content: solid(60, 50, Color::rgba(200, 100, 50, 255)),
    }).unwrap();
    scene.set_shadow(front, true).unwrap();
    let packet = scene.capture_composition(100, 100).unwrap();
    assert!(!packet.draws().any(|d| d.id.node == back), "covered window must be culled even behind a shadowed window");
    assert!(packet.draws().any(|d| d.id.node == front));
}

#[test]
fn partial_occlusion_crops_destination_and_source_offset_and_multi_window_culls() {
    let mut scene = Scene::new();
    let img = image(); // 9x7
    let back = scene.insert(None, Node {
        position: Point { x: 0, y: 0 },
        clip: None,
        content: Content::Image(img.clone()),
    }).unwrap();
    let left_cover = scene.insert(None, Node {
        position: Point { x: 0, y: 0 },
        clip: None,
        content: Content::Solid { width: 4, height: 7, color: Color::rgba(1, 2, 3, 255) },
    }).unwrap();
    let packet = scene.capture_composition(9, 7).unwrap();
    let back_draw = packet.draws().find(|d| d.id.node == back).expect("exposed right half");
    assert_eq!(back_draw.destination, aluminos_scene::composition::DrawRect { x: 4, y: 0, width: 5, height: 7 });
    match back_draw.source {
        Source::Image { x, y, .. } => assert_eq!((x, y), (4, 0)),
        _ => panic!("expected image source"),
    }
    let _right_cover = scene.insert(None, Node {
        position: Point { x: 4, y: 0 },
        clip: None,
        content: Content::Solid { width: 5, height: 7, color: Color::rgba(4, 5, 6, 255) },
    }).unwrap();
    let packet2 = scene.capture_composition(9, 7).unwrap();
    assert!(!packet2.draws().any(|d| d.id.node == back), "two adjacent opaque windows must together cull back");
    assert!(packet2.draws().any(|d| d.id.node == left_cover));
}

#[test]
fn translucent_isolation_does_not_occlude_background_but_is_culled_by_opaque_cover() {
    let mut scene = Scene::new();
    let solid = |width, height, color| Content::Solid { width, height, color };
    let back = scene.insert(None, Node {
        position: Point { x: 0, y: 0 },
        clip: None,
        content: solid(20, 20, Color::rgba(10, 20, 30, 255)),
    }).unwrap();
    let translucent = scene.insert(None, Node {
        position: Point { x: 0, y: 0 },
        clip: Some(Rect { x: 0, y: 0, width: 20, height: 20 }),
        content: solid(20, 20, Color::rgba(200, 0, 0, 255)),
    }).unwrap();
    scene.set_root_opacity(translucent, 128).unwrap();
    let p1 = scene.capture_composition(20, 20).unwrap();
    assert!(p1.draws().any(|d| d.id.node == back), "translucent root must not occlude background");
    let opaque_top = scene.insert(None, Node {
        position: Point { x: 0, y: 0 },
        clip: None,
        content: solid(20, 20, Color::rgba(0, 200, 0, 255)),
    }).unwrap();
    let p2 = scene.capture_composition(20, 20).unwrap();
    assert_eq!(p2.draws().map(|d| d.id.node).collect::<Vec<_>>(), [opaque_top]);
}

#[test]
fn packed_windows_pixels_are_opaque_and_preserve_red_and_blue() {
    use aluminos_scene::{Frame, Content, CpuRenderer, Node, Renderer, Scene};
    let bytes = vec![0, 0, 255, 0, 255, 0, 0, 37];
    let address = bytes.as_ptr();
    let image = Frame::from_bgrx(2, 1, bytes).unwrap();
    assert_eq!(image.bytes().as_ptr(), address);
    let mut scene = Scene::new();
    scene.insert(None, Node { content: Content::Image(image), ..Node::group() }).unwrap();
    let mut frame = Frame::new(2, 1, 8).unwrap();
    CpuRenderer.render(&scene, &mut frame);
    assert_eq!(frame.bytes(), &[255, 0, 0, 255, 0, 0, 255, 255]);
    assert!(Frame::from_bgrx(2, 1, vec![0; 7]).is_err());
}
