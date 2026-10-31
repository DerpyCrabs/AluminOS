use aluminos_derp::{feed::*,Error,ViewId};

fn start(b:&mut Broker)->Producer {
    let delivery=b.take_delivery().expect("producer start");
    let Message::Start(lease)=delivery.message() else{panic!("wrong control")};
    let producer=b.producer().unwrap();assert_eq!(*lease,producer.lease);assert!(b.is_current(&delivery));producer
}
fn stop(b:&mut Broker)->StopToken {
    let delivery=b.take_delivery().expect("producer stop");
    let Message::Stop(token)=delivery.message() else{panic!("wrong control")};
    assert!(b.is_current(&delivery));*token
}
fn event(path:&str)->Event {Event::new("files-changed",Some(path),None,None).unwrap()}
fn data(b:&mut Broker)->Vec<(ViewId,SubscriptionId,Event)> {
    let mut result=Vec::new();while let Some(delivery)=b.take_delivery(){
        assert!(b.is_current(&delivery));
        let Message::Data{subscription,event}=delivery.message() else{panic!("unexpected control")};
        result.push((delivery.view(),*subscription,(**event).clone()));
    }result
}
#[test]
fn production_feed_grows_channels_and_mailboxes_without_losing_events() {
    let mut broker=Broker::memory_backed();
    broker.subscribe(ViewId(3),None).unwrap();let producer=start(&mut broker);
    for n in 1..128 {broker.subscribe(ViewId(n+3),None).unwrap();}
    let path="p".repeat(8193);let kind="k".repeat(129);
    for _ in 0..64 {
        assert!(broker.publish(producer.view,producer.channel,producer.lease,
            Event::new(&kind,Some(&path),None,None).unwrap()).unwrap());
    }
    let mut counts=vec![0;128];
    while let Some(delivery)=broker.take_delivery() {
        assert!(broker.is_current(&delivery));
        let Message::Data{event,..}=delivery.message() else{panic!("unexpected control")};
        assert_eq!(event.kind(),kind);assert_eq!(event.path(),Some(path.as_str()));
        counts[(delivery.view().0-3) as usize]+=1;
    }
    assert_eq!(counts,vec![64;128]);assert_eq!(broker.producer(),Some(producer));
}

