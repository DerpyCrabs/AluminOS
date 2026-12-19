//! Modern MMIO transport, direct split rings only. Service with the vCPU stopped.
pub use crate::guest_memory::GuestMemory;
use crate::{
    guest_memory::MemoryError,
    hv_ffi::{Vm, hv_mmio_read, hv_mmio_write, hv_resume},
    virtqueue::{DescFlags, DescriptorChain, QueueError},
};
use alloc::{vec, vec::Vec};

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
    #[doc(hidden)]
    fn sector_io(&mut self) -> Option<&mut dyn SectorIo> {
        None
    }
    #[doc(hidden)]
    fn console_io(&mut self) -> Option<&mut dyn ConsoleIo> {
        None
    }
    /// None leaves an empty receive request pending for host input.
    fn process<M: GuestMemory + ?Sized>(
        &mut self,
        queue: u32,
        memory: &mut M,
        chain: &DescriptorChain,
    ) -> Result<Option<u32>, Error>;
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
    fn sector_io(&mut self) -> Option<&mut dyn SectorIo> {
        Some(&mut self.0)
    }
    fn process<M: GuestMemory + ?Sized>(
        &mut self,
        _queue: u32,
        m: &mut M,
        c: &DescriptorChain,
    ) -> Result<Option<u32>, Error> {
        process_chain(self, 0, m, c)
    }
}
impl<C: ConsoleIo> Device for Console<C> {
    const ID: u32 = 3;
    const QUEUES: usize = 2;

    fn console_io(&mut self) -> Option<&mut dyn ConsoleIo> {
        Some(&mut self.0)
    }
    fn process<M: GuestMemory + ?Sized>(
        &mut self,
        queue: u32,
        m: &mut M,
        c: &DescriptorChain,
    ) -> Result<Option<u32>, Error> {
        process_chain(self, queue, m, c)
    }
}

pub struct VirtioMmio<D> {
    pub device: D,
    vm: Vm,
}

fn open<D: Device>(device: &D) -> Vm {
    let sectors = u64::from(device.config(0)) | u64::from(device.config(4)) << 32;
    Vm::new(sectors)
}

impl<D: Device> VirtioMmio<D> {
    pub fn new(device: D) -> Self {
        Self {
            vm: open(&device),
            device,
        }
    }
    pub fn irq_pending(&self) -> bool {
        self.read(0x60) != 0
    }
    pub fn read(&self, offset: u32) -> u32 {
        hv_mmio_read(self.vm.id(), D::ID, offset).value as u32
    }
    /// QueueNotify services available descriptors synchronously. A malformed queue
    /// sets DEVICE_NEEDS_RESET and raises a configuration interrupt.
    pub fn write<M: GuestMemory + ?Sized>(
        &mut self,
        offset: u32,
        value: u32,
        m: &mut M,
    ) -> Result<(), Error> {
        execute(&self.vm, &mut self.device, offset, value, m)
    }
    pub fn service<M: GuestMemory + ?Sized>(&mut self, index: u32, m: &mut M) -> Result<(), Error> {
        self.write(0x50, index, m)
    }
}

