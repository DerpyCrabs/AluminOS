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
fn transient_output_contraction_restores_window_geometry_on_growth() {
 let mut d=Desktop::new(2366,1273).unwrap();let mut r=Registry::new(3);
 let wanted=Rect{x:48,y:88,width:720,height:520};
 let app=r.create(&mut d,WindowRole::Application,wanted,color()).unwrap();let w=r.window(app).unwrap();
 r.reflow_output(&mut d,323,258).unwrap();assert_eq!(d.bounds(w),Some(Rect{x:0,y:0,width:323,height:218}));
 r.reflow_output(&mut d,2366,1273).unwrap();assert_eq!(d.bounds(w),Some(wanted));
}

#[test]
fn user_geometry_replaces_pre_contraction_preference_and_close_preserves_it() {
 let mut d=Desktop::new(1024,768).unwrap();let mut r=Registry::new(3);
 let original=Rect{x:48,y:88,width:720,height:520};
 let app=r.create(&mut d,WindowRole::Application,original,color()).unwrap();
 r.reflow_output(&mut d,323,258).unwrap();
 // Explicitly accepting the current size is still a user preference.
 let chosen=d.bounds(r.window(app).unwrap()).unwrap();r.set_bounds(&mut d,app,chosen).unwrap();
 r.reflow_output(&mut d,1024,768).unwrap();assert_eq!(d.bounds(r.window(app).unwrap()),Some(chosen));
 r.set_bounds(&mut d,app,original).unwrap();r.reflow_output(&mut d,323,258).unwrap();
 let token=r.begin_close(app).unwrap();r.finish_close(&mut d,token,true).unwrap();
 r.reflow_output(&mut d,1024,768).unwrap();r.reopen(&mut d,app).unwrap();
 assert_eq!(d.bounds(r.window(app).unwrap()),Some(original));
 let moved=Rect{x:72,y:96,width:600,height:460};
 d.set_bounds(r.window(app).unwrap(),moved).unwrap(); // system-owned legacy drag
 r.reflow_output(&mut d,640,480).unwrap();r.reflow_output(&mut d,1024,768).unwrap();
 assert_eq!(d.bounds(r.window(app).unwrap()),Some(moved));
 assert!(r.set_bounds(&mut d,app,Rect{x:-1,..original}).is_err());
 r.reflow_output(&mut d,640,480).unwrap();r.reflow_output(&mut d,1024,768).unwrap();
 assert_eq!(d.bounds(r.window(app).unwrap()),Some(moved));
}

#[test]
fn output_reflow_negotiates_each_live_view_even_after_an_unfinished_previous_mode() {
 let mut d=Desktop::new(1024,768).unwrap();let mut r=Registry::new(3);
 let a=r.create(&mut d,WindowRole::Browser,Rect{x:32,y:72,width:960,height:640},color()).unwrap();
 let b=r.create(&mut d,WindowRole::Application,Rect{x:100,y:100,width:720,height:520},color()).unwrap();
 let c=r.create(&mut d,WindowRole::Application,bounds(),color()).unwrap();
 let stopped_later=r.begin_close(c).unwrap();
 let wa=r.window(a).unwrap();let wb=r.window(b).unwrap();let wc=r.window(c).unwrap();
 let expected=vec![(wa,Rect{x:0,y:0,width:640,height:440}),(wb,Rect{x:0,y:0,width:640,height:440})];
 let first=r.reflow_output(&mut d,640,480).unwrap();assert_eq!(first,expected);
 assert_eq!(first.iter().map(|(_,b)|(b.width,b.height-36)).collect::<Vec<_>>(),vec![(640,404),(640,404)]);
 assert!(!first.iter().any(|(w,_)|*w==wc));assert!(d.bounds(wc).is_some());
 // Growth restores preferred geometry, and still negotiates every live view
 // because a previous viewport delivery can remain queued/Busy.
 assert_eq!(r.reflow_output(&mut d,1280,720).unwrap(),vec![(wa,Rect{x:32,y:40,width:960,height:640}),(wb,Rect{x:100,y:100,width:720,height:520})]);
 assert_eq!(r.reflow_output(&mut d,800,600).unwrap(),vec![(wa,Rect{x:0,y:0,width:800,height:560}),(wb,Rect{x:80,y:40,width:720,height:520})]);
 r.finish_close(&mut d,stopped_later,false).unwrap();
 assert_eq!(r.reflow_output(&mut d,640,480).unwrap().len(),3);
}

