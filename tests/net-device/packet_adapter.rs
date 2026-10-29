//! Shared native scalar access composed with the real split queue packet buffers.
#[path = "../../kernel/src/virtio_device.rs"]
mod adapter;
#[path = "../../drivers/virtio/tests/support/mod.rs"]
mod support;
use aluminos_virtio::{
    Error, QueueMemory, Transport, Width,
    queue::{Layout, SplitQueue},
};
struct Scalars(support::Memory);
unsafe impl QueueMemory for Scalars {
    fn len(&self) -> usize {
        self.0.len()
    }
    fn address(&self) -> u64 {
        self.0.address()
    }
    fn read(&mut self, o: usize, w: Width) -> Result<u64, Error> {
        adapter::queue_read(o, w, self.len(), |offset| {
            self.0.read(offset, Width::U16).map(|v| v as u16)
        })
    }
    fn write(&mut self, o: usize, w: Width, v: u64) -> Result<(), Error> {
        adapter::queue_write(o, w, self.len(), v, |offset, value| {
            self.0.write(offset, Width::U16, u64::from(value))
        })
    }
    fn publish(&mut self) {
        self.0.publish()
    }
    fn acquire(&mut self) {
        self.0.acquire()
    }
    fn before_doorbell(&mut self) {
        self.0.before_doorbell()
    }
    fn notification_barrier(&mut self) {
        self.0.notification_barrier()
    }
}
#[test]
fn native_scalar_packet_copy_excludes_padding_and_obeys_live_ownership() {
    let (mut backend, model) = support::model();
    let layout = Layout::new(4, 1528).unwrap();
    let memory = Scalars(backend.allocate(layout).unwrap());
    let mut queue = SplitQueue::<_, 4>::new(memory, layout).unwrap();
    let frame = [0x5a; 61];
    for (i, pair) in frame.chunks(2).enumerate() {
        let word = u16::from_le_bytes([pair[0], *pair.get(1).unwrap_or(&0)]);
        queue
            .write_buffer(0, 12 + i * 2, Width::U16, u64::from(word))
            .unwrap();
    }
    queue.submit(0, 73, false).unwrap();
    assert!(queue.read_buffer(0, 12, Width::U16).is_err());
    assert!(queue.write_buffer(0, 12, Width::U16, 0).is_err());
    {
        let m = model.borrow();
        let s = m.regions[0].1.borrow();
        assert_eq!(support::read(&s.bytes, 8, Width::U32), 73);
        assert_eq!(&s.bytes[layout.buffers + 12..layout.buffers + 73], &frame);
        assert_eq!(s.bytes[layout.buffers + 73], 0);
    }
    model.borrow_mut().complete(0, 0, 0);
    assert_eq!(queue.pop_used().unwrap().unwrap().len, 0);
    assert_eq!(queue.read_buffer(0, 72, Width::U16).unwrap(), 0x5a);
    assert!(queue.read_buffer(0, 73, Width::U8).is_err());
    drop(queue);
    assert!(!model.borrow().regions[0].1.borrow().dropped);
}
