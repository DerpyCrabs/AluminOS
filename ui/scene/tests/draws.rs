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
