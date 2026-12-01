use aluminos_derp::{connection::ConnectionGeneration as Generation,local::*};
fn next(hub:&mut Ledger)->Delivery{hub.take().unwrap().unwrap()}
fn reply(body:&[u8],stream:bool)->Reply{Reply{status:200,headers:vec![],body:if stream{Body::Stream(body.to_vec())}else{Body::Finite(body.to_vec())}}}
#[test]
fn reservation_failure_and_abort_never_publish_or_consume_owned_reply(){
    let mut hub=Ledger::bounded(1,1).unwrap();let first=hub.reserve(Generation(1)).unwrap();assert_eq!(hub.reserve(Generation(1)),Err(Error::Capacity));assert!(hub.take().unwrap().is_none());assert!(hub.abort(first));assert!(hub.retired(Generation(1)));
    let key=hub.reserve(Generation(1)).unwrap();let reply=reply(b"retained",false);let pointer=match &reply.body{Body::Finite(bytes)=>bytes.as_ptr(),_=>unreachable!()};
    let rejected=hub.commit(first,reply).unwrap_err();assert_eq!(match &rejected.body{Body::Finite(bytes)=>bytes.as_ptr(),_=>unreachable!()},pointer);hub.commit(key,rejected).unwrap();
}
#[test]
fn cancel_before_headers_emits_only_one_finish_and_retires_after_callback_ack(){
    let mut hub=Ledger::memory_backed();let key=hub.reserve(Generation(1)).unwrap();hub.commit(key,reply(b"body",false)).unwrap();assert!(hub.cancel(key));
    let terminal=next(&mut hub);assert!(matches!(terminal.output(),Output::Finish));assert_eq!(hub.decision(&terminal),Decision::CancelledFinish);assert!(!hub.retired(Generation(1)));assert!(hub.take().unwrap().is_none());hub.complete(terminal).unwrap();assert!(hub.retired(Generation(1)));assert!(!hub.cancel(key));assert!(hub.take().unwrap().is_none());
}
#[test]
fn nested_cancel_during_body_retains_payload_and_suppresses_future_data(){
    let mut hub=Ledger::memory_backed();let key=hub.reserve(Generation(7)).unwrap();hub.commit(key,reply(b"borrowed through callback",false)).unwrap();
    let headers=next(&mut hub);assert!(matches!(headers.output(),Output::Headers{..}));hub.complete(headers).unwrap();
    let body=next(&mut hub);let pointer=match body.output(){Output::Body(bytes)=>bytes.as_ptr(),_=>panic!("body")};assert_eq!(hub.decision(&body),Decision::Deliver);
    assert!(hub.cancel(key));assert!(hub.take().unwrap().is_none());assert!(!hub.retired(Generation(7)));assert_eq!(match body.output(){Output::Body(bytes)=>bytes.as_ptr(),_=>unreachable!()},pointer);
    hub.complete(body).unwrap();let finish=next(&mut hub);assert_eq!(hub.decision(&finish),Decision::CancelledFinish);hub.complete(finish).unwrap();assert!(hub.retired(Generation(7)));
}
#[test]
fn rejected_task_returns_delivery_and_old_generation_cannot_ack_new_request(){
    let mut hub=Ledger::memory_backed();let key=hub.reserve(Generation(1)).unwrap();hub.commit(key,reply(b"body",false)).unwrap();
    let headers=next(&mut hub);let old_token=headers.token();hub.return_delivery(headers).unwrap();let headers=next(&mut hub);assert_ne!(headers.token(),old_token);hub.complete(headers).unwrap();
    let body=next(&mut hub);hub.complete(body).unwrap();let finish=next(&mut hub);let old_key=finish.key();hub.complete(finish).unwrap();
    let fresh=hub.reserve(Generation(2)).unwrap();assert_ne!(fresh,old_key);hub.commit(fresh,reply(b"new",false)).unwrap();assert!(!hub.cancel(old_key));assert!(!hub.retired(Generation(2)));assert!(hub.retired(Generation(1)));
}
#[test]
fn sse_close_waits_real_finish_and_mailbox_backpressure_returns_bytes(){
    let mut hub=Ledger::bounded(2,1).unwrap();let key=hub.reserve(Generation(4)).unwrap();hub.commit(key,reply(b"connected",true)).unwrap();
    for _ in 0..2{let event=next(&mut hub);hub.complete(event).unwrap();}assert!(hub.take().unwrap().is_none());
    hub.push(key,b"changed".to_vec()).unwrap();let rejected=hub.push(key,b"backpressure".to_vec()).unwrap_err();assert_eq!(rejected,b"backpressure");
    let body=next(&mut hub);hub.cancel_generation(Generation(4));assert_eq!(hub.decision(&body),Decision::Skip);assert!(!hub.retired(Generation(4)));hub.complete(body).unwrap();let finish=next(&mut hub);assert_eq!(hub.decision(&finish),Decision::CancelledFinish);hub.complete(finish).unwrap();assert!(hub.retired(Generation(4)));
}
#[test]
fn cancelled_reservation_rejects_commit_until_explicit_abort(){
    let mut hub=Ledger::memory_backed();let key=hub.reserve(Generation(9)).unwrap();
    assert!(hub.cancel(key));let reply=reply(b"unpublished",false);
    let pointer=match &reply.body{Body::Finite(bytes)=>bytes.as_ptr(),_=>unreachable!()};
    let returned=hub.commit(key,reply).unwrap_err();
    assert_eq!(match &returned.body{Body::Finite(bytes)=>bytes.as_ptr(),_=>unreachable!()},pointer);
    assert!(hub.take().unwrap().is_none());assert!(!hub.retired(Generation(9)));
    assert!(hub.abort(key));assert!(hub.retired(Generation(9)));assert!(!hub.abort(key));
}
#[test]
fn invalid_status_returns_exact_reply_and_keeps_reservation_abortable(){
    let mut hub=Ledger::memory_backed();let key=hub.reserve(Generation(3)).unwrap();
    let mut reply=reply(b"retained",false);reply.status=600;
    let pointer=match &reply.body{Body::Finite(bytes)=>bytes.as_ptr(),_=>unreachable!()};
    let returned=hub.commit(key,reply).unwrap_err();assert_eq!(returned.status,600);
    assert_eq!(match &returned.body{Body::Finite(bytes)=>bytes.as_ptr(),_=>unreachable!()},pointer);
    assert!(hub.take().unwrap().is_none());assert!(hub.abort(key));assert!(hub.retired(Generation(3)));
}
#[test]
fn streamed_file_chunk_admission_waits_headers_and_body_ack_then_closes_once(){
    let mut hub=Ledger::memory_backed();let key=hub.reserve(Generation(4)).unwrap();hub.commit(key,reply(b"",true)).unwrap();assert!(!hub.wants_chunk(key));
    let headers=next(&mut hub);assert!(!hub.wants_chunk(key));hub.complete(headers).unwrap();assert!(hub.wants_chunk(key));hub.push(key,b"only chunk".to_vec()).unwrap();assert!(!hub.wants_chunk(key));
    let body=next(&mut hub);assert!(!hub.wants_chunk(key));hub.return_delivery(body).unwrap();assert!(!hub.wants_chunk(key));let body=next(&mut hub);hub.complete(body).unwrap();assert!(hub.wants_chunk(key));hub.finish(key).unwrap();assert!(!hub.wants_chunk(key));let terminal=next(&mut hub);assert!(terminal.failure().is_none());hub.complete(terminal).unwrap();assert!(hub.retired(Generation(4)));
}
#[test]
fn reader_failure_keeps_borrowed_chunk_and_finishes_with_accurate_native_error(){
    let mut hub=Ledger::memory_backed();let key=hub.reserve(Generation(2)).unwrap();hub.commit(key,reply(b"bytes",true)).unwrap();let headers=next(&mut hub);hub.complete(headers).unwrap();let body=next(&mut hub);
    assert!(hub.fail(key,TerminalFailure::Storage));assert_eq!(hub.decision(&body),Decision::Skip);assert!(!hub.retired(Generation(2)));hub.complete(body).unwrap();let terminal=next(&mut hub);assert!(matches!(terminal.output(),Output::Finish));assert_eq!(terminal.failure(),Some(TerminalFailure::Storage));assert_eq!(hub.decision(&terminal),Decision::Deliver);hub.complete(terminal).unwrap();assert!(hub.retired(Generation(2)));
}

