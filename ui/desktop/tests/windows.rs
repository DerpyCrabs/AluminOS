use aluminos_desktop::Desktop;
use aluminos_input::{Axis, Button, Event, InputSink};
use aluminos_scene::{Color, Frame, Point, Rect};
fn motion(x: u16, y: u16) -> [Event; 2] {
    [
        Event::Absolute {
            axis: Axis::X,
            position: x * 655,
        },
        Event::Absolute {
            axis: Axis::Y,
            position: y * 655,
        },
    ]
}
fn click(pressed: bool) -> Event {
    Event::Button {
        button: Button::Primary,
        pressed,
    }
}
fn pixel(f: &Frame, x: usize, y: usize) -> &[u8] {
    let i = y * f.stride() + x * 4;
    &f.bytes()[i..i + 4]
}
#[test]
fn topmost_hit_focus_raise_and_title_capture_render() {
    let mut d = Desktop::new(100, 100).unwrap();
    let a = d
        .add_window(
            Rect {
                x: 10,
                y: 10,
                width: 60,
                height: 60,
            },
            Color::rgba(200, 0, 0, 255),
        )
        .unwrap();
    let b = d
        .add_window(
            Rect {
                x: 40,
                y: 40,
                width: 50,
                height: 50,
            },
            Color::rgba(0, 200, 0, 255),
        )
        .unwrap();
    d.batch(&motion(50, 50));
    d.batch(&[click(true), click(false)]);
    assert_eq!(d.focused(), Some(b));
    d.batch(&motion(20, 20));
    d.batch(&[click(true)]);
    assert_eq!(d.focused(), Some(a));
    d.batch(&motion(30, 30));
    d.batch(&[click(false)]);
    assert_eq!(d.position(a), Some(Point { x: 20, y: 20 }));
    let mut f = Frame::new(100, 100, 400).unwrap();
    d.render(&mut f);
    assert_eq!(pixel(&f, 50, 60), [200, 0, 0, 255]);
}
#[test]
fn lost_report_cancels_capture_and_requires_fresh_coordinates() {
    let mut d = Desktop::new(100, 100).unwrap();
    let a = d
        .add_window(
            Rect {
                x: 10,
                y: 10,
                width: 60,
                height: 60,
            },
            Color::rgba(200, 0, 0, 255),
        )
        .unwrap();
    d.batch(&motion(20, 20));
    d.batch(&[click(true), Event::Resynchronize]);
    d.batch(&[
        Event::Absolute {
            axis: Axis::X,
            position: 60000,
        },
        click(true),
    ]);
    assert_eq!(d.position(a), Some(Point { x: 10, y: 10 }));
    assert_eq!(d.pointer(), None);
    d.batch(&[
        Event::Absolute {
            axis: Axis::Y,
            position: 60000,
        },
        click(false),
    ]);
    assert!(d.pointer().is_some());
    assert_eq!(d.position(a), Some(Point { x: 10, y: 10 }));
}
#[test]
fn body_click_does_not_drag_and_window_removal_clears_focus() {
    let mut d = Desktop::new(100, 100).unwrap();
    let a = d
        .add_window(
            Rect {
                x: 10,
                y: 10,
                width: 60,
                height: 80,
            },
            Color::rgba(200, 0, 0, 255),
        )
        .unwrap();
    d.batch(&motion(30, 70));
    d.batch(&[click(true)]);
    d.batch(&motion(70, 80));
    assert_eq!(d.position(a), Some(Point { x: 10, y: 10 }));
    d.remove_window(a).unwrap();
    assert_eq!(d.focused(), None);
    assert_eq!(d.position(a), None);
}
#[test]
fn ui_scale_scales_title_panel_and_body_bounds() {
    use aluminos_desktop::DesktopCommand;
    let mut d = Desktop::new(2880, 1800).unwrap();
    assert_eq!(d.title_height(), 32);
    assert_eq!(d.panel_height(), 32);
    let mut rev = 0;
    d.apply_batch(1, &mut rev, 0, &[DesktopCommand::UiScale { percent: 200 }])
        .unwrap();
    assert_eq!(rev, 1);
    assert_eq!(d.ui_scale_percent(), 200);
    assert_eq!(d.title_height(), 64);
    assert_eq!(d.panel_height(), 64);
    let area = d
        .work_area(Rect { x: 0, y: 0, width: 2880, height: 1800 })
        .unwrap();
    assert_eq!(area.height, 1736);
    let win = d
        .add_window(
            Rect { x: 48, y: 72, width: 1600, height: 1120 },
            Color::rgba(255, 255, 255, 255),
        )
        .unwrap();
    let body = d.content_bounds(win).unwrap();
    assert_eq!(body, Rect { x: 48, y: 136, width: 1600, height: 1056 });
}
#[test]
fn ui_scale_reflows_existing_window_title_and_body_without_clipping() {
    use aluminos_desktop::DesktopCommand;
    let mut d = Desktop::new(400, 300).unwrap();
    let win = d
        .add_window(
            Rect { x: 20, y: 20, width: 200, height: 200 },
            Color::rgba(10, 10, 10, 255),
        )
        .unwrap();
    let mut old_body = Frame::new(200, 168, 800).unwrap();
    for px in old_body.bytes_mut().chunks_exact_mut(4) {
        px.copy_from_slice(&[20, 20, 200, 255]);
    }
    d.set_content(win, old_body.freeze().unwrap()).unwrap();

    let mut rev = 0;
    d.apply_batch(1, &mut rev, 0, &[DesktopCommand::UiScale { percent: 200 }])
        .unwrap();
    assert_eq!(d.title_height(), 64);
    assert_eq!(
        d.content_bounds(win),
        Some(Rect { x: 20, y: 84, width: 200, height: 136 })
    );

    let mut decor = Frame::new(200, 200, 800).unwrap();
    for px in decor.bytes_mut().chunks_exact_mut(4) {
        px.copy_from_slice(&[220, 40, 40, 255]);
    }
    assert!(
        d.set_decoration(win, 9, 1, decor.freeze().unwrap(), Vec::new())
            .unwrap()
    );

    let mut out = Frame::new(400, 300, 1600).unwrap();
    d.render(&mut out);
    // Row 50 inside the window (y = 70 on screen) is in the lower half of the 64px header
    // and must show the decoration, NOT be covered by the old body at y = 32.
    assert_eq!(pixel(&out, 40, 70), [220, 40, 40, 255]);
    // Row 80 inside the window (y = 100 on screen) is inside the reflowed body.
    assert_eq!(pixel(&out, 40, 100), [20, 20, 200, 255]);
}
#[test]
fn client_decorated_window_omits_server_title_and_supports_interactive_move() {
    use aluminos_desktop::DesktopCommand;
    use aluminos_input::{Axis, Button, Event, InputSink};
    let mut d = Desktop::new(400, 300).unwrap();
    let win = d
        .add_window(
            Rect { x: 40, y: 30, width: 200, height: 120 },
            Color::rgba(10, 10, 10, 255),
        )
        .unwrap();
    d.set_client_decorated(win, true).unwrap();
    assert!(d.is_client_decorated(win));
    assert_eq!(
        d.content_bounds(win),
        Some(Rect { x: 40, y: 30, width: 200, height: 120 })
    );
    let mut body = Frame::new(200, 120, 800).unwrap();
    for px in body.bytes_mut().chunks_exact_mut(4) {
        px.copy_from_slice(&[30, 180, 90, 255]);
    }
    d.set_content(win, body.freeze().unwrap()).unwrap();
    let mut decor = Frame::new(200, 120, 800).unwrap();
    for px in decor.bytes_mut().chunks_exact_mut(4) {
        px.copy_from_slice(&[220, 40, 40, 255]);
    }
    assert!(
        !d.set_decoration(win, 7, 1, decor.freeze().unwrap(), Vec::new())
            .unwrap()
    );
    // Changing UI scale keeps CSD window bounds and zero top inset intact.
    let mut rev = 0;
    d.apply_batch(1, &mut rev, 0, &[DesktopCommand::UiScale { percent: 200 }])
        .unwrap();
    assert_eq!(
        d.content_bounds(win),
        Some(Rect { x: 40, y: 30, width: 200, height: 120 })
    );
    let mut out = Frame::new(400, 300, 1600).unwrap();
    d.render(&mut out);
    // Top row of CSD window must render client content, not server titlebar.
    assert_eq!(pixel(&out, 100, 35), [30, 180, 90, 255]);
    // Pressing inside top strip does not start server titlebar drag until client requests begin_move.
    let to_abs = |v: u32, max: u32| ((u64::from(v) * 65535 + u64::from(max - 1) / 2) / u64::from(max - 1)) as u16;
    d.batch(&[
        Event::Absolute { axis: Axis::X, position: to_abs(100, 400) },
        Event::Absolute { axis: Axis::Y, position: to_abs(40, 300) },
        Event::Button { button: Button::Primary, pressed: true },
    ]);
    assert_eq!(d.pointer_capture(), None);
    assert!(d.begin_move(win).unwrap());
    assert_eq!(d.pointer_capture(), Some(win));
    d.batch(&[
        Event::Absolute { axis: Axis::X, position: to_abs(140, 400) },
        Event::Absolute { axis: Axis::Y, position: to_abs(70, 300) },
        Event::Button { button: Button::Primary, pressed: false },
    ]);
    assert_eq!(
        d.bounds(win),
        Some(Rect { x: 80, y: 60, width: 200, height: 120 })
    );
}
