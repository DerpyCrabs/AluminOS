use super::*;
extern crate std;
struct OracleRenderer;
impl Renderer for OracleRenderer {
    fn render(&mut self, scene: &Scene, frame: &mut Frame) {
        frame.bytes_mut().fill(0);
        frame.format = PixelFormat::Rgba8Premultiplied;
        let screen = Bounds::rect(0, 0, frame.width, frame.height);
        let mut pending = Vec::new();
        for id in scene.roots.iter().rev() {
            pending.push((*id, 0i64, 0i64, screen));
        }
        while let Some((id, parent_x, parent_y, inherited_clip)) = pending.pop() {
            let entry = &scene.nodes[&id];
            let node = &entry.node;
            let x = parent_x.saturating_add(i64::from(node.position.x));
            let y = parent_y.saturating_add(i64::from(node.position.y));
            let clip = match node.clip {
                Some(r) => inherited_clip.intersect(Bounds::rect(
                    x.saturating_add(i64::from(r.x)),
                    y.saturating_add(i64::from(r.y)),
                    r.width,
                    r.height,
                )),
                None => inherited_clip,
            };
            if clip.left >= clip.right || clip.top >= clip.bottom {
                continue;
            }
            if let Content::Solid {
                width,
                height,
                color,
            } = &node.content
            {
                let area = clip.intersect(Bounds::rect(x, y, *width, *height));
                let alpha = u32::from(color.a);
                let channels = [color.r, color.g, color.b, color.a];
                for py in area.top..area.bottom {
                    for px in area.left..area.right {
                        let offset = py as usize * frame.stride + px as usize * 4;
                        for (channel, source) in channels.iter().enumerate() {
                            let source = if channel == 3 {
                                alpha
                            } else {
                                (u32::from(*source) * alpha + 127) / 255
                            };
                            let destination = u32::from(frame.bytes[offset + channel]);
                            frame.bytes[offset + channel] =
                                (source + (destination * (255 - alpha) + 127) / 255) as u8;
                        }
                    }
                }
            }
            if let Content::Image(image) = &node.content {
                let area = clip.intersect(Bounds::rect(x, y, image.width(), image.height()));
                for py in area.top..area.bottom {
                    for px in area.left..area.right {
                        let source_offset =
                            (py - y) as usize * image.stride() + (px - x) as usize * 4;
                        let destination_offset = py as usize * frame.stride + px as usize * 4;
                        let source = &image.bytes()[source_offset..source_offset + 4];
                        let source = match image.format() {
                            PixelFormat::Rgba8Premultiplied => {
                                [source[0], source[1], source[2], source[3]]
                            }
                            PixelFormat::Bgra8Premultiplied => {
                                [source[2], source[1], source[0], source[3]]
                            }
                        };
                        let alpha = u32::from(source[3]);
                        for (channel, source) in source.iter().enumerate() {
                            let destination = u32::from(frame.bytes[destination_offset + channel]);
                            frame.bytes[destination_offset + channel] = (u32::from(*source)
                                + (destination * (255 - alpha) + 127) / 255)
                                as u8;
                        }
                    }
                }
            }
            for child in entry.children.iter().rev() {
                pending.push((*child, x, y, clip));
            }
        }
    }
}

fn fixture(width: u32, height: u32, mode: u32, seed: u32) -> Scene {
    let mut scene = Scene::new();
    scene
        .insert(
            None,
            Node {
                content: Content::Solid {
                    width,
                    height,
                    color: Color::rgba(39, 121, 207, 255),
                },
                ..Node::group()
            },
        )
        .unwrap();
    let mut state = seed;
    let mut random = || {
        state = state.wrapping_mul(1664525).wrapping_add(1013904223);
        state
    };
    for i in 0..12 {
        let alpha = [0, 1, 127, 128, 254, 255][(random() % 6) as usize];
        let w = width / 2 + random() % 5;
        let h = height / 2 + random() % 5;
        let content = if mode == 0 || (mode == 2 && i % 2 == 0) {
            Content::Solid {
                width: w,
                height: h,
                color: Color::rgba(random() as u8, random() as u8, random() as u8, alpha),
            }
        } else {
            let format = if i % 2 == 0 {
                PixelFormat::Rgba8Premultiplied
            } else {
                PixelFormat::Bgra8Premultiplied
            };
            let mut frame = Frame::new_with_format(w, h, w as usize * 4 + 13, format).unwrap();
            frame.bytes_mut().fill(213);
            for y in 0..h as usize {
                for x in 0..w as usize {
                    let a = if mode == 3 {
                        255
                    } else {
                        [0, 1, 127, 128, 254, 255][(random() % 6) as usize]
                    };
                    let p = y * frame.stride() + x * 4;
                    frame.bytes_mut()[p..p + 4].copy_from_slice(&[
                        (random() % (u32::from(a) + 1)) as u8,
                        (random() % (u32::from(a) + 1)) as u8,
                        (random() % (u32::from(a) + 1)) as u8,
                        a,
                    ]);
                }
            }
            Content::Image(frame.freeze().unwrap())
        };
        let parent = scene
            .insert(
                None,
                Node {
                    position: Point {
                        x: (random() % 13) as i32 - 6,
                        y: (random() % 11) as i32 - 5,
                    },
                    clip: Some(Rect {
                        x: -3,
                        y: -2,
                        width: width.saturating_sub(i),
                        height,
                    }),
                    ..Node::group()
                },
            )
            .unwrap();
        scene
            .insert(
                Some(parent),
                Node {
                    position: Point {
                        x: (random() % 9) as i32 - 4,
                        y: (random() % 7) as i32 - 3,
                    },
                    content,
                    ..Node::group()
                },
            )
            .unwrap();
    }
    scene
        .insert(
            None,
            Node {
                position: Point {
                    x: i32::MAX,
                    y: i32::MIN,
                },
                content: Content::Solid {
                    width: u32::MAX,
                    height: 0,
                    color: Color::rgba(0, 0, 0, 255),
                },
                ..Node::group()
            },
        )
        .unwrap();
    scene
}

