//! Actual TCP + TLS tests over the existing deterministic in-memory wire.
use super::*;
use aluminos_http::client::Error as ClientError;
#[derive(Clone, Copy)]
enum Case { Get, Head, PostUnsent, PostSent, Twice, Partial, PartialHeader, WrongSecondRoot, Deadline, Cancel, PollBudget }
fn run(case: Case) -> Vec<Event> {
    let (network, mut wire, mut peer, mut iface, mut sockets, handle) = setup();
    let (root, config) = fixture_config();
    let (_, wrong_config) = fixture_config();
    let mut tls = rustls::ServerConnection::new(config.clone()).unwrap();
    let mut manager = Manager::new_bounded(network);
    let mut req = request();
    if matches!(case,Case::Head){req.method=b"HEAD".to_vec();}
    if matches!(case, Case::PostUnsent | Case::PostSent) { req.method=b"POST".to_vec(); }
    let mut cap=limits(); if matches!(case,Case::PollBudget){cap.max_polls=128;}
    let id=manager.start_queued(route(),req,vec![root],&CLOCK,&RUNTIME,cap,0).unwrap();
    let mut events=Vec::new(); let mut received=Vec::new(); let mut pending=VecDeque::new();
    let mut drops=0; let mut answered=false; let mut partial_closed=false;
    for now in 0..10_000 {
        let batch=manager.poll(&mut wire,now);
        let retried=batch.iter().any(|e|matches!(e,Event::Retrying{..}));
        events.extend(batch);
        if retried && matches!(case,Case::Deadline) {
            events.extend(manager.poll(&mut wire,u64::from(limits().timeout_ms)));break;
        }
        if retried && matches!(case,Case::PollBudget) {
            for additional in 1..=u64::from(cap.max_polls)-now {
                let batch=manager.poll(&mut wire,now);
                if additional < u64::from(cap.max_polls)-now {assert!(batch.is_empty());}
                else {assert_eq!(batch,vec![Event::Finish{id,result:Err(ClientError::Timeout)}]);}
                events.extend(batch);
            }
            break;
        }
        if retried && matches!(case,Case::Cancel) {
            events.push(manager.cancel(id).unwrap());break;
        }
        if events.iter().any(|e|matches!(e,Event::Finish{..})) {break;}
        iface.poll(Instant::from_millis(now as i64),&mut peer,&mut sockets);
        let socket=sockets.get_mut::<tcp::Socket>(handle);
        if socket.state()==tcp::State::Closed {
            socket.listen(443).unwrap();
            tls=rustls::ServerConnection::new(if matches!(case,Case::WrongSecondRoot){wrong_config.clone()}else{config.clone()}).unwrap();
            received.clear();pending.clear();answered=false;
        }
        if socket.can_recv() {
            if matches!(case,Case::PostUnsent) && drops==0 {socket.abort();drops+=1;continue;}
            let bytes=socket.recv(|b|(b.len(),b.to_vec())).unwrap();let mut cursor=Cursor::new(bytes);
            while cursor.position() < cursor.get_ref().len() as u64 {
                assert!(tls.read_tls(&mut cursor).unwrap()>0);
                // The wrong-root case may receive the client's fatal TLS alert.
                if tls.process_new_packets().is_err() {break;}
            }
            let mut plain=[0u8;4096];
            while let Ok(n)=tls.reader().read(&mut plain) {if n==0{break;}received.extend_from_slice(&plain[..n]);}
        }
        if !answered && received.ends_with(b"\r\n\r\n") {
            if !matches!(case,Case::Partial | Case::PartialHeader) && drops < if matches!(case,Case::Twice){2}else{1}
                && !(matches!(case,Case::PostUnsent) && drops==1) {
                socket.abort();drops+=1;continue;
            }
            tls.writer().write_all(if matches!(case,Case::Partial | Case::PartialHeader){
                if matches!(case,Case::PartialHeader){b"HTTP/1.".as_slice()}else{b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhe"}
            }else if matches!(case,Case::Head){b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\n"}else{b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello"}).unwrap();
            answered=true;
        }
        if tls.wants_write(){let mut bytes=Vec::new();tls.write_tls(&mut bytes).unwrap();pending.extend(bytes);}
        if socket.can_send() && !pending.is_empty(){let b:Vec<_>=pending.iter().copied().take(1500).collect();let n=socket.send_slice(&b).unwrap();pending.drain(..n);}
        if matches!(case,Case::Partial | Case::PartialHeader) && answered && pending.is_empty() && !partial_closed {
            socket.close();partial_closed=true;
        }
    }
    assert_eq!(events.iter().filter(|e|matches!(e,Event::Finish{id:got,..} if *got==id)).count(),1,"{events:?}");
    assert_eq!(manager.active(),0);assert!(manager.cancel(id).is_none());assert!(manager.shutdown().is_empty());
    events
}
#[test]
fn closed_get_and_unsent_post_reconnect_once_with_same_id_and_actual_tls_body() {
    for case in [Case::Get,Case::Head,Case::PostUnsent] {
        let events=run(case);
        let id=match events.first(){Some(Event::Retrying{id,..})=>*id,other=>panic!("{other:?}")};
        assert_eq!(events.iter().filter(|e|matches!(e,Event::Retrying{..})).count(),1);
        assert_eq!(events.last(),Some(&Event::Finish{id,result:Ok(())}));
        let body:Vec<u8>=events.iter().filter_map(|e|match e{Event::Body{bytes,..}=>Some(bytes.as_slice()),_=>None}).flatten().copied().collect();assert_eq!(body,if matches!(case,Case::Head){b"".as_slice()}else{b"hello"});
    }
}
#[test]
fn sent_post_partial_response_and_second_failure_do_not_replay() {
    for case in [Case::PostSent,Case::Partial,Case::PartialHeader,Case::Twice] {
        let events=run(case);
        assert_eq!(events.iter().filter(|e|matches!(e,Event::Retrying{..})).count(),usize::from(matches!(case,Case::Twice)));
        if matches!(case, Case::Partial | Case::PartialHeader) {
            assert!(matches!(events.last(), Some(Event::Finish { result: Err(ClientError::Http(aluminos_http::Error::Incomplete)), .. })));
        } else {
            assert!(matches!(events.last(),Some(Event::Finish{result:Err(_),..})));
        }
    }
}
#[test]
fn retry_revalidates_certificate_and_preserves_deadline_and_cancellation() {
    for case in [Case::WrongSecondRoot,Case::Deadline,Case::Cancel,Case::PollBudget] {
        let events=run(case);assert_eq!(events.iter().filter(|e|matches!(e,Event::Retrying{..})).count(),1);
        match (case,events.last()) {
            (Case::WrongSecondRoot,Some(Event::Finish{result:Err(ClientError::Tls(_)),..}))
            |(Case::Deadline | Case::PollBudget,Some(Event::Finish{result:Err(ClientError::Timeout),..}))
            |(Case::Cancel,Some(Event::Finish{result:Err(ClientError::Cancelled),..}))=>(),
            (_,other)=>panic!("{other:?}"),
        }
    }
}
