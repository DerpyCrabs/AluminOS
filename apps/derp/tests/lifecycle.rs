use aluminos_derp::*;

fn directory(path: &str) -> Target { Target::new(path, Kind::Directory, false).unwrap() }
#[test]
fn repeated_opens_are_distinct_and_ready_delivers_owned_target() {
    let mut apps = Applications::new(2);
    let a=apps.open(directory("Media" )).unwrap();
    let b=apps.open(directory("Media" )).unwrap();
    assert_ne!(a,b);
    assert_eq!(apps.ready(a).unwrap(),directory("Media"));
    assert_eq!(apps.ready(a),Err(Error::State));
    assert_eq!(apps.open(directory("Other")),Err(Error::Capacity));
}
#[test]
fn failed_flush_preserves_window_and_stale_reply_cannot_close_reopened_app() {
    let mut apps=Applications::new(1);
    let a=apps.open(directory("Notes")).unwrap();
    apps.ready(a).unwrap();
    let token=apps.begin_close(a).unwrap();
    assert!(!apps.finish_close(token,false).unwrap());
    assert_eq!(apps.target(a).unwrap(),&directory("Notes"));
    assert_eq!(apps.finish_close(token,true),Err(Error::State));
    let token=apps.begin_close(a).unwrap();
    assert!(apps.finish_close(token,true).unwrap());
    assert_eq!(apps.ready(a),Err(Error::State));
    apps.reopen(a).unwrap();
    assert_eq!(apps.finish_close(token,true),Err(Error::State));
    assert_eq!(apps.ready(a).unwrap(),directory("Notes"));
}
#[test]
fn closed_history_is_bounded_without_reusing_identities() {
    let mut apps=Applications::new(1);
    let first=apps.open(directory("First")).unwrap();
    let token=apps.begin_close(first).unwrap();
    apps.finish_close(token,true).unwrap();
    let mut previous=None;
    for _ in 0..50 {
        let id=apps.open(directory("Repeated")).unwrap();
        if let Some(old)=previous { assert_ne!(old,id); }
        let token=apps.begin_close(id).unwrap();
        apps.finish_close(token,true).unwrap();
        previous=Some(id);
    }
    assert_eq!(apps.reopen(first),Err(Error::Unknown));
    apps.reopen(previous.unwrap()).unwrap();
}
#[test]
fn clipboard_is_owned_scoped_and_cut_clears_only_after_success() {
    let mut clipboard=FileClipboard::default();
    let mut paths=vec![String::from("Media/photo.png")];
    let first=clipboard.set("server-a",&paths,Transfer::Cut).unwrap();
    paths.clear();
    assert_eq!(clipboard.read("server-a").unwrap().paths,vec![String::from("Media/photo.png")]);
    assert_eq!(clipboard.read("server-b"),Err(Error::Namespace));
    clipboard.complete(first,false);
    assert!(clipboard.read("server-a").is_ok());
    let second=clipboard.set("server-a",&[String::from("Other")],Transfer::Copy).unwrap();
    clipboard.complete(first,true);
    assert_eq!(clipboard.read("server-a").unwrap().generation,second);
    clipboard.complete(second,true);
    assert!(clipboard.read("server-a").is_ok());
    let third=clipboard.set("server-a",&[String::from("Other")],Transfer::Cut).unwrap();
    clipboard.complete(third,true);
    assert_eq!(clipboard.read("server-a"),Err(Error::Empty));
}
#[test]
fn invalid_targets_and_clipboards_do_not_publish_state() {
    for path in ["/etc/passwd","../x","a/../b","a\0b","a//b"] {
        assert_eq!(Target::new(path,Kind::Text,false),Err(Error::Path));
    }
    let mut clipboard=FileClipboard::default();
    clipboard.set("server",&[String::from("good")],Transfer::Copy).unwrap();
    assert_eq!(clipboard.set("server",&[String::from("../bad")],Transfer::Cut),Err(Error::Path));
    assert_eq!(clipboard.read("server").unwrap().paths[0],"good");
}
#[test]
fn close_veto_during_loading_keeps_ready_handshake_pending() {
    let mut apps=Applications::new(1);
    let id=apps.open(directory("Still loading")).unwrap();
    let token=apps.begin_close(id).unwrap();
    assert!(!apps.finish_close(token,false).unwrap());
    assert_eq!(apps.ready(id).unwrap(),directory("Still loading"));
}
#[test]
fn typed_service_routes_native_values_without_transport() {
    let mut service=Service::new(1,"fixture-library").unwrap();
    assert_eq!(service.dispatch(Request::HasFiles).unwrap(),Reply::Boolean(false));
    let Reply::Opened(id)=service.dispatch(Request::Open(directory(""))).unwrap() else {panic!()};
    assert_eq!(service.dispatch(Request::Ready(id)).unwrap(),Reply::Target(directory("")));
    let Reply::Closing(token)=service.dispatch(Request::BeginClose(id)).unwrap() else {panic!()};
    assert_eq!(service.dispatch(Request::FinishClose(token,false)).unwrap(),Reply::Closed(false));
    service.dispatch(Request::Copy{paths:vec![String::from("arm-notes.txt")],transfer:Transfer::Copy}).unwrap();
    assert_eq!(service.dispatch(Request::HasFiles).unwrap(),Reply::Boolean(true));
    let Reply::Files(files)=service.dispatch(Request::Clipboard).unwrap() else {panic!()};
    assert_eq!(files.namespace,"fixture-library");
}
#[test]
fn registry_is_window_authority_and_retired_views_are_rejected() {
    use aluminos_desktop::Desktop;
    use aluminos_scene::Rect;
    let mut desktop=Desktop::new(1024,768).unwrap();
    let mut windows=Windows::new(2,"host-library").unwrap();
    let bounds=Rect{x:30,y:40,width:500,height:400};
    let mut registry=aluminos_desktop::shell::Registry::new(10);
    let browser=registry.create(&mut desktop,aluminos_desktop::shell::WindowRole::Browser,bounds,aluminos_scene::Color::rgba(0,0,0,255)).unwrap();
    let browser_view=registry.view(browser).unwrap();
    let a=windows.open(&mut desktop,&mut registry,directory("Media"),bounds).unwrap();
    let b=windows.open(&mut desktop,&mut registry,directory("Media"),bounds).unwrap();
    assert_ne!(a,b);
    assert_ne!(a,browser);assert_ne!(b,browser);
    assert_ne!(windows.view(&registry,a).unwrap(),browser_view);
    assert_ne!(windows.view(&registry,b).unwrap(),browser_view);
    assert_eq!(windows.view(&registry,browser),None);
    assert_eq!(windows.app_for_view(&registry,browser_view),Err(Error::Unknown));
    let view=windows.view(&registry,a).unwrap();
    assert_eq!(windows.ready(&registry,view).unwrap(),directory("Media"));
    windows.focus(&mut desktop,&mut registry,b).unwrap();
    let close=windows.begin_close(&mut registry,view).unwrap();
    assert!(!windows.finish_close(&mut desktop,&mut registry,close,false).unwrap());
    assert_eq!(windows.view(&registry,a),Some(view));
    let close=windows.begin_close(&mut registry,view).unwrap();
    assert!(windows.finish_close(&mut desktop,&mut registry,close,true).unwrap());
    assert_eq!(windows.app_for_view(&registry,view),Err(Error::Unknown));
    let next=windows.reopen(&mut desktop,&mut registry,a).unwrap();
    assert_ne!(next,view);
    assert_eq!(windows.app_for_view(&registry,next).unwrap(),a);
    assert_eq!(windows.ready(&registry,next).unwrap(),directory("Media"));
    assert_eq!(registry.view(browser),Some(browser_view));
}
#[test]
fn direct_target_and_namespace_admission_preserve_syntax_without_byte_caps() {
    let mut apps=Applications::new(1);
    let forged=Target{path:String::from("../escape"),kind:Kind::Text,reader:false};
    assert_eq!(apps.open(forged),Err(Error::Path));
    assert!(Service::new(1,&"x".repeat(8193)).is_ok());
    assert!(Target::new(&"x".repeat(8193),Kind::Text,false).is_ok());
}

