use aluminos_desktop::{Desktop, shell::{Registry, WindowRole}};
use aluminos_scene::{Color, Frame, Rect};
fn bounds()->Rect {Rect{x:20,y:30,width:200,height:160}}
fn color()->Color {Color::rgba(220,30,40,255)}
#[test]
fn close_is_a_revocable_handshake_and_reopen_gets_new_view() {
    let mut d=Desktop::new(512,384).unwrap();
    let mut r=Registry::new(10);
    let a=r.create(&mut d,WindowRole::Application,bounds(),color()).unwrap();
    let b=r.create(&mut d,WindowRole::Application,bounds(),color()).unwrap();
    assert_ne!(a,b);assert_ne!(r.view(a),r.view(b));
    let old=r.view(a).unwrap();let old_window=r.window(a).unwrap();
    let cancel=r.begin_close(a).unwrap();
    assert!(!r.finish_close(&mut d,cancel,false).unwrap());
    assert_eq!(r.window(a),Some(old_window));
    let close=r.begin_close(a).unwrap();
    assert!(r.finish_close(&mut d,cancel,true).is_err());
    assert!(r.finish_close(&mut d,close,true).unwrap());
    assert!(d.bounds(old_window).is_none());assert!(r.view(a).is_none());
    let fresh=r.reopen(&mut d,a).unwrap();assert_ne!(fresh,old);
    assert_ne!(r.window(a),Some(old_window));
    assert!(r.finish_close(&mut d,close,true).is_err());
    assert!(r.reopen(&mut d,a).is_err());
}
#[test]
fn focus_raises_retained_content_and_close_restores_top_focus() {
    let mut d=Desktop::new(512,384).unwrap();let mut r=Registry::new(1);
    let a=r.create(&mut d,WindowRole::Browser,bounds(),color()).unwrap();
    let b=r.create(&mut d,WindowRole::Application,bounds(),Color::rgba(30,220,40,255)).unwrap();
    r.focus(&mut d,a).unwrap();
    let mut frame=Frame::new(512,384,2048).unwrap();d.render_pending(&mut frame).unwrap();
    let p=100*frame.stride()+100*4;assert_eq!(&frame.bytes()[p..p+4],&[220,30,40,255]);
    let token=r.begin_close(a).unwrap();r.finish_close(&mut d,token,true).unwrap();
    assert_eq!(d.focused(),r.window(b));
    d.render_pending(&mut frame).unwrap();assert_eq!(&frame.bytes()[p..p+4],&[30,220,40,255]);
    assert!(d.render_pending(&mut frame).unwrap().is_empty());
}
#[test]
fn exhausted_view_identity_does_not_create_a_window() {
    let mut d=Desktop::new(512,384).unwrap();let mut r=Registry::new(u64::MAX);
    assert!(r.create(&mut d,WindowRole::Browser,bounds(),color()).is_err());
    assert_eq!(d.focused(),None);
}
#[test]
fn adopting_boot_browser_reserves_engine_identity_before_application_launches() {
 use aluminos_desktop::shell::ViewId;
 let mut d=Desktop::new(512,384).unwrap();let mut r=Registry::new(3);
 let w=d.add_window(bounds(),color()).unwrap();
 let app=r.adopt(&d,WindowRole::Browser,w,ViewId(1),color()).unwrap();
 assert_eq!(r.window(app),Some(w));assert_eq!(r.view(app),Some(ViewId(1)));
 assert!(r.adopt(&d,WindowRole::Browser,w,ViewId(1),color()).is_err());
 let next=r.create(&mut d,WindowRole::Application,bounds(),color()).unwrap();assert_eq!(r.view(next),Some(ViewId(3)));
}

