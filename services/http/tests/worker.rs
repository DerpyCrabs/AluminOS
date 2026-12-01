use aluminos_http::{Header, client::{Limits, Request}, worker::*};
fn work() -> Work {
    Work { destination: Destination::Resolve { server_name: "example.test".into(), authority: b"example.test".to_vec(), port: 443, dns_server: [10,0,2,3] },
        request: Request { method: b"GET".to_vec(), path: b"/".to_vec(), headers: vec![], body: vec![] },
        roots: vec![], limits: Limits { timeout_ms: 100, max_polls: 10, max_body: 1024 } }
}
fn submit(s: &mut Supervisor) -> Key { s.submit(work()).unwrap_or_else(|_| panic!("admission")) }
#[test]
fn full_data_queue_cannot_consume_terminal_reservations() {
    let mut s = Supervisor::new_bounded(32, 128, 128).unwrap();
    let keys: Vec<_> = (0..32).map(|_| submit(&mut s)).collect();
    assert!(matches!(s.submit(work()), Err(Rejected { reason: Rejection::Capacity, .. })));
    for _ in 0..32 { assert!(s.take_work().is_some()); }
    for i in 0..128 { assert!(s.publish(keys[i % 32], Data::Body(vec![i as u8])).is_ok()); }
    assert!(matches!(s.publish(keys[0], Data::Body(vec![0])), Err(Rejected { reason: Rejection::OutputFull, .. })));
    assert!(s.worker_finished(keys[0], Terminal::Complete));
    assert!(s.cancel(keys[1]));
    s.fail(); s.shutdown(); s.fail();
    let mut data = 0; let mut terminals = [0; 32];
    while let Some(delivery) = s.take_completion() {
        let c = delivery.completion();
        let index = keys.iter().position(|k| *k == c.key).unwrap();
        match &c.output {
            Output::Data(Data::Body(bytes)) => { assert_eq!(bytes.as_slice(), [data as u8]); assert_eq!(terminals[index], 0); data += 1; }
            Output::Terminal(t) => { terminals[index] += 1; assert_eq!(*t, match index { 0 => Terminal::Complete, 1 => Terminal::Cancelled, _ => Terminal::WorkerFailed }); }
            _ => panic!("unexpected output"),
        }
        assert!(s.complete_delivery(delivery).is_ok());
    }
    assert_eq!(data, 128); assert_eq!(terminals, [1; 32]); assert_eq!(s.active(), 0);
    assert!(s.closed()); assert!(s.take_work().is_none());
}
#[test]
fn retained_capacity_is_bounded_and_header_buffers_move_without_descriptors() {
    let mut s = Supervisor::new_bounded(1, 2, 100).unwrap(); let key = submit(&mut s);
    assert!(matches!(s.publish(key, Data::Body(vec![])), Err(Rejected { reason: Rejection::NotRunning, .. })));
    s.take_work().unwrap();
    let fields = vec![Header::new(b"a", b"b")]; let name = fields[0].name.as_ptr();
    assert!(s.publish(key, Data::Headers { status: 200, fields }).is_ok());
    let body = vec![1; 60]; let address = body.as_ptr();
    let rejected = s.publish(key, Data::Body(body)).err().unwrap(); assert_eq!(rejected.reason, Rejection::OutputFull);
    let delivery = s.take_completion().unwrap();
    match &delivery.completion().output { Output::Data(Data::Headers { fields, .. }) => assert_eq!(fields[0].name.as_ptr(), name), _ => panic!("headers") }
    assert!(s.complete_delivery(delivery).is_ok());
    assert!(s.publish(key, rejected.value).is_ok());
    let delivery = s.take_completion().unwrap();
    match &delivery.completion().output { Output::Data(Data::Body(bytes)) => assert_eq!(bytes.as_ptr(), address), _ => panic!("body") }
    assert!(s.complete_delivery(delivery).is_ok());
    let mut oversized = Vec::with_capacity(101); oversized.push(1);
    assert!(matches!(s.publish(key, Data::Body(oversized)), Err(Rejected { reason: Rejection::Oversized, .. })));
}
#[test]
fn queued_shutdown_cancel_and_reused_slots_preserve_exact_terminal_identity() {
    let mut s = Supervisor::new_bounded(2, 1, 16).unwrap();
    let old = submit(&mut s); let other = submit(&mut s);
    assert!(s.cancel(old)); assert!(!s.cancel(old));
    assert_eq!(s.pending(), 1); assert_eq!(s.active(), 2);
    assert!(matches!(s.submit(work()), Err(Rejected { reason: Rejection::Capacity, .. })));
    let delivery = s.take_completion().unwrap();
    assert_eq!(delivery.completion(), &Completion { key: old, output: Output::Terminal(Terminal::Cancelled) });
    assert!(s.complete_delivery(delivery).is_ok());
    let new = submit(&mut s); assert!(new.get() > other.get()); assert_ne!(old, new);
    assert!(!s.worker_finished(old, Terminal::Complete));
    assert!(matches!(s.publish(old, Data::Body(vec![])), Err(Rejected { reason: Rejection::Unknown, .. })));
    s.shutdown(); s.fail();
    assert_eq!(s.pending(), 0); assert!(s.take_work().is_none());
    let mut keys = vec![];
    while let Some(delivery) = s.take_completion() { let c = delivery.completion(); assert_eq!(c.output, Output::Terminal(Terminal::Shutdown)); keys.push(c.key); assert!(s.complete_delivery(delivery).is_ok()); }
    assert_eq!(keys.len(), 2); assert!(keys.contains(&other) && keys.contains(&new));
    assert!(matches!(s.submit(work()), Err(Rejected { reason: Rejection::Closed, .. })));
}
#[test]
fn delivery_leases_bound_nested_backlogs_and_reject_foreign_owners() {
    let mut s = Supervisor::new_bounded(1, 1, 16).unwrap(); let key = submit(&mut s); drop(s.take_work());
    assert!(s.publish(key, Data::Body(vec![9; 16])).is_ok());
    let data = s.take_completion().unwrap();
    assert!(s.worker_finished(key, Terminal::Complete));
    let terminal = s.take_completion().unwrap(); // Nested owner pump is permitted.
    assert!(s.complete_delivery(terminal).is_ok());
    let new = submit(&mut s); drop(s.take_work());
    assert!(matches!(s.publish(new, Data::Body(vec![0])), Err(Rejected { reason: Rejection::OutputFull, .. })));
    let mut other = Supervisor::new_bounded(1, 1, 16).unwrap(); let foreign = submit(&mut other);
    assert_ne!(key, foreign); assert!(!other.worker_finished(key, Terminal::Complete));
    let data = other.complete_delivery(data).err().expect("foreign lease rejected");
    assert!(s.complete_delivery(data).is_ok());
    assert!(s.publish(new, Data::Body(vec![0])).is_ok());
}
#[test]
fn cancellation_retains_worker_capacity_until_explicit_acknowledgment() {
    let mut s = Supervisor::new_bounded(1, 1, 16).unwrap(); let key = submit(&mut s);
    let worker = s.take_work().unwrap();
    assert!(s.cancel(key)); let terminal = s.take_completion().unwrap();
    assert!(s.complete_delivery(terminal).is_ok());
    assert_eq!(s.active(), 1); assert_eq!(s.cancellation(), Some(key));
    assert!(matches!(s.submit(work()), Err(Rejected { reason: Rejection::Capacity, .. })));
    assert!(matches!(s.publish(key, Data::Body(vec![])), Err(Rejected { reason: Rejection::Finished, .. })));
    drop(worker);
    assert!(!s.worker_finished(key, Terminal::Cancelled));
    assert_eq!(s.active(), 0); assert_eq!(s.cancellation(), None);
    let new = submit(&mut s); assert_ne!(new, key);
    assert!(!s.worker_finished(key, Terminal::Complete));
}

