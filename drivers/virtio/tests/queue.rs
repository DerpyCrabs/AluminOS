use aluminos_virtio::{
    Error, QueueMemory, Width,
    queue::{Layout, SplitQueue},
};
use std::{cell::RefCell, rc::Rc};
#[derive(Default)]
struct State {
    bytes: Vec<u8>,
    log: Vec<&'static str>,
    dropped: bool,
    complete_at_barrier: Option<(usize, u16)>,
    fail_read: bool,
    fail_write: bool,
}
struct Memory(Rc<RefCell<State>>);
impl Drop for Memory {
    fn drop(&mut self) {
        self.0.borrow_mut().dropped = true;
    }
}
unsafe impl QueueMemory for Memory {
    fn len(&self) -> usize {
        self.0.borrow().bytes.len()
    }
    fn address(&self) -> u64 {
        0x1000
    }
    fn read(&mut self, offset: usize, width: Width) -> Result<u64, Error> {
        let mut s = self.0.borrow_mut();
        s.log.push("read");
        if s.fail_read { return Err(Error::Backend); }
        let mut b = [0; 8];
        b[..width.bytes()].copy_from_slice(&s.bytes[offset..offset + width.bytes()]);
        Ok(u64::from_le_bytes(b))
    }
    fn write(&mut self, offset: usize, width: Width, value: u64) -> Result<(), Error> {
        let mut s = self.0.borrow_mut();
        s.log.push("write");
        if s.fail_write { return Err(Error::Backend); }
        s.bytes[offset..offset + width.bytes()]
            .copy_from_slice(&value.to_le_bytes()[..width.bytes()]);
        Ok(())
    }
    fn publish(&mut self) {
        self.0.borrow_mut().log.push("publish");
    }
    fn acquire(&mut self) {
        self.0.borrow_mut().log.push("acquire");
    }
    fn before_doorbell(&mut self) {
        self.0.borrow_mut().log.push("doorbell");
    }
    fn notification_barrier(&mut self) {
        let mut s = self.0.borrow_mut();
        s.log.push("notification-barrier");
        // Model completion publication racing with notification enable. The
        // descriptor body is prepared by the test before this index release.
        if let Some((offset, index)) = s.complete_at_barrier.take() {
            s.bytes[offset..offset+2].copy_from_slice(&index.to_le_bytes());
        }
    }
}
fn queue() -> (SplitQueue<Memory, 4>, Rc<RefCell<State>>, Layout) {
    let l = Layout::new(4, 8).unwrap();
    let s = Rc::new(RefCell::new(State {
        bytes: vec![0; l.bytes],
        ..State::default()
    }));
    (SplitQueue::new(Memory(s.clone()), l).unwrap(), s, l)
}
fn used(s: &Rc<RefCell<State>>, l: Layout, index: u16, id: u32, len: u32) {
    let mut s = s.borrow_mut();
    let o = l.used + 4 + usize::from(index.wrapping_sub(1) % 4) * 8;
    s.bytes[o..o + 4].copy_from_slice(&id.to_le_bytes());
    s.bytes[o + 4..o + 8].copy_from_slice(&len.to_le_bytes());
    s.bytes[l.used + 2..l.used + 4].copy_from_slice(&index.to_le_bytes());
}
#[test]
fn receives_recycles_and_orders() {
    let (mut q, s, l) = queue();
    q.submit(0, 8, true).unwrap();
    assert!(s.borrow().log.windows(2).any(|w| w == ["publish", "write"]));
    used(&s, l, 1, 0, 8);
    let c = q.pop_used().unwrap().unwrap();
    assert_eq!((c.id, c.len), (0, 8));
    assert!(s.borrow().log.contains(&"acquire"));
    q.submit(0, 8, true).unwrap();
    q.before_doorbell();
    assert_eq!(s.borrow().log.last(), Some(&"doorbell"));
}
#[test]
fn rejects_invalid_id_length_duplicate_and_jump() {
    for (idx, id, len) in [(1, 4, 8), (1, 0, 9), (5, 0, 8)] {
        let (mut q, s, l) = queue();
        q.submit(0, 8, true).unwrap();
        used(&s, l, idx, id, len);
        assert_eq!(q.pop_used(), Err(Error::Queue));
    }
    let (mut q, s, l) = queue();
    q.submit(0, 8, true).unwrap();
    used(&s, l, 1, 0, 8);
    q.pop_used().unwrap();
    used(&s, l, 2, 0, 8);
    assert_eq!(q.pop_used(), Err(Error::Queue));
}
#[test]
fn wraps_indices_without_confusing_empty_and_full() {
    let (mut q, s, l) = queue();
    for n in 1u32..=65538 {
        q.submit(0, 8, true).unwrap();
        assert!(!q.arm_notifications().unwrap());
        used(&s, l, n as u16, 0, 8);
        assert!(q.arm_notifications().unwrap());
        assert_eq!(q.pop_used().unwrap().unwrap().id, 0);
    }
}
#[test]
fn drop_quarantines_memory_and_layout_is_bounded() {
    let (q, s, _) = queue();
    drop(q);
    assert!(!s.borrow().dropped);
    assert_eq!(Layout::new(3, 8), Err(Error::Queue));
    assert_eq!(Layout::new(4, usize::MAX), Err(Error::Bounds));
}
#[test]
fn out_of_order_and_device_read_only_completions() {
    let (mut q, s, l) = queue();
    q.submit(0, 8, true).unwrap();
    q.submit(1, 8, true).unwrap();
    used(&s, l, 1, 1, 8);
    assert_eq!(q.pop_used().unwrap().unwrap().id, 1);
    used(&s, l, 2, 0, 8);
    assert_eq!(q.pop_used().unwrap().unwrap().id, 0);
    q.submit(0, 8, false).unwrap();
    used(&s, l, 3, 0, 1);
    assert_eq!(q.pop_used(), Err(Error::Queue));
    assert_eq!(q.read_buffer(1, 0, Width::U16), Err(Error::Bounds));
}
#[test]
fn cpu_cannot_touch_inflight_buffers() {
    let (mut q, _, _) = queue();
    q.submit(0, 8, true).unwrap();
    assert_eq!(q.read_buffer(0, 0, Width::U16), Err(Error::Bounds));
    assert_eq!(q.write_buffer(0, 0, Width::U16, 3), Err(Error::Bounds));
    assert_eq!(q.submit(0, 8, true), Err(Error::Queue));
    assert_eq!(q.write_buffer(1, 7, Width::U16, 3), Err(Error::Bounds));
}

