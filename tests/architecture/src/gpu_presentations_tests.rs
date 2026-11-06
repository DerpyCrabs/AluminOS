#[path="../../../kernel/src/gpu_presentations.rs"]
mod receipts;
#[test]
fn independent_outputs_join_only_the_affected_receipts() {
    let mut q=receipts::Queue::new(2);
    q.push(vec![(1,1)],"fast").unwrap();
    q.complete(1,1).unwrap();
    assert_eq!(q.take_ready().unwrap().value,"fast"); // no primary completion
    q.push(vec![(0,1),(1,2)],"crossing").unwrap();
    q.push(vec![(1,3)],"new fast").unwrap();
    q.complete(1,2).unwrap();q.complete(1,3).unwrap();
    assert!(q.take_ready().is_none()); // peer only blocks acknowledgements
    q.complete(0,1).unwrap();
    let crossed=q.take_ready().unwrap();assert_eq!(crossed.value,"crossing");assert_eq!(crossed.outputs,vec![(0,1),(1,2)]);
    assert_eq!(q.take_ready().unwrap().value,"new fast");
    q.push(vec![],"no visible damage").unwrap();
    assert_eq!(q.take_ready().unwrap().value,"no visible damage");
    assert!(q.take_ready().is_none());
    assert!(q.complete(1,3).is_err());assert!(q.complete(1,5).is_err());assert!(q.complete(2,1).is_err());
    assert!(q.push(vec![(1,4),(1,4)],"duplicate").is_err());
    assert!(q.push(vec![(2,1)],"unknown").is_err());assert!(q.push(vec![(0,0)],"zero").is_err());
}