#[test]
fn input_budget_counts_spare_capacity_without_copying_or_accepting_it() {
    let mut supervisor = Supervisor::new_bounded(1, 1, 64).unwrap();
    let mut input = work();
    input.request.body = Vec::with_capacity(MAX_WORK_BYTES + 1);
    let pointer = input.request.body.as_ptr();
    let rejected = supervisor.submit(input).err().expect("retained input budget");
    assert_eq!(rejected.reason, Rejection::Oversized);
    assert_eq!(rejected.value.request.body.as_ptr(), pointer);
    assert_eq!(supervisor.active(), 0);
    assert_eq!(supervisor.pending(), 0);
}

#[test]
fn retirement_includes_data_lease_after_terminal_and_request_retire() {
    let mut s = Supervisor::new_bounded(1, 1, 16).unwrap();
    assert!(s.retired());
    let key = submit(&mut s); drop(s.take_work());
    assert!(s.publish(key, Data::Body(vec![1])).is_ok());
    let data = s.take_completion().unwrap();
    assert!(s.worker_finished(key, Terminal::Complete));
    let terminal = s.take_completion().unwrap();
    assert!(s.complete_delivery(terminal).is_ok());
    assert_eq!(s.active(), 0);
    assert!(!s.has_output());
    assert!(!s.retired());
    assert!(s.complete_delivery(data).is_ok());
    assert!(s.retired());
}

