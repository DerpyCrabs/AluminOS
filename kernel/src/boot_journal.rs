//! Bounded pre-allocation byte log. A snapshot returns the newest bytes in order.
// A single completed vkQuake profile produces over 1 MiB before the network
// owner gets another turn. Retain burst output without blocking the producer.
#[cfg(not(test))]
pub(crate) const CAPACITY: usize = 4 * 1024 * 1024;
// The early echo and one-shot snapshot retain their original protocol size.
#[cfg(not(test))]
pub(crate) const SNAPSHOT_BYTES: usize = 16 * 1024;
use core::{fmt::{self, Write}, sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering}};

// Separate storage from the console lock: a failure can interrupt its owner.
pub(crate) const FATAL_BYTES: usize = 1024;
#[repr(C, align(64))]
struct FatalRecord {
    bytes: [AtomicU8; FATAL_BYTES],
    length: AtomicUsize,
    claimed: AtomicBool,
}
impl FatalRecord {
    const fn new() -> Self {
        Self { bytes: [const { AtomicU8::new(0) }; FATAL_BYTES], length: AtomicUsize::new(0), claimed: AtomicBool::new(false) }
    }
    fn publish(&self, args: fmt::Arguments<'_>) {
        self.publish_with(|writer| { let _ = writer.write_fmt(args); });
    }
    fn publish_with(&self, fill: impl FnOnce(&mut FatalWriter<'_>)) {
        if self.claimed.swap(true, Ordering::AcqRel) { return; }
        let mut writer = FatalWriter { bytes: &self.bytes, used: 0 };
        fill(&mut writer);
        self.length.store(writer.used, Ordering::Release);
        #[cfg(not(test))]
        crate::arch::persist_record(self);
    }
}
struct FatalWriter<'a> { bytes: &'a [AtomicU8], used: usize }
impl Write for FatalWriter<'_> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        for byte in text.bytes().take(self.bytes.len() - 1 - self.used) {
            self.bytes[self.used].store(byte, Ordering::Relaxed);
            self.used += 1;
        }
        Ok(())
    }
}
static FIRST_FATAL: FatalRecord = FatalRecord::new();
/// Available even when the normal console lock is held by a stopped CPU.
#[cfg(not(test))]
pub(crate) fn fatal_bytes(output: &mut [u8]) -> usize {
    let count = FIRST_FATAL.length.load(Ordering::Acquire).min(output.len());
    for (dst, src) in output[..count].iter_mut().zip(&FIRST_FATAL.bytes) {
        *dst = src.load(Ordering::Relaxed);
    }
    count
}
#[cfg(not(test))]
#[track_caller]
pub(crate) fn record_reason(reason: fmt::Arguments<'_>) {
    FIRST_FATAL.publish(format_args!("{reason} at {}", core::panic::Location::caller()));
}
/// Publish the reason before walking the stack so a secondary fault in the
/// unwinder still leaves the original failure available to the reset observer.
#[cfg(not(test))]
pub(crate) fn record_panic(info: &core::panic::PanicInfo<'_>) {
    FIRST_FATAL.publish_with(|writer| {
        // Reserve half the record for registers and the bounded unwind trace.
        let mut reason = FatalWriter { bytes: &writer.bytes[..512], used: 0 };
        let _ = writeln!(reason, "{info}");
        writer.used = reason.used;
        FIRST_FATAL.length.store(writer.used, Ordering::Release);
        crate::arch::persist_record(&FIRST_FATAL);
        crate::browser_guest::write_fault_trace(writer);
    });
}
pub(crate) struct Journal<const N: usize> {
    bytes: [u8; N],
    next: usize,
    len: usize,
    written: u64,
    fatal_reported: bool,
}
impl<const N: usize> Journal<N> {
    pub(crate) const fn new() -> Self {
        assert!(N > 0);
        Self { bytes: [0; N], next: 0, len: 0, written: 0, fatal_reported: false }
    }
    pub(crate) fn push(&mut self, byte: u8) {
        self.written = self.written.saturating_add(1);
        self.bytes[self.next] = byte;
        self.next = (self.next + 1) % N;
        self.len = (self.len + 1).min(N);
    }
    fn append_fatal(&mut self, fatal: &FatalRecord) {
        if self.fatal_reported { return; }
        let count = fatal.length.load(Ordering::Acquire);
        if count == 0 { return; }
        self.fatal_reported = true;
        for byte in b"\nAluminOS: terminal failure: " { self.push(*byte); }
        for byte in &fatal.bytes[..count] { self.push(byte.load(Ordering::Relaxed)); }
        self.push(b'\n');
    }
    pub(crate) fn read_since(&mut self, cursor: u64, out: &mut [u8]) -> (u64, usize) {
        self.append_fatal(&FIRST_FATAL);
        let oldest = self.written - self.len as u64;
        let first = cursor.clamp(oldest, self.written);
        let remaining = (self.written - first) as usize;
        let count = remaining.min(out.len());
        let index = (self.next + N - remaining) % N;
        let head = count.min(N - index);
        out[..head].copy_from_slice(&self.bytes[index..index+head]);
        out[head..count].copy_from_slice(&self.bytes[..count-head]);
        (first, count)
    }
    pub(crate) fn snapshot(&mut self, output: &mut [u8]) -> usize {
        self.append_fatal(&FIRST_FATAL);
        let count = output.len().min(self.len);
        let first = (self.next + N - count) % N;
        let head = count.min(N - first);
        output[..head].copy_from_slice(&self.bytes[first..first + head]);
        output[head..count].copy_from_slice(&self.bytes[..count - head]);
        count
    }
}
impl<const N: usize> fmt::Write for Journal<N> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        for byte in text.bytes() { self.push(byte); }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::Journal;
    #[test]
    fn fatal_survives_console_contention_and_is_reported_once() {
        let record = super::FatalRecord::new();
        let mut log = Journal::<128>::new();
        log.append_fatal(&record);
        record.publish(format_args!("first fault {}", 7));
        record.publish(format_args!("secondary failure"));
        log.append_fatal(&record);
        log.append_fatal(&record);
        let mut out = [0; 128];
        let count = log.snapshot(&mut out);
        assert_eq!(&out[..count], b"\nAluminOS: terminal failure: first fault 7\n");
    }
    #[test]
    fn follow_reports_overwrite_and_resumes_exactly() {
        let mut log = Journal::<4>::new();
        for byte in *b"abcdef" { log.push(byte); }
        let mut buf = [0; 3];
        assert_eq!(log.read_since(0, &mut buf), (2, 3));
        assert_eq!(&buf, b"cde");
        assert_eq!(log.read_since(5, &mut buf), (5, 1));
        assert_eq!(buf[0], b'f');
        assert_eq!(log.read_since(6, &mut buf), (6, 0));
    }
    #[test]
    fn snapshot_preserves_order_across_overwrite_and_short_reads() {
        let mut log = Journal::<4>::new();
        let mut out = [0; 6];
        assert_eq!(log.snapshot(&mut out), 0);
        for byte in *b"ab" { log.push(byte); }
        assert_eq!(log.snapshot(&mut out), 2);
        assert_eq!(&out[..2], b"ab");
        for byte in *b"cdefg" { log.push(byte); }
        assert_eq!(log.snapshot(&mut out), 4);
        assert_eq!(&out[..4], b"defg");
        assert_eq!(log.snapshot(&mut out[..2]), 2);
        assert_eq!(&out[..2], b"fg");
    }
}
