use aluminos_scene::{
    Color, Content, CpuRenderer, Error, Frame, Node, PixelFormat, Renderer, Scene, SurfaceError,
    SurfacePool,
};
const BGRA: PixelFormat = PixelFormat::Bgra8Premultiplied;

#[test]
fn memory_backed_pool_exceeds_native_32_surface_quota_without_losing_readers() {
    let mut pool=SurfacePool::memory_backed();let mut ids=Vec::new();let mut readers=Vec::new();
    for value in 0..130u8 {
        let id=pool.create(1,1,4,BGRA).unwrap();let frame=pool.begin_write(id).unwrap();
        frame.bytes_mut().copy_from_slice(&[value,0,0,255]);pool.finish_write(id).unwrap();
        ids.push(id);readers.push(pool.image(id).unwrap());
    }
    assert_eq!(pool.create(u32::MAX,1,0,BGRA),Err(SurfaceError::Frame(Error::InvalidFrame)));
    for (index,id) in ids.into_iter().enumerate() {
        assert_eq!(pool.begin_write(id).unwrap_err(),SurfaceError::RetainedReaders);
        pool.release(id).unwrap();assert_eq!(readers[index].bytes(),&[index as u8,0,0,255]);
    }
}

#[test]
fn identical_publication_has_no_damage_and_keeps_the_surface_read_only() {
    let mut pool = SurfacePool::new(1);
    let id = pool.create(64, 33, 272, BGRA).unwrap();
    let frame = pool.begin_write(id).unwrap();
    for row in frame.bytes_mut().chunks_exact_mut(272) {
        for p in row[..256].chunks_exact_mut(4) { p.copy_from_slice(&[30, 20, 10, 255]); }
        row[256..].fill(177);
    }
    pool.finish_write(id).unwrap();
    let first = pool.image(id).unwrap();
    let second = first.clone();
    let allocation = first.bytes().as_ptr();
    let pixels = first.bytes().to_vec();
    assert!(aluminos_scene::image_damage(Some(&first), &second).is_empty());
    assert_eq!(second.bytes(), pixels);
    assert_eq!(second.bytes().as_ptr(), allocation);
    assert_eq!(pool.begin_write(id).unwrap_err(), SurfaceError::RetainedReaders);
    drop(first);
    assert_eq!(pool.begin_write(id).unwrap_err(), SurfaceError::RetainedReaders);
    drop(second);
    assert_eq!(pool.begin_write(id).unwrap().bytes().as_ptr(), allocation);
}

#[test]
fn shared_storage_damage_distinguishes_different_crops_and_matches_nested_views() {
    let mut frame = Frame::new(66, 34, 272).unwrap();
    for row in frame.bytes_mut().chunks_exact_mut(272) {
        for (x, p) in row[..264].chunks_exact_mut(4).enumerate() {
            p.copy_from_slice(&[x as u8, 0, 0, 255]);
        }
        row[264..].fill(199);
    }
    let image = frame.freeze().unwrap();
    let left = image.region(0, 0, 32, 32).unwrap();
    let shifted = image.region(1, 0, 32, 32).unwrap();
    assert_eq!(aluminos_scene::image_damage(Some(&left), &shifted),
        [aluminos_scene::DamageRect { x: 0, y: 0, width: 32, height: 32 }]);
    let direct = image.region(1, 1, 32, 32).unwrap();
    let nested = image.region(0, 0, 34, 34).unwrap().region(1, 1, 32, 32).unwrap();
    assert_eq!(direct.bytes().as_ptr(), nested.bytes().as_ptr());
    assert!(aluminos_scene::image_damage(Some(&direct), &nested).is_empty());
    assert_eq!(direct.bytes(), nested.bytes());
    assert!(aluminos_scene::image_damage(Some(&direct), &image).iter()
        .any(|r| r.width == 66 && r.height == 34));
}