#[test]
fn memory_backed_applications_and_history_exceed_fixture_limits() {
    let mut apps=Applications::memory_backed();
    let first=apps.open(directory("First")).unwrap();
    for _ in 0..128 {apps.open(directory("More")).unwrap();}
    let close=apps.begin_close(first).unwrap();apps.finish_close(close,true).unwrap();
    for _ in 0..50 {
        let id=apps.open(directory("History")).unwrap();
        let close=apps.begin_close(id).unwrap();apps.finish_close(close,true).unwrap();
    }
    apps.reopen(first).unwrap();
    assert_eq!(apps.ready(first).unwrap().path,"First");
}

#[test]
fn memory_backed_windows_and_large_clipboard_keep_owned_targets() {
    use aluminos_desktop::{Desktop,shell::Registry};
    let namespace="library".repeat(1300);
    let mut windows=Windows::memory_backed(&namespace).unwrap();
    let mut desktop=Desktop::new(640,480).unwrap();let mut registry=Registry::new(1);
    let bounds=aluminos_scene::Rect{x:0,y:40,width:320,height:300};
    for _ in 0..40 {
        let id=windows.open(&mut desktop,&mut registry,directory("Media"),bounds).unwrap();
        let view=windows.view(&registry,id).unwrap();
        assert_eq!(windows.target(&registry,view).unwrap().path,"Media");
        assert_eq!(windows.ready(&registry,view).unwrap().path,"Media");
    }
    let long="folder/".repeat(1300)+"file.txt";
    let mut paths=(0..1500).map(|i|format!("Media/file-{i}")).collect::<Vec<_>>();
    paths[0]=long.clone();let mut clipboard=FileClipboard::default();
    clipboard.set(&namespace,&paths,Transfer::Copy).unwrap();paths.clear();
    let files=clipboard.read(&namespace).unwrap();assert_eq!(files.paths.len(),1500);assert_eq!(files.paths[0],long);
}
#[test]
fn native_launch_associations_match_the_actual_derp_manifest() {
    let mut kind=None;
    for line in include_str!("fixtures/applications.json").lines() {
        let line=line.trim().trim_end_matches(',');
        if line.starts_with("\"id\":") {
            kind=Some(match line.split('"').nth(3).unwrap(){"image"=>Kind::Image,"video"=>Kind::Video,"audio"=>Kind::Audio,"text"=>Kind::Text,"reader"=>Kind::Reader,_=>panic!()});
        }
        if let Some(pattern)=line.strip_prefix("\"*.").and_then(|s|s.strip_suffix('"')) {
            assert_eq!(associations::classify(&format!("Media/file.{pattern}"),false),Ok(kind.unwrap()));
            assert_eq!(associations::classify(&format!("Media/FILE.{}",pattern.to_uppercase()),false),Ok(kind.unwrap()));
        }
    }
    assert_eq!(associations::classify("",false),Ok(Kind::Directory));
    assert_eq!(associations::classify("Unknown",false),Err(Error::Path));
    assert_eq!(associations::classify("Folder",true),Ok(Kind::Directory));
}
#[test]
fn resolved_host_metadata_is_validated_and_preserved() {
    for (name,kind) in [("image",Kind::Image),("video",Kind::Video),("audio",Kind::Audio),("text",Kind::Text),("book",Kind::Reader),("pdf",Kind::Pdf),("document",Kind::Document),("other",Kind::Other)] {
        assert_eq!(Target::resolved("unusual.name",false,name,false).unwrap().kind,kind);
    }
    assert_eq!(Target::resolved("folder.with.dot",true,"folder",true).unwrap().kind,Kind::Directory);
    for (directory,media) in [(false,"folder"),(true,"pdf"),(false,"unknown")] {
        assert_eq!(Target::resolved("x",directory,media,false),Err(Error::Path));
    }
    assert_eq!(Target::resolved("../escape",true,"folder",false),Err(Error::Path));
    assert_eq!(Target::resolved("",false,"text",false),Err(Error::Path));
}
#[test]
fn reopened_window_is_recent_in_closed_history() {
    let mut apps=Applications::new(1);
    let first=apps.open(directory("first")).unwrap();
    let close=apps.begin_close(first).unwrap();apps.finish_close(close,true).unwrap();
    let mut second=None;
    for i in 0..19 {
        let app=apps.open(directory(&format!("later-{i}"))).unwrap();
        if second.is_none(){second=Some(app);}
        let close=apps.begin_close(app).unwrap();apps.finish_close(close,true).unwrap();
    }
    apps.reopen(first).unwrap();
    let close=apps.begin_close(first).unwrap();apps.finish_close(close,true).unwrap();
    let last=apps.open(directory("last")).unwrap();
    let close=apps.begin_close(last).unwrap();apps.finish_close(close,true).unwrap();
    assert_eq!(apps.reopen(second.unwrap()),Err(Error::Unknown));
    apps.reopen(first).unwrap();
}
#[test]
fn rejected_factory_without_a_producer_leaves_no_ghost_and_preserves_browser() {
    use aluminos_desktop::{Desktop,shell::{Registry,WindowRole}};
    use aluminos_scene::{Rect,Color};
    let mut desktop=Desktop::new(1024,768).unwrap();let mut registry=Registry::new(3);
    let bounds=Rect{x:40,y:50,width:600,height:400};
    let browser=registry.create(&mut desktop,WindowRole::Browser,bounds,Color::rgba(0,0,0,255)).unwrap();
    let browser_view=registry.view(browser).unwrap();
    let mut before=aluminos_scene::Frame::new(1024,768,4096).unwrap();desktop.render(&mut before);
    let mut apps=Windows::new(1,"host-library").unwrap();
    let rejected=apps.open(&mut desktop,&mut registry,directory(""),bounds).unwrap();
    let old_view=apps.view(&registry,rejected).unwrap();
    assert_eq!(apps.abort_unpublished(&mut desktop,&mut registry,rejected,ProducerState::Draining),Err(Error::State));
    assert!(registry.view(rejected).is_some());
    apps.abort_unpublished(&mut desktop,&mut registry,rejected,ProducerState::NeverStarted).unwrap();
    assert_eq!(registry.view(rejected),None);assert_eq!(apps.app_for_view(&registry,old_view),Err(Error::Unknown));
    assert_eq!(registry.live().count(),1);assert_eq!(registry.view(browser),Some(browser_view));
    let mut after=aluminos_scene::Frame::new(1024,768,4096).unwrap();desktop.render(&mut after);
    assert_eq!(after.bytes(),before.bytes(),"factory rollback must restore the actual desktop raster");
    let retry=apps.open(&mut desktop,&mut registry,directory(""),bounds).unwrap();
    assert_ne!(retry,rejected);assert_ne!(apps.view(&registry,retry).unwrap(),old_view);
    apps.ready(&registry,apps.view(&registry,retry).unwrap()).unwrap();
    assert_eq!(apps.abort_unpublished(&mut desktop,&mut registry,retry,ProducerState::NeverStarted),Err(Error::State));
}

