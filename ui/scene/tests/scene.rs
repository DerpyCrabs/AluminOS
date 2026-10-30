use aluminos_scene::*;

#[test]
fn external_backend_can_traverse_retained_nodes_and_write_frame() {
    struct Backend;
    impl Renderer for Backend {
        fn render(&mut self, scene: &Scene, frame: &mut Frame) {
            let root = scene.roots()[0];
            let child = scene.children(root).unwrap()[0];
            assert_eq!(scene.get(child).unwrap().position, Point { x: 2, y: 3 });
            assert_eq!((frame.width(), frame.height()), (1, 1));
            frame.bytes_mut().fill(255);
        }
    }
    let mut scene = Scene::new();
    let root = scene.insert(None, Node::group()).unwrap();
    scene
        .insert(
            Some(root),
            panel(2, 3, 1, 1, Color::rgba(255, 255, 255, 255)),
        )
        .unwrap();
    let mut frame = Frame::new(1, 1, 4).unwrap();
    let backend: &mut dyn Renderer = &mut Backend;
    backend.render(&scene, &mut frame);
    assert_eq!(frame.bytes(), [255; 4]);
}

#[test]
fn descendant_clips_intersect_and_subtree_order_survives_updates() {
    let mut scene = Scene::new();
    let mut outer = Node::group();
    outer.clip = Some(Rect {
        x: 1,
        y: 0,
        width: 2,
        height: 1,
    });
    let outer = scene.insert(None, outer).unwrap();
    let top = scene
        .insert(None, panel(2, 0, 1, 1, Color::rgba(0, 255, 0, 255)))
        .unwrap();
    let mut inner = Node::group();
    inner.position.x = 1;
    inner.clip = Some(Rect {
        x: 1,
        y: 0,
        width: 2,
        height: 1,
    });
    let inner = scene.insert(Some(outer), inner).unwrap();
    // Inserted after top, but still belongs to the earlier root's subtree.
    let leaf = scene
        .insert(Some(inner), panel(-1, 0, 4, 1, Color::rgba(255, 0, 0, 255)))
        .unwrap();
    let mut frame = Frame::new(4, 1, 16).unwrap();
    CpuRenderer.render(&scene, &mut frame);
    assert_eq!(pixel(&frame, 1, 0), [0; 4]);
    assert_eq!(pixel(&frame, 2, 0), [0, 255, 0, 255]);
    assert_eq!(pixel(&frame, 3, 0), [0; 4]);
    scene.remove(top).unwrap();
    CpuRenderer.render(&scene, &mut frame);
    assert_eq!(pixel(&frame, 2, 0), [255, 0, 0, 255]);
    assert!(scene.get(leaf).is_ok());
    scene.remove(inner).unwrap();
    assert!(scene.children(outer).unwrap().is_empty());
    CpuRenderer.render(&scene, &mut frame);
    assert!(frame.bytes().iter().all(|b| *b == 0));
}

fn panel(x: i32, y: i32, width: u32, height: u32, color: Color) -> Node {
    Node {
        position: Point { x, y },
        clip: None,
        content: Content::Solid {
            width,
            height,
            color,
        },
    }
}

fn pixel(frame: &Frame, x: usize, y: usize) -> &[u8] {
    let offset = y * frame.stride() + x * 4;
    &frame.bytes()[offset..offset + 4]
}

#[test]
fn retained_mutation_subtree_removal_and_stale_ids() {
    let mut scene = Scene::new();
    let group = scene.insert(None, Node::group()).unwrap();
    let child = scene
        .insert(Some(group), panel(0, 0, 2, 2, Color::rgba(255, 0, 0, 255)))
        .unwrap();
    let mut frame = Frame::new(3, 2, 16).unwrap();
    let mut renderer = CpuRenderer;
    renderer.render(&scene, &mut frame);
    assert_eq!(pixel(&frame, 0, 0), [255, 0, 0, 255]);
    let allocation = frame.bytes().as_ptr();
    scene
        .update(child, panel(1, 0, 1, 1, Color::rgba(0, 255, 0, 255)))
        .unwrap();
    renderer.render(&scene, &mut frame);
    assert_eq!(pixel(&frame, 0, 0), [0, 0, 0, 0]);
    assert_eq!(pixel(&frame, 1, 0), [0, 255, 0, 255]);
    assert_eq!(allocation, frame.bytes().as_ptr());
    scene.remove(group).unwrap();
    let replacement = scene.insert(None, Node::group()).unwrap();
    assert_ne!(group, replacement);
    assert_eq!(scene.get(child), Err(Error::InvalidNode));
    assert_eq!(scene.update(group, Node::group()), Err(Error::InvalidNode));
    assert_eq!(scene.remove(child), Err(Error::InvalidNode));
    assert_eq!(
        scene.insert(Some(group), Node::group()),
        Err(Error::InvalidNode)
    );
    renderer.render(&scene, &mut frame);
    assert!(frame.bytes().iter().all(|b| *b == 0));
}