#[test]
fn differential_pixels_clips_formats_strides_and_allocation() {
    for seed in 0..32 {
        for mode in 0..4 {
            for (w, h) in [(0, 0), (0, 9), (1, 1), (19, 13), (32, 23)] {
                let scene = fixture(w, h, mode, seed);
                let mut actual = Frame::new_with_format(
                    w,
                    h,
                    w as usize * 4 + 17,
                    PixelFormat::Bgra8Premultiplied,
                )
                .unwrap();
                let mut expected = Frame::new_with_format(
                    w,
                    h,
                    w as usize * 4 + 17,
                    PixelFormat::Bgra8Premultiplied,
                )
                .unwrap();
                actual.bytes_mut().fill(91);
                expected.bytes_mut().fill(91);
                let allocation = actual.bytes().as_ptr();
                CpuRenderer.render(&scene, &mut actual);
                assert!(!actual.known_opaque || actual.validate_opacity()==Ok(true));
                OracleRenderer.render(&scene, &mut expected);
                assert_eq!(actual, expected, "seed={seed} mode={mode} {w}x{h}");
                assert_eq!(actual.bytes().as_ptr(), allocation);
            }
        }
    }
}

#[test]
#[ignore = "release-only representative composition benchmark"]
fn release_composition_benchmark() {
    use std::{hint::black_box, time::Instant};
    for (mode, name) in [
        (0, "solids"),
        (1, "mixed_alpha_images"),
        (2, "mixed_scene"),
        (3, "opaque_images"),
    ] {
        let scene = fixture(1280, 720, mode, 42);
        let mut frame = Frame::new(1280, 720, 1280 * 4 + 16).unwrap();
        let mut reference = Frame::new(1280, 720, 1280 * 4 + 16).unwrap();
        CpuRenderer.render(&scene, &mut frame);
        OracleRenderer.render(&scene, &mut reference);
        assert_eq!(frame, reference);
        for round in 0..7 {
            // Alternate timing order to reduce systematic warmup/order bias.
            let mut times = [0u128; 2];
            for which in if round % 2 == 0 { [0, 1] } else { [1, 0] } {
                let start = Instant::now();
                for _ in 0..20 {
                    if which == 0 {
                        OracleRenderer.render(black_box(&scene), black_box(&mut frame));
                    } else {
                        CpuRenderer.render(black_box(&scene), black_box(&mut frame));
                    }
                    black_box(frame.bytes());
                }
                times[which] = start.elapsed().as_nanos() / 20;
            }
            std::println!(
                "{name},round={round},baseline_ns={},candidate_ns={}",
                times[0],
                times[1]
            );
        }
    }
}

#[test]
fn every_solid_alpha_matches_original_rounding() {
    for alpha in 0..=255 {
        let mut scene = Scene::new();
        for color in [
            Color::rgba(63, 129, 251, 199),
            Color::rgba(255, 127, 1, alpha),
        ] {
            scene
                .insert(
                    None,
                    Node {
                        content: Content::Solid {
                            width: 7,
                            height: 3,
                            color,
                        },
                        ..Node::group()
                    },
                )
                .unwrap();
        }
        let mut actual = Frame::new(7, 3, 33).unwrap();
        let mut expected = Frame::new(7, 3, 33).unwrap();
        CpuRenderer.render(&scene, &mut actual);
        assert!(!actual.known_opaque || actual.validate_opacity()==Ok(true));
        OracleRenderer.render(&scene, &mut expected);
        assert_eq!(actual, expected, "alpha={alpha}");
        assert!(actual.validated_pixels);
        assert!(actual.validate_opacity().is_ok(), "alpha={alpha}");
    }
}

#[test]
fn opacity_ignores_padding_and_is_recomputed_after_recovery() {
    for format in [PixelFormat::Rgba8Premultiplied, PixelFormat::Bgra8Premultiplied] {
        let mut frame = Frame::new_with_format(7, 3, 35, format).unwrap();
        for row in frame.bytes_mut().chunks_exact_mut(35) {
            for p in row[..28].chunks_exact_mut(4) { p.copy_from_slice(&[3, 7, 11, 255]); }
            row[28..].fill(19); // Not pixels, and not opaque.
        }
        let image = frame.freeze().unwrap();
        assert!(image.opaque);
        let clone = image.clone();
        let recovered_error = image.try_into_frame().unwrap_err();
        assert!(recovered_error.opaque);
        drop(clone);
        let mut frame = recovered_error.try_into_frame().unwrap();
        frame.bytes_mut()[2 * 35 + 6 * 4 + 3] = 127;
        let image = frame.freeze().unwrap();
        assert!(!image.opaque);
        let mut scene = Scene::new();
        scene.insert(None, Node { content: Content::Image(image), position: Point { x: -1, y: 1 }, clip: Some(Rect { x: 0, y: 0, width: 7, height: 3 }) }).unwrap();
        let mut actual = Frame::new(9, 7, 40).unwrap();
        let mut expected = Frame::new(9, 7, 40).unwrap();
        CpuRenderer.render(&scene, &mut actual);
        assert!(!actual.known_opaque || actual.validate_opacity()==Ok(true));
        OracleRenderer.render(&scene, &mut expected);
        assert_eq!(actual, expected);
    }
}