#[test]
fn failed_reopen_retains_closed_target_and_never_reuses_attempted_view() {
    use aluminos_desktop::{Desktop,shell::{Registry,WindowRole}};
    use aluminos_scene::{Rect,Color};
    let mut desktop=Desktop::new(1024,768).unwrap();let mut registry=Registry::new(1);
    let bounds=Rect{x:30,y:40,width:500,height:400};
    let browser=registry.create(&mut desktop,WindowRole::Browser,bounds,Color::rgba(0,0,0,255)).unwrap();
    let mut windows=Windows::new(2,"host-library").unwrap();
    assert_eq!(windows.last_closed(),None);
    let app=windows.open(&mut desktop,&mut registry,directory("Media"),bounds).unwrap();let first=windows.view(&registry,app).unwrap();
    windows.ready(&registry,first).unwrap();let close=windows.begin_close(&mut registry,first).unwrap();windows.finish_close(&mut desktop,&mut registry,close,true).unwrap();
    assert_eq!(windows.last_closed(),Some(app));
    let failed=windows.reopen(&mut desktop,&mut registry,app).unwrap();assert_ne!(first,failed);assert_eq!(windows.last_closed(),None);
    assert_eq!(windows.abort_unpublished_reopen(&mut desktop,&mut registry,app,ProducerState::Draining),Err(Error::State));
    windows.abort_unpublished_reopen(&mut desktop,&mut registry,app,ProducerState::NeverStarted).unwrap();
    assert_eq!(windows.last_closed(),Some(app));assert_eq!(registry.view(app),None);assert!(registry.view(browser).is_some());
    let retry=windows.reopen(&mut desktop,&mut registry,app).unwrap();assert_ne!(retry,failed);assert_ne!(retry,first);
    assert_eq!(windows.ready(&registry,retry).unwrap(),directory("Media"));
    assert_eq!(windows.abort_unpublished_reopen(&mut desktop,&mut registry,app,ProducerState::NeverStarted),Err(Error::State));
}