fn execute<D: Device, M: GuestMemory + ?Sized>(
    vm: &Vm,
    device: &mut D,
    offset: u32,
    value: u32,
    m: &mut M,
) -> Result<(), Error> {
    let mut event = hv_mmio_write(vm.id(), D::ID, offset, value);
    let mut buf = [0; 512];
    while event.action != 0 {
        let addr = event.address;
        let n = event.length as usize;
        let mut amount = 0;
        // Resume on failure so the VM can complete a failed disk request
        // or raise DEVICE_NEEDS_RESET before returning a guest access error.
        let code = match event.action {
            1 | 2 => m
                .check(addr, event.length, event.action == 2)
                .err()
                .map_or(0, MemoryError::code),
            3 => m
                .read(addr, &mut buf[..n])
                .err()
                .map_or(0, MemoryError::code),
            4 => m.write(addr, &buf[..n]).err().map_or(0, MemoryError::code),
            5 => u32::from(
                !device
                    .sector_io()
                    .is_some_and(|io| io.read_sector(addr, &mut buf)),
            ),
            6 => u32::from(
                !device
                    .sector_io()
                    .is_some_and(|io| io.write_sector(addr, &buf)),
            ),
            7 => {
                if let Some(io) = device.console_io() {
                    amount = io.receive(&mut buf[..n]) as u64;
                    0
                } else {
                    MemoryError::Unmapped.code()
                }
            }
            8 => {
                if let Some(io) = device.console_io() {
                    io.transmit(&buf[..n]);
                    0
                } else {
                    MemoryError::Unmapped.code()
                }
            }
            _ => return Err(Error::Layout),
        };
        event = hv_resume(vm.id(), D::ID, code, amount, &mut buf);
    }
    match event.status {
        0 => Ok(()),
        code @ 1..=5 => Err(Error::Memory(MemoryError::from_status(code))),
        code @ (18..=22 | 33..=37) => Err(Error::Chain(QueueError::from_status(code))),
        _ => Err(Error::Layout),
    }
}

// Direct Device::process callers supply a decoded chain without guest rings.
// Give the VM a private ring and a separate 4 GiB window per descriptor so
// even guest addresses overlapping the ring resolve to the caller's memory.
struct Request<'a, M: ?Sized> {
    ring: Vec<u8>,
    chain: &'a DescriptorChain,
    memory: &'a mut M,
}

impl<M: ?Sized> Request<'_, M> {
    fn address(&self, addr: u64) -> Result<u64, MemoryError> {
        let i = (addr >> 32) as usize - 1;
        let d = self
            .chain
            .readable
            .get(i)
            .or_else(|| self.chain.writable.get(i - self.chain.readable.len()))
            .ok_or(MemoryError::Unmapped)?;
        d.addr
            .checked_add(addr & 0xffff_ffff)
            .ok_or(MemoryError::Overflow)
    }
}

impl<M: GuestMemory + ?Sized> GuestMemory for Request<'_, M> {
    fn check(&self, addr: u64, len: u64, write: bool) -> Result<(), MemoryError> {
        if addr >> 32 == 0 {
            self.ring.as_slice().check(addr, len, write)
        } else {
            self.memory.check(self.address(addr)?, len, write)
        }
    }
    fn read(&self, addr: u64, dst: &mut [u8]) -> Result<(), MemoryError> {
        if addr >> 32 == 0 {
            self.ring.as_slice().read(addr, dst)
        } else {
            self.memory.read(self.address(addr)?, dst)
        }
    }
    fn write(&mut self, addr: u64, src: &[u8]) -> Result<(), MemoryError> {
        if addr >> 32 == 0 {
            self.ring.as_mut_slice().write(addr, src)
        } else {
            self.memory.write(self.address(addr)?, src)
        }
    }
}