#[test]
fn retained_reader_retry_reuses_pixels_and_release_preserves_reader() {
    let mut pool = SurfacePool::new(1);
    let id = pool.create(1, 1, 4, BGRA).unwrap();
    let image = pool.image(id).unwrap();
    let allocation = image.bytes().as_ptr();
    assert_eq!(image.format(), BGRA);
    assert_eq!(
        pool.begin_write(id).unwrap_err(),
        SurfaceError::RetainedReaders
    );
    drop(image);
    let frame = pool.begin_write(id).unwrap();
    assert_eq!(frame.bytes().as_ptr(), allocation);
    frame.bytes_mut().copy_from_slice(&[10, 20, 30, 255]);
    pool.finish_write(id).unwrap();
    let image = pool.image(id).unwrap();
    assert_eq!(image.bytes().as_ptr(), allocation);
    pool.release(id).unwrap();
    assert_eq!(image.bytes(), &[10, 20, 30, 255]);
    assert_eq!(pool.image(id), Err(SurfaceError::InvalidSurface));
    let next = pool.create(1, 1, 4, BGRA).unwrap();
    assert_ne!(next, id);
    assert_eq!(pool.release(id), Err(SurfaceError::InvalidSurface));
}
#[test]
fn capacity_phases_invalid_pixels_and_isolation() {
    let mut pool = SurfacePool::new(2);
    let a = pool.create(1, 1, 4, BGRA).unwrap();
    let b = pool.create(1, 1, 4, BGRA).unwrap();
    assert_eq!(pool.create(1, 1, 4, BGRA), Err(SurfaceError::Capacity));
    assert_eq!(pool.finish_write(a), Err(SurfaceError::InvalidPhase));
    assert_eq!(
        pool.writing_frame(a).unwrap_err(),
        SurfaceError::InvalidPhase
    );
    pool.begin_write(a)
        .unwrap()
        .bytes_mut()
        .copy_from_slice(&[255, 0, 0, 0]);
    assert_eq!(pool.begin_write(a).unwrap_err(), SurfaceError::InvalidPhase);
    assert_eq!(pool.image(a), Err(SurfaceError::InvalidPhase));
    assert_eq!(
        pool.finish_write(a),
        Err(SurfaceError::Frame(Error::InvalidPremultipliedPixel))
    );
    assert_eq!(pool.image(b).unwrap().bytes(), &[0; 4]);
    pool.writing_frame(a).unwrap().bytes_mut()[3] = 255;
    pool.finish_write(a).unwrap();
    assert_eq!(pool.image(a).unwrap().bytes(), &[255, 0, 0, 255]);
    pool.begin_write(a).unwrap();
    pool.release(a).unwrap();
    assert_eq!(
        pool.begin_write(a).unwrap_err(),
        SurfaceError::InvalidSurface
    );
    assert_eq!(pool.finish_write(a), Err(SurfaceError::InvalidSurface));
}
#[test]
fn bgra_blends_as_logical_rgba_and_output_is_rgba() {
    let mut scene = Scene::new();
    scene
        .insert(
            None,
            Node {
                content: Content::Solid {
                    width: 1,
                    height: 1,
                    color: Color::rgba(0, 0, 255, 255),
                },
                ..Node::group()
            },
        )
        .unwrap();
    let mut source = Frame::new_with_format(1, 1, 4, BGRA).unwrap();
    source.bytes_mut().copy_from_slice(&[0, 0, 128, 128]);
    scene
        .insert(
            None,
            Node {
                content: Content::Image(source.freeze().unwrap()),
                ..Node::group()
            },
        )
        .unwrap();
    let mut output = Frame::new_with_format(1, 1, 4, BGRA).unwrap();
    CpuRenderer.render(&scene, &mut output);
    assert_eq!(output.format(), PixelFormat::Rgba8Premultiplied);
    assert_eq!(output.bytes(), &[128, 0, 127, 255]);
}
#[test]
fn image_thaw_failure_returns_original_storage() {
    let image = Frame::new(1, 1, 4).unwrap().freeze().unwrap();
    let clone = image.clone();
    let pointer = image.bytes().as_ptr();
    let image = image.try_into_frame().unwrap_err();
    assert_eq!(image.bytes().as_ptr(), pointer);
    drop(clone);
    assert_eq!(image.try_into_frame().unwrap().bytes().as_ptr(), pointer);
}

