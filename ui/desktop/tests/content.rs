use aluminos_desktop::Desktop;
use aluminos_scene::{Color, Frame, Rect};

#[test]
fn owned_window_surface_is_clipped_below_title_and_replaced() {
    let mut desktop=Desktop::new(32,48).unwrap();
    let window=desktop.add_window(Rect{x:2,y:3,width:20,height:40},Color::rgba(0,0,0,255)).unwrap();
    let mut image=Frame::new(24,8,96).unwrap();
    for pixel in image.bytes_mut().chunks_exact_mut(4) {pixel.copy_from_slice(&[255,0,0,255]);}
    desktop.set_content(window,image.freeze().unwrap()).unwrap();
    let mut frame=Frame::new(32,48,128).unwrap();
    desktop.render(&mut frame);
    let pixel=|f:&Frame,x:usize,y:usize| -> [u8;4] { f.bytes()[y*128+x*4..y*128+x*4+4].try_into().unwrap() };
    assert_eq!(pixel(&frame,2,38),[60,86,140,255]);
    assert_eq!(pixel(&frame,2,39),[255,0,0,255]);
    assert_eq!(pixel(&frame,21,42),[255,0,0,255]);
    assert_eq!(pixel(&frame,22,39),[24,28,38,255]);
    assert_eq!(pixel(&frame,2,43),[24,28,38,255]);
    let mut replacement=Frame::new(1,1,4).unwrap();
    replacement.bytes_mut().copy_from_slice(&[0,255,0,255]);
    desktop.set_content(window,replacement.freeze().unwrap()).unwrap();
    desktop.render(&mut frame);
    assert_eq!(pixel(&frame,2,39),[0,255,0,255]);
    assert_eq!(pixel(&frame,3,39),[0,0,0,255]);
}

#[test]
fn replacement_snapshot_retires_surface_without_changing_display() {
    use aluminos_scene::{PixelFormat, SurfaceError, SurfacePool};
    let mut desktop = Desktop::new(32, 48).unwrap();
    let window = desktop.add_window(Rect { x: 2, y: 3, width: 20, height: 40 }, Color::rgba(0, 0, 0, 255)).unwrap();
    let mut pool = SurfacePool::new(2);
    let old = pool.create(24, 8, 100, PixelFormat::Bgra8Premultiplied).unwrap();
    let frame = pool.begin_write(old).unwrap();
    for row in frame.bytes_mut().chunks_exact_mut(100) {
        for pixel in row[..96].chunks_exact_mut(4) { pixel.copy_from_slice(&[10, 20, 30, 128]); }
    }
    pool.finish_write(old).unwrap();
    let image = pool.image(old).unwrap();
    let allocation = image.bytes().as_ptr();
    desktop.set_content(window, image).unwrap();
    let mut before = Frame::new(32, 48, 128).unwrap();
    desktop.render(&mut before);
    // A skipped obsolete presentation leaves the old displayed reader alive.
    assert_eq!(pool.begin_write(old).unwrap_err(), SurfaceError::RetainedReaders);
    let other_reader = pool.image(old).unwrap();
    desktop.snapshot_content(window).unwrap();
    // Retiring the desktop's reader does not revoke any independent reader.
    assert_eq!(pool.begin_write(old).unwrap_err(), SurfaceError::RetainedReaders);
    drop(other_reader);
    let frame = pool.begin_write(old).unwrap();
    assert_eq!(frame.bytes().as_ptr(), allocation);
    frame.bytes_mut().fill(0);
    let mut after = Frame::new(32, 48, 128).unwrap();
    desktop.render(&mut after);
    assert_eq!(before.bytes(), after.bytes());
    // Normal publication still retains its source and rejects concurrent writes.
    let next = pool.create(1, 1, 4, PixelFormat::Bgra8Premultiplied).unwrap();
    desktop.set_content(window, pool.image(next).unwrap()).unwrap();
    assert_eq!(pool.begin_write(next).unwrap_err(), SurfaceError::RetainedReaders);
}
