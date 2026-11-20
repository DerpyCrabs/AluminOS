use aluminos_desktop::{Desktop,outputs::Layout};
use aluminos_scene::{Rect,Point};
use aluminos_input::{Axis,Event,InputSink};
fn monitors()->[Rect;2] {[Rect{x:0,y:0,width:1920,height:1280},Rect{x:1920,y:0,width:2560,height:1600}]}
#[test]
fn layout_holes_boundaries_and_overflow() {
    let outputs=monitors();let layout=Layout::new(&outputs).unwrap();
    assert_eq!(layout.extent(),(4480,1600));
    assert_eq!(layout.nearest(Point{x:1919,y:100}),(0,Point{x:1919,y:100}));
    assert_eq!(layout.nearest(Point{x:1920,y:100}),(1,Point{x:1920,y:100}));
    assert_eq!(layout.nearest(Point{x:100,y:1599}),(0,Point{x:100,y:1279}));
    assert_eq!(layout.nearest(Point{x:1900,y:1500}),(1,Point{x:1920,y:1500}));
    assert_eq!(layout.nearest(Point{x:i32::MIN,y:i32::MIN}),(0,Point{x:0,y:0}));
    assert!(Layout::new(&[]).is_err());
    assert!(Layout::new(&[outputs[0],outputs[0]]).is_err());
    assert!(Layout::new(&[Rect{x:i32::MAX,y:0,width:1,height:1}]).is_err());
}
#[test]
fn desktop_pointer_never_enters_missing_monitor_pixels() {
    let mut desktop=Desktop::new(1920,1280).unwrap();
    desktop.configure_outputs(&monitors()).unwrap();
    desktop.batch(&[Event::Absolute{axis:Axis::X,position:0},Event::Absolute{axis:Axis::Y,position:65535}]);
    assert_eq!(desktop.pointer(),Some(Point{x:0,y:1279}));
    desktop.batch(&[Event::Absolute{axis:Axis::X,position:65535}]);
    assert_eq!(desktop.pointer(),Some(Point{x:4479,y:1599}));
    let before=desktop.output_layout().clone();
    assert!(desktop.configure_outputs(&[]).is_err());assert_eq!(desktop.output_layout(),&before);
    desktop.configure_outputs(&[Rect{x:0,y:0,width:4480,height:1600}]).unwrap();
    assert_eq!(desktop.pointer(),None);
}

#[test]
fn windows_choose_visible_monitor_and_new_windows_follow_focus() {
    use aluminos_desktop::shell::{active_output,fit_on_output};
    let mut desktop=Desktop::new(4480,1600).unwrap();desktop.configure_outputs(&monitors()).unwrap();
    let layout=desktop.output_layout();
    assert_eq!(layout.for_rect(Rect{x:1800,y:50,width:800,height:600}),1);
    assert_eq!(layout.for_rect(Rect{x:1600,y:50,width:640,height:600}),0);
    assert_eq!(layout.for_rect(Rect{x:200,y:1400,width:100,height:100}),0);
    assert_eq!(active_output(&desktop),monitors()[0]);
    let window=desktop.add_window(Rect{x:2100,y:80,width:800,height:600},aluminos_scene::Color::rgba(0,0,0,255)).unwrap();
    desktop.focus_window(window).unwrap();assert_eq!(active_output(&desktop),monitors()[1]);
    let fitted=fit_on_output(Rect{x:1900,y:0,width:9000,height:9000},active_output(&desktop)).unwrap();
    assert_eq!(fitted,Rect{x:1920,y:40,width:2560,height:1560});
    let offset=fit_on_output(Rect{x:4100,y:1500,width:800,height:600},Rect{x:1920,y:200,width:2560,height:1400}).unwrap();
    assert_eq!(offset,Rect{x:3680,y:1000,width:800,height:600});
}

#[test]
fn damage_marks_only_intersecting_outputs_and_both_sides_of_a_move() {
    use aluminos_desktop::outputs::Layout;
    use aluminos_scene::Rect;
    let r=|x,y,width,height|Rect{x,y,width,height};
    let layout=Layout::new(&[r(0,0,100,100),r(100,0,80,60)]).unwrap();
    for (damage,expected) in [
        (vec![r(120,10,10,10)],[false,true]),
        (vec![r(90,10,10,10)],[true,false]),
        (vec![r(90,10,20,10)],[true,true]),
        (vec![r(90,10,10,10),r(120,10,10,10)],[true,true]),
        (vec![r(120,70,10,10)],[false,false]),
        (vec![r(90,10,0,10)],[false,false]),
        (vec![r(i32::MAX,0,u32::MAX,1)],[false,false]),
    ] {assert_eq!([layout.damaged(0,&damage),layout.damaged(1,&damage)],expected);}
}

#[test]
fn relative_pointer_initializes_and_can_leave_screen_edges() {
    let mut d=Desktop::new(1280,720).unwrap();
    d.batch(&[Event::Relative{axis:Axis::X,delta:10},Event::Relative{axis:Axis::Y,delta:-20}]);
    assert_eq!(d.pointer(),Some(Point{x:650,y:340}));
    d.batch(&[Event::Relative{axis:Axis::X,delta:i32::MAX}]);
    assert_eq!(d.pointer(),Some(Point{x:1279,y:340}));
    d.batch(&[Event::Relative{axis:Axis::X,delta:-100}]);
    assert_eq!(d.pointer(),Some(Point{x:1179,y:340}));
}

#[test]
fn horizontal_layout_preserves_connector_order_and_coordinate_limits() {
    let layout = Layout::horizontal(&[(1920,1280),(2560,1600)]).unwrap();
    assert_eq!(layout.outputs(), monitors());
    assert_eq!(layout.extent(), (4480,1600));
    for invalid in [&[][..], &[(0,1)], &[(1,0)], &[(i32::MAX as u32,1),(1,1)], &[(1,u32::MAX)]] {
        assert!(Layout::horizontal(invalid).is_err());
    }
}
