//! Existing switch cancellation must not publish an order with a stale mask.
use aluminos_desktop::{Desktop,Error,shell::{Registry,WindowRole},switching::WindowSwitch};
use aluminos_input::{Axis,Button,Event,InputSink,Key,KeyState};
use aluminos_scene::{Color,Frame,Rect,SurfacePool,SurfaceError,PixelFormat};
#[path="support/fault_allocator.rs"] mod allocator;
use allocator::{ACTIVE,FAIL_AT,CALLS};
fn cancel(ordinal:usize,full:bool,external:bool,round_trip:bool)->usize {
    let mut d=Desktop::new(320,240).unwrap();let mut r=Registry::new(1);
    let a=r.create(&mut d,WindowRole::Browser,Rect{x:0,y:40,width:200,height:190},Color::rgba(10,200,30,255)).unwrap();
    let b=r.create(&mut d,WindowRole::Browser,Rect{x:100,y:60,width:210,height:180},Color::rgba(200,20,30,255)).unwrap();r.focus(&mut d,b).unwrap();
    let mut pool=SurfacePool::new(1);let surface=pool.create(320,240,1280,PixelFormat::Rgba8Premultiplied).unwrap();
    let shell=pool.begin_write(surface).unwrap();let pointer=shell.bytes().as_ptr();for p in shell.bytes_mut().chunks_exact_mut(4){p.copy_from_slice(&[80,40,120,255]);}pool.finish_write(surface).unwrap();
    d.set_shell_content(pool.image(surface).unwrap()).unwrap();d.set_shell_interactive_regions(vec![Rect{x:120,y:100,width:40,height:40}]).unwrap();
    let mut s=WindowSwitch::new();s.event(&mut r,&mut d,Event::Key{key:Key::LeftAlt,state:KeyState::Pressed});
    let preview=s.event(&mut r,&mut d,Event::Key{key:Key::Tab,state:KeyState::Pressed});assert_eq!(preview.focus,r.window(a));
    if round_trip {s.event(&mut r,&mut d,Event::Key{key:Key::Tab,state:KeyState::Released});assert_eq!(s.event(&mut r,&mut d,Event::Key{key:Key::Tab,state:KeyState::Pressed}).focus,r.window(b));}
    // Real native blank-chrome click makes shell focus authoritative while the
    // held switch snapshot still contains its original committed order.
    if external {d.batch(&[Event::Absolute{axis:Axis::X,position:2055},Event::Absolute{axis:Axis::Y,position:5484},Event::Button{button:Button::Primary,pressed:true},Event::Button{button:Button::Primary,pressed:false}]);
    assert_eq!(d.focused(),None);s.external_focus();}
    let mut output=Frame::new(320,240,1280).unwrap();d.render_pending(&mut output).unwrap();let before=output.bytes().to_vec();let order:Vec<_>=d.ordered_window_ids().collect();let focus=d.focused();let pointer_before=d.pointer();let capture=d.pointer_capture();
    if full {d.invalidate_all();}
    FAIL_AT.with(|v|v.set(ordinal));CALLS.with(|v|v.set(0));ACTIVE.with(|v|v.set(true));let result=s.event(&mut r,&mut d,Event::Key{key:Key::Escape,state:KeyState::Pressed});ACTIVE.with(|v|v.set(false));
    let calls=CALLS.with(|v|v.get());let failed=ordinal!=0&&ordinal<=calls;let after_order:Vec<_>=d.ordered_window_ids().collect();let mut actual=Frame::new(320,240,1280).unwrap();d.render(&mut actual);
    eprintln!("restore ordinal={ordinal} failure={:?} calls={calls} oldorder={order:?} neworder={after_order:?} focus={:?} pixels_same={} changed={}",result.failure,d.focused(),actual.bytes()==before,result.changed);
    if ordinal<=1 {
        let root=std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().parent().unwrap().join("target/switch-order-transaction");
        let out=root.join(format!("{}-{}-{external}-{full}-{ordinal}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));std::fs::create_dir_all(&out).unwrap();
        std::fs::write(out.join("before.rgba"),&before).unwrap();std::fs::write(out.join("after.rgba"),actual.bytes()).unwrap();
    }
    if failed {assert_eq!(d.focused(),focus,"rejected cancel published final focus");}else{assert_eq!(d.focused(),if external {None}else{r.window(b)});}
    assert_eq!(d.pointer(),pointer_before);assert_eq!(d.pointer_capture(),capture);assert_eq!(r.window(a),Some(order[if round_trip {0}else{1}]));assert_eq!(r.window(b),Some(order[if round_trip {1}else{0}]));
    if failed {
        assert_eq!(result.failure,Some(Error::NoSpace));assert_eq!(after_order,order,"rejected restore published window order");assert!(actual.bytes()==before,"rejected restore published pixels");
        assert_eq!(d.render_pending(&mut output).unwrap(),if full {vec![Rect{x:0,y:0,width:320,height:240}]}else{Vec::new()});assert!(output.bytes()==before);
    }else{
        assert_eq!(result.failure,None);assert_eq!(after_order,vec![r.window(a).unwrap(),r.window(b).unwrap()]);assert_eq!(result.changed,!round_trip);
        assert_eq!(d.render_pending(&mut output).unwrap(),if round_trip&&!full {Vec::new()}else{vec![Rect{x:0,y:0,width:320,height:240}]});
        d.set_shell_content(pool.image(surface).unwrap()).unwrap();let mut fresh=Frame::new(320,240,1280).unwrap();d.render(&mut fresh);assert!(output==fresh,"accepted order used stale mask or damage");
    }
    for key in [Key::Escape,Key::Tab,Key::LeftAlt] {assert!(s.event(&mut r,&mut d,Event::Key{key,state:KeyState::Released}).consumed);}
    assert!(!s.capturing()&&!s.active());assert_eq!(d.focused(),if failed {focus}else if external {None}else{r.window(b)});assert_eq!(pool.begin_write(surface).unwrap_err(),SurfaceError::RetainedReaders);
    d.clear_shell_content().unwrap();assert_eq!(pool.begin_write(surface).unwrap().bytes().as_ptr(),pointer);calls
}
#[test]
fn every_rejected_switch_restore_preserves_order_pixels_and_authoritative_focus() {
    for external in [true,false] {for full in [false,true] {
        let calls=cancel(0,full,external,false);eprintln!("switch restore external={external} full={full} allocations={calls}");
        for ordinal in 1..=calls+1 {cancel(ordinal,full,external,false);}
    }}
}

#[test]
fn normal_cancel_raster_and_reader_lifetime() {eprintln!("normal cancel allocations={}",cancel(0,false,false,false));}
#[test]
fn already_restored_order_does_not_allocate_or_invent_failure() {assert_eq!(cancel(1,false,true,true),0);}
