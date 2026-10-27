mod support;
use aluminos_net::{Frame, FrameRef, FrameSink, NetworkDevice};
use aluminos_virtio::{Error, QueueMemory, Transport, Width, net::Driver, queue::Layout};
use std::{cell::RefCell, rc::Rc};
use support::*;

struct NetBackend(Backend, u64);
struct Scalars(Memory);
unsafe impl QueueMemory for Scalars {
    fn len(&self) -> usize {
        self.0.len()
    }
    fn address(&self) -> u64 {
        self.0.address()
    }
    fn read(&mut self, o: usize, w: Width) -> Result<u64, Error> {
        assert_ne!(w, Width::U8);
        self.0.read(o, w)
    }
    fn write(&mut self, o: usize, w: Width, v: u64) -> Result<(), Error> {
        assert_ne!(w, Width::U8);
        self.0.write(o, w, v)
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
}
unsafe impl Transport for NetBackend {
    type Memory = Scalars;
    fn config_read(&mut self, o: usize, w: Width) -> Result<u64, Error> {
        self.0.config_read(o, w)
    }
    fn bar_len(&self, b: u8) -> Option<u64> {
        self.0.bar_len(b)
    }
    fn bar_read(&mut self, b: u8, o: u64, w: Width) -> Result<u64, Error> {
        if o == 4 && read(&self.0.0.borrow().common, 0, Width::U32) == 0 {
            return Ok(self.1);
        }
        if (0x300..0x306).contains(&o) {
            return Ok([2, 0, 0, 0, 0, 1][(o - 0x300) as usize]);
        }
        self.0.bar_read(b, o, w)
    }
    fn bar_write(&mut self, b: u8, o: u64, w: Width, v: u64) -> Result<(), Error> {
        if o == 12 && read(&self.0.0.borrow().common, 8, Width::U32) == 0 {
            assert_eq!(v, 1 << 5);
        }
        if o == 0x102 {
            let mut m = self.0.0.borrow_mut();
            assert_eq!(m.log.borrow().last(), Some(&"barrier"));
            if m.fail_notify {
                return Err(Error::Backend);
            }
            m.notifications.push(v as u16);
            return Ok(());
        }
        self.0.bar_write(b, o, w, v)
    }
    fn allocate(&mut self, l: Layout) -> Result<Scalars, Error> {
        self.0.allocate(l).map(Scalars)
    }
    fn enable_dma(&mut self) -> Result<(), Error> {
        self.0.enable_dma()
    }
}
fn net_model() -> (NetBackend, Rc<RefCell<Model>>) {
    let (b, m) = model();
    write(&mut m.borrow_mut().cfg, 2, Width::U16, 0x1041);
    write(&mut m.borrow_mut().cfg, 0x88 + 12, Width::U32, 6);
    (NetBackend(b, 1 << 5), m)
}
fn receive(m: &mut Model, id: u16, bytes: &[u8], buffers: u16) {
    let (l, s) = &m.regions[0];
    let o = l.buffers + usize::from(id) * l.stride;
    {
        let mut s = s.borrow_mut();
        s.bytes[o..o + 12].fill(0);
        write(&mut s.bytes, o + 10, Width::U16, u64::from(buffers));
        s.bytes[o + 12..o + 12 + bytes.len()].copy_from_slice(bytes);
    }
    m.complete(0, u32::from(id), (12 + bytes.len()) as u32);
}
#[derive(Default)]
struct Sink(Vec<Frame>);
impl FrameSink for Sink {
    fn receive(&mut self, frame: FrameRef<'_>) {
        self.0.push(Frame::copy_from(frame));
    }
}
#[test]
fn modern_header_odd_frame_bounded_poll_and_tx_backpressure() {
    let (b, m) = net_model();
    let mut d = Driver::<_, 8>::initialize(b, 4).unwrap();
    assert_eq!(d.mac_address().0, [2, 0, 0, 0, 0, 1]);
    let bytes = [0x5a; 61];
    let f = FrameRef::new(&bytes).unwrap();
    for _ in 0..4 {
        d.transmit(f).unwrap();
    }
    assert_eq!(d.transmit(f), Err(aluminos_net::Error::Busy));
    {
        let m = m.borrow();
        let (l, s) = &m.regions[1];
        let s = s.borrow();
        assert_eq!(&s.bytes[l.buffers..l.buffers + 12], &[0; 12]);
        assert_eq!(&s.bytes[l.buffers + 12..l.buffers + 73], &bytes);
        assert_eq!(s.bytes[l.buffers + 73], 0);
        assert_eq!(read(&s.bytes, 8, Width::U32), 73);
    }
    let mut sink = Sink::default();
    receive(&mut m.borrow_mut(), 0, &bytes, 1);
    assert_eq!(d.poll(0, &mut sink).unwrap(), 0);
    assert_eq!(d.poll(1, &mut sink).unwrap(), 1);
    assert_eq!(sink.0[0].as_ref().bytes(), &bytes);
    m.borrow_mut().complete(1, 0, 0);
    assert_eq!(d.poll(1, &mut sink).unwrap(), 1);
    d.transmit(f).unwrap();
    let proof = d.shutdown(4).ok().unwrap();
    let parts = unsafe { proof.into_parts() };
    drop(parts);
    assert!(m.borrow().backend_dropped);
    assert!(m.borrow().regions.iter().all(|(_, s)| s.borrow().dropped));
}
#[test]
fn malformed_rx_tx_and_changed_configuration_fail_closed() {
    for fault in 0..7 {
        let (b, m) = net_model();
        let mut d = Driver::<_, 8>::initialize(b, 4).unwrap();
        match fault {
            0 => m.borrow_mut().complete(0, 0, 11),
            1 => receive(&mut m.borrow_mut(), 0, &[0; 60], 2),
            2 => m.borrow_mut().complete(0, 99, 72),
            3 => m.borrow_mut().complete(0, 0, 1527),
            4 => {
                d.transmit(FrameRef::new(&[0; 60]).unwrap()).unwrap();
                m.borrow_mut().complete(1, 0, 1);
            }
            5 => m.borrow_mut().generation = 1,
            _ => {
                receive(&mut m.borrow_mut(), 0, &[0; 60], 1);
                let m = m.borrow();
                let (l, s) = &m.regions[0];
                s.borrow_mut().bytes[l.buffers] = 1;
            }
        }
        assert!(d.poll(8, &mut Sink::default()).is_err(), "fault {fault}");
        assert!(d.poll(8, &mut Sink::default()).is_err());
        drop(d);
        assert!(!m.borrow().backend_dropped);
        assert!(m.borrow().regions.iter().all(|(_, s)| !s.borrow().dropped));
    }
}
#[test]
fn strict_device_minimum_configuration_and_init_quarantine() {
    for fault in 0..7 {
        let (mut b, m) = net_model();
        match fault {
            0 => write(&mut m.borrow_mut().cfg, 2, Width::U16, 0x1052),
            1 => write(&mut m.borrow_mut().cfg, 0x88 + 12, Width::U32, 5),
            2 => m.borrow_mut().version = false,
            3 => m.borrow_mut().fail_allocation = Some(1),
            4 => m.borrow_mut().generation_unstable = true,
            5 => m.borrow_mut().reject_features = true,
            _ => b.1 = 0,
        }
        assert!(Driver::<_, 8>::initialize(b, 4).is_err(), "fault {fault}");
        assert!(!m.borrow().backend_dropped);
        assert!(m.borrow().regions.iter().all(|(_, s)| !s.borrow().dropped));
    }
}
#[test]
fn full_sized_frame_refill_and_failed_reset_retain_owners() {
    let (b, m) = net_model();
    let mut d = Driver::<_, 8>::initialize(b, 4).unwrap();
    let mut sink = Sink::default();
    let bytes = [0xa5; 1514];
    for _ in 0..20 {
        receive(&mut m.borrow_mut(), 0, &bytes, 1);
        assert_eq!(d.poll(usize::MAX, &mut sink).unwrap(), 1);
    }
    assert_eq!(sink.0.last().unwrap().as_ref().bytes(), &bytes);
    d.transmit(FrameRef::new(&bytes).unwrap()).unwrap();
    m.borrow_mut().reset_stuck = true;
    let (e, d) = d.shutdown(2).err().unwrap();
    assert_eq!(e, Error::ResetTimeout);
    assert!(!m.borrow().backend_dropped);
    m.borrow_mut().reset_stuck = false;
    let parts = unsafe { d.shutdown(2).ok().unwrap().into_parts() };
    drop(parts);
    assert!(m.borrow().backend_dropped);
}
#[test]
fn doorbell_failure_quarantines_and_frame_bounds_are_typed() {
    assert!(FrameRef::new(&[0; 13]).is_err());
    assert!(FrameRef::new(&[0; 1515]).is_err());
    let (b, m) = net_model();
    let mut d = Driver::<_, 8>::initialize(b, 4).unwrap();
    m.borrow_mut().fail_notify = true;
    assert!(d.transmit(FrameRef::new(&[0; 60]).unwrap()).is_err());
    assert!(d.poll(0, &mut Sink::default()).is_err());
    drop(d);
    assert!(!m.borrow().backend_dropped);
    assert!(m.borrow().regions.iter().all(|(_, s)| !s.borrow().dropped));
}
#[test]
fn input_constructor_still_requires_input_identity_and_136_bytes() {
    for (device, length) in [(0x1041, 136), (0x1052, 135)] {
        let (b, m) = model();
        write(&mut m.borrow_mut().cfg, 2, Width::U16, device);
        write(&mut m.borrow_mut().cfg, 0x88 + 12, Width::U32, length);
        assert!(aluminos_virtio::pci::Modern::discover(b).is_err());
        assert!(!m.borrow().backend_dropped);
    }
}
