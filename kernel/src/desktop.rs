//! First retained geometry on an output; input/window policy comes later.
use aluminos_display::{DamageRect, DisplayOutput};
use aluminos_scene::{Color, Content, CpuRenderer, Frame, Node, Point, Rect, Renderer, Scene};

fn solid(width: u32, height: u32, rgb: [u8; 3]) -> Node {
    Node {
        position: Point::default(),
        clip: None,
        content: Content::Solid {
            width,
            height,
            color: Color::rgba(rgb[0], rgb[1], rgb[2], 255),
        },
    }
}

pub fn draw(output: &mut impl DisplayOutput) -> Result<(), &'static str> {
    let info = output.info();
    if (info.width(), info.height()) != (1024, 768) {
        return Err("unexpected display mode");
    }
    draw_frames(|frame, damage| {
        let image = frame.freeze().map_err(|_| "freeze")?;
        output.present_image(image.clone(), damage).map_err(|_| "presentation")?;
        image.try_into_frame().map_err(|_| "display retained completed frame")
    })
}

/// Reuse the owner's scoped display operation, including after its external
/// one-shot handle has been dropped. The backend validates actual frame geometry.
pub fn draw_owned(active: &mut crate::arch::memory::Active) -> Result<(), &'static str> {
    draw_frames(|frame, _| {
        active.present_display(&frame).map_err(|_| "owned presentation")?;
        Ok(frame)
    })
}
fn draw_frames(mut present: impl FnMut(Frame, &[DamageRect]) -> Result<Frame, &'static str>) -> Result<(), &'static str> {
    let mut scene = Scene::new();
    scene.insert(None, solid(1024, 768, [24, 28, 38])).map_err(|_| "background")?;
    let mut panels = [None, None];
    for (index, (x, y, width, height, body, title)) in [
        (96, 112, 520, 360, [225, 231, 240], [60, 86, 140]),
        (400, 200, 420, 300, [238, 241, 246], [74, 114, 92]),
    ].into_iter().enumerate() {
        let mut node = solid(width, height, body);
        node.position = Point { x, y };
        node.clip = Some(Rect { x: 0, y: 0, width, height });
        let id = scene.insert(None, node).map_err(|_| "panel")?;
        scene.insert(Some(id), solid(width, 36, title)).map_err(|_| "title bar")?;
        panels[index] = Some(id);
    }
    let mut frame = Frame::new(1024, 768, 4096).map_err(|_| "frame allocation")?;
    CpuRenderer.render(&scene, &mut frame);
    frame = present(frame, &[DamageRect { x: 0, y: 0, width: 1024, height: 768 }])?;
    let id = panels[1].ok_or("second panel")?;
    let mut node = scene.get(id).map_err(|_| "retained panel")?.clone();
    node.position = Point { x: 448, y: 240 };
    scene.update(id, node).map_err(|_| "retained update")?;
    CpuRenderer.render_damage(&scene, &mut frame, &[Rect { x: 400, y: 200, width: 468, height: 340 }])
        .map_err(|_| "damage composition")?;
    present(frame, &[DamageRect { x: 400, y: 200, width: 468, height: 340 }]).map(|_| ())
}
