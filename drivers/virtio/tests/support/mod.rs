#![allow(dead_code)]
use aluminos_virtio::{Error, QueueMemory, Transport, Width, queue::Layout};
use std::{cell::RefCell, rc::Rc};
#[derive(Default)]
pub struct Storage {
    pub bytes: Vec<u8>,
    pub dropped: bool,
}
pub struct Memory {
    pub storage: Rc<RefCell<Storage>>,
    pub address: u64,
    pub log: Rc<RefCell<Vec<&'static str>>>,
}
impl Drop for Memory {
    fn drop(&mut self) {
        self.storage.borrow_mut().dropped = true;
    }
}
unsafe impl QueueMemory for Memory {
    fn len(&self) -> usize {
        self.storage.borrow().bytes.len()
    }
    fn address(&self) -> u64 {
        self.address
    }
    fn read(&mut self, o: usize, w: Width) -> Result<u64, Error> {
        self.log.borrow_mut().push("read");
        Ok(read(&self.storage.borrow().bytes, o, w))
    }
    fn write(&mut self, o: usize, w: Width, v: u64) -> Result<(), Error> {
        self.log.borrow_mut().push("write");
        write(&mut self.storage.borrow_mut().bytes, o, w, v);
        Ok(())
    }
    fn publish(&mut self) {
        self.log.borrow_mut().push("publish");
    }
    fn acquire(&mut self) {
        self.log.borrow_mut().push("acquire");
    }
    fn before_doorbell(&mut self) {
        self.log.borrow_mut().push("barrier");
    }
    fn notification_barrier(&mut self) {
        self.log.borrow_mut().push("notification-barrier");
    }
}
pub fn read(b: &[u8], o: usize, w: Width) -> u64 {
    let mut a = [0; 8];
    a[..w.bytes()].copy_from_slice(&b[o..o + w.bytes()]);
    u64::from_le_bytes(a)
}
pub fn write(b: &mut [u8], o: usize, w: Width, v: u64) {
    b[o..o + w.bytes()].copy_from_slice(&v.to_le_bytes()[..w.bytes()]);
}
#[derive(Default)]
pub struct Queue {
    pub size: u16,
    pub enabled: bool,
    pub addresses: [u64; 3],
    pub consumed: u16,
    pub used: u16,
    pub notify_off: u16,
    pub vector: u16,
}
pub struct Model {
    pub cfg: [u8; 256],
    pub common: [u8; 56],
    pub queues: [Queue; 2],
    pub selected: usize,
    pub regions: Vec<(Layout, Rc<RefCell<Storage>>)>,
    pub log: Rc<RefCell<Vec<&'static str>>>,
    pub status: u8,
    pub status_log: Vec<u8>,
    pub device_select: u8,
    pub subselect: u8,
    pub config: Vec<(u8, u8, Vec<u8>)>,
    pub version: bool,
    pub reset_stuck: bool,
    pub reject_features: bool,
    pub fail_allocation: Option<usize>,
    pub fail_notify: bool,
    pub generation: u8,
    pub generation_unstable: bool,
    pub isr: u8,
    pub backend_dropped: bool,
    pub dma: bool,
    pub notifications: Vec<u16>,
    pub led_events: Vec<(u16, u16, u32)>,
    pub reject_vector: Option<u16>,
    pub vector_writes: Vec<(u16, u16)>,
}
pub struct Backend(pub Rc<RefCell<Model>>);
impl Drop for Backend {
    fn drop(&mut self) {
        self.0.borrow_mut().backend_dropped = true;
    }
}
fn bitmap(codes: &[u16]) -> Vec<u8> {
    let mut b = vec![0; 128];
    for c in codes {
        b[usize::from(*c) / 8] |= 1 << (*c % 8);
    }
    b
}
pub fn model() -> (Backend, Rc<RefCell<Model>>) {
    let mut m = Model {
        cfg: [0; 256],
        common: [0; 56],
        queues: [
            Queue {
                size: 8,
                ..Queue::default()
            },
            Queue {
                size: 4,
                notify_off: 1,
                ..Queue::default()
            },
        ],
        selected: 0,
        regions: vec![],
        log: Rc::default(),
        status: 0,
        status_log: vec![],
        device_select: 0,
        subselect: 0,
        config: vec![],
        version: true,
        reset_stuck: false,
        reject_features: false,
        fail_allocation: None,
        fail_notify: false,
        generation: 0,
        generation_unstable: false,
        isr: 0,
        backend_dropped: false,
        dma: false,
        notifications: vec![],
        led_events: vec![],
        reject_vector: None,
        vector_writes: vec![],
    };
    write(&mut m.cfg, 0, Width::U16, 0x1af4);
    write(&mut m.cfg, 2, Width::U16, 0x1052);
    write(&mut m.cfg, 6, Width::U16, 0x10);
    m.cfg[0x34] = 0x40;
    for (i, (offset, length)) in [(0u64, 56u64), (0x100, 4), (0x200, 1), (0x300, 136)]
        .into_iter()
        .enumerate()
    {
        let p = 0x40 + i * 24;
        m.cfg[p] = 9;
        m.cfg[p + 1] = if i < 3 { (p + 24) as u8 } else { 0 };
        m.cfg[p + 2] = if i == 1 { 20 } else { 16 };
        m.cfg[p + 3] = (i + 1) as u8;
        write(&mut m.cfg, p + 8, Width::U32, offset);
        write(&mut m.cfg, p + 12, Width::U32, length);
        if i == 1 {
            write(&mut m.cfg, p + 16, Width::U32, 2);
        }
    }
    m.config.push((0x11, 1, bitmap(&[30, 42, 272])));
    m.config.push((0x11, 0x11, bitmap(&[0, 1, 2])));
    m.config.push((0x11, 3, bitmap(&[0, 1])));
    for axis in 0..2 {
        let mut bounds = vec![0; 20];
        bounds[..4].copy_from_slice(&(-100i32).to_le_bytes());
        bounds[4..8].copy_from_slice(&100i32.to_le_bytes());
        m.config.push((0x12, axis, bounds));
    }
    let m = Rc::new(RefCell::new(m));
    (Backend(m.clone()), m)
}
unsafe impl Transport for Backend {
    type Memory = Memory;
    fn config_read(&mut self, o: usize, w: Width) -> Result<u64, Error> {
        Ok(read(&self.0.borrow().cfg, o, w))
    }
    fn bar_len(&self, b: u8) -> Option<u64> {
        if b == 0 { Some(0x400) } else { None }
    }
    fn bar_read(&mut self, b: u8, o: u64, w: Width) -> Result<u64, Error> {
        assert_eq!(b, 0);
        let mut m = self.0.borrow_mut();
        let q = m.selected;
        Ok(match o {
            4 => {
                if read(&m.common, 0, Width::U32) == 1 {
                    u64::from(m.version)
                } else {
                    0
                }
            }
            18 => 2,
            20 => u64::from(m.status),
            21 => {
                if m.generation_unstable {
                    m.generation = m.generation.wrapping_add(1);
                }
                u64::from(m.generation)
            }
            24 => u64::from(m.queues[q].size),
            26 => u64::from(m.queues[q].vector),
            28 => u64::from(m.queues[q].enabled),
            30 => u64::from(m.queues[q].notify_off),
            0x200 => {
                let v = m.isr;
                m.isr = 0;
                u64::from(v)
            }
            0x302 => m
                .config
                .iter()
                .find(|(s, sub, _)| *s == m.device_select && *sub == m.subselect)
                .map_or(0, |(_, _, v)| v.len() as u64),
            0x308..=0x387 => m
                .config
                .iter()
                .find(|(s, sub, _)| *s == m.device_select && *sub == m.subselect)
                .map_or(0, |(_, _, v)| u64::from(v[(o - 0x308) as usize])),
            _ => read(&m.common, o as usize, w),
        })
    }
    fn bar_write(&mut self, b: u8, o: u64, w: Width, v: u64) -> Result<(), Error> {
        assert_eq!(b, 0);
        let mut m = self.0.borrow_mut();
        let q = m.selected;
        match o {
            20 => {
                m.status_log.push(v as u8);
                m.status = if v == 0 && m.reset_stuck {
                    1
                } else if v == 11 && m.reject_features {
                    3
                } else {
                    v as u8
                };
                if v == 0 && !m.reset_stuck {
                    for q in &mut m.queues {
                        q.enabled = false;
                    }
                }
            }
            22 => m.selected = v as usize,
            24 => m.queues[q].size = v as u16,
            16 | 26 => {
                let event = if o == 16 { u16::MAX } else { q as u16 };
                m.vector_writes.push((event, v as u16));
                let value = if m.reject_vector == Some(event) && v != 0xffff { 0xffff } else { v };
                if o == 16 { write(&mut m.common, 16, w, value); }
                else { m.queues[q].vector = value as u16; }
            }
            28 => {
                assert!(m.dma);
                m.queues[q].enabled = v == 1;
            }
            32 | 40 | 48 => m.queues[q].addresses[((o - 32) / 8) as usize] = v,
            36 | 44 | 52 => m.queues[q].addresses[((o - 36) / 8) as usize] |= v << 32,
            0x100 | 0x102 => {
                assert_eq!(m.status, 15);
                assert_eq!(m.log.borrow().last(), Some(&"barrier"));
                m.log.borrow_mut().push("notify");
                if m.fail_notify {
                    return Err(Error::Backend);
                }
                m.notifications.push(v as u16);
                if v == 1 {
                    m.consume_status();
                }
            }
            0x300 => m.device_select = v as u8,
            0x301 => m.subselect = v as u8,
            _ => write(&mut m.common, o as usize, w, v),
        }
        Ok(())
    }
    fn allocate(&mut self, l: Layout) -> Result<Memory, Error> {
        let mut m = self.0.borrow_mut();
        let n = m.regions.len();
        if m.fail_allocation == Some(n) {
            return Err(Error::Backend);
        }
        let storage = Rc::new(RefCell::new(Storage {
            bytes: vec![0; l.bytes],
            dropped: false,
        }));
        m.regions.push((l, storage.clone()));
        Ok(Memory {
            storage,
            address: 0x10000 + (n as u64) * 0x10000,
            log: m.log.clone(),
        })
    }
    fn enable_dma(&mut self) -> Result<(), Error> {
        let mut m = self.0.borrow_mut();
        assert_eq!(m.status, 11);
        assert_eq!(read(&m.common, 8, Width::U32), 1);
        assert_eq!(read(&m.common, 12, Width::U32), 1);
        m.dma = true;
        Ok(())
    }
}
impl Model {
    fn descriptor(&mut self, qi: usize) -> (u16, usize) {
        let (l, storage) = &self.regions[qi];
        let b = storage.borrow();
        let q = &mut self.queues[qi];
        assert!(q.enabled);
        assert_ne!(
            read(&b.bytes, l.available + 2, Width::U16) as u16,
            q.consumed,
            "eventq exhausted"
        );
        assert_eq!(
            q.addresses,
            [
                0x10000 + qi as u64 * 0x10000,
                0x10000 + qi as u64 * 0x10000 + l.available as u64,
                0x10000 + qi as u64 * 0x10000 + l.used as u64
            ]
        );
        assert_eq!(read(&b.bytes, l.available, Width::U16), 1);
        let id = read(
            &b.bytes,
            l.available + 4 + usize::from(q.consumed % l.size) * 2,
            Width::U16,
        ) as u16;
        let d = usize::from(id) * 16;
        let address = read(&b.bytes, d, Width::U32) | (read(&b.bytes, d + 4, Width::U32) << 32);
        assert_eq!(read(&b.bytes, d + 8, Width::U32), 8);
        assert_eq!(
            read(&b.bytes, d + 12, Width::U16),
            if qi == 0 { 2 } else { 0 }
        );
        q.consumed = q.consumed.wrapping_add(1);
        (id, (address - (0x10000 + qi as u64 * 0x10000)) as usize)
    }
    pub fn complete(&mut self, qi: usize, id: u32, len: u32) {
        let (l, s) = &self.regions[qi];
        let mut b = s.borrow_mut();
        let q = &mut self.queues[qi];
        let o = l.used + 4 + usize::from(q.used % l.size) * 8;
        write(&mut b.bytes, o, Width::U32, u64::from(id));
        write(&mut b.bytes, o + 4, Width::U32, u64::from(len));
        q.used = q.used.wrapping_add(1);
        write(&mut b.bytes, l.used + 2, Width::U16, u64::from(q.used));
    }
    pub fn event(&mut self, kind: u16, code: u16, value: i32) {
        let (id, o) = self.descriptor(0);
        {
            let mut s = self.regions[0].1.borrow_mut();
            write(&mut s.bytes, o, Width::U16, u64::from(kind));
            write(&mut s.bytes, o + 2, Width::U16, u64::from(code));
            write(&mut s.bytes, o + 4, Width::U32, value as u32 as u64);
        }
        self.complete(0, u32::from(id), 8);
    }
    fn consume_status(&mut self) {
        let (id, o) = self.descriptor(1);
        {
            let s = self.regions[1].1.borrow();
            self.led_events.push((
                read(&s.bytes, o, Width::U16) as u16,
                read(&s.bytes, o + 2, Width::U16) as u16,
                read(&s.bytes, o + 4, Width::U32) as u32,
            ));
        }
        self.complete(1, u32::from(id), 0);
    }
}
