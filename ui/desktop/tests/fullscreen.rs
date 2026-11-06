//! Fullscreen owns one physical output, without replacing the retained surface.
use aluminos_desktop::Desktop;
use aluminos_scene::{Color,Frame,Point,Rect};
use aluminos_input::{Axis,Button,Event,InputSink};
fn image(width:u32,height:u32,color:[u8;4])->aluminos_scene::Image {
    let mut f=Frame::new(width,height,width as usize*4).unwrap();
    for pixel in f.bytes_mut().chunks_exact_mut(4) {pixel.copy_from_slice(&color);}
    f.freeze().unwrap()
}
fn save(frame:&Frame,name:&str) {
    use std::io::Write;
    let root=std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().parent().unwrap();
    let directory=root.join("target/desktop-fullscreen").join(std::process::id().to_string());
    std::fs::create_dir_all(&directory).unwrap();
    let mut out=std::fs::File::create(directory.join(format!("{name}.ppm"))).unwrap();
    write!(out,"P6\n640 240\n255\n").unwrap();
    for row in frame.bytes().chunks_exact(frame.stride()) {for pixel in row[..640*4].chunks_exact(4) {out.write_all(&pixel[..3]).unwrap();}}
    println!("rendered={}",directory.display());
}
fn pixel(frame:&Frame,x:usize,y:usize)->&[u8] {let p=y*frame.stride()+x*4;&frame.bytes()[p..p+4]}
fn pointer(d:&mut Desktop,x:u32,y:u32) {
    d.batch(&[Event::Absolute{axis:Axis::X,position:((x*65535+319)/639) as u16},Event::Absolute{axis:Axis::Y,position:((y*65535+119)/239) as u16}]);
}
#[test]
fn borderless_output_pixels_input_and_restore() {
    let mut d=Desktop::new(640,240).unwrap();
    d.configure_outputs(&[Rect{x:0,y:0,width:320,height:240},Rect{x:320,y:0,width:320,height:240}]).unwrap();
    d.set_cursor_plane(true).unwrap();
    let original=Rect{x:350,y:50,width:240,height:160};
    let w=d.add_window(original,Color::rgba(0,0,0,255)).unwrap();
    d.set_resizable(w,true).unwrap();
    d.set_shell_interactive_regions(vec![Rect{x:0,y:0,width:640,height:40}]).unwrap();
    d.set_shell_content(image(640,240,[180,0,0,255])).unwrap();
    d.set_content(w,image(320,240,[0,190,0,255])).unwrap();
    let output=Rect{x:320,y:0,width:320,height:240};
    assert_eq!(d.fullscreen_bounds(w,true),Some(output));
    assert_eq!(d.bounds(w),Some(original));
    assert!(!d.is_fullscreen(w));
    assert_eq!(d.set_fullscreen(w,true).unwrap(),output);
    assert_eq!(d.content_bounds(w),Some(output));
    assert!(d.is_fullscreen(w));
    assert_eq!(d.set_fullscreen(w,true).unwrap(),output); // No restore-history overwrite.
    assert!(d.set_bounds(w,original).is_err());
    assert_eq!(d.visible_body_regions(w).unwrap(),vec![output]);
    assert!(!d.shell_interactive_hit(Point{x:350,y:10}));
    assert!(d.shell_interactive_hit(Point{x:20,y:10}));
    let mut frame=Frame::new(640,240,2560).unwrap();d.render_pending(&mut frame).unwrap();
    for y in 0..240 {for x in 320..640 {assert_eq!(pixel(&frame,x,y),[0,190,0,255]);}}
    assert_eq!(pixel(&frame,20,10),[180,0,0,255]);save(&frame,"fullscreen");
    // Neither the former title nor the old resize affordance can capture input.
    for (x,y) in [(350,10),(638,238)] {
        pointer(&mut d,x,y);d.batch(&[Event::Button{button:Button::Primary,pressed:true}]);
        assert_eq!(d.focused(),Some(w));assert_eq!(d.pointer_capture(),None);
        d.batch(&[Event::Button{button:Button::Primary,pressed:false}]);
    }
    d.set_resizable(w,false).unwrap();d.set_resizable(w,true).unwrap();
    d.render_pending(&mut frame).unwrap();assert_eq!(pixel(&frame,635,235),[0,190,0,255]);
    assert_eq!(d.fullscreen_bounds(w,false),Some(original));
    assert_eq!(d.bounds(w),Some(output));
    assert!(d.is_fullscreen(w));
    assert_eq!(d.set_fullscreen(w,false).unwrap(),original);
    assert_eq!(d.content_bounds(w),Some(Rect{y:86,height:124,..original}));
    assert!(!d.is_fullscreen(w));
    assert!(d.shell_interactive_hit(Point{x:350,y:10}));
    d.render_pending(&mut frame).unwrap();
    assert_eq!(pixel(&frame,355,55),[60,86,140,255]);
    assert_eq!(pixel(&frame,355,90),[0,190,0,255]);save(&frame,"restored");
}

