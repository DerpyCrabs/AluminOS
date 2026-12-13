// SPDX-License-Identifier: MIT
use aluminos_desktop::Desktop;
use aluminos_input::{Axis, Event, InputSink};
use aluminos_scene::{Color, Frame, GpuImageDomain, PixelFormat, Rect};

fn solid_image(width: u32, height: u32, px: [u8; 4]) -> aluminos_scene::Image {
    let mut frame = Frame::new(width, height, width as usize * 4).unwrap();
    for chunk in frame.bytes_mut().chunks_exact_mut(4) {
        chunk.copy_from_slice(&px);
    }
    frame.freeze().unwrap()
}

#[test]
fn occluded_window_and_shell_behind_fullscreen_emit_zero_damage() {
    let mut desktop = Desktop::new(320, 240).unwrap();
    let mut domain = GpuImageDomain::default();
    let back = desktop
        .add_window(
            Rect { x: 20, y: 40, width: 120, height: 100 },
            Color::rgba(20, 20, 20, 255),
        )
        .unwrap();
    let front = desktop
        .add_window(
            Rect { x: 40, y: 40, width: 120, height: 100 },
            Color::rgba(10, 10, 10, 255),
        )
        .unwrap();
    desktop.set_fullscreen(front, true).unwrap();
    let (fs_img, _lease) = domain
        .publish(320, 240, PixelFormat::Rgba8Premultiplied)
        .unwrap();
    let fs_img = fs_img.with_opaque_alpha();
    desktop
        .set_configured_gpu_content(front, fs_img, 1, None)
        .unwrap();

    desktop
        .set_shell_interactive_regions(vec![Rect { x: 0, y: 0, width: 320, height: 28 }])
        .unwrap();
    let shell_frame = desktop.capture_shell_frame().unwrap();
    let (shell_img, _slease) = domain
        .publish(320, 240, PixelFormat::Rgba8Premultiplied)
        .unwrap();
    desktop
        .publish_gpu_shell_frame(shell_frame.clone(), shell_img)
        .unwrap();
    let _ = desktop.capture_composition().unwrap();
    assert!(!desktop.has_damage());
    assert!(desktop.window_is_occluded(back));
    assert!(!desktop.window_is_occluded(front));
    assert!(desktop.shell_is_occluded());

    // Background GPU/CPU content updates and decoration updates must emit ZERO damage.
    let (back_gpu, _blease) = domain
        .publish(120, 64, PixelFormat::Rgba8Premultiplied)
        .unwrap();
    desktop
        .set_configured_gpu_content(back, back_gpu, 2, None)
        .unwrap();
    assert!(!desktop.has_damage(), "occluded GPU window must not emit damage");

    desktop
        .set_configured_content(back, solid_image(120, 64, [255, 0, 0, 255]), 3)
        .unwrap();
    assert!(!desktop.has_damage(), "occluded CPU window must not emit damage");

    // Fullscreen window decoration update is 0x0 clipped and must emit ZERO damage.
    let (dec_img, _dlease) = domain
        .publish(320, 240, PixelFormat::Rgba8Premultiplied)
        .unwrap();
    assert!(desktop.set_decoration(front, 77, 1, dec_img, vec![]).unwrap());
    assert!(!desktop.has_damage(), "fullscreen decoration must not emit damage");

    // GPU shell repaint behind opaque fullscreen window must emit ZERO damage.
    let (shell_img2, _slease2) = domain
        .publish(320, 240, PixelFormat::Rgba8Premultiplied)
        .unwrap();
    desktop
        .publish_gpu_shell_damage(
            shell_frame,
            shell_img2,
            Some(&[Rect { x: 4, y: 4, width: 24, height: 20 }]),
        )
        .unwrap();
    assert!(
        !desktop.has_damage(),
        "shell behind opaque fullscreen window must not emit damage"
    );

    use aluminos_scene::composition::Source;
    let latest = solid_image(120, 64, [0, 0, 255, 255]);
    desktop.set_configured_content(back, latest.clone(), 4).unwrap();
    assert!(!desktop.has_damage());

    // Fullscreen opaque GpuImage must collapse to a single draw and enable direct scanout.
    desktop.invalidate_all();
    let comp = desktop
        .capture_output(Rect { x: 0, y: 0, width: 320, height: 240 })
        .unwrap();
    assert_eq!(comp.draws().len(), 1);
    assert!(comp.direct_scanout_image().is_some());

    desktop.remove_window(front).unwrap();
    assert!(desktop.has_damage());
    let (revealed, _) = desktop.capture_composition().unwrap();
    assert!(revealed.draws().any(|draw| matches!(draw.source,
        Source::Image { image, .. } if image.same_publication(&latest))));
}

