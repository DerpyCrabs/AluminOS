//! No initialize/namespace/AML/MMIO calls: exercise only the private callback ABI.
use aluminos_acpi::host::*;
use std::{
    alloc::{Layout, alloc, dealloc},
    num::NonZeroUsize,
    ptr::NonNull,
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};
struct Mock {
    allocations: AtomicUsize,
    work: Mutex<Option<Work>>,
    irq: Mutex<Option<InterruptHandler>>,
}
static MOCK: Mock = Mock {
    allocations: AtomicUsize::new(0),
    work: Mutex::new(None),
    irq: Mutex::new(None),
};
fn one() -> NonZeroUsize {
    NonZeroUsize::new(1).unwrap()
}
unsafe impl Host for Mock {
    fn allocate(&self, bytes: usize) -> Result<NonNull<u8>> {
        let layout = Layout::from_size_align(bytes.max(1), 16).map_err(|_| HostError::NoMemory)?;
        let p = NonNull::new(unsafe { alloc(layout) }).ok_or(HostError::NoMemory)?;
        self.allocations.fetch_add(1, Ordering::SeqCst);
        Ok(p)
    }
    unsafe fn free(&self, p: NonNull<u8>, bytes: usize) {
        unsafe {
            dealloc(
                p.as_ptr(),
                Layout::from_size_align(bytes.max(1), 16).unwrap(),
            );
        }
        self.allocations.fetch_sub(1, Ordering::SeqCst);
    }
    fn map(&self, physical: u64, bytes: usize) -> Result<NonNull<u8>> {
        // Owned ordinary test RAM only; no hardware mapping or access.
        if physical != 0x20003 || bytes != 19 {
            return Err(HostError::Mapping);
        }
        self.allocate(bytes + 3)
            .map(|p| unsafe { NonNull::new_unchecked(p.as_ptr().add(3)) })
    }
    unsafe fn unmap(&self, p: NonNull<u8>, bytes: usize) {
        assert_eq!(bytes, 19);
        unsafe {
            self.free(NonNull::new_unchecked(p.as_ptr().sub(3)), bytes + 3);
        }
    }
    unsafe fn memory_read(&self, _: NonNull<u8>, _: MemoryWidth) -> u64 {
        panic!("MMIO forbidden in fixture");
    }
    unsafe fn memory_write(&self, _: NonNull<u8>, _: MemoryWidth, _: u64) {
        panic!("MMIO forbidden in fixture");
    }
    fn pci_open(&self, a: PciAddress) -> Result<PciDevice> {
        if a.bus != 17 {
            return Err(HostError::Denied);
        }
        Ok(PciDevice(one()))
    }
    fn pci_close(&self, _: PciDevice) {}
    fn pci_read(&self, _: &PciDevice, off: usize, width: Width) -> Result<u32> {
        assert_eq!((off, width), (4, Width::U32));
        Ok(0x89abcdef)
    }
    fn pci_write(&self, _: &PciDevice, _: usize, _: Width, _: u32) -> Result<()> {
        Err(HostError::Denied)
    }
    fn io_map(&self, _: u64, _: usize) -> Result<IoRange> {
        Err(HostError::Unsupported)
    }
    fn io_unmap(&self, _: IoRange) {
        panic!("no live IO");
    }
    fn io_read(&self, _: &IoRange, _: usize, _: Width) -> Result<u32> {
        Err(HostError::Unsupported)
    }
    fn io_write(&self, _: &IoRange, _: usize, _: Width, _: u32) -> Result<()> {
        Err(HostError::Unsupported)
    }
    fn now_ns(&self) -> u64 {
        123456789
    }
    fn stall_us(&self, us: u8) {
        assert_eq!(us, 7);
    }
    fn sleep_ms(&self, ms: u64) {
        assert_eq!(ms, 13);
    }
    fn thread_id(&self) -> NonZeroUsize {
        one()
    }
    fn disable_interrupts(&self) -> InterruptState {
        InterruptState(0xa5)
    }
    fn restore_interrupts(&self, s: InterruptState) {
        assert_eq!(s.0, 0xa5);
    }
    fn semaphore_create(&self, units: u32) -> Result<Semaphore> {
        if units != 0 {
            return Err(HostError::NoMemory);
        }
        Ok(Semaphore(one()))
    }
    fn semaphore_free(&self, _: Semaphore) {}
    fn semaphore_wait(&self, _: &Semaphore, timeout: Wait) -> Result<()> {
        assert_eq!(timeout, Wait::Poll);
        Err(HostError::Timeout)
    }
    fn semaphore_signal(&self, _: &Semaphore) {}
    fn spinlock_create(&self) -> Result<Spinlock> {
        Ok(Spinlock(one()))
    }
    fn spinlock_free(&self, _: Spinlock) {}
    fn spinlock_lock(&self, _: &Spinlock) -> InterruptState {
        InterruptState(0xa5)
    }
    fn spinlock_unlock(&self, _: &Spinlock, s: InterruptState) {
        assert_eq!(s.0, 0xa5);
    }
    fn interrupt_install(&self, gsi: u32, handler: InterruptHandler) -> Result<Interrupt> {
        if gsi != 9 {
            return Err(HostError::Unsupported);
        }
        *self.irq.lock().unwrap() = Some(handler);
        Ok(Interrupt(one()))
    }
    fn interrupt_uninstall(&self, _: &Interrupt) -> Result<()> {
        self.irq.lock().unwrap().take().ok_or(HostError::NotFound)?;
        Ok(())
    }
    fn work_create(&self) -> Result<WorkItem> {
        Ok(WorkItem(one()))
    }
    fn work_free(&self, _: WorkItem) {
        assert!(self.work.lock().unwrap().is_none());
    }
    fn work_schedule(&self, kind: WorkKind, _: &WorkItem, work: Work) {
        assert!(matches!(kind, WorkKind::GpeOnBootCpu));
        assert!(self.work.lock().unwrap().replace(work).is_none());
    }
    fn work_completion(&self) -> Result<()> {
        loop {
            let work = self.work.lock().unwrap().take();
            match work {
                Some(work) => unsafe {
                    work.run();
                },
                None => return Ok(()),
            }
        }
    }
}
unsafe extern "C" {
    fn aluminos_callback_fixture() -> i32;
    fn aluminos_resource_fixture() -> i32;
    fn aluminos_log_fixture();
}
#[test]
fn abi_errors_owned_allocation_irq_and_deferred_work() {
    unsafe {
        install(&MOCK).unwrap();
    }
    unsafe { aluminos_log_fixture() };
    let mut log = [0; 4096];
    let used = aluminos_acpi::diagnostic_log(&mut log);
    let text = core::str::from_utf8(&log[..used]).unwrap();
    assert!(text.contains("fixture error\nfixture warning\n"));
    assert!(!text.contains("fixture info"));
    let mut short = [0xa5; 5];
    assert_eq!(aluminos_acpi::diagnostic_log(&mut short[..4]), 4);
    assert_eq!(&short, b"fixt\xa5");
    assert_eq!(aluminos_acpi::diagnostic_log(&mut []), 0);
    assert_eq!(unsafe { aluminos_callback_fixture() }, 0);
    assert_eq!(unsafe { aluminos_resource_fixture() }, 0);
    assert_eq!(MOCK.allocations.load(Ordering::SeqCst), 0);
    assert!(MOCK.irq.lock().unwrap().is_none());
    assert!(MOCK.work.lock().unwrap().is_none());
    assert_eq!(unsafe { install(&MOCK) }, Err(HostError::Denied));
    failed_transition_retains_borrows();
}

