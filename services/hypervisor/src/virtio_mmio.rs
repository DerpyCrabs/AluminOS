//! Modern MMIO transport, direct split rings only. Service with the vCPU stopped.
pub use crate::guest_memory::GuestMemory;
use crate::{
    guest_memory::MemoryError,
    virtqueue::{DescFlags, DescriptorChain, QueueError, VirtqDesc},
};
use alloc::vec::Vec;
const QUEUE_MAX: u32 = 256;
#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Memory(MemoryError),
    Chain(QueueError),
    Layout,
}
impl From<MemoryError> for Error {
    fn from(e: MemoryError) -> Self {
        Self::Memory(e)
    }
}
pub trait SectorIo {
    fn sectors(&self) -> u64;
    fn read_sector(&mut self, sector: u64, data: &mut [u8; 512]) -> bool;
    fn write_sector(&mut self, sector: u64, data: &[u8; 512]) -> bool;
}
impl SectorIo for &mut [u8] {
    fn sectors(&self) -> u64 {
        (self.len() / 512) as u64
    }

    fn read_sector(&mut self, sector: u64, data: &mut [u8; 512]) -> bool {
        if sector >= self.sectors() {
            return false;
        }
        let start = sector as usize * 512;
        data.copy_from_slice(&self[start..start + 512]);
        true
    }

    fn write_sector(&mut self, sector: u64, data: &[u8; 512]) -> bool {
        if sector >= self.sectors() {
            return false;
        }
        let start = sector as usize * 512;
        self[start..start + 512].copy_from_slice(data);
        true
    }
}

pub trait ConsoleIo {
    fn transmit(&mut self, data: &[u8]);
    /// Return bytes received, or zero when no input is available.
    fn receive(&mut self, data: &mut [u8]) -> usize;
}
pub struct Block<B>(pub B);
pub struct Console<C>(pub C);
pub trait Device {
    const ID: u32;
    const QUEUES: usize;
    fn config(&self, _offset: u32) -> u32 {
        0
    }
    /// None leaves an empty receive request pending for host input.
    fn process<M: GuestMemory + ?Sized>(
        &mut self,
        queue: u32,
        memory: &mut M,
        chain: &DescriptorChain,
    ) -> Result<Option<u32>, Error>;
}
struct Stream<'a> {
    descs: &'a [VirtqDesc],
    offset: u32,
    remaining: u64,
}
impl<'a> Stream<'a> {
    fn new(descs: &'a [VirtqDesc]) -> Self {
        Self {
            descs,
            offset: 0,
            remaining: descs.iter().map(|d| u64::from(d.len)).sum(),
        }
    }
    fn piece(&mut self, max: usize) -> Result<(u64, usize), Error> {
        while let Some(d) = self.descs.first() {
            if self.offset == d.len {
                self.descs = &self.descs[1..];
                self.offset = 0;
                continue;
            }
            let n = max.min((d.len - self.offset) as usize);
            let addr = d
                .addr
                .checked_add(u64::from(self.offset))
                .ok_or(Error::Layout)?;
            self.offset += n as u32;
            self.remaining -= n as u64;
            return Ok((addr, n));
        }
        Err(Error::Layout)
    }
    fn read<M: GuestMemory + ?Sized>(&mut self, m: &M, mut dst: &mut [u8]) -> Result<(), Error> {
        while !dst.is_empty() {
            let (a, n) = self.piece(dst.len())?;
            m.read(a, &mut dst[..n])?;
            dst = &mut dst[n..];
        }
        Ok(())
    }
    fn write<M: GuestMemory + ?Sized>(&mut self, m: &mut M, mut src: &[u8]) -> Result<(), Error> {
        while !src.is_empty() {
            let (a, n) = self.piece(src.len())?;
            m.write(a, &src[..n])?;
            src = &src[n..];
        }
        Ok(())
    }
}
impl<B: SectorIo> Device for Block<B> {
    const ID: u32 = 2;
    const QUEUES: usize = 1;
    fn config(&self, offset: u32) -> u32 {
        match offset {
            0 => self.0.sectors() as u32,
            4 => (self.0.sectors() >> 32) as u32,
            _ => 0,
        }
    }
    fn process<M: GuestMemory + ?Sized>(
        &mut self,
        _queue: u32,
        m: &mut M,
        c: &DescriptorChain,
    ) -> Result<Option<u32>, Error> {
        let mut input = Stream::new(&c.readable);
        let mut output = Stream::new(&c.writable);
        let last = c
            .writable
            .iter()
            .rev()
            .find(|d| d.len > 0)
            .ok_or(Error::Layout)?;
        let status_addr = last
            .addr
            .checked_add(u64::from(last.len - 1))
            .ok_or(Error::Layout)?;
        let mut header = [0; 16];
        input.read(m, &mut header)?;
        let op = u32::from_le_bytes(header[..4].try_into().unwrap());
        let start = u64::from_le_bytes(header[8..].try_into().unwrap());
        let len = if op == 0 {
            output.remaining - 1
        } else {
            input.remaining
        };
        let mut status = 0;
        let mut written = 1;
        if op > 1 {
            status = 2;
        } else if len % 512 != 0
            || len >= u64::from(u32::MAX)
            || (op == 0 && input.remaining != 0)
            || (op == 1 && output.remaining != 1)
            || start
                .checked_add(len / 512)
                .is_none_or(|end| end > self.0.sectors())
        {
            status = 1;
        } else {
            let mut sector = [0; 512];
            for i in 0..len / 512 {
                if op == 0 {
                    if !self.0.read_sector(start + i, &mut sector) {
                        status = 1;
                        break;
                    }
                    output.write(m, &sector)?;
                    written += 512;
                } else {
                    input.read(m, &mut sector)?;
                    if !self.0.write_sector(start + i, &sector) {
                        status = 1;
                        break;
                    }
                }
            }
        }
        m.write(status_addr, &[status])?;
        Ok(Some(written))
    }
}
impl<C: ConsoleIo> Device for Console<C> {
    const ID: u32 = 3;
    const QUEUES: usize = 2;
    fn process<M: GuestMemory + ?Sized>(
        &mut self,
        queue: u32,
        m: &mut M,
        c: &DescriptorChain,
    ) -> Result<Option<u32>, Error> {
        let mut buf = [0; 512];
        if queue == 1 && c.writable.is_empty() {
            let mut input = Stream::new(&c.readable);
            while input.remaining > 0 {
                let n = input.remaining.min(512) as usize;
                input.read(m, &mut buf[..n])?;
                self.0.transmit(&buf[..n]);
            }
            return Ok(Some(0));
        }
        if queue != 0 || !c.readable.is_empty() {
            return Err(Error::Layout);
        }
        let mut output = Stream::new(&c.writable);
        let capacity = output.remaining.min(512) as usize;
        let n = self.0.receive(&mut buf[..capacity]);
        if n > capacity {
            return Err(Error::Layout);
        }
        if n == 0 {
            return Ok(None);
        }
        output.write(m, &buf[..n])?;
        Ok(Some(n as u32))
    }
}

