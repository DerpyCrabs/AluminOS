//! Private pinned C ABI adapters; never exported as a native kernel interface.
use crate::host::*;
use core::{ffi::c_void, num::NonZeroUsize, ptr::NonNull};
fn status(result: Result<()>) -> i32 {
    result.map_or_else(HostError::status, |_| 0)
}
fn id(value: usize) -> NonZeroUsize {
    NonZeroUsize::new(value).expect("invalid uACPI native handle")
}
#[unsafe(no_mangle)]
extern "C" fn uacpi_kernel_alloc(bytes: usize) -> *mut u8 {
    get()
        .and_then(|h| h.allocate(bytes))
        .map_or(core::ptr::null_mut(), NonNull::as_ptr)
}
#[unsafe(no_mangle)]
unsafe extern "C" fn uacpi_kernel_free(p: *mut u8, bytes: usize) {
    if let Some(p) = NonNull::new(p) {
        unsafe {
            required().free(p, bytes);
        }
    }
}
#[unsafe(no_mangle)]
extern "C" fn uacpi_kernel_get_nanoseconds_since_boot() -> u64 {
    required().now_ns()
}
#[unsafe(no_mangle)]
extern "C" fn uacpi_kernel_stall(us: u8) {
    required().stall_us(us);
}
#[unsafe(no_mangle)]
extern "C" fn uacpi_kernel_sleep(ms: u64) {
    required().sleep_ms(ms);
}
#[unsafe(no_mangle)]
extern "C" fn uacpi_kernel_get_thread_id() -> usize {
    let id = required().thread_id().get();
    assert_ne!(id, usize::MAX, "reserved uACPI thread identity");
    id
}
#[unsafe(no_mangle)]
extern "C" fn uacpi_kernel_disable_interrupts() -> usize {
    required().disable_interrupts().0
}
#[unsafe(no_mangle)]
extern "C" fn uacpi_kernel_restore_interrupts(s: usize) {
    required().restore_interrupts(InterruptState(s));
}
#[unsafe(no_mangle)]
extern "C" fn uacpi_kernel_create_semaphore(units: u32) -> usize {
    get()
        .and_then(|h| h.semaphore_create(units))
        .map_or(0, |v| v.0.get())
}
#[unsafe(no_mangle)]
extern "C" fn uacpi_kernel_wait_for_semaphore(s: usize, timeout: u16) -> i32 {
    status(get().and_then(|h| h.semaphore_wait(&Semaphore(id(s)), Wait::from_millis(timeout))))
}
#[unsafe(no_mangle)]
extern "C" fn uacpi_kernel_signal_semaphore(s: usize) {
    required().semaphore_signal(&Semaphore(id(s)));
}
#[unsafe(no_mangle)]
extern "C" fn uacpi_kernel_lock_spinlock(s: usize) -> usize {
    required().spinlock_lock(&Spinlock(id(s))).0
}
#[unsafe(no_mangle)]
extern "C" fn uacpi_kernel_unlock_spinlock(s: usize, flags: usize) {
    required().spinlock_unlock(&Spinlock(id(s)), InterruptState(flags));
}
#[unsafe(no_mangle)]
unsafe extern "C" fn uacpi_kernel_install_interrupt_handler(
    gsi: u32,
    call: unsafe extern "C" fn(*mut c_void) -> u32,
    ctx: *mut c_void,
    out: *mut usize,
) -> i32 {
    match get().and_then(|h| {
        h.interrupt_install(
            gsi,
            InterruptHandler {
                call,
                context: ctx as usize,
            },
        )
    }) {
        Ok(v) => {
            unsafe {
                out.write(v.0.get());
            }
            0
        }
        Err(e) => e.status(),
    }
}
#[unsafe(no_mangle)]
extern "C" fn uacpi_kernel_uninstall_interrupt_handler(
    _call: unsafe extern "C" fn(*mut c_void) -> u32,
    handle: usize,
) -> i32 {
    status(get().and_then(|h| h.interrupt_uninstall(&Interrupt(id(handle)))))
}
#[unsafe(no_mangle)]
extern "C" fn uacpi_kernel_schedule_work(
    kind: u32,
    item: usize,
    call: unsafe extern "C" fn(*mut c_void),
    ctx: *mut c_void,
) {
    let kind = match kind {
        0 => WorkKind::GpeOnBootCpu,
        1 => WorkKind::Notification,
        _ => panic!("invalid work kind"),
    };
    required().work_schedule(
        kind,
        &WorkItem(id(item)),
        Work {
            call,
            context: ctx as usize,
        },
    );
}
#[unsafe(no_mangle)]
extern "C" fn uacpi_kernel_wait_for_work_completion() -> i32 {
    status(get().and_then(|h| h.work_completion()))
}
// Breakpoint/Fatal handling is deliberately unsupported, never successful.
#[unsafe(no_mangle)]
extern "C" fn uacpi_kernel_handle_firmware_request(_request: *const c_void) -> i32 {
    HostError::Unsupported.status()
}
#[unsafe(no_mangle)]
unsafe extern "C" fn aluminos_pci_open(
    segment: u16,
    bus: u8,
    device: u8,
    function: u8,
    out: *mut usize,
) -> i32 {
    let result = PciAddress::new(segment, bus, device, function).and_then(|a| get()?.pci_open(a));
    match result {
        Ok(v) => {
            unsafe {
                out.write(v.0.get());
            }
            0
        }
        Err(e) => e.status(),
    }
}
#[unsafe(no_mangle)]
unsafe extern "C" fn uacpi_kernel_io_map(base: u64, bytes: usize, out: *mut usize) -> i32 {
    if bytes == 0 || base.checked_add(bytes as u64).is_none() {
        return HostError::Invalid.status();
    }
    match get().and_then(|h| h.io_map(base, bytes)) {
        Ok(v) => {
            unsafe {
                out.write(v.0.get());
            }
            0
        }
        Err(e) => e.status(),
    }
}
#[unsafe(no_mangle)]
extern "C" fn uacpi_kernel_free_semaphore(v: usize) {
    required().semaphore_free(Semaphore(id(v)));
}
#[unsafe(no_mangle)]
extern "C" fn uacpi_kernel_create_spinlock() -> usize {
    get()
        .and_then(|h| h.spinlock_create())
        .map_or(0, |v| v.0.get())
}
#[unsafe(no_mangle)]
extern "C" fn uacpi_kernel_free_spinlock(v: usize) {
    required().spinlock_free(Spinlock(id(v)));
}
#[unsafe(no_mangle)]
extern "C" fn uacpi_kernel_create_work_item() -> usize {
    get().and_then(|h| h.work_create()).map_or(0, |v| v.0.get())
}
#[unsafe(no_mangle)]
extern "C" fn uacpi_kernel_free_work_item(v: usize) {
    required().work_free(WorkItem(id(v)));
}
#[unsafe(no_mangle)]
extern "C" fn uacpi_kernel_pci_device_close(v: usize) {
    required().pci_close(PciDevice(id(v)));
}
#[unsafe(no_mangle)]
unsafe extern "C" fn uacpi_kernel_pci_read8(v: usize, offset: usize, out: *mut u8) -> i32 {
    if offset % 1 != 0 || offset.checked_add(1).is_none_or(|end| end > 4096) {
        return HostError::Invalid.status();
    }
    match get().and_then(|h| h.pci_read(&PciDevice(id(v)), offset, Width::U8)) {
        Ok(value) => {
            unsafe {
                out.write(value as u8);
            }
            0
        }
        Err(e) => e.status(),
    }
}
#[unsafe(no_mangle)]
extern "C" fn uacpi_kernel_pci_write8(v: usize, offset: usize, value: u8) -> i32 {
    if offset % 1 != 0 || offset.checked_add(1).is_none_or(|end| end > 4096) {
        return HostError::Invalid.status();
    }
    status(get().and_then(|h| h.pci_write(&PciDevice(id(v)), offset, Width::U8, value as u32)))
}
#[unsafe(no_mangle)]
unsafe extern "C" fn uacpi_kernel_pci_read16(v: usize, offset: usize, out: *mut u16) -> i32 {
    if offset % 2 != 0 || offset.checked_add(2).is_none_or(|end| end > 4096) {
        return HostError::Invalid.status();
    }
    match get().and_then(|h| h.pci_read(&PciDevice(id(v)), offset, Width::U16)) {
        Ok(value) => {
            unsafe {
                out.write(value as u16);
            }
            0
        }
        Err(e) => e.status(),
    }
}
#[unsafe(no_mangle)]
extern "C" fn uacpi_kernel_pci_write16(v: usize, offset: usize, value: u16) -> i32 {
    if offset % 2 != 0 || offset.checked_add(2).is_none_or(|end| end > 4096) {
        return HostError::Invalid.status();
    }
    status(get().and_then(|h| h.pci_write(&PciDevice(id(v)), offset, Width::U16, value as u32)))
}
#[unsafe(no_mangle)]
unsafe extern "C" fn uacpi_kernel_pci_read32(v: usize, offset: usize, out: *mut u32) -> i32 {
    if offset % 4 != 0 || offset.checked_add(4).is_none_or(|end| end > 4096) {
        return HostError::Invalid.status();
    }
    match get().and_then(|h| h.pci_read(&PciDevice(id(v)), offset, Width::U32)) {
        Ok(value) => {
            unsafe {
                out.write(value as u32);
            }
            0
        }
        Err(e) => e.status(),
    }
}
#[unsafe(no_mangle)]
extern "C" fn uacpi_kernel_pci_write32(v: usize, offset: usize, value: u32) -> i32 {
    if offset % 4 != 0 || offset.checked_add(4).is_none_or(|end| end > 4096) {
        return HostError::Invalid.status();
    }
    status(get().and_then(|h| h.pci_write(&PciDevice(id(v)), offset, Width::U32, value as u32)))
}
#[unsafe(no_mangle)]
extern "C" fn uacpi_kernel_io_unmap(v: usize) {
    required().io_unmap(IoRange(id(v)));
}
#[unsafe(no_mangle)]
unsafe extern "C" fn uacpi_kernel_io_read8(v: usize, offset: usize, out: *mut u8) -> i32 {
    match get().and_then(|h| h.io_read(&IoRange(id(v)), offset, Width::U8)) {
        Ok(value) => {
            unsafe {
                out.write(value as u8);
            }
            0
        }
        Err(e) => e.status(),
    }
}
#[unsafe(no_mangle)]
extern "C" fn uacpi_kernel_io_write8(v: usize, offset: usize, value: u8) -> i32 {
    status(get().and_then(|h| h.io_write(&IoRange(id(v)), offset, Width::U8, value as u32)))
}
#[unsafe(no_mangle)]
unsafe extern "C" fn uacpi_kernel_io_read16(v: usize, offset: usize, out: *mut u16) -> i32 {
    match get().and_then(|h| h.io_read(&IoRange(id(v)), offset, Width::U16)) {
        Ok(value) => {
            unsafe {
                out.write(value as u16);
            }
            0
        }
        Err(e) => e.status(),
    }
}
#[unsafe(no_mangle)]
extern "C" fn uacpi_kernel_io_write16(v: usize, offset: usize, value: u16) -> i32 {
    status(get().and_then(|h| h.io_write(&IoRange(id(v)), offset, Width::U16, value as u32)))
}
#[unsafe(no_mangle)]
unsafe extern "C" fn uacpi_kernel_io_read32(v: usize, offset: usize, out: *mut u32) -> i32 {
    match get().and_then(|h| h.io_read(&IoRange(id(v)), offset, Width::U32)) {
        Ok(value) => {
            unsafe {
                out.write(value as u32);
            }
            0
        }
        Err(e) => e.status(),
    }
}
#[unsafe(no_mangle)]
extern "C" fn uacpi_kernel_io_write32(v: usize, offset: usize, value: u32) -> i32 {
    status(get().and_then(|h| h.io_write(&IoRange(id(v)), offset, Width::U32, value as u32)))
}