#[test]
fn chrome_composites_into_exclusive_original_bgra_pages_once_per_damaged_pixel() {
    use aluminos_scene::{Point, Rect};
    let mut pool = SurfacePool::new(1);
    let id = pool.create(4, 3, 20, BGRA).unwrap();
    let frame = pool.begin_write(id).unwrap();
    for row in frame.bytes_mut().chunks_exact_mut(20) {
        for pixel in row[..16].chunks_exact_mut(4) { pixel.copy_from_slice(&[80, 60, 40, 255]); }
        row[16..].fill(177);
    }
    pool.finish_write(id).unwrap();
    let reader = pool.image(id).unwrap();
    let pointer = reader.bytes().as_ptr();
    let before = reader.bytes().to_vec();
    assert_eq!(pool.begin_write(id).unwrap_err(), SurfaceError::RetainedReaders);
    drop(reader);
    let mut chrome = Scene::new();
    chrome.insert(None, Node { content: Content::Solid { width: 4, height: 3,
        color: Color::rgba(200, 40, 20, 128) }, ..Node::group() }).unwrap();
    // Both source byte orders must compose into BGRA without converting the destination.
    for (x, format, bytes) in [(0, PixelFormat::Rgba8Premultiplied, [10, 30, 50, 128]),
                               (1, BGRA, [50, 30, 10, 128])] {
        let mut image = Frame::new_with_format(1, 1, 4, format).unwrap();
        image.bytes_mut().copy_from_slice(&bytes);
        chrome.insert(None, Node { position: Point { x, y: 1 },
            content: Content::Image(image.freeze().unwrap()), ..Node::group() }).unwrap();
    }
    let frame = pool.begin_write(id).unwrap();
    CpuRenderer.composite_damage(&chrome, frame, &[
        Rect { x: -1, y: 0, width: 3, height: 3 },
        Rect { x: 1, y: 1, width: 3, height: 1 },
        Rect { x: 0, y: 1, width: 4, height: 1 },
    ]).unwrap();
    assert_eq!(frame.bytes().as_ptr(), pointer);
    assert_eq!(frame.format(), BGRA);
    for y in 0..3 { for x in 0..4 {
        let offset = y * 20 + x * 4;
        let expected: &[u8] = if y == 1 && x < 2 { &[75, 55, 70, 255] }
            else if x < 2 || y == 1 { &[50, 50, 120, 255] }
            else { &before[offset..offset+4] };
        assert_eq!(&frame.bytes()[offset..offset+4], expected, "pixel {x},{y}");
    }}
    for row in frame.bytes().chunks_exact(20) { assert_eq!(&row[16..], &[177; 4]); }
    pool.finish_write(id).unwrap();
    assert_eq!(pool.image(id).unwrap().bytes().as_ptr(), pointer);
}

#[test]
fn image_region_keeps_original_storage_and_blocks_whole_surface_writes() {
    let mut pool = SurfacePool::new(1);
    let id = pool.create(4, 3, 20, BGRA).unwrap();
    let frame = pool.begin_write(id).unwrap();
    for (index, p) in frame.bytes_mut().chunks_exact_mut(4).enumerate() {
        p.copy_from_slice(&[index as u8, 0, 0, 255]);
    }
    pool.finish_write(id).unwrap();
    let whole = pool.image(id).unwrap();
    let region = whole.region(1, 1, 3, 2).unwrap();
    assert_eq!((region.width(), region.height(), region.stride()), (3, 2, 20));
    assert_eq!(region.bytes().as_ptr(), whole.bytes()[24..].as_ptr());
    assert_eq!(region.bytes().len(), 32);
    let nested = region.region(2, 1, 1, 1).unwrap();
    assert_eq!(nested.bytes(), &[13, 0, 0, 255]);
    assert!(whole.region(3, 2, 2, 1).is_err());
    assert!(whole.region(u32::MAX, 0, 1, 1).is_err());
    assert!(whole.region(0, 0, 0, 1).is_err());
    drop(whole);
    assert_eq!(pool.begin_write(id).unwrap_err(), SurfaceError::RetainedReaders);
    assert!(region.try_into_frame().is_err());
    drop(nested);
    assert!(pool.begin_write(id).is_ok());
}

#[test]
fn cropped_image_composes_only_its_visible_rows() {
    let mut frame = Frame::new_with_format(3, 2, 16, BGRA).unwrap();
    frame.bytes_mut().copy_from_slice(&[
        0,0,0,255, 0,0,20,255, 0,0,30,255, 99,99,99,99,
        0,0,0,255, 0,0,40,255, 0,0,50,255, 99,99,99,99,
    ]);
    let image = frame.freeze().unwrap().region(1, 0, 2, 2).unwrap();
    let mut scene = Scene::new();
    scene.insert(None, Node { content: Content::Image(image), ..Node::group() }).unwrap();
    let mut out = Frame::new(2, 2, 8).unwrap();
    CpuRenderer.render(&scene, &mut out);
    assert_eq!(out.bytes(), &[20,0,0,255, 30,0,0,255, 40,0,0,255, 50,0,0,255]);
}
