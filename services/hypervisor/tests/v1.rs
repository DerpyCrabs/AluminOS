use aluminos_hypervisor::{
    boot::*,
    guest_memory::{GuestMemory, MemoryError},
    io_dispatch::*,
    uart::*,
    virtio_mmio::*,
};

#[test]
fn uart_fifo_divisor_and_interrupt_priority() {
    let mut u = Uart16550::default();
    u.write(3, 0x83);
    u.write(0, 12);
    u.write(1, 1);
    assert_eq!((u.read(0), u.read(1)), (12, 1));
    assert_eq!(u.pop_tx(), None);
    u.write(3, 3);
    u.write(2, 1);
    u.write(1, 7);
    u.write(0, 42);
    assert_eq!(u.pop_tx(), Some(42));
    for n in 0..16 {
        assert!(u.push_rx(n))
    }
    assert!(!u.push_rx(17));
    assert_eq!(u.read(2), 0xc6);
    assert_eq!(u.read(5), 0x63);
    assert_eq!(u.read(2), 0xc4);
    for n in 0..16 {
        assert_eq!(u.read(0), n)
    }
    assert_eq!(u.read(5), 0x60);
    assert!(u.irq_pending());
    assert_eq!(u.read(2), 0xc2);
    assert!(!u.irq_pending());
}
#[test]
fn legacy_dispatch() {
    let mut io = IoBus::default();
    use Width::*;
    io.write(COM1, Byte, 42);
    assert_eq!(io.uart.pop_tx(), Some(42));
    io.write(0x21, Byte, 0xaa);
    assert_eq!(io.read(0x21, Byte), 0xaa);
    io.write(0x43, Byte, 0x34);
    io.write(0x40, Byte, 0x34);
    io.write(0x40, Byte, 0x12);
    io.advance_pit(4);
    io.write(0x43, Byte, 0);
    assert_eq!(io.read(0x40, Byte), 0x30);
    io.advance_pit(0x100);
    assert_eq!(io.read(0x40, Byte), 0x12);
    io.write(0xcf8, Dword, 0x80000000);
    assert_eq!(io.read(0xcf8, Dword), 0x80000000);
    assert_eq!(io.read(0xcfc, Dword), u32::MAX);
    assert_eq!(io.read(0x999, Byte), 255);
    io.write(0x70, Byte, 0x8d);
    assert_eq!(io.read(0x71, Byte), 0x80);
    let mut msr = MsrState::default();
    assert_eq!(msr.read(0xc0000080), Some(0x500));
    assert!(msr.write(0x277, 7));
    assert_eq!(msr.read(0x277), Some(7));
    assert!(!msr.write(123456, 0));
}
fn kernel() -> Vec<u8> {
    let mut i = vec![0; 4096];
    i[0x1fe..0x208].copy_from_slice(&[0x55, 0xaa, 0xeb, 0x6a, b'H', b'd', b'r', b'S', 13, 2]);
    i[0x211] = 1;
    i[0x230..0x234].copy_from_slice(&0x200000u32.to_le_bytes());
    i[0x234] = 1;
    i[0x236] = 1;
    i[0x238..0x23c].copy_from_slice(&2048u32.to_le_bytes());
    i[0x260..0x264].copy_from_slice(&0x400000u32.to_le_bytes());
    i[0x22c..0x230].copy_from_slice(&0x7fffffffu32.to_le_bytes());
    i[2560..].fill(42);
    i
}
#[test]
fn reject_images_and_overlap_before_writes() {
    let mut i = kernel();
    i[0x202] = 0;
    assert!(matches!(
        parse_bzimage_header(&i),
        Err(aluminos_hypervisor::linux_boot::BootError::Magic)
    ));
    i[0x202] = b'H';
    i[0x206] = 12;
    assert!(matches!(
        parse_bzimage_header(&i),
        Err(aluminos_hypervisor::linux_boot::BootError::Protocol)
    ));
    let mut ram = vec![0xab; 8 << 20];
    assert!(matches!(
        load_linux(
            &mut ram[..],
            8 << 20,
            &kernel(),
            2 << 20,
            CMDLINE,
            Some((4 << 20, &[1]))
        ),
        Err(LoadError::Layout)
    ));
    assert_eq!(ram[ZERO_PAGE as usize], 0xab);
}
struct Sparse(std::collections::BTreeMap<u64, u8>);
impl GuestMemory for Sparse {
    fn check(&self, a: u64, n: u64, _: bool) -> Result<(), MemoryError> {
        if a.checked_add(n).is_some_and(|end| end <= 1 << 32) {
            Ok(())
        } else {
            Err(MemoryError::Unmapped)
        }
    }
    fn write(&mut self, a: u64, b: &[u8]) -> Result<(), MemoryError> {
        for (i, v) in b.iter().enumerate() {
            self.0.insert(a + i as u64, *v);
        }
        Ok(())
    }
    fn read(&self, a: u64, b: &mut [u8]) -> Result<(), MemoryError> {
        for (i, v) in b.iter_mut().enumerate() {
            *v = self.0.get(&(a + i as u64)).copied().unwrap_or(0);
        }
        Ok(())
    }
}
fn bytes<const N: usize>(m: &impl GuestMemory, a: u64) -> [u8; N] {
    let mut b = [0; N];
    m.read(a, &mut b).unwrap();
    b
}
#[test]
fn startup64_at_four_gib() {
    let mut m = Sparse(Default::default());
    let entry = load_linux(
        &mut m,
        1 << 32,
        &kernel(),
        2 << 20,
        CMDLINE,
        Some((8 << 20, b"initrd")),
    )
    .unwrap();
    assert_eq!(
        (entry.rip, entry.rsi, entry.cr3, entry.cs, entry.ss),
        (0x200200, ZERO_PAGE, PML4, 16, 24)
    );
    let rsdp = u64::from_le_bytes(bytes(&m, ZERO_PAGE + 0x70));
    let root = bytes::<20>(&m, rsdp);
    let sum = |b: &[u8]| b.iter().fold(0u8, |a, b| a.wrapping_add(*b));
    assert_eq!(&root[..8], b"RSD PTR ");
    assert_eq!(sum(&root), 0);
    let ptr = |a| u64::from(u32::from_le_bytes(bytes(&m, a)));
    let rsdt = ptr(rsdp + 16);
    let fadt = ptr(rsdt + 36);
    let dsdt = ptr(fadt + 40);
    for (addr, signature) in [(rsdt, b"RSDT"), (fadt, b"FACP"), (dsdt, b"DSDT")] {
        assert_eq!(&bytes::<4>(&m, addr), signature);
        let mut table = vec![0; ptr(addr + 4) as usize];
        m.read(addr, &mut table).unwrap();
        assert_eq!(sum(&table), 0);
    }
    assert_eq!(ptr(fadt + 64), 0x604);
    assert_eq!(&bytes::<4>(&m, dsdt + 37), b"_S5_");
    assert_eq!(bytes::<1>(&m, entry.rip), [42]);
    assert_eq!(bytes::<6>(&m, 8 << 20), *b"initrd");
    assert_eq!(
        bytes::<8>(&m, GDT + 16),
        0x00af9b000000ffffu64.to_le_bytes()
    );
    assert_eq!(bytes::<1>(&m, ZERO_PAGE + 0x210), [255]);
    for (off, val) in [(0x228, COMMAND_LINE as u32), (0x218, 8 << 20), (0x21c, 6)] {
        assert_eq!(bytes::<4>(&m, ZERO_PAGE + off), val.to_le_bytes());
    }
    assert_eq!(bytes::<1>(&m, ZERO_PAGE + 0x1e8), [3]);
    for (i, (addr, size, kind)) in [
        (0u64, 0x9fc00u64, 1u32),
        (0x9fc00, 0x60400, 2),
        (1 << 20, (1 << 32) - (1 << 20), 1),
    ]
    .into_iter()
    .enumerate()
    {
        let at = ZERO_PAGE + 0x2d0 + i as u64 * 20;
        assert_eq!(bytes::<8>(&m, at), addr.to_le_bytes());
        assert_eq!(bytes::<8>(&m, at + 8), size.to_le_bytes());
        assert_eq!(bytes::<4>(&m, at + 16), kind.to_le_bytes());
    }
    assert_eq!(
        bytes::<{ CMDLINE.len() }>(&m, COMMAND_LINE),
        CMDLINE.as_bytes()
    );
    assert_eq!(bytes::<1>(&m, COMMAND_LINE + CMDLINE.len() as u64), [0]);
    assert_eq!(u64::from_le_bytes(bytes(&m, PML4)), PML4 + 0x1003);
    for i in 0..4 {
        let pd = PML4 + 0x2000 + i * 4096;
        assert_eq!(u64::from_le_bytes(bytes(&m, PML4 + 0x1000 + i * 8)), pd | 3);
        assert_eq!(
            u64::from_le_bytes(bytes(&m, pd + 511 * 8)),
            ((i * 512 + 511) << 21) | 0x83
        );
    }
}
struct Disk([u8; 512]);
impl SectorIo for Disk {
    fn sectors(&self) -> u64 {
        1
    }
    fn read_sector(&mut self, s: u64, b: &mut [u8; 512]) -> bool {
        assert_eq!(s, 0);
        *b = self.0;
        true
    }
    fn write_sector(&mut self, s: u64, b: &[u8; 512]) -> bool {
        assert_eq!(s, 0);
        self.0 = *b;
        true
    }
}
fn setup<D: Device>(d: &mut VirtioMmio<D>, q: u32, m: &mut [u8]) {
    setup_at(d, q, m, 0);
}
fn setup_at<D: Device>(d: &mut VirtioMmio<D>, q: u32, m: &mut [u8], base: u32) {
    for (reg, val) in [(0x70, 1), (0x70, 3), (0x14, 1)] {
        d.write(reg, val, m).unwrap()
    }
    assert_eq!(d.read(0x10), 1);
    for (reg, val) in [
        (0x24, 1),
        (0x20, 1),
        (0x70, 11),
        (0x30, q),
        (0x38, 8),
        (0x80, base + 0x100),
        (0x90, base + 0x200),
        (0xa0, base + 0x300),
        (0x44, 1),
        (0x70, 15),
    ] {
        d.write(reg, val, m).unwrap()
    }
    assert_eq!(d.read(0x44), 1);
}
fn desc(m: &mut [u8], i: usize, addr: u64, len: u32, flags: u16, next: u16) {
    let at = 0x100 + i * 16;
    m[at..at + 8].copy_from_slice(&addr.to_le_bytes());
    m[at + 8..at + 12].copy_from_slice(&len.to_le_bytes());
    m[at + 12..at + 14].copy_from_slice(&flags.to_le_bytes());
    m[at + 14..at + 16].copy_from_slice(&next.to_le_bytes());
}
#[test]
fn disk_read_write_and_status() {
    let mut d = VirtioMmio::new(Block(Disk([42; 512])));
    let mut m = vec![0; 4096];
    setup(&mut d, 0, &mut m);
    assert_eq!(d.read(0x100), 1);
    desc(&mut m, 0, 0x400, 16, 1, 1);
    desc(&mut m, 1, 0x500, 255, 3, 2);
    desc(&mut m, 2, 0x700, 257, 3, 3);
    desc(&mut m, 3, 0x900, 1, 2, 0);
    m[0x202] = 1;
    m[0x900] = 255;
    d.write(0x50, 0, &mut m[..]).unwrap();
    assert_eq!(&m[0x500..0x5ff], &[42; 255]);
    assert_eq!(&m[0x700..0x801], &[42; 257]);
    assert_eq!(m[0x900], 0);
    assert_eq!(m[0x302], 1);
    assert_eq!(&m[0x308..0x30c], &513u32.to_le_bytes());
    assert!(d.irq_pending());
    d.write(0x64, 1, &mut m[..]).unwrap();
    m[0x400] = 1;
    m[0x500] = 12;
    desc(&mut m, 1, 0x500, 255, 1, 2);
    desc(&mut m, 2, 0x700, 257, 1, 3);
    m[0x202] = 2;
    d.service(0, &mut m[..]).unwrap();
    assert_eq!(d.device.0.0[0], 12);
    assert_eq!(m[0x310], 1);
    m[0x408] = 1;
    m[0x202] = 3;
    d.service(0, &mut m[..]).unwrap();
    assert_eq!(m[0x900], 1);
}
struct Terminal(Vec<u8>, Option<u8>);
impl ConsoleIo for Terminal {
    fn transmit(&mut self, b: &[u8]) {
        self.0.extend_from_slice(b)
    }
    fn receive(&mut self, b: &mut [u8]) -> usize {
        if let Some(v) = self.1.take() {
            b[0] = v;
            1
        } else {
            0
        }
    }
}
#[test]
fn console_tx_rx_and_reset() {
    let mut d = VirtioMmio::new(Console(Terminal(vec![], None)));
    let mut m = vec![0; 4096];
    setup(&mut d, 1, &mut m);
    desc(&mut m, 0, 0x400, 3, 0, 0);
    m[0x400..0x403].copy_from_slice(b"log");
    m[0x202] = 1;
    d.write(0x50, 1, &mut m[..]).unwrap();
    assert_eq!(d.device.0.0, b"log");
    assert_eq!(m[0x302], 1);
    d.write(0x70, 0, &mut m[..]).unwrap();
    assert_eq!(d.read(0x44), 0);
    assert!(!d.irq_pending());
    m.fill(0);
    setup(&mut d, 0, &mut m);
    desc(&mut m, 0, 0x400, 3, 2, 0);
    m[0x202] = 1;
    d.service(0, &mut m[..]).unwrap();
    assert_eq!(m[0x302], 0);
    d.device.0.1 = Some(42);
    d.service(0, &mut m[..]).unwrap();
    assert_eq!((m[0x400], m[0x302], m[0x308]), (42, 1, 1));
}
#[test]
fn invalid_features_and_queue_cycle() {
    let mut d = VirtioMmio::new(Block(Disk([0; 512])));
    let mut m = vec![0; 4096];
    d.write(0x20, 1, &mut m[..]).unwrap();
    d.write(0x70, 15, &mut m[..]).unwrap();
    assert_eq!(d.read(0x70), 3);
    d.write(0x70, 0, &mut m[..]).unwrap();
    setup(&mut d, 0, &mut m);
    desc(&mut m, 0, 0x400, 16, 1, 0);
    m[0x202] = 1;
    assert!(d.service(0, &mut m[..]).is_err());
    assert_eq!(d.read(0x60), 2);
    assert_eq!(d.read(0x70) & 64, 64);
    assert_eq!(m[0x302], 0);
}