#[test]
fn shell_reflow_keeps_window_above_bottom_panel_and_reopen_refits_closed_geometry() {
 let mut d=Desktop::new(1024,768).unwrap();let mut r=Registry::new(3);
 let a=r.create(&mut d,WindowRole::Browser,Rect{x:32,y:72,width:960,height:640},color()).unwrap();
 let b=r.create(&mut d,WindowRole::Application,Rect{x:48,y:88,width:720,height:520},color()).unwrap();
 let old=r.view(b).unwrap();let token=r.begin_close(b).unwrap();r.finish_close(&mut d,token,true).unwrap();
 let wa=r.window(a).unwrap();
 assert_eq!(r.reflow_output(&mut d,640,480).unwrap(),vec![(wa,Rect{x:0,y:0,width:640,height:440})]);
 let fresh=r.reopen(&mut d,b).unwrap();assert_ne!(fresh,old);
 let b=d.bounds(r.window(b).unwrap()).unwrap();
 assert_eq!(b,Rect{x:0,y:0,width:640,height:440});
 assert_eq!(b.y+36,36);assert_eq!(b.height-36,404);
}

#[test]
fn native_usable_area_fits_cascades_without_frontend_bounds_repair() {
 use aluminos_desktop::shell::fit_window;
 let d=Desktop::new(640,480).unwrap();
 let full=fit_window(&d,Rect{x:-10,y:0,width:800,height:600}).unwrap();
 assert_eq!(full,Rect{x:0,y:0,width:640,height:440});
 let requested=Rect{x:full.x+16,y:full.y+16,width:full.width-32,height:full.height-32};
 assert_eq!(fit_window(&d,requested),Ok(requested));assert_eq!(requested.y,16);
 assert!(fit_window(&d,Rect{height:36,..requested}).is_err());
 assert_eq!(fit_window(&d,Rect{y:72,..requested}).unwrap().y,32);
}

#[test]
fn unsupported_shell_output_rejects_without_partial_desktop_mutation() {
 let mut d=Desktop::new(640,480).unwrap();let mut r=Registry::new(3);
 let a=r.create(&mut d,WindowRole::Browser,Rect{x:0,y:40,width:640,height:440},color()).unwrap();
 let b=r.create(&mut d,WindowRole::Application,Rect{x:16,y:56,width:400,height:300},color()).unwrap();
 let closing=r.begin_close(a).unwrap();
 let before=r.ordered_live(&d).map(|entry|(entry,d.bounds(entry.2))).collect::<Vec<_>>();
 let focus=d.focused();let mut frame=Frame::new(640,480,2560).unwrap();d.render_pending(&mut frame).unwrap();
 let pixels=frame.bytes().to_vec();
 for (width,height) in [(640,64),(640,76),(0,480),(640,u32::MAX)] {
  assert!(r.reflow_output(&mut d,width,height).is_err());
  assert_eq!(r.ordered_live(&d).map(|entry|(entry,d.bounds(entry.2))).collect::<Vec<_>>(),before);
  assert_eq!(d.focused(),focus);assert_eq!(r.view(b).unwrap().0,4);
  assert!(d.render_pending(&mut frame).unwrap().is_empty());assert_eq!(frame.bytes(),pixels);
 }
 assert!(!r.finish_close(&mut d,closing,false).unwrap());
 // The contract applies even when no placement would execute validation.
 let mut empty=Registry::new(3);let mut empty_desktop=Desktop::new(640,480).unwrap();
 assert!(empty.reflow_output(&mut empty_desktop,640,64).is_err());
}

#[test]
fn closing_an_inactive_group_tab_keeps_the_selected_client_live_and_focused() {
    let mut desktop = Desktop::new(512, 384).unwrap();
    let mut registry = Registry::new(10);
    let [first, second] = [(); 2].map(|_| {
        registry.create(&mut desktop, WindowRole::Browser, bounds(), color()).unwrap()
    });
    let background = registry.window(first).unwrap();
    let selected = registry.window(second).unwrap();
    desktop.merge_groups(selected, background).unwrap();
    let close = registry.begin_close(first).unwrap();
    assert_eq!(registry.window(first), Some(background));
    assert_eq!(desktop.focused(), Some(selected));
    assert!(registry.finish_close(&mut desktop, close, true).unwrap());
    assert_eq!(desktop.focused(), Some(selected));
    assert_eq!(desktop.window_group(selected).unwrap().tabs(), &[selected]);
    assert!(registry.view(first).is_none());
}
