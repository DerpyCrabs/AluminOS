//! Resize-policy changes admit damage before editing handles or capture.
use aluminos_desktop::{Desktop, Error};
use aluminos_input::{Axis, Button, Event, InputSink};
use aluminos_scene::{Color, Frame, PixelFormat, Point, Rect, SurfaceError, SurfacePool};
#[path="support/fault_allocator.rs"] mod allocator;
use allocator::{ACTIVE, CALLS, FAIL_AT};

fn motion(d: &mut Desktop, x: u32, y: u32) {
    d.batch(&[
        Event::Absolute { axis: Axis::X, position: ((x*65535+159)/319) as u16 },
        Event::Absolute { axis: Axis::Y, position: ((y*65535+119)/239) as u16 },
    ]);
}
fn case(disable: bool, reject: bool) {
    let mut d=Desktop::new(320,240).unwrap();
    let bounds=Rect{x:20,y:40,width:200,height:160};
    let w=d.add_window(bounds,Color::rgba(20,30,40,255)).unwrap();
    let mut pool=SurfacePool::new(1);
    let id=pool.create(200,124,800,PixelFormat::Rgba8Premultiplied).unwrap();
    let f=pool.begin_write(id).unwrap();let ptr=f.bytes().as_ptr();
    for p in f.bytes_mut().chunks_exact_mut(4) { p.copy_from_slice(&[10,200,30,255]); }
    pool.finish_write(id).unwrap();d.set_content(w,pool.image(id).unwrap()).unwrap();
    if disable {
        d.set_resizable(w,true).unwrap();motion(&mut d,216,196);
        d.batch(&[Event::Button{button:Button::Primary,pressed:true}]);
        assert_eq!(d.pointer_capture(),Some(w));
        // Keep the actual capture while moving the software pointer onto its
        // independent plane, so the handle's pixels remain directly visible.
        d.set_cursor_plane(true).unwrap();
    }
    let popup=Rect{x:60,y:90,width:25,height:20};d.set_shell_interactive_regions(vec![popup]).unwrap();
    let mut frame=Frame::new(320,240,1280).unwrap();d.render_pending(&mut frame).unwrap();
    let before=frame.bytes().to_vec();let focus=d.focused();let pointer=d.pointer();let capture=d.pointer_capture();
    let order:Vec<_>=d.ordered_window_ids().collect();let visible=d.visible_body_regions(w).unwrap();
    FAIL_AT.with(|v|v.set(usize::from(reject)));CALLS.with(|v|v.set(0));ACTIVE.with(|v|v.set(true));
    let result=d.set_resizable(w,!disable);ACTIVE.with(|v|v.set(false));let calls=CALLS.with(|v|v.get());
    if reject {
        assert_eq!(result,Err(Error::NoSpace));assert_eq!(calls,1);
        assert_eq!(d.bounds(w),Some(bounds));assert_eq!(d.focused(),focus);assert_eq!(d.pointer(),pointer);assert_eq!(d.pointer_capture(),capture);
        assert_eq!(d.ordered_window_ids().collect::<Vec<_>>(),order);assert_eq!(d.visible_body_regions(w).unwrap(),visible);
        for y in 0..240 {for x in 0..320 {
            assert_eq!(d.shell_interactive_hit(Point{x,y}),(60..85).contains(&x)&&(90..110).contains(&y));
        }}
        let mut full=Frame::new(320,240,1280).unwrap();d.render(&mut full);assert_eq!(full.bytes(),before);
        assert_eq!(pool.begin_write(id).unwrap_err(),SurfaceError::RetainedReaders);
        assert!(d.render_pending(&mut frame).unwrap().is_empty());assert_eq!(frame.bytes(),before);
        d.set_resizable(w,!disable).unwrap();
    } else { result.unwrap(); }
    assert_eq!(d.bounds(w),Some(bounds));assert_eq!(d.pointer_capture(),None);
    d.render_pending(&mut frame).unwrap();
    for y in 0..240usize { for x in 0..320usize {
        let pixel=if (20..220).contains(&x)&&(40..76).contains(&y) { [60,86,140,255] }
            else if !disable&&(210..218).contains(&x)&&(190..198).contains(&y) { [60,86,140,255] }
            else if (20..220).contains(&x)&&(76..200).contains(&y) { [10,200,30,255] }
            else { [24,28,38,255] };
        assert_eq!(&frame.bytes()[y*1280+x*4..y*1280+x*4+4],&pixel,"pixel {x},{y}");
    }}
    if !reject {
        let root=std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().parent().unwrap();
        let out=root.join("target/resizable-transaction").join(format!("render-{}-{disable}",std::process::id()));
        std::fs::create_dir_all(&out).unwrap();std::fs::write(out.join("before.rgba"),before).unwrap();std::fs::write(out.join("after.rgba"),frame.bytes()).unwrap();
    }
    // Accepted disable cancels an actual resize; a later physical release must
    // not apply the stale drag. Enable admits a fresh corner capture instead.
    if disable {
        motion(&mut d,100,100);d.batch(&[Event::Button{button:Button::Primary,pressed:false}]);assert_eq!(d.bounds(w),Some(bounds));
    } else {
        motion(&mut d,216,196);d.batch(&[Event::Button{button:Button::Primary,pressed:true}]);assert_eq!(d.pointer_capture(),Some(w));
        d.batch(&[Event::Button{button:Button::Primary,pressed:false}]);
    }
    assert_eq!(pool.begin_write(id).unwrap_err(),SurfaceError::RetainedReaders);
    d.remove_window(w).unwrap();assert_eq!(pool.begin_write(id).unwrap().bytes().as_ptr(),ptr);
}
#[test]
fn resizable_failure_child() {
    if let Ok(mode)=std::env::var("ALUMINOS_RESIZABLE_DISABLE") { case(mode=="1",true); }
}
#[test]
fn rejected_damage_preserves_handle_capture_pixels_and_reader() {
    let root=std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().parent().unwrap();
    for disable in [false,true] {
        case(disable,false);
        let out=root.join("target/resizable-transaction").join(format!("{}-{}-{disable}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir_all(&out).unwrap();
        let output=std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact","resizable_failure_child","--nocapture"]).env("ALUMINOS_RESIZABLE_DISABLE",if disable{"1"}else{"0"}).current_dir(&out).output().unwrap();
        std::fs::write(out.join("stderr.log"),&output.stderr).unwrap();
        assert!(output.status.success(),"disable={disable} raw={} status={} stderr={}",out.display(),output.status,String::from_utf8_lossy(&output.stderr));
    }
}
#[test]
fn invalid_resize_policy_does_not_publish_damage() {
    for bounds in [Rect{x:20,y:40,width:10,height:40},Rect{x:300,y:220,width:40,height:60}] {
        let mut d=Desktop::new(320,240).unwrap();let w=d.add_window(bounds,Color::rgba(20,30,40,255)).unwrap();
        let mut f=Frame::new(320,240,1280).unwrap();d.render_pending(&mut f).unwrap();let before=f.bytes().to_vec();
        let focus=d.focused();let pointer=d.pointer();let capture=d.pointer_capture();let order=d.ordered_window_ids().collect::<Vec<_>>();
        let visible=d.visible_body_regions(w).unwrap();
        FAIL_AT.with(|v|v.set(1));CALLS.with(|v|v.set(0));ACTIVE.with(|v|v.set(true));
        let result=d.set_resizable(w,true);ACTIVE.with(|v|v.set(false));
        assert_eq!(result,Err(Error::InvalidNode));assert_eq!(CALLS.with(|v|v.get()),0);
        assert_eq!(d.bounds(w),Some(bounds));assert_eq!(d.focused(),focus);assert_eq!(d.pointer(),pointer);assert_eq!(d.pointer_capture(),capture);
        assert_eq!(d.ordered_window_ids().collect::<Vec<_>>(),order);assert_eq!(d.visible_body_regions(w).unwrap(),visible);
        assert!(d.render_pending(&mut f).unwrap().is_empty(),"rejected policy must not add dirty output");assert_eq!(f.bytes(),before);
    }
}