#[test]
fn production_request_tracking_grows_without_quarantining_valid_owners() {
    use aluminos_derp::feed::requests::{Requests,Observation};
    let mut requests=Requests::default();let mut producers=Vec::new();let mut next=1;
    for n in 0..64 {
        let p=Producer{view:ViewId(n+3),channel:ChannelId(n+1),lease:LeaseId(n+100)};
        requests.register(p.view,p.channel).unwrap();requests.expect(p).unwrap();
        for _ in 0..4 {assert_eq!(requests.started(p.view,next),Observation::Tracked);next+=1;}
        producers.push(p);
    }
    assert!(!requests.any_poisoned());
    for p in producers {
        let ids=requests.snapshot(p).unwrap();assert_eq!(ids.len(),4);
        for id in ids {assert!(requests.owns(p,id));assert!(requests.finished(p.view,id));}
        assert!(requests.finish_drain(p,true,true));
    }
}
#[test]
fn one_producer_owned_fields_and_connected_delivery_to_new_subscriber(){
    let mut b=Broker::new(16).unwrap();let a=b.subscribe(ViewId(3),None).unwrap();let p=start(&mut b);
    assert!(b.publish(p.view,p.channel,p.lease,Event::new("connected",None,None,None).unwrap()).unwrap());
    data(&mut b);
    let c=b.subscribe(ViewId(4),None).unwrap();assert_eq!(b.producer(),Some(p));
    let ready=data(&mut b);assert_eq!(ready.len(),1);assert_eq!(ready[0].0,ViewId(4));assert_eq!(ready[0].2.kind(),"connected");
    let path=String::from("Source/文.txt");let message=Event::new("file-renamed",None,Some(&path),Some("Target/文.txt")).unwrap();drop(path);
    assert!(b.publish(p.view,p.channel,p.lease,message).unwrap());let received=data(&mut b);
    assert_eq!(received.len(),2);assert_eq!(received[0].1,a.id);assert_eq!(received[1].1,c.id);
    for (_,_,e) in received {assert_eq!(e.old_path(),Some("Source/文.txt"));assert_eq!(e.new_path(),Some("Target/文.txt"));assert_eq!(e.path(),None);}
}
#[test]
fn live_leader_unsubscribe_keeps_producer_until_all_refs_stop_and_native_fence_completes(){
    let mut b=Broker::new(16).unwrap();let a=b.subscribe(ViewId(3),None).unwrap();let p=start(&mut b);let c=b.subscribe(ViewId(4),None).unwrap();
    assert!(b.unsubscribe(ViewId(3),a).unwrap());assert_eq!(b.producer(),Some(p));assert_eq!(b.active_subscribers(),1);
    assert!(b.publish(p.view,p.channel,p.lease,event("A")).unwrap());assert_eq!(data(&mut b)[0].0,ViewId(4));
    assert!(b.unsubscribe(ViewId(4),c).unwrap());assert!(b.current_stop(p.view,p.channel,p.lease).is_none());
    let token=stop(&mut b);assert_eq!(b.current_stop(p.view,p.channel,p.lease),Some(token));
    let d=b.subscribe(ViewId(5),None).unwrap();assert!(b.take_delivery().is_none());
    assert!(!b.publish(p.view,p.channel,p.lease,event("late")).unwrap());
    assert_eq!(b.finish_stop(token,false),Err(Error::State));assert_eq!(b.producer(),Some(p));
    b.finish_stop(token,true).unwrap();let next=start(&mut b);assert_eq!(next.view,ViewId(5));assert_eq!(next.channel,d.channel);assert!(next.lease.0>p.lease.0);
    assert_eq!(b.finish_stop(token,true),Err(Error::State));assert!(!b.publish(p.view,p.channel,p.lease,event("late")).unwrap());
}
#[test]
fn unsubscribe_and_resubscribe_revoke_already_queued_recipient_generation(){
    let mut b=Broker::new(16).unwrap();let a=b.subscribe(ViewId(3),None).unwrap();let p=start(&mut b);b.subscribe(ViewId(4),None).unwrap();
    b.publish(p.view,p.channel,p.lease,event("old")).unwrap();let old=b.take_delivery().unwrap();assert_eq!(old.view(),ViewId(3));
    b.unsubscribe(ViewId(3),a).unwrap();let new=b.subscribe(ViewId(3),Some(a.channel)).unwrap();assert_ne!(new.id,a.id);
    assert!(!b.is_current(&old));assert!(!b.unsubscribe(ViewId(3),a).unwrap());assert_eq!(b.active_subscribers(),2);
    b.publish(p.view,p.channel,p.lease,event("new")).unwrap();let received=data(&mut b);
    assert!(received.iter().filter(|(v,_,_)|*v==ViewId(3)).all(|(_,id,e)|*id==new.id&&e.path()==Some("new")));
}
#[test]
fn full_recipient_rejects_atomically_without_partial_data_or_fake_connected_state(){
    let mut b=Broker::new(16).unwrap();b.subscribe(ViewId(3),None).unwrap();let p=start(&mut b);b.subscribe(ViewId(4),None).unwrap();
    for n in 0..MAILBOX_CAPACITY {b.publish(p.view,p.channel,p.lease,event(&n.to_string())).unwrap();}
    let first=b.take_delivery().unwrap();assert_eq!(first.view(),ViewId(3));
    assert_eq!(b.publish(p.view,p.channel,p.lease,Event::new("connected",None,None,None).unwrap()),Err(Error::Capacity));
    b.subscribe(ViewId(5),None).unwrap();let received=data(&mut b);
    assert_eq!(received.len(),MAILBOX_CAPACITY*2-1);assert!(received.iter().all(|(_,_,e)|e.kind()=="files-changed"));
    assert!(!received.iter().any(|(view,_,_)|*view==ViewId(5)));
}
#[test]
fn offline_online_and_reconnect_do_not_reuse_lease_or_fake_connection(){
    let mut b=Broker::new(16).unwrap();let a=b.subscribe(ViewId(3),None).unwrap();let p=start(&mut b);let c=b.subscribe(ViewId(4),None).unwrap();
    b.publish(p.view,p.channel,p.lease,Event::new("connected",None,None,None).unwrap()).unwrap();data(&mut b);
    assert!(b.disconnected(p.view,p.channel,p.lease));b.subscribe(ViewId(5),None).unwrap();assert!(b.take_delivery().is_none());
    b.set_online(ViewId(3),a.channel,false).unwrap();let token=stop(&mut b);b.set_online(ViewId(4),c.channel,true).unwrap();assert!(b.take_delivery().is_none());
    b.finish_stop(token,true).unwrap();let fresh=start(&mut b);assert_ne!(fresh.lease,p.lease);
    assert!(!b.disconnected(p.view,p.channel,p.lease));assert!(!b.publish(p.view,p.channel,p.lease,event("old retry")).unwrap());
    b.publish(fresh.view,fresh.channel,fresh.lease,Event::new("connected",None,None,None).unwrap()).unwrap();data(&mut b);
    b.subscribe(ViewId(6),None).unwrap();assert_eq!(data(&mut b)[0].2.kind(),"connected");
}
#[test]
fn actual_window_stop_revokes_publication_but_handoff_needs_real_stopped_proof(){
    let mut b=Broker::new(16).unwrap();b.subscribe(ViewId(3),None).unwrap();let p=start(&mut b);b.subscribe(ViewId(4),None).unwrap();
    // A veto has no broker operation: it must retain this lease and stream.
    assert_eq!(b.producer(),Some(p));assert!(b.publish(p.view,p.channel,p.lease,event("veto stays live")).unwrap());data(&mut b);
    b.begin_view_stop(ViewId(3));assert!(!b.publish(p.view,p.channel,p.lease,event("after destruction starts")).unwrap());
    assert_eq!(b.retire_view(ViewId(3),false),Err(Error::State));assert!(b.take_delivery().is_none());
    b.retire_view(ViewId(3),true).unwrap();let next=start(&mut b);assert_eq!(next.view,ViewId(4));assert_ne!(next.lease,p.lease);
    assert!(!b.publish(p.view,p.channel,p.lease,event("late callback")).unwrap());
}
#[test]
fn closing_before_queued_start_and_late_stop_ack_cannot_acquire_authority(){
    let mut b=Broker::new(16).unwrap();let a=b.subscribe(ViewId(3),None).unwrap();let p=start(&mut b);b.subscribe(ViewId(4),None).unwrap();
    b.unsubscribe(ViewId(3),a).unwrap(); // Still serves window4.
    let c=b.subscribe(ViewId(4),b.channel(ViewId(4)));assert_eq!(c,Err(Error::State));
    b.begin_view_stop(ViewId(3));b.retire_view(ViewId(3),true).unwrap();let pending=b.take_delivery().unwrap();
    assert!(matches!(pending.message(),Message::Start(_)));b.begin_view_stop(ViewId(4));assert!(!b.is_current(&pending));
    assert!(!b.publish(p.view,p.channel,p.lease,event("old")).unwrap());b.retire_view(ViewId(4),true).unwrap();assert!(b.producer().is_none());
}
#[test]
fn observer_quarantine_cannot_be_cleared_by_empty_set_or_js_stop_ack(){
    let mut b=Broker::new(16).unwrap();let a=b.subscribe(ViewId(3),None).unwrap();let p=start(&mut b);b.subscribe(ViewId(4),None).unwrap();
    b.quarantine(ViewId(3));assert_eq!(b.publish(p.view,p.channel,p.lease,event("overflow")),Err(Error::Capacity));
    b.set_online(ViewId(3),a.channel,false).unwrap();let token=stop(&mut b);b.set_online(ViewId(3),a.channel,true).unwrap();
    assert_eq!(b.finish_stop(token,true),Err(Error::State));assert_eq!(b.producer(),Some(p));
    b.begin_view_stop(ViewId(3));b.retire_view(ViewId(3),true).unwrap();let next=start(&mut b);assert_eq!(next.view,ViewId(4));
}
#[test]
fn event_and_channel_bounds_and_wrong_view_callbacks_are_checked(){
    assert_eq!(Broker::new(0).err(),Some(Error::Capacity));assert!(Broker::new(17).is_ok());
    assert_eq!(Event::new("",None,None,None),Err(Error::Empty));assert!(Event::new(&"x".repeat(129),None,None,None).is_ok());
    assert!(Event::new("files-changed",Some(&"x".repeat(8193)),None,None).is_ok());assert_eq!(Event::new("files-changed",Some("A\0B"),None,None),Err(Error::Path));
    let mut b=Broker::new(2).unwrap();let a=b.subscribe(ViewId(3),None).unwrap();let p=start(&mut b);b.subscribe(ViewId(4),None).unwrap();
    assert_eq!(b.subscribe(ViewId(5),None),Err(Error::Capacity));assert!(!b.publish(ViewId(4),a.channel,p.lease,event("wrong view")).unwrap());
    assert!(!b.unsubscribe(ViewId(4),a).unwrap());assert_eq!(b.active_subscribers(),2);
}