#[test]
fn legacy_power_commands_respect_port_and_width() {
    let mut bus = IoBus::default();
    bus.write(0xcf8, Width::Dword, 0x8000_0600);
    bus.write(0xcf9, Width::Byte, 2);
    bus.write(0x64, Width::Byte, 0xff);
    bus.write(0x604, Width::Byte, 0x2000);
    bus.write(0x604, Width::Word, 0x0400);
    assert!(!bus.reset_requested && !bus.shutdown_requested);
    assert_eq!(bus.read(0xcf8, Width::Dword), 0x8000_0600);
    bus.advance_pit(42);
    assert_eq!(bus.read(0x608, Width::Dword), 126);
    let control = bus.read(0x604, Width::Word);
    assert_eq!(control, 1);
    bus.write(0x604, Width::Word, control | 0x2000);
    assert!(bus.shutdown_requested && !bus.reset_requested);
    for (port, value) in [(0x64, 0xfe), (0xcf9, 6), (0xcf9, 0x0e)] {
        let mut bus = IoBus::default();
        bus.write(port, Width::Byte, value);
        assert!(bus.reset_requested && !bus.shutdown_requested);
    }
}

#[test]
fn console_and_ram_disk_negotiate_independently() {
    let mut sectors = [0; 1024];
    let mut block = VirtioMmio::new(Block(&mut sectors[..]));
    let mut console = VirtioMmio::new(Console(Terminal(vec![], None)));
    let mut ram = [0; 4096];
    assert_eq!(
        (console.read(8), block.read(8), block.read(0x100)),
        (3, 2, 2)
    );
    setup(&mut console, 1, &mut ram);
    desc(&mut ram, 0, 0x400, 1, 0, 0);
    ram[0x202] = 1;
    console.write(0x50, 1, &mut ram[..]).unwrap();
    assert!(console.irq_pending());
    assert!(!block.irq_pending());
    assert_eq!(block.read(0x70), 0);
    setup_at(&mut block, 0, &mut ram, 0x700);
    desc(&mut ram[0x700..], 0, 0xb00, 16, 1, 1);
    desc(&mut ram[0x700..], 1, 0xc00, 512, 3, 2);
    desc(&mut ram[0x700..], 2, 0xe00, 1, 2, 0);
    ram[0x902] = 1;
    ram[0xe00] = 255;
    block.write(0x50, 0, &mut ram[..]).unwrap();
    assert_eq!((ram[0xe00], ram[0xa02], ram[0x302]), (0, 1, 1));
    block.write(0x64, 1, &mut ram[..]).unwrap();
    assert!(!block.irq_pending());
    assert!(console.irq_pending());
    assert!(block.device.0.write_sector(1, &[42; 512]));
    let mut data = [0; 512];
    assert!(block.device.0.read_sector(1, &mut data));
    assert_eq!(data, [42; 512]);
    assert!(!block.device.0.read_sector(u64::MAX, &mut data));
}
