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