#[test]
fn nested_clip_translation_tree_order_and_alpha() {
    let mut scene = Scene::new();
    scene
        .insert(None, panel(0, 0, 4, 3, Color::rgba(0, 0, 255, 255)))
        .unwrap();
    let mut group = Node::group();
    group.position = Point { x: 1, y: 1 };
    group.clip = Some(Rect {
        x: 0,
        y: 0,
        width: 2,
        height: 1,
    });
    let group = scene.insert(None, group).unwrap();
    scene
        .insert(
            Some(group),
            panel(-1, -1, 4, 4, Color::rgba(255, 0, 0, 128)),
        )
        .unwrap();
    scene
        .insert(None, panel(2, 1, 1, 1, Color::rgba(0, 255, 0, 255)))
        .unwrap();
    let mut frame = Frame::new(4, 3, 20).unwrap();
    let renderer: &mut dyn Renderer = &mut CpuRenderer;
    renderer.render(&scene, &mut frame);
    assert_eq!(pixel(&frame, 0, 1), [0, 0, 255, 255]);
    assert_eq!(pixel(&frame, 1, 1), [128, 0, 127, 255]);
    assert_eq!(pixel(&frame, 2, 1), [0, 255, 0, 255]);
    assert_eq!(pixel(&frame, 1, 2), [0, 0, 255, 255]);
    assert_eq!(&frame.bytes()[16..20], [0; 4]);
    assert_eq!(frame.format(), PixelFormat::Rgba8Premultiplied);
}

#[test]
fn transparent_edges_empty_clips_and_extreme_coordinates() {
    let mut scene = Scene::new();
    scene
        .insert(None, panel(-1, 0, 2, 1, Color::rgba(255, 100, 0, 128)))
        .unwrap();
    scene
        .insert(None, panel(0, 0, 2, 1, Color::rgba(255, 255, 255, 0)))
        .unwrap();
    let mut hidden = panel(0, 0, 1, 1, Color::rgba(255, 255, 255, 255));
    hidden.clip = Some(Rect {
        x: 0,
        y: 0,
        width: 0,
        height: 1,
    });
    scene.insert(None, hidden).unwrap();
    let far = scene
        .insert(
            None,
            panel(
                i32::MAX,
                i32::MIN,
                u32::MAX,
                u32::MAX,
                Color::rgba(255, 255, 255, 255),
            ),
        )
        .unwrap();
    scene
        .insert(
            Some(far),
            panel(i32::MAX, 0, 1, 1, Color::rgba(255, 255, 255, 255)),
        )
        .unwrap();
    let mut frame = Frame::new(2, 1, 8).unwrap();
    CpuRenderer.render(&scene, &mut frame);
    assert_eq!(pixel(&frame, 0, 0), [128, 50, 0, 128]);
    assert_eq!(pixel(&frame, 1, 0), [0, 0, 0, 0]);
    assert!(matches!(Frame::new(2, 1, 7), Err(Error::InvalidFrame)));
    assert!(matches!(
        Frame::new(1, u32::MAX, usize::MAX),
        Err(Error::InvalidFrame)
    ));
    let mut empty = Frame::new(0, 0, 0).unwrap();
    CpuRenderer.render(&scene, &mut empty);
    assert!(empty.bytes().is_empty());
}

#[test]
fn frozen_image_validates_visible_channels_but_not_padding() {
    for channel in 0..3 {
        let mut frame = Frame::new(1, 1, 7).unwrap();
        frame.bytes_mut()[channel] = 1;
        assert!(matches!(
            frame.freeze(),
            Err(Error::InvalidPremultipliedPixel)
        ));
    }
    let mut frame = Frame::new(1, 1, 7).unwrap();
    frame
        .bytes_mut()
        .copy_from_slice(&[64, 32, 16, 64, 255, 254, 253]);
    let image = frame.freeze().unwrap();
    assert_eq!((image.width(), image.height(), image.stride()), (1, 1, 7));
    assert_eq!(image.format(), PixelFormat::Rgba8Premultiplied);
    assert_eq!(image.bytes(), &[64, 32, 16, 64, 255, 254, 253]);
    assert!(
        Frame::new(0, 2, 0)
            .unwrap()
            .freeze()
            .unwrap()
            .bytes()
            .is_empty()
    );
    assert!(
        Frame::new(2, 0, 8)
            .unwrap()
            .freeze()
            .unwrap()
            .bytes()
            .is_empty()
    );
}

