use aluminos_desktop::Desktop;
use aluminos_scene::{Color, Frame, Rect};

#[test]
fn software_pointer_has_an_outlined_arrow_and_transparent_corners() {
    use aluminos_input::{Axis,Event,InputSink};
    let mut desktop=Desktop::new(200,100).unwrap();
    desktop.batch(&[
        Event::Absolute{axis:Axis::X,position:((100u32*65535+99)/199)as u16},
        Event::Absolute{axis:Axis::Y,position:((50u32*65535+49)/99)as u16},
    ]);
    let mut frame=Frame::new(200,100,800).unwrap();desktop.render(&mut frame);
    let mut dark=0;let mut light=0;let mut background=0;
    for y in 50..74 {for x in 100..116 {
        let p=&frame.bytes()[y*800+x*4..y*800+x*4+4];
        dark+=usize::from(p==[0,0,0,255]);
        light+=usize::from(p==[255,255,255,255]);
        background+=usize::from(p==[24,28,38,255]);
    }}
    assert!(dark>=12,"pointer needs a visible outline on white document backgrounds");
    assert!(light>=12,"pointer needs a visible interior on dark backgrounds");
    assert!(background>200,"the pointer must not be an opaque rectangular block");
}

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
    assert_eq!(desktop.content_snapshot_bytes(window).unwrap(),other_reader.stride()*other_reader.height() as usize);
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

#[test]
fn cropped_browser_content_snapshot_releases_output_allocation() {
    use aluminos_scene::{PixelFormat, SurfaceError, SurfacePool};
    let mut pool = SurfacePool::new(1);
    let id = pool.create(32, 48, 128, PixelFormat::Bgra8Premultiplied).unwrap();
    let frame = pool.begin_write(id).unwrap();
    for p in frame.bytes_mut().chunks_exact_mut(4) { p.copy_from_slice(&[10,20,30,255]); }
    pool.finish_write(id).unwrap();
    let mut desktop = Desktop::new(32, 48).unwrap();
    let window = desktop.add_window(Rect { x: 0, y: 0, width: 32, height: 48 }, Color::rgba(0,0,0,255)).unwrap();
    desktop.set_content(window, pool.image(id).unwrap().region(0,36,32,12).unwrap()).unwrap();
    let mut before = Frame::new(32,48,128).unwrap();
    desktop.render(&mut before);
    assert_eq!(pool.begin_write(id).unwrap_err(), SurfaceError::RetainedReaders);
    desktop.snapshot_content(window).unwrap();
    pool.begin_write(id).unwrap().bytes_mut().fill(0);
    let mut after = Frame::new(32,48,128).unwrap();
    desktop.render(&mut after);
    assert_eq!(before, after);
}

#[test]
fn direct_chrome_matches_composition_without_touching_browser_body() {
    use aluminos_scene::{PixelFormat, SurfacePool};
    let mut desktop = Desktop::new(32,48).unwrap();
    let window = desktop.add_window(Rect { x:0,y:0,width:32,height:48 }, Color::rgba(240,240,240,255)).unwrap();
    let body = desktop.direct_body(window).unwrap();
    let mut pool = SurfacePool::new(1);
    let id = pool.create(32,48,128,PixelFormat::Bgra8Premultiplied).unwrap();
    let frame = pool.begin_write(id).unwrap();
    for p in frame.bytes_mut()[36*128..].chunks_exact_mut(4) { p.copy_from_slice(&[70,80,90,255]); }
    pool.finish_write(id).unwrap();
    desktop.set_content(window, pool.image(id).unwrap().region(0,36,32,12).unwrap()).unwrap();
    let mut expected = Frame::new(32,48,128).unwrap();
    desktop.render(&mut expected);
    desktop.clear_content(window).unwrap();
    let frame = pool.begin_write(id).unwrap();
    desktop.paint_outside_body(frame, body).unwrap();
    for (actual, expected) in frame.bytes().chunks_exact(4).zip(expected.bytes().chunks_exact(4)) {
        assert_eq!([actual[2], actual[1], actual[0], actual[3]], expected);
    }
    desktop.set_resizable(window,true).unwrap();
    assert!(desktop.direct_body(window).is_none());
}

#[test]
fn independent_cursor_keeps_body_direct_and_input_position_intact() {
    use aluminos_input::{Axis,Event,InputSink};
    let mut desktop = Desktop::new(32,48).unwrap();
    let window = desktop.add_window(Rect { x:0,y:0,width:32,height:48 }, Color::rgba(0,0,0,255)).unwrap();
    desktop.batch(&[Event::Absolute { axis:Axis::X, position:32000 }, Event::Absolute { axis:Axis::Y, position:60000 }]);
    assert!(desktop.direct_body(window).is_none());
    let point = desktop.pointer().unwrap();
    desktop.set_cursor_plane(true).unwrap();
    assert_eq!(desktop.pointer(), Some(point));
    assert!(desktop.direct_body(window).is_some());
    desktop.set_cursor_plane(false).unwrap();
    assert!(desktop.direct_body(window).is_none());
}

