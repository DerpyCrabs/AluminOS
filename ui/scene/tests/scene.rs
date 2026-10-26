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