#[unsafe(no_mangle)]
unsafe extern "C" fn uacpi_kernel_mmio_read8(p: *mut u8) -> u8 {
    unsafe { required().memory_read(NonNull::new(p).expect("null MMIO"), MemoryWidth::U8) as u8 }
}
#[unsafe(no_mangle)]
unsafe extern "C" fn uacpi_kernel_mmio_write8(p: *mut u8, value: u8) {
    unsafe {
        required().memory_write(
            NonNull::new(p).expect("null MMIO"),
            MemoryWidth::U8,
            value as u64,
        );
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn uacpi_kernel_mmio_read16(p: *mut u8) -> u16 {
    unsafe { required().memory_read(NonNull::new(p).expect("null MMIO"), MemoryWidth::U16) as u16 }
}
#[unsafe(no_mangle)]
unsafe extern "C" fn uacpi_kernel_mmio_write16(p: *mut u8, value: u16) {
    unsafe {
        required().memory_write(
            NonNull::new(p).expect("null MMIO"),
            MemoryWidth::U16,
            value as u64,
        );
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn uacpi_kernel_mmio_read32(p: *mut u8) -> u32 {
    unsafe { required().memory_read(NonNull::new(p).expect("null MMIO"), MemoryWidth::U32) as u32 }
}
#[unsafe(no_mangle)]
unsafe extern "C" fn uacpi_kernel_mmio_write32(p: *mut u8, value: u32) {
    unsafe {
        required().memory_write(
            NonNull::new(p).expect("null MMIO"),
            MemoryWidth::U32,
            value as u64,
        );
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn uacpi_kernel_mmio_read64(p: *mut u8) -> u64 {
    unsafe { required().memory_read(NonNull::new(p).expect("null MMIO"), MemoryWidth::U64) as u64 }
}
#[unsafe(no_mangle)]
unsafe extern "C" fn uacpi_kernel_mmio_write64(p: *mut u8, value: u64) {
    unsafe {
        required().memory_write(
            NonNull::new(p).expect("null MMIO"),
            MemoryWidth::U64,
            value as u64,
        );
    }
}