fn failed_transition_retains_borrows() {
    use aluminos_acpi::{AcpiMemoryRegion, Error};
    fn sum(b: &mut [u8], i: usize) {
        b[i] = 0;
        b[i] = 0u8.wrapping_sub(b.iter().fold(0u8, |a, b| a.wrapping_add(*b)));
    }
    fn table(sig: &[u8; 4], size: usize) -> Vec<u8> {
        let mut t = vec![0; size];
        t[..4].copy_from_slice(sig);
        t[4..8].copy_from_slice(&(size as u32).to_le_bytes());
        t[8] = 6;
        sum(&mut t, 9);
        t
    }
    let ram = Box::leak(vec![0u8; 65536].into_boxed_slice());
    let mut entries = vec![
        (0x1000, table(b"APIC", 44)),
        (0x2000, table(b"MCFG", 44)),
        (0x3000, table(b"FACP", 276)),
    ];
    // More than inline descriptors forces migration out of permanent early metadata.
    for i in 0..40 {
        entries.push((0x4000 + i * 128, table(b"SSDT", 36)));
    }
    let mut xsdt = table(b"XSDT", 36 + entries.len() * 8);
    for (i, (address, t)) in entries.iter().enumerate() {
        xsdt[36 + i * 8..44 + i * 8].copy_from_slice(&(*address as u64).to_le_bytes());
        ram[*address..*address + t.len()].copy_from_slice(t);
    }
    sum(&mut xsdt, 9);
    ram[0x200..0x200 + xsdt.len()].copy_from_slice(&xsdt);
    let rsdp = &mut ram[0x100..0x124];
    rsdp[..8].copy_from_slice(b"RSD PTR ");
    rsdp[15] = 2;
    rsdp[20..24].copy_from_slice(&36u32.to_le_bytes());
    rsdp[24..32].copy_from_slice(&0x200u64.to_le_bytes());
    sum(&mut rsdp[..20], 8);
    sum(rsdp, 32);
    let mut acpi = unsafe {
        aluminos_acpi::init_with_regions(
            0x100,
            ram.as_ptr() as u64,
            &[AcpiMemoryRegion {
                start: 0x100,
                length: 0xff00,
            }],
        )
        .unwrap()
    };
    let before = acpi.madt().as_ptr();
    // The mock refuses the table mutex before any register/AML initialization.
    assert!(matches!(
        unsafe { acpi.start_interpreter() },
        Err(Error::Uacpi(2))
    ));
    assert_eq!(acpi.madt().as_ptr(), before);
    assert_eq!(&acpi.madt()[..4], b"APIC");
    assert_eq!(&acpi.mcfg()[..4], b"MCFG");
    assert_eq!(&acpi.fadt()[..4], b"FACP");
    assert!(matches!(
        unsafe { acpi.start_interpreter() },
        Err(Error::AlreadyInitialized)
    ));
    unsafe extern "C" {
        fn uacpi_kernel_map(physical: u64, bytes: usize) -> *mut u8;
        fn uacpi_kernel_unmap(pointer: *mut u8, bytes: usize);
    }
    let retained = unsafe { uacpi_kernel_map(0x1000, 44) };
    assert_eq!(retained.cast_const(), before);
    unsafe {
        uacpi_kernel_unmap(retained, 44);
    }
    assert_eq!(MOCK.allocations.load(Ordering::SeqCst), 0);
    let lease = unsafe { uacpi_kernel_map(0x20003, 19) };
    assert!(!lease.is_null() && lease as usize != usize::MAX);
    assert_eq!(lease as usize % 16, 3);
    assert_eq!(MOCK.allocations.load(Ordering::SeqCst), 1);
    unsafe {
        uacpi_kernel_unmap(lease, 19);
    }
    assert_eq!(
        unsafe { uacpi_kernel_map(0x123456, 4) } as usize,
        usize::MAX
    );
    assert_eq!(MOCK.allocations.load(Ordering::SeqCst), 0);
}
