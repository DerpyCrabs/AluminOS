impl Renderer for CpuRenderer {
    fn render(&mut self, scene: &Scene, frame: &mut Frame) {
        frame.bytes.fill(0);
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