#[test]
fn pending_damage_restores_removed_content_without_repainting_clean_output() {
    let mut d=Desktop::new(200,100).unwrap();
    let w=d.add_window(Rect{x:10,y:10,width:120,height:80},Color::rgba(90,80,70,255)).unwrap();
    let mut frame=Frame::new(200,100,800).unwrap();
    assert_eq!(d.render_pending(&mut frame).unwrap(),vec![Rect{x:0,y:0,width:200,height:100}]);
    assert!(d.render_pending(&mut frame).unwrap().is_empty());
    let mut body=Frame::new(120,44,480).unwrap();
    for p in body.bytes_mut().chunks_exact_mut(4) {p.copy_from_slice(&[30,40,50,255]);}
    d.set_content(w,body.freeze().unwrap()).unwrap();
    let dirty=d.render_pending(&mut frame).unwrap();
    assert_eq!(dirty,vec![Rect{x:10,y:46,width:120,height:44}]);
    let mut full=Frame::new(200,100,800).unwrap();d.render(&mut full);
    assert_eq!(frame,full);
    // A clean sentinel is deliberately outside the invalidated window extent.
    frame.bytes_mut()[0..4].copy_from_slice(&[1,2,3,255]);
    d.remove_window(w).unwrap();
    assert_eq!(d.render_pending(&mut frame).unwrap(),vec![Rect{x:10,y:10,width:120,height:80}]);
    assert_eq!(&frame.bytes()[0..4],&[1,2,3,255]);
    assert_eq!(&frame.bytes()[46*800+10*4..46*800+10*4+4],&[24,28,38,255]);
}

#[test]
fn pending_pointer_and_window_damage_matches_full_composition() {
    use aluminos_input::{Axis,Button,Event,InputSink};
    fn point(x:u16,y:u16)->[Event;2] {[
        Event::Absolute{axis:Axis::X,position:((u32::from(x)*65535+99)/199) as u16},
        Event::Absolute{axis:Axis::Y,position:((u32::from(y)*65535+49)/99) as u16}]}
    let mut d=Desktop::new(200,100).unwrap();
    d.add_window(Rect{x:10,y:10,width:120,height:80},Color::rgba(90,80,70,255)).unwrap();
    let mut frame=Frame::new(200,100,800).unwrap();d.render_pending(&mut frame).unwrap();
    let batches=vec![point(20,20).to_vec(),
        vec![Event::Button{button:Button::Primary,pressed:true}],point(40,25).to_vec(),
        vec![Event::Button{button:Button::Primary,pressed:false}],point(180,90).to_vec(),
        vec![Event::Resynchronize]];
    for events in batches {
        d.batch(&events);d.render_pending(&mut frame).unwrap();
        let mut full=Frame::new(200,100,800).unwrap();d.render(&mut full);
        assert_eq!(frame,full);
    }
}

#[test]
fn replacement_content_compares_dirty_tiles_and_skips_unchanged_pixels() {
    fn snapshot(source:&Frame)->aluminos_scene::Image {
        let mut frame=Frame::new(source.width(),source.height(),source.stride()).unwrap();
        frame.bytes_mut().copy_from_slice(source.bytes());frame.freeze().unwrap()
    }
    let mut d=Desktop::new(128,100).unwrap();
    let w=d.add_window(Rect{x:0,y:0,width:128,height:100},Color::rgba(0,0,0,255)).unwrap();
    let mut source=Frame::new(128,64,512).unwrap();
    for p in source.bytes_mut().chunks_exact_mut(4) {p.copy_from_slice(&[10,20,30,255]);}
    d.set_content(w,snapshot(&source)).unwrap();
    let mut output=Frame::new(128,100,512).unwrap();d.render_pending(&mut output).unwrap();
    source.bytes_mut()[40*512+40*4..40*512+40*4+4].copy_from_slice(&[40,50,60,255]);
    d.set_content(w,snapshot(&source)).unwrap();
    assert_eq!(d.render_pending(&mut output).unwrap(),vec![Rect{x:32,y:68,width:32,height:32}]);
    let mut full=Frame::new(128,100,512).unwrap();d.render(&mut full);assert_eq!(output,full);
    d.set_content(w,source.freeze().unwrap()).unwrap();assert!(d.render_pending(&mut output).unwrap().is_empty());
}