fn process_chain<D: Device, M: GuestMemory + ?Sized>(
    device: &mut D,
    queue: u32,
    memory: &mut M,
    chain: &DescriptorChain,
) -> Result<Option<u32>, Error> {
    let count = chain.readable.len() + chain.writable.len();
    if count > 256 || queue as usize >= D::QUEUES {
        return Err(Error::Layout);
    }
    let size = count.next_power_of_two();
    let avail = size * 16;
    let used = (avail + 4 + 2 * size).next_multiple_of(4);
    let mut ring = vec![0; used + 4 + size * 8];
    for (i, d) in chain.readable.iter().chain(&chain.writable).enumerate() {
        let desc = &mut ring[i * 16..][..16];
        let mut flags = if i < chain.readable.len() {
            0
        } else {
            DescFlags::WRITE
        };
        if i + 1 < count {
            flags |= DescFlags::NEXT;
        }
        desc[..8].copy_from_slice(&(((i + 1) as u64) << 32).to_le_bytes());
        desc[8..12].copy_from_slice(&d.len.to_le_bytes());
        desc[12..14].copy_from_slice(&flags.to_le_bytes());
        desc[14..].copy_from_slice(&((i + 1) as u16).to_le_bytes());
    }
    if count == 0 && queue == 0 {
        ring[12] = DescFlags::WRITE as u8;
    }
    ring[avail + 2] = 1;
    let mut request = Request {
        ring,
        chain,
        memory,
    };
    let vm = open(device);
    for (addr, value) in [
        (0x24, 1),
        (0x20, 1),
        (0x70, 15),
        (0x30, queue),
        (0x38, size as u32),
        (0x90, avail as u32),
        (0xa0, used as u32),
        (0x44, 1),
        (0x50, queue),
    ] {
        match execute(&vm, device, addr, value, &mut request) {
            Err(Error::Chain(QueueError::Memory(e))) => return Err(Error::Memory(e)),
            result => result?,
        }
    }
    let result = &request.ring[used..];
    Ok((result[2] != 0).then(|| u32::from_le_bytes(result[8..12].try_into().unwrap())))
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use crate::guest_memory::{GuestMemoryMap, MemorySlot};
    use crate::io_dispatch::{IoBus, MsrState};
    use crate::uart::COM1;
    use crate::virtqueue::VirtqDesc;

    // The capacity check needs the entire process-wide pool.
    static POOL: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn all_eight_slots_are_reusable_after_drop() {
        let _guard = POOL.lock().unwrap();
        for _ in 0..3 {
            let mut disks = [[0u8; 512]; 2];
            let mut maps = [GuestMemoryMap::new(), GuestMemoryMap::new()];
            let mut buses = [IoBus::default(), IoBus::default()];
            let mut msrs = [MsrState::default(), MsrState::default()];
            let mut devices = disks.each_mut().map(|d| VirtioMmio::new(Block(&mut d[..])));
            assert_eq!(crate::hv_ffi::hv_open(0), 0);
            for i in 0..2 {
                let slot = MemorySlot {
                    gpa: 0,
                    size: 1,
                    hpa: 4096,
                    readonly: false,
                };
                maps[i].insert(slot).unwrap();
                assert_eq!(buses[i].uart.pop_tx(), None);
                buses[i].write(COM1, crate::io_dispatch::Width::Byte, 1);
                assert_eq!(msrs[i].read(0x1a0), Some(1));
                assert!(msrs[i].write(0x1a0, 2));
                assert_eq!(devices[i].read(0x70), 0);
                devices[i].write(0x70, 1, &mut [][..]).unwrap();
            }
        }
    }

    struct Tty(Option<u8>);
    impl ConsoleIo for Tty {
        fn transmit(&mut self, data: &[u8]) {
            self.0 = Some(data[0]);
        }
        fn receive(&mut self, data: &mut [u8]) -> usize {
            if let Some(byte) = self.0.take() {
                data[0] = byte;
                1
            } else {
                0
            }
        }
    }

    #[test]
    fn direct_requests_use_guest_addresses_independently_of_ring_storage() {
        let _guard = POOL.lock().unwrap();
        let desc = |addr, len| VirtqDesc {
            addr,
            len,
            flags: DescFlags(0),
            next: 0,
        };
        let mut disk = [42; 512];
        let mut ram = [0; 529];
        let mut block = Block(&mut disk[..]);
        let chain = DescriptorChain {
            readable: vec![desc(0, 16)],
            writable: vec![desc(16, 512), desc(528, 1)],
        };
        assert_eq!(
            block.process(0, &mut ram[..528], &chain),
            Err(Error::Memory(MemoryError::Unmapped))
        );
        assert_eq!(block.process(0, &mut ram[..], &chain), Ok(Some(513)));
        assert_eq!(ram[16..528], disk);
        assert_eq!(ram[528], 0);
        let mut console = Console(Tty(None));
        let send = DescriptorChain {
            readable: vec![desc(16, 1)],
            writable: vec![],
        };
        let recv = DescriptorChain {
            readable: vec![],
            writable: vec![desc(0, 1)],
        };
        assert_eq!(console.process(0, &mut ram[..], &recv), Ok(None));
        assert_eq!(console.process(1, &mut ram[..], &send), Ok(Some(0)));
        assert_eq!(console.process(0, &mut ram[..], &recv), Ok(Some(1)));
        assert_eq!(ram[0], 42);
    }
}
