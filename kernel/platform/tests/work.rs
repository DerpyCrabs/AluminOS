use aluminos_platform::work::{Error, WorkQueue};

#[test]
fn reservation_bounds_and_fifo_delivery() {
    let mut queue = WorkQueue::<&str, 2>::new();
    let first = queue.reserve().unwrap();
    let second = queue.reserve().unwrap();
    assert_eq!(queue.reserve(), Err(Error::Capacity));
    queue.enqueue(second, "second").unwrap();
    queue.enqueue(first, "first").unwrap();
    assert_eq!(queue.pending(), 2);
    assert_eq!(queue.dequeue(), Some("second"));
    assert_eq!(queue.dequeue(), Some("first"));
    assert_eq!(queue.dequeue(), None);
    assert_eq!(queue.pending(), 0);
}

#[test]
fn queued_work_retains_ownership_and_reservation() {
    let mut queue = WorkQueue::<String, 1>::new();
    let id = queue.reserve().unwrap();
    queue.enqueue(id, "owned".into()).unwrap();
    assert_eq!(queue.release(id), Err(Error::Busy));
    let (error, returned) = queue.enqueue(id, "returned".into()).unwrap_err();
    assert_eq!(error, Error::Busy);
    assert_eq!(returned, "returned");
    assert_eq!(queue.dequeue().unwrap(), "owned");
    queue.release(id).unwrap();
}

#[test]
fn callback_may_free_its_item_before_returning() {
    let mut queue = WorkQueue::<Box<u64>, 1>::new();
    let id = queue.reserve().unwrap();
    queue.enqueue(id, Box::new(7)).unwrap();
    let work = queue.dequeue().unwrap();
    queue.release(id).unwrap();
    let replacement = queue.reserve().unwrap();
    assert_ne!(replacement, id);
    assert!(queue.resolve(id.get()).is_none());
    assert_eq!(queue.resolve(replacement.get()), Some(replacement));
    assert_eq!(queue.enqueue(id, Box::new(9)).unwrap_err().0, Error::InvalidId);
    queue.enqueue(replacement, Box::new(11)).unwrap();
    assert_eq!(*work, 7);
    assert_eq!(*queue.dequeue().unwrap(), 11);
}

#[test]
fn transitive_rescheduling_uses_reserved_capacity() {
    let mut queue = WorkQueue::<u32, 2>::new();
    let a = queue.reserve().unwrap();
    let b = queue.reserve().unwrap();
    queue.enqueue(a, 1).unwrap();
    queue.enqueue(b, 2).unwrap();
    assert_eq!(queue.dequeue(), Some(1));
    queue.enqueue(a, 3).unwrap();
    assert_eq!(queue.dequeue(), Some(2));
    assert_eq!(queue.dequeue(), Some(3));
    queue.release(a).unwrap();
    queue.release(b).unwrap();
    assert_eq!(queue.release(a), Err(Error::InvalidId));
    assert_eq!(queue.pending(), 0);
}

#[test]
fn zero_capacity_and_invalid_handles_do_not_publish_work() {
    let mut queue = WorkQueue::<(), 0>::new();
    assert_eq!(queue.reserve(), Err(Error::Capacity));
    assert!(queue.resolve(0).is_none());
    assert!(queue.resolve(usize::MAX).is_none());
    assert_eq!(queue.dequeue(), None);
}
