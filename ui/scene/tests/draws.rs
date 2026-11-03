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
        scene.visit_draws(17, 15, |draw| {
            let r = draw.destination;
            assert!(r.x + r.width <= 17 && r.y + r.height <= 15);
            for y in 0..r.height { for x in 0..r.width {
                let src = match draw.source {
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
