use aluminos_scene::{
    Color, Content, CpuRenderer, Error, Frame, Node, PixelFormat, Renderer, Scene, SurfaceError,
    SurfacePool,
};
const BGRA: PixelFormat = PixelFormat::Bgra8Premultiplied;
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