#[test]
fn partial_shell_damage_decoration_updates_and_noop_mutations_avoid_full_redraws() {
    let mut desktop = Desktop::new(320, 240).unwrap();
    let mut domain = GpuImageDomain::default();
    let win = desktop
        .add_window(
            Rect { x: 40, y: 40, width: 160, height: 120 },
            Color::rgba(20, 20, 20, 255),
        )
        .unwrap();
    desktop
        .set_shell_interactive_regions(vec![Rect { x: 0, y: 0, width: 320, height: 28 }])
        .unwrap();
    let shell_frame = desktop.capture_shell_frame().unwrap();
    let (shell_img1, _sl1) = domain
        .publish(320, 240, PixelFormat::Rgba8Premultiplied)
        .unwrap();
    desktop
        .publish_gpu_shell_frame(shell_frame.clone(), shell_img1)
        .unwrap();
    // First decoration adds shadow/radius.
    let (dec1, _dl1) = domain
        .publish(160, 120, PixelFormat::Rgba8Premultiplied)
        .unwrap();
    assert!(desktop.set_decoration(win, 5, 1, dec1, vec![]).unwrap());
    let _ = desktop.capture_composition().unwrap();
    assert!(!desktop.has_damage());

    // Second decoration on same window damages ONLY title strip (h=36), NOT body!
    let (dec2, _dl2) = domain
        .publish(160, 120, PixelFormat::Rgba8Premultiplied)
        .unwrap();
    assert!(desktop.set_decoration(win, 5, 2, dec2, vec![]).unwrap());
    let (_, dmg) = desktop.capture_composition().unwrap();
    assert!(!dmg.is_empty());
    assert!(
        dmg.iter()
            .all(|r| r.y + r.height as i32 <= 40 + 36 || r.y >= 40 + 120 - 12),
        "subsequent decoration update must not damage window body: {dmg:?}"
    );

    // Partial shell update in top bar damages ONLY that sub-rect.
    let (shell_img2, _sl2) = domain
        .publish(320, 240, PixelFormat::Rgba8Premultiplied)
        .unwrap();
    let clock_rect = Rect { x: 280, y: 4, width: 30, height: 18 };
    desktop
        .publish_gpu_shell_damage(shell_frame, shell_img2, Some(&[clock_rect]))
        .unwrap();
    let (_, shell_dmg) = desktop.capture_composition().unwrap();
    assert_eq!(shell_dmg, vec![clock_rect]);

    // No-op set_bounds and already-focused top-most focus_window emit ZERO damage (PSR1 idle).
    desktop.focus_window(win).unwrap();
    let _ = desktop.capture_composition().unwrap();
    desktop
        .set_bounds(win, Rect { x: 40, y: 40, width: 160, height: 120 })
        .unwrap();
    assert!(!desktop.has_damage(), "no-op set_bounds must not emit damage");
    desktop.focus_window(win).unwrap();
    assert!(
        !desktop.has_damage(),
        "already-focused top window must not emit damage"
    );

    // Inactive workspace window update emits ZERO damage.
    desktop.switch_workspace(0, 2).unwrap();
    let _ = desktop.capture_composition().unwrap();
    assert!(desktop.window_is_occluded(win));
    desktop
        .set_configured_content(win, solid_image(160, 84, [0, 255, 0, 255]), 9)
        .unwrap();
    assert!(
        !desktop.has_damage(),
        "inactive-workspace window must not emit damage"
    );

    // Ensure software cursor move to same pixel does not emit damage.
    desktop.set_cursor_plane(false).unwrap();
    desktop.batch(&[
        Event::Absolute { axis: Axis::X, position: 10_000 },
        Event::Absolute { axis: Axis::Y, position: 10_000 },
    ]);
    let _ = desktop.capture_composition().unwrap();
    desktop.batch(&[
        Event::Absolute { axis: Axis::X, position: 10_000 },
        Event::Absolute { axis: Axis::Y, position: 10_000 },
    ]);
    assert!(
        !desktop.has_damage(),
        "unchanged pointer position must not emit damage"
    );
}