#[test]
fn ordinary_supervisor_grows_live_and_cancelled_ownership_without_copying_large_work() {
    let mut s = Supervisor::new(1, 1, 16).unwrap();
    let mut large = work(); large.request.body = Vec::with_capacity(MAX_WORK_BYTES + 1);
    let pointer = large.request.body.as_ptr();
    let first = s.submit(large).unwrap_or_else(|_| panic!("memory-backed input"));
    let owned = s.take_work().unwrap(); assert_eq!(owned.work.request.body.as_ptr(), pointer);
    let keys: Vec<_> = (0..129).map(|_| submit(&mut s)).collect();
    for key in &keys { assert!(s.cancel(*key)); }
    // Queued cancellation retains one terminal per key, but is not an admission ceiling.
    let more: Vec<_> = (0..129).map(|_| submit(&mut s)).collect();
    assert_eq!(s.active(),259);
    let body = vec![9; 17]; let pointer = body.as_ptr();
    assert!(s.publish(first, Data::Body(body)).is_ok()); // sole oversized owned record
    let rejected = s.publish(first, Data::Body(vec![1])).err().unwrap();
    assert_eq!(rejected.reason, Rejection::OutputFull);
    let mut terminals = Vec::new();
    while let Some(delivery) = s.take_completion() {
        match &delivery.completion().output {
            Output::Terminal(Terminal::Cancelled) => terminals.push(delivery.completion().key),
            Output::Data(Data::Body(bytes)) => assert_eq!(bytes.as_ptr(),pointer),
            _ => panic!("unexpected delivery"),
        }
        assert!(s.complete_delivery(delivery).is_ok());
    }
    assert_eq!(terminals,keys);
    assert!(s.publish(first,rejected.value).is_ok());
    let delivery = s.take_completion().unwrap(); assert!(s.complete_delivery(delivery).is_ok());
    drop(owned); assert!(s.worker_finished(first,Terminal::Complete));
    s.shutdown();
    let mut finished = Vec::new();
    while let Some(delivery) = s.take_completion() { finished.push(delivery.completion().key); assert!(s.complete_delivery(delivery).is_ok()); }
    assert_eq!(finished.len(),more.len()+1); assert!(s.retired());
}

#[test]
fn impossible_constructor_geometry_returns_resource_error() {
    assert!(matches!(Supervisor::new(usize::MAX,1,1),Err(Rejection::Capacity)));
    assert!(matches!(Supervisor::new(1,usize::MAX,1),Err(Rejection::Capacity)));
    assert!(Supervisor::new(33,129,1).is_ok());
}

#[test]
fn streamed_credit_waits_for_all_owned_body_leases_and_survives_cancellation() {
    let mut s = Supervisor::new(2, 4, 1024).unwrap();
    let key = s.submit_streamed(work()).unwrap_or_else(|_| panic!("stream admission"));
    assert!(s.pause_response(key, false)); // Resume before worker admission.
    assert_eq!(s.take_work().unwrap().response_paused, Some(false));
    assert_eq!(s.take_response_control(), None);
    for bytes in [vec![1], vec![2]] { assert!(s.publish(key, Data::Body(bytes)).is_ok()); }
    assert_eq!(s.take_response_control(), Some((key, true)));
    let first = s.take_completion().unwrap();
    let second = s.take_completion().unwrap();
    assert!(s.pause_response(key, false));
    assert_eq!(s.take_response_control(), Some((key, true)));
    assert!(s.complete_delivery(first).is_ok());
    assert_eq!(s.take_response_control(), Some((key, true)));
    assert!(s.pause_response(key, true));
    assert!(s.complete_delivery(second).is_ok());
    assert_eq!(s.take_response_control(), Some((key, true)));
    assert!(s.pause_response(key, false));
    assert_eq!(s.take_response_control(), Some((key, false)));
    assert!(s.publish(key, Data::Body(vec![3])).is_ok());
    let held = s.take_completion().unwrap();
    assert!(s.cancel(key));
    assert!(!s.pause_response(key, false));
    assert_eq!(s.take_response_control(), None);
    assert!(!s.worker_finished(key, Terminal::Cancelled));
    let terminal = s.take_completion().unwrap();
    assert!(s.complete_delivery(terminal).is_ok());
    assert!(!s.retired());
    assert!(s.complete_delivery(held).is_ok());
    assert!(s.retired());
}

#[test]
fn replacing_a_manager_preserves_queued_work_and_other_interfaces() {
    let mut supervisor = Supervisor::new_bounded(3, 3, 256).unwrap();
    let lost = submit(&mut supervisor);
    let standby = submit(&mut supervisor);
    let waiting = submit(&mut supervisor);
    assert_eq!(supervisor.take_work().unwrap().key, lost);
    assert_eq!(supervisor.take_work().unwrap().key, standby);
    assert_eq!(supervisor.manager_retired(|key| key == standby), 1);
    let delivery = supervisor.take_completion().unwrap();
    assert_eq!(delivery.completion().key, lost);
    assert!(matches!(delivery.completion().output, Output::Terminal(Terminal::WorkerFailed)));
    assert!(supervisor.complete_delivery(delivery).is_ok());
    assert_eq!(supervisor.take_work().unwrap().key, waiting);
    assert!(supervisor.worker_finished(standby, Terminal::Complete));
    assert!(supervisor.worker_finished(waiting, Terminal::Complete));
    let replacement = submit(&mut supervisor);
    assert_ne!(replacement, lost);
}