#[test]
fn notification_recheck_retains_racing_completion() {
    let (mut q, s, l) = queue();
    q.submit(0, 8, true).unwrap();
    used(&s, l, 1, 0, 8);
    {
        let mut state = s.borrow_mut();
        state.bytes[l.used+2..l.used+4].copy_from_slice(&0u16.to_le_bytes());
        state.complete_at_barrier = Some((l.used+2, 1));
        state.log.clear();
    }
    assert!(q.arm_notifications().unwrap(), "must observe completion racing with enable");
    assert_eq!(s.borrow().log, ["write", "notification-barrier", "read", "acquire"]);
    assert_eq!(q.read_buffer(0, 0, Width::U16), Err(Error::Bounds));
    assert!(q.arm_notifications().unwrap(), "recheck must not consume completion");
    assert_eq!(q.pop_used().unwrap().unwrap().id, 0);
    assert!(!q.arm_notifications().unwrap());
    assert_eq!(&s.borrow().bytes[l.available..l.available+2], &[0, 0]);
    q.suppress_notifications().unwrap();
    assert_eq!(&s.borrow().bytes[l.available..l.available+2], &[1, 0]);
}

#[test]
fn notification_failures_quarantine_without_further_access() {
    for failure in 0..4 {
        let (mut q, s, l) = queue();
        q.submit(0, 8, true).unwrap();
        match failure {
            0 | 3 => s.borrow_mut().fail_write = true,
            1 => s.borrow_mut().fail_read = true,
            _ => used(&s, l, 2, 0, 8), // impossible used-index advance
        }
        if failure == 3 { assert_eq!(q.suppress_notifications(), Err(Error::Backend)); }
        else { assert!(q.arm_notifications().is_err()); }
        s.borrow_mut().fail_write = false;
        s.borrow_mut().fail_read = false;
        s.borrow_mut().log.clear();
        assert_eq!(q.arm_notifications(), Err(Error::Queue));
        assert_eq!(q.suppress_notifications(), Err(Error::Queue));
        assert_eq!(q.pop_used(), Err(Error::Queue));
        assert_eq!(q.submit(1, 8, true), Err(Error::Queue));
        assert!(s.borrow().log.is_empty());
        drop(q);
        assert!(!s.borrow().dropped);
    }
}

#[test]
fn request_response_chain_owns_both_descriptors_until_head_completion() {
    let (mut q, s, l) = queue();
    q.submit_request(0, 8, 1, 4).unwrap();
    let snapshot = s.borrow().bytes.clone();
    let bytes = &snapshot;
    assert_eq!(u16::from_le_bytes(bytes[12..14].try_into().unwrap()), 1);
    assert_eq!(u16::from_le_bytes(bytes[14..16].try_into().unwrap()), 1);
    assert_eq!(u16::from_le_bytes(bytes[28..30].try_into().unwrap()), 2);
    assert_eq!(q.free_id(), Some(2));
    assert!(q.write_buffer(1, 0, Width::U32, 0).is_err());
    used(&s, l, 1, 0, 4);
    assert_eq!(q.pop_used().unwrap().unwrap().len, 4);
    assert_eq!(q.free_id(), Some(0));
    q.write_buffer(1, 0, Width::U32, 7).unwrap();
}

