//! Early x86 diagnostic output. The retained byte journal survives display handoff.
use core::fmt::{self, Write};
use aluminos_display::ValidatedBootDisplay;
use spin::Mutex;

const GLYPHS: &[u8; 95 * 16] = include_bytes!("../../resources/fonts/cjk/boot-ascii.bin");
use crate::boot_journal::CAPACITY;
struct Screen { display: ValidatedBootDisplay, x: usize, y: usize }
struct Log { screen: Option<Screen>, journal: crate::boot_journal::Journal<CAPACITY> }
static LOG: Mutex<Log> = Mutex::new(Log { screen: None, journal: crate::boot_journal::Journal::new() });

impl Screen {
    fn put(&mut self, byte: u8) {
        let info = self.display.info();
        let rows = info.height() as usize / 16;
        let cols = info.width() as usize / 8;
        match byte {
            b'\r' => self.x = 0,
            b'\n' => { self.x = 0; self.y = (self.y + 1) % rows; }
            _ => {
                if self.x == cols { self.x = 0; self.y = (self.y + 1) % rows; }
                if self.x == 0 {
                    for row in 0..16 {
                        let start = (self.y * 16 + row) * info.pitch();
                        for col in 0..info.width() as usize {
                            // SAFETY: each store addresses a visible pixel of this owned text row.
                            unsafe { ((self.display.virtual_base() as usize + start + col * 4) as *mut u32).write_volatile(0); }
                        }
                    }
                }
                let ascii = if (32..=126).contains(&byte) { byte } else { b'?' };
                let glyph = usize::from(ascii - 32) * 16;
                let white = info.shifts().iter().fold(0u32, |pixel, shift| pixel | (255 << shift));
                for row in 0..16 {
                    let start = (self.y * 16 + row) * info.pitch() + self.x * 32;
                    for col in 0..8 {
                        let pixel = if GLYPHS[glyph + row] & (128 >> col) != 0 { white } else { 0 };
                        // SAFETY: validated pitch and dimensions bound each complete cell;
                        // the boot CPU owns the loader framebuffer until release_screen.
                        unsafe { ((self.display.virtual_base() as usize + start + col * 4) as *mut u32).write_volatile(pixel); }
                    }
                }
                self.x += 1;
            }
        }
    }
}
impl Log {
    fn put(&mut self, byte: u8) {
        self.journal.push(byte);
        if let Some(screen) = &mut self.screen { screen.put(byte); }
    }
}
impl Write for Log {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for byte in s.bytes() { self.put(byte); }
        Ok(())
    }
}
// Interrupt handlers and ordinary tasks share this log on every CPU.
fn with_log<R>(operation: impl FnOnce(&mut Log) -> R) -> R {
    crate::arch::runtime::with_local_interrupts_masked(|| operation(&mut LOG.lock()))
}
pub fn install(display: ValidatedBootDisplay) {
    if display.info().width() >= 8 && display.info().height() >= 16 {
        with_log(|log| log.screen = Some(Screen { display, x: 0, y: 0 }));
    }
}
pub(crate) fn journal_line(args: fmt::Arguments<'_>) {
    with_log(|log| { let _ = writeln!(log.journal, "{args}"); });
}
pub fn release_screen() { with_log(|log| log.screen = None); }
pub fn put(byte: u8) { with_log(|log| log.put(byte)); }
pub fn panic(info: &core::panic::PanicInfo<'_>) {
    crate::arch::runtime::with_local_interrupts_masked(|| {
        if let Some(mut log) = LOG.try_lock() { let _ = writeln!(log, "\n{info}"); }
    });
}

/// Persist the journal's backing memory before a supervised firmware reset.
/// Flushing cache lines needs no log lock and can run if its owner has failed.
pub(crate) fn persist_for_reset() {
    let cpu = core::arch::x86_64::__cpuid(1);
    let line = ((cpu.ebx as usize >> 8) & 255) * 8;
    if cpu.edx & (1 << 19) == 0 || line == 0 { return; }
    let base = core::ptr::addr_of!(LOG).cast::<u8>();
    let bytes = core::mem::size_of_val(&LOG);
    for offset in (0..bytes).step_by(line) {
        unsafe { core::arch::x86_64::_mm_clflush(base.add(offset)); }
    }
    unsafe {
        core::arch::x86_64::_mm_clflush(base.add(bytes - 1));
        core::arch::x86_64::_mm_mfence();
    }
}

pub fn snapshot(output: &mut [u8]) -> usize { with_log(|log| log.journal.snapshot(output)) }

pub(crate) fn try_snapshot(output: &mut [u8]) -> Option<usize> {
    crate::arch::runtime::with_local_interrupts_masked(|| Some(LOG.try_lock()?.journal.snapshot(output)))
}

fn read_log(log: &mut Log, cursor: u64, bytes: &mut [u8]) -> (u64, usize) {
    #[cfg(target_arch="x86_64")]
    if let Some((vector, pc, cr2)) = crate::arch::faults::terminal_exception() {
        static REPORTED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
        if !REPORTED.swap(true, core::sync::atomic::Ordering::Relaxed) {
            let _ = writeln!(log, "AluminOS: terminal exception vector={vector} rip={pc:#x} cr2={cr2:#x}");
        }
    }
    #[cfg(all(target_arch="x86_64", feature="test-network"))]
    if let Some(location) = crate::arch::tco::reset_location() {
        static REPORTED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
        if !REPORTED.swap(true, core::sync::atomic::Ordering::Relaxed) {
            let _ = writeln!(log, "AluminOS: trial reset at {location}");
        }
    }
    log.journal.read_since(cursor, bytes)
}

pub(crate) fn read_since(cursor: u64, bytes: &mut [u8]) -> (u64, usize) {
    with_log(|log| read_log(log, cursor, bytes))
}

pub(crate) fn try_read_since(cursor: u64, bytes: &mut [u8]) -> Option<(u64,usize)> {
    crate::arch::runtime::with_local_interrupts_masked(|| Some(read_log(&mut *LOG.try_lock()?, cursor, bytes)))
}
