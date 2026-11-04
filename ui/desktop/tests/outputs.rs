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