#[path="support/fault_allocator.rs"] mod allocator;
fn transaction(enabled:bool,fail_at:usize)->usize {
    use allocator::{ACTIVE,CALLS,FAIL_AT};
    let mut d=Desktop::new(640,240).unwrap();
    let w=d.add_window(Rect{x:340,y:50,width:240,height:160},Color::rgba(0,0,0,255)).unwrap();
    d.configure_outputs(&[Rect{x:0,y:0,width:320,height:240},Rect{x:320,y:0,width:320,height:240}]).unwrap();
    d.set_shell_interactive_regions(vec![Rect{x:0,y:0,width:640,height:40}]).unwrap();
    d.set_shell_content(image(640,240,[180,0,0,255])).unwrap();
    d.set_content(w,image(320,240,[0,190,0,255])).unwrap();
    if !enabled {d.set_fullscreen(w,true).unwrap();}
    let mut frame=Frame::new(640,240,2560).unwrap();d.render_pending(&mut frame).unwrap();
    let before=frame.bytes().to_vec();let bounds=d.bounds(w);let body=d.content_bounds(w);let focused=d.focused();
    let visible=d.visible_body_regions(w).unwrap();let mode=d.is_fullscreen(w);
    FAIL_AT.with(|v|v.set(fail_at));CALLS.with(|v|v.set(0));ACTIVE.with(|v|v.set(true));
    let result=d.set_fullscreen(w,enabled);
    ACTIVE.with(|v|v.set(false));let count=CALLS.with(|v|v.get());
    if fail_at!=0 {
        assert_eq!(result,Err(aluminos_desktop::Error::NoSpace));
        assert_eq!(d.bounds(w),bounds);assert_eq!(d.content_bounds(w),body);assert_eq!(d.is_fullscreen(w),mode);
        assert_eq!(d.focused(),focused);assert_eq!(d.visible_body_regions(w).unwrap(),visible);
        assert!(d.render_pending(&mut frame).unwrap().is_empty());assert_eq!(frame.bytes(),before);
        let mut complete=Frame::new(640,240,2560).unwrap();d.render(&mut complete);assert_eq!(complete.bytes(),before);
    } else {result.unwrap();}
    count
}
#[test]
fn allocation_failure_child() {
    if let Ok(value)=std::env::var("ALUMINOS_FULLSCREEN_FAULT") {
        let (mode,ordinal)=value.split_once(':').unwrap();transaction(mode=="enter",ordinal.parse().unwrap());
    }
}
#[test]
fn mode_changes_are_atomic_at_every_allocation() {
    for enabled in [true,false] {
        let count=transaction(enabled,0);assert!(count>0);
        for ordinal in 1..=count {
            let value=format!("{}:{ordinal}",if enabled{"enter"}else{"leave"});
            let output=std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact","allocation_failure_child","--nocapture"])
                .env("ALUMINOS_FULLSCREEN_FAULT",&value).output().unwrap();
            assert!(output.status.success(),"{value}: {}",String::from_utf8_lossy(&output.stderr));
        }
    }
}