#[test]
fn request_chain_rejects_tail_completion_and_response_overrun() {
    for (id, len) in [(1, 4), (0, 5)] {
        let (mut q, s, l) = queue();
        q.submit_request(0, 8, 1, 4).unwrap();
        used(&s, l, 1, id, len);
        assert_eq!(q.pop_used(), Err(Error::Queue));
        assert!(q.write_buffer(0, 0, Width::U32, 0).is_err());
    }
}

#[test]
fn invalid_request_chain_does_not_publish() {
    let (mut q, s, _) = queue();
    for (head, tail, len) in [(0, 0, 4), (0, 4, 4), (0, 1, 0), (0, 1, 9)] {
        assert!(q.submit_request(head, 8, tail, len).is_err());
    }
    assert!(!s.borrow().log.contains(&"publish"));
    q.submit(1, 8, true).unwrap();
    assert!(q.submit_request(0, 8, 1, 4).is_err());
}

#[test]
fn failed_chain_publication_quarantines_both_buffers() {
    let (mut q, s, _) = queue();
    s.borrow_mut().fail_write = true;
    assert_eq!(q.submit_request(0, 8, 1, 4), Err(Error::Backend));
    s.borrow_mut().fail_write = false;
    assert_eq!(q.pop_used(), Err(Error::Queue));
    assert!(q.write_buffer(0, 0, Width::U32, 0).is_err());
    assert!(q.write_buffer(1, 0, Width::U32, 0).is_err());
    drop(q);
    assert!(!s.borrow().dropped);
}

#[test]
fn completed_chain_descriptors_can_be_reused_independently() {
    let (mut q, s, l) = queue();
    q.submit_request(0, 8, 1, 4).unwrap();
    used(&s, l, 1, 0, 4);
    q.pop_used().unwrap().unwrap();
    q.submit(0, 8, false).unwrap();
    q.submit(1, 8, true).unwrap();
    used(&s, l, 2, 1, 8);
    assert_eq!(q.pop_used().unwrap().unwrap().id, 1);
    used(&s, l, 3, 0, 0);
    assert_eq!(q.pop_used().unwrap().unwrap().id, 0);
}

#[test]
fn payload_copy_is_bounded_and_requires_returned_ownership() {
    let (mut q,s,l)=queue();
    q.write_payload(0,0,&[1,2,3,4,5,6,7,8]).unwrap();
    let mut bytes=[0;8];q.read_payload(0,0,&mut bytes).unwrap();
    assert_eq!(bytes,[1,2,3,4,5,6,7,8]);
    q.fill_payload(1,0,8,0x12345678).unwrap();
    q.read_payload(1,0,&mut bytes).unwrap();
    assert_eq!(bytes,[0x78,0x56,0x34,0x12,0x78,0x56,0x34,0x12]);
    for (id,offset,len) in [(4,0,4),(0,1,4),(0,0,3),(0,4,8),(0,usize::MAX-3,8)] {
        let before=s.borrow().bytes.clone();let calls=s.borrow().log.len();
        assert_eq!(q.read_payload(id,offset,&mut vec![0;len]),Err(Error::Bounds));
        assert_eq!(q.write_payload(id,offset,&vec![0;len]),Err(Error::Bounds));
        assert_eq!(q.fill_payload(id,offset,len,0),Err(Error::Bounds));
        assert_eq!(s.borrow().bytes,before);assert_eq!(s.borrow().log.len(),calls);
    }
    q.submit_request(0,8,1,8).unwrap();
    for id in [0,1] {
        assert_eq!(q.read_payload(id,0,&mut bytes),Err(Error::Bounds));
        assert_eq!(q.write_payload(id,0,&bytes),Err(Error::Bounds));
        assert_eq!(q.fill_payload(id,0,8,0),Err(Error::Bounds));
    }
    used(&s,l,1,0,8);q.pop_used().unwrap().unwrap();
    q.read_payload(1,0,&mut bytes).unwrap();
    assert_eq!(bytes,[0x78,0x56,0x34,0x12,0x78,0x56,0x34,0x12]);
}

#[test]
fn payload_backend_errors_propagate() {
    let (mut q,s,_)=queue();s.borrow_mut().fail_read=true;
    assert_eq!(q.read_payload(0,0,&mut [0;8]),Err(Error::Backend));
    s.borrow_mut().fail_write=true;
    assert_eq!(q.write_payload(0,0,&[0;8]),Err(Error::Backend));
    assert_eq!(q.fill_payload(0,0,8,0),Err(Error::Backend));
}