#[test]
fn retained_image_translates_clips_and_blends_exact_rgba_without_mutating_source() {
    let mut source = Frame::new(3, 2, 15).unwrap();
    source.bytes_mut().copy_from_slice(&[
        255, 0, 0, 255, 0, 0, 0, 0, 0, 64, 0, 64, 250, 251, 252, 10, 20, 30, 255, 128, 0, 0, 128,
        0, 0, 255, 255, 253, 254, 255,
    ]);
    let image = source.freeze().unwrap();
    let before = image.bytes().to_vec();
    let mut scene = Scene::new();
    scene
        .insert(None, panel(0, 0, 4, 3, Color::rgba(0, 0, 255, 128)))
        .unwrap();
    let mut parent = Node::group();
    parent.position = Point { x: 1, y: 1 };
    parent.clip = Some(Rect {
        x: -1,
        y: -1,
        width: 3,
        height: 2,
    });
    let parent = scene.insert(None, parent).unwrap();
    let node = Node {
        position: Point { x: -1, y: -1 },
        clip: Some(Rect {
            x: 0,
            y: 0,
            width: 2,
            height: 2,
        }),
        content: Content::Image(image.clone()),
    };
    let id = scene.insert(Some(parent), node).unwrap();
    let mut frame = Frame::new(4, 3, 19).unwrap();
    CpuRenderer.render(&scene, &mut frame);
    assert_eq!(pixel(&frame, 0, 0), [255, 0, 0, 255]);
    assert_eq!(pixel(&frame, 1, 0), [0, 0, 128, 128]);
    assert_eq!(pixel(&frame, 0, 1), [10, 20, 30, 255]);
    assert_eq!(pixel(&frame, 1, 1), [128, 0, 64, 192]);
    assert_eq!(pixel(&frame, 2, 1), [0, 0, 128, 128]);
    assert_eq!(pixel(&frame, 0, 2), [0, 0, 128, 128]);
    for row in frame.bytes().chunks_exact(19) {
        assert_eq!(&row[16..], [0; 3]);
    }
    // Screen clipping must advance the source origin, including its padded row stride.
    let mut moved = scene.get(id).unwrap().clone();
    moved.position = Point { x: -2, y: -2 };
    moved.clip = None;
    scene.update(id, moved).unwrap();
    CpuRenderer.render(&scene, &mut frame);
    assert_eq!(pixel(&frame, 0, 0), [128, 0, 64, 192]);
    assert_eq!(pixel(&frame, 1, 0), [0, 0, 255, 255]);
    assert_eq!(pixel(&frame, 2, 0), [0, 0, 128, 128]);
    assert_eq!(image.bytes(), before);
}

#[test]
fn damage_matches_full_render_and_preserves_padding_and_other_pixels() {
    let mut scene = Scene::new();
    scene.insert(None, panel(0, 0, 6, 4, Color::rgba(30, 60, 90, 255))).unwrap();
    let moving = scene.insert(None, panel(1, 1, 2, 2, Color::rgba(240, 40, 80, 128))).unwrap();
    let mut actual = Frame::new(6, 4, 28).unwrap();
    CpuRenderer.render(&scene, &mut actual);
    for row in actual.bytes_mut().chunks_exact_mut(28) { row[24..].fill(177); }
    let before = actual.bytes().to_vec();
    scene.update(moving, panel(2, 1, 2, 2, Color::rgba(240, 40, 80, 128))).unwrap();
    let mut expected = Frame::new(6, 4, 28).unwrap();
    CpuRenderer.render(&scene, &mut expected);
    // Overlap must not blend a translucent node twice. Offscreen rectangles
    // must clip without affecting either visible pixels or row padding.
    CpuRenderer.render_damage(&scene, &mut actual, &[
        Rect { x: 1, y: 1, width: 3, height: 2 },
        Rect { x: 2, y: 1, width: 1, height: 1 },
        Rect { x: -8, y: -8, width: 2, height: 2 },
    ]).unwrap();
    for y in 0..4 { for x in 0..6 {
        assert_eq!(pixel(&actual, x, y), pixel(&expected, x, y));
        if !(1..4).contains(&x) || !(1..3).contains(&y) {
            assert_eq!(pixel(&actual, x, y), &before[y * 28 + x * 4..y * 28 + x * 4 + 4]);
        }
    }
    }
    for row in actual.bytes().chunks_exact(28) { assert_eq!(&row[24..], &[177; 4]); }
}

#[test]
fn damage_preserves_bgra_format_and_empty_damage_is_noop() {
    let mut scene = Scene::new();
    scene.insert(None, panel(0, 0, 1, 1, Color::rgba(90, 60, 30, 255))).unwrap();
    let mut frame = Frame::new_with_format(2, 2, 8, PixelFormat::Bgra8Premultiplied).unwrap();
    frame.bytes_mut().fill(255);
    CpuRenderer.render_damage(&scene, &mut frame, &[]).unwrap();
    assert_eq!(frame.bytes(), &[255; 16]);
    CpuRenderer.render_damage(&scene, &mut frame, &[Rect { x: 0, y: 0, width: 1, height: 1 }]).unwrap();
    assert_eq!(frame.format(), PixelFormat::Bgra8Premultiplied);
    assert_eq!(&frame.bytes()[..4], &[30, 60, 90, 255]);
    assert_eq!(&frame.bytes()[4..], &[255; 12]);
}
