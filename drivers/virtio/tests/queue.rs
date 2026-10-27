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
        let s = self.0.borrow();
        let mut b = [0; 8];
        b[..width.bytes()].copy_from_slice(&s.bytes[offset..offset + width.bytes()]);
        Ok(u64::from_le_bytes(b))
    }
    fn write(&mut self, offset: usize, width: Width, value: u64) -> Result<(), Error> {
        let mut s = self.0.borrow_mut();
        s.log.push("write");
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
        used(&s, l, n as u16, 0, 8);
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