#[test]
fn streamed_local_reply_obeys_credit_and_retries_the_exact_batch() {
    let mut ledger = Ledger::memory_backed();
    let key = ledger.reserve(Generation(3)).unwrap();
    let payload: Vec<u8> = (0..140_000).map(|i| (i % 251) as u8).collect();
    ledger.commit(key, reply(&payload, false)).unwrap();
    assert!(ledger.pause_response(key, true));
    assert!(ledger.take().unwrap().is_none());
    assert!(ledger.pause_response(key, false));
    let headers = next(&mut ledger);
    assert!(matches!(headers.output(), Output::Headers { .. }));
    ledger.complete(headers).unwrap();
    let first = next(&mut ledger);
    ledger.return_delivery(first).unwrap();
    let mut received = Vec::new();
    while received.len() < payload.len() {
        let delivery = next(&mut ledger);
        let Output::Body(bytes) = delivery.output() else { panic!("expected response body"); };
        assert!(!bytes.is_empty() && bytes.len() <= 65536);
        received.extend_from_slice(bytes);
        assert!(ledger.pause_response(key, true));
        ledger.complete(delivery).unwrap();
        assert!(ledger.take().unwrap().is_none());
        assert!(ledger.pause_response(key, false));
    }
    assert_eq!(received, payload);
    let finish = next(&mut ledger);
    assert!(matches!(finish.output(), Output::Finish));
    ledger.complete(finish).unwrap();
    assert!(ledger.retired(Generation(3)));
}