#[derive(Default, Clone, Copy)]
struct Queue {
    size: u16,
    desc: u64,
    avail: u64,
    used: u64,
    ready: bool,
    next: u16,
    published: u16,
}
pub struct VirtioMmio<D> {
    pub device: D,
    queues: Vec<Queue>,
    selected: u32,
    dev_sel: u32,
    drv_sel: u32,
    features: [u32; 2],
    status: u32,
    irq: u32,
}
impl<D: Device> VirtioMmio<D> {
    pub fn new(device: D) -> Self {
        Self {
            device,
            queues: alloc::vec![Queue::default();D::QUEUES],
            selected: 0,
            dev_sel: 0,
            drv_sel: 0,
            features: [0; 2],
            status: 0,
            irq: 0,
        }
    }
    pub fn irq_pending(&self) -> bool {
        self.irq != 0
    }
    pub fn read(&self, offset: u32) -> u32 {
        let q = self.queues.get(self.selected as usize);
        match offset {
            0 => 0x74726976,
            4 => 2,
            8 => D::ID,
            12 => 0x414c554d,
            0x10 => u32::from(self.dev_sel == 1),
            0x34 => {
                if q.is_some() {
                    QUEUE_MAX
                } else {
                    0
                }
            }
            0x44 => u32::from(q.is_some_and(|q| q.ready)),
            0x60 => self.irq,
            0x70 => self.status,
            0x100.. => self.device.config(offset - 0x100),
            _ => 0,
        }
    }
    /// QueueNotify services available descriptors synchronously. A malformed queue
    /// sets DEVICE_NEEDS_RESET and raises a configuration interrupt.
    pub fn write<M: GuestMemory + ?Sized>(
        &mut self,
        offset: u32,
        value: u32,
        m: &mut M,
    ) -> Result<(), Error> {
        match offset {
            0x14 => self.dev_sel = value,
            0x24 => self.drv_sel = value,
            0x20 if self.status & 8 == 0 => {
                if let Some(word) = self.features.get_mut(self.drv_sel as usize) {
                    *word = value;
                }
            }
            0x30 => self.selected = value,
            0x50 => return self.service(value, m),
            0x64 => self.irq &= !value,
            0x70 if value == 0 => {
                self.queues.fill(Queue::default());
                self.features = [0; 2];
                self.selected = 0;
                self.drv_sel = 0;
                self.dev_sel = 0;
                self.status = 0;
                self.irq = 0;
            }
            0x70 => {
                self.status |= value & 0x8f;
                if self.features != [0, 1] || self.status & 3 != 3 {
                    self.status &= !8;
                }
                if self.status & 8 == 0 {
                    self.status &= !4;
                }
            }
            _ => {
                if let Some(q) = self.queues.get_mut(self.selected as usize) {
                    if offset == 0x44 {
                        q.ready = value == 1
                            && q.size != 0
                            && q.desc % 16 == 0
                            && q.avail % 2 == 0
                            && q.used % 4 == 0;
                    } else if !q.ready {
                        match offset {
                            0x38 => {
                                q.size = if value.is_power_of_two() && value <= QUEUE_MAX {
                                    value as u16
                                } else {
                                    0
                                }
                            }
                            0x80 | 0x84 | 0x90 | 0x94 | 0xa0 | 0xa4 => {
                                let address = match offset & 0xf0 {
                                    0x80 => &mut q.desc,
                                    0x90 => &mut q.avail,
                                    _ => &mut q.used,
                                };
                                let shift = (offset & 4) * 8;
                                *address =
                                    *address & !(0xffffffff << shift) | u64::from(value) << shift;
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
        Ok(())
    }
    pub fn service<M: GuestMemory + ?Sized>(&mut self, index: u32, m: &mut M) -> Result<(), Error> {
        if self.status & 0xcf != 15 {
            return Ok(());
        }
        let Some(q) = self.queues.get_mut(index as usize).filter(|q| q.ready) else {
            return Ok(());
        };
        let result = drain(q, index, m, &mut self.device, &mut self.irq);
        if result.is_err() {
            self.status |= 64;
            self.irq |= 2;
        }
        result
    }
}
fn read16<M: GuestMemory + ?Sized>(m: &M, a: u64) -> Result<u16, Error> {
    let mut b = [0; 2];
    m.read(a, &mut b)?;
    Ok(u16::from_le_bytes(b))
}
fn drain<M: GuestMemory + ?Sized, D: Device>(
    q: &mut Queue,
    index: u32,
    m: &mut M,
    device: &mut D,
    irq: &mut u32,
) -> Result<(), Error> {
    let size = u64::from(q.size);
    m.check(q.desc, size * 16, false)?;
    m.check(q.avail, 4 + size * 2, false)?;
    m.check(q.used, 4 + size * 8, true)?;
    let end = read16(m, q.avail + 2)?;
    if end.wrapping_sub(q.next) > q.size {
        return Err(Error::Layout);
    }
    if end == q.next {
        return Ok(());
    }
    let mut table = Vec::with_capacity(q.size as usize);
    for i in 0..size {
        let mut b = [0; 16];
        m.read(q.desc + i * 16, &mut b)?;
        table.push(VirtqDesc {
            addr: u64::from_le_bytes(b[..8].try_into().unwrap()),
            len: u32::from_le_bytes(b[8..12].try_into().unwrap()),
            flags: DescFlags(u16::from_le_bytes(b[12..14].try_into().unwrap())),
            next: u16::from_le_bytes(b[14..].try_into().unwrap()),
        });
    }
    while q.next != end {
        let head = read16(m, q.avail + 4 + 2 * u64::from(q.next % q.size))?;
        let chain = DescriptorChain::walk_checked(&table, head, |a, n, w| m.check(a, n, w))
            .map_err(Error::Chain)?;
        let Some(written) = device.process(index, m, &chain)? else {
            break;
        };
        let at = q.used + 4 + 8 * u64::from(q.published % q.size);
        m.write(at, &u32::from(head).to_le_bytes())?;
        m.write(at + 4, &written.to_le_bytes())?;
        let published = q.published.wrapping_add(1);
        m.write(q.used + 2, &published.to_le_bytes())?;
        q.published = published;
        q.next = q.next.wrapping_add(1);
        if read16(m, q.avail)? & 1 == 0 {
            *irq |= 1;
        }
    }
    Ok(())
}