#[test]
fn boot_adoption_cannot_reintroduce_a_retired_engine_identity() {
 use aluminos_desktop::shell::ViewId;
 let mut d=Desktop::new(512,384).unwrap();let mut r=Registry::new(3);
 let boot=d.add_window(bounds(),color()).unwrap();
 let app=r.adopt(&d,WindowRole::Browser,boot,ViewId(1),color()).unwrap();
 let token=r.begin_close(app).unwrap();r.finish_close(&mut d,token,true).unwrap();
 let replacement=d.add_window(bounds(),color()).unwrap();
 assert!(r.adopt(&d,WindowRole::Browser,replacement,ViewId(1),color()).is_err());
 let fresh=r.create(&mut d,WindowRole::Application,bounds(),color()).unwrap();
 assert_eq!(r.view(fresh),Some(ViewId(3)));
}
#[test]
fn view_lookup_revokes_closed_identity_and_follows_fresh_reopen() {
 let mut d=Desktop::new(512,384).unwrap();let mut r=Registry::new(3);
 let a=r.create(&mut d,WindowRole::Application,bounds(),color()).unwrap();let view=r.view(a).unwrap();
 assert_eq!(r.app_for_view(view),Some(a));let token=r.begin_close(a).unwrap();
 r.finish_close(&mut d,token,true).unwrap();assert_eq!(r.app_for_view(view),None);
 let fresh=r.reopen(&mut d,a).unwrap();assert_ne!(view,fresh);assert_eq!(r.app_for_view(fresh),Some(a));assert_eq!(r.app_for_view(view),None);
}
#[test]
fn exported_stack_order_follows_focus_close_and_reopen() {
 let mut d=Desktop::new(512,384).unwrap();let mut r=Registry::new(3);
 let a=r.create(&mut d,WindowRole::Browser,bounds(),color()).unwrap();
 let b=r.create(&mut d,WindowRole::Application,bounds(),color()).unwrap();
 let wa=r.window(a).unwrap();let wb=r.window(b).unwrap();
 assert_eq!(d.ordered_window_ids().collect::<Vec<_>>(),vec![wa,wb]);
 r.focus(&mut d,a).unwrap();assert_eq!(d.ordered_window_ids().collect::<Vec<_>>(),vec![wb,wa]);
 let token=r.begin_close(a).unwrap();r.finish_close(&mut d,token,true).unwrap();
 r.reopen(&mut d,a).unwrap();let fresh=r.window(a).unwrap();assert_ne!(fresh,wa);
 assert_eq!(d.ordered_window_ids().collect::<Vec<_>>(),vec![wb,fresh]);
}
#[test]
fn native_window_snapshot_uses_compositor_order_live_identity_and_close_phase() {
 let mut d=Desktop::new(512,384).unwrap();let mut r=Registry::new(3);
 let a=r.create(&mut d,WindowRole::Browser,bounds(),color()).unwrap();
 let b=r.create(&mut d,WindowRole::Application,bounds(),color()).unwrap();
 let va=r.view(a).unwrap();let vb=r.view(b).unwrap();r.focus(&mut d,a).unwrap();
 let entries=r.ordered_live(&d).map(|(a,v,_,role,closing)|(a,v,role,closing)).collect::<Vec<_>>();
 assert_eq!(entries,vec![(b,vb,WindowRole::Application,false),(a,va,WindowRole::Browser,false)]);
 let token=r.begin_close(a).unwrap();assert!(r.ordered_live(&d).last().unwrap().4);
 r.finish_close(&mut d,token,true).unwrap();let fresh=r.reopen(&mut d,a).unwrap();
 assert_ne!(fresh,va);assert_eq!(r.ordered_live(&d).map(|(id,v,..)|(id,v)).collect::<Vec<_>>(),vec![(b,vb),(a,fresh)]);
}

#[test]
fn output_reflow_negotiates_each_live_view_even_after_an_unfinished_previous_mode() {
 let mut d=Desktop::new(1024,768).unwrap();let mut r=Registry::new(3);
 let a=r.create(&mut d,WindowRole::Browser,Rect{x:32,y:72,width:960,height:640},color()).unwrap();
 let b=r.create(&mut d,WindowRole::Application,Rect{x:100,y:100,width:720,height:520},color()).unwrap();
 let c=r.create(&mut d,WindowRole::Application,bounds(),color()).unwrap();
 let stopped_later=r.begin_close(c).unwrap();
 let wa=r.window(a).unwrap();let wb=r.window(b).unwrap();let wc=r.window(c).unwrap();
 let expected=vec![(wa,Rect{x:0,y:0,width:640,height:480}),(wb,Rect{x:0,y:0,width:640,height:480})];
 let first=r.reflow_output(&mut d,640,480).unwrap();assert_eq!(first,expected);
 assert_eq!(first.iter().map(|(_,b)|(b.width,b.height-36)).collect::<Vec<_>>(),vec![(640,444),(640,444)]);
 assert!(!first.iter().any(|(w,_)|*w==wc));assert!(d.bounds(wc).is_some());
 // Growth leaves window sizes unchanged. Reissue both current sizes because
 // their previous negotiations can still be queued/Busy on the engine owner.
 assert_eq!(r.reflow_output(&mut d,1280,720).unwrap(),expected);
 assert_eq!(r.reflow_output(&mut d,800,600).unwrap(),expected);
 r.finish_close(&mut d,stopped_later,false).unwrap();
 assert_eq!(r.reflow_output(&mut d,640,480).unwrap().len(),3);
}