#[test]
fn never_dispatched_start_has_explicit_no_producer_drain_path(){
    use aluminos_derp::feed::requests::Requests;
    let mut b=Broker::new(16).unwrap();let a=b.subscribe(ViewId(3),None).unwrap();let p=b.producer().unwrap();
    let mut requests=Requests::default();requests.register(ViewId(3),a.channel).unwrap();
    b.unsubscribe(ViewId(3),a).unwrap();let token=stop(&mut b);assert!(!token.start_dispatched());
    assert!(!requests.finish_drain(p,false,false));assert!(requests.finish_drain(p,false,true));assert!(!requests.finish_drain(p,false,true));assert_eq!(requests.expect(p),Err(Error::State));b.finish_stop(token,true).unwrap();
    assert!(b.producer().is_none());assert!(!b.publish(p.view,p.channel,p.lease,event("late")).unwrap());
}
#[test]
fn tracked_native_finish_and_fifo_are_both_required_and_other_view_cannot_be_cancelled(){
    use aluminos_derp::feed::requests::{Requests,Observation};
    let mut r=Requests::default();let a=Producer{view:ViewId(3),channel:ChannelId(1),lease:LeaseId(10)};let b=Producer{view:ViewId(4),channel:ChannelId(2),lease:LeaseId(11)};
    for p in [a,b]{r.register(p.view,p.channel).unwrap();r.expect(p).unwrap();}
    assert_eq!(r.started(a.view,20),Observation::Tracked);assert_eq!(r.started(b.view,21),Observation::Tracked);
    assert!(r.owns(a,20));assert!(!r.owns(a,21));assert!(!r.finished(a.view,21));assert!(r.owns(b,21));
    assert!(!r.finish_drain(a,true,true));r.finished(a.view,20);assert!(!r.finish_drain(a,true,false));assert!(r.finish_drain(a,true,true));
    assert_eq!(r.snapshot(b).unwrap(),[21]);assert!(!r.finish_drain(a,true,true));
}
#[test]
fn reconnect_and_stale_epoch_callbacks_never_gain_new_request_ownership(){
    use aluminos_derp::feed::requests::{Requests,Observation};
    let mut r=Requests::default();let a=Producer{view:ViewId(3),channel:ChannelId(1),lease:LeaseId(10)};
    r.register(a.view,a.channel).unwrap();r.expect(a).unwrap();assert_eq!(r.started(a.view,20),Observation::Tracked);r.finished(a.view,20);
    assert_eq!(r.started(a.view,21),Observation::Tracked); // Same producer reconnect.
    r.finished(a.view,21);assert!(r.finish_drain(a,true,true));
    let fresh=Producer{lease:LeaseId(11),..a};r.expect(fresh).unwrap();
    assert_eq!(r.started(a.view,20),Observation::Stale);assert_eq!(r.started(a.view,22),Observation::Tracked);
    assert!(!r.finished(a.view,20));assert!(!r.owns(a,22));assert!(r.owns(fresh,22));assert!(!r.finish_drain(a,true,true));
}
#[test]
fn observer_overflow_and_unowned_reconnect_poison_even_after_all_known_finishes(){
    use aluminos_derp::feed::requests::{Requests,Observation};
    const MAX_REQUESTS:usize=64;
    let mut r=Requests::with_limits(16,MAX_REQUESTS);let p=Producer{view:ViewId(3),channel:ChannelId(1),lease:LeaseId(10)};
    r.register(p.view,p.channel).unwrap();r.expect(p).unwrap();
    for id in 1..=MAX_REQUESTS as u64{assert_eq!(r.started(p.view,id),Observation::Tracked);}
    assert_eq!(r.started(p.view,MAX_REQUESTS as u64+1),Observation::Quarantined);
    for id in 1..=MAX_REQUESTS as u64{assert!(r.finished(p.view,id));}
    assert!(r.poisoned(p.view));assert!(!r.finish_drain(p,true,true));assert_eq!(r.snapshot(p),Err(Error::State));
    assert_eq!(r.retire_view(p.view,false),Err(Error::State));r.retire_view(p.view,true).unwrap();assert!(!r.any_poisoned());
    r.register(ViewId(4),ChannelId(2)).unwrap();assert_eq!(r.started(ViewId(4),1000),Observation::Quarantined);assert!(r.poisoned(ViewId(4)));
    assert_eq!(r.started(ViewId(99),1001),Observation::Ignored); // No native channel: legacy app.
}
#[test]
fn duplicate_ids_cannot_replace_another_views_tracked_set(){
    use aluminos_derp::feed::requests::{Requests,Observation};
    let mut r=Requests::default();let a=Producer{view:ViewId(3),channel:ChannelId(1),lease:LeaseId(10)};let b=Producer{view:ViewId(4),channel:ChannelId(2),lease:LeaseId(11)};
    for p in [a,b]{r.register(p.view,p.channel).unwrap();r.expect(p).unwrap();}
    r.started(a.view,20);assert_eq!(r.started(b.view,20),Observation::Quarantined);
    assert!(r.owns(a,20));assert!(!r.owns(b,20));assert!(r.poisoned(a.view)&&r.poisoned(b.view));
    assert!(!r.finished(b.view,20));assert!(r.finished(a.view,20));
}
#[test]
fn capacity_recovery_requires_native_drain_and_atomic_connected_resync_invalidation(){
    let mut b=Broker::new(16).unwrap();b.subscribe(ViewId(3),None).unwrap();let p=start(&mut b);b.subscribe(ViewId(4),None).unwrap();
    for _ in 0..MAILBOX_CAPACITY{b.publish(p.view,p.channel,p.lease,event("accepted")).unwrap();}
    assert_eq!(b.publish(p.view,p.channel,p.lease,event("rejected")),Err(Error::Capacity));
    assert!(!b.request_resync(ViewId(4),p.channel,p.lease));assert!(b.request_resync(p.view,p.channel,p.lease));
    let token=stop(&mut b);assert_eq!(b.finish_stop(token,false),Err(Error::State));
    b.finish_stop(token,true).unwrap();let fresh=start(&mut b);
    assert_eq!(b.publish(fresh.view,fresh.channel,fresh.lease,Event::new("connected",None,None,None).unwrap()),Err(Error::Capacity));
    let old=data(&mut b);assert_eq!(old.len(),MAILBOX_CAPACITY*2);assert!(old.iter().all(|(_,_,e)|e.path()==Some("accepted")));
    b.publish(fresh.view,fresh.channel,fresh.lease,Event::new("connected",None,None,None).unwrap()).unwrap();
    let recovered=data(&mut b);assert_eq!(recovered.len(),4);
    for view in [ViewId(3),ViewId(4)]{assert_eq!(recovered.iter().filter(|(v,_,_)|*v==view).map(|(_,_,e)|e.kind()).collect::<Vec<_>>(),["connected","resync-required"]);}
    assert!(!b.request_resync(p.view,p.channel,p.lease));
}
