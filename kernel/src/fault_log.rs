//! An unwind handler only gathers evidence. Its task writes the record after
//! the owned operation and all of its destructors have left the boundary.
#![forbid(unsafe_code)]
use core::{fmt::{self, Write}, sync::atomic::{AtomicBool, Ordering}};
use aluminos_ext4::{CreateOptions, Error};
use aluminos_scheduler::Thread;
use crate::ext4_channel::Channel;

const SIZE: usize = 4096;
const HEADER: usize = 24;
const SLOTS: usize = 8;
const LEGACY_MAGIC: &[u8; 8] = b"ALUMFLT1";
const MAGIC: &[u8; 8] = b"ALUMFLT2";

// CRC covers the sequence and payload so a torn overwrite cannot masquerade
// as the most recent crash. Length is included through the slice bounds.
fn checksum(sequence: u64, payload: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for byte in sequence.to_le_bytes().iter().chain(payload) {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb88320 & 0u32.wrapping_sub(crc & 1));
        }
    }
    !crc
}
fn valid_sequence(page: &[u8; SIZE], slot: usize) -> Option<u64> {
    let seq = u64::from_le_bytes(page[8..16].try_into().ok()?);
    if seq.checked_sub(1)? % SLOTS as u64 != slot as u64 { return None }
    let len = u32::from_le_bytes(page[16..20].try_into().ok()?) as usize;
    if !(1..=SIZE-HEADER).contains(&len) { return None }
    let crc = u32::from_le_bytes(page[20..24].try_into().ok()?);
    let valid = (&page[..8] == MAGIC && crc == checksum(seq, &page[HEADER..HEADER+len]))
        || (&page[..8] == LEGACY_MAGIC && crc == 0);
    valid.then_some(seq)
}
static ROOT: spin::Once<&'static Channel<'static>> = spin::Once::new();
static WRITING: AtomicBool = AtomicBool::new(false);
static PERSISTED: AtomicBool = AtomicBool::new(false);
static RECORDS: [spin::Mutex<Record>; crate::arch::CPU_CAPACITY] =
    [const { spin::Mutex::new(Record { bytes: [0; SIZE], used: HEADER }) }; crate::arch::CPU_CAPACITY];

pub(crate) struct Record { bytes: [u8; SIZE], used: usize }
impl Write for Record {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        let n = text.len().min(SIZE - self.used);
        self.bytes[self.used..self.used+n].copy_from_slice(&text.as_bytes()[..n]);
        self.used += n;
        Ok(())
    }
}
pub(crate) fn install(channel: &'static Channel<'static>) {
    ROOT.call_once(|| channel);
}
#[allow(dead_code, reason = "Queried by arch trial-reset grace window when supported")]
pub(crate) fn is_installed() -> bool {
    ROOT.get().is_some()
}
#[allow(dead_code, reason = "Queried by arch trial-reset grace window when supported")]
pub(crate) fn is_persisted() -> bool {
    PERSISTED.load(Ordering::Acquire)
}
pub(crate) fn capture(info: &core::panic::PanicInfo<'_>) {
    let Some(cpu) = crate::arch::runtime::current_cpu_index() else { return };
    let Some(mut record) = RECORDS[cpu].try_lock() else { return };
    record.used = HEADER;
    let _ = writeln!(record, "cpu={cpu} {info}");
    record.used = record.used.min(HEADER + 512);
    crate::browser_guest::write_fault_trace(&mut *record);
    let _ = writeln!(record, "\njournal:");
    let start = record.used;
    if let Some(n) = crate::boot_console::try_snapshot(&mut record.bytes[start..]) {
        record.used += n;
    }
}
// A terminal exception can stop a CPU on its exception stack. A surviving
// scheduled client can still submit a normal transaction to the root owner.
pub(crate) fn observe_terminal(thread: &dyn Thread) {
    static CLAIMED: AtomicBool = AtomicBool::new(false);
    if ROOT.get().is_none() || CLAIMED.load(Ordering::Acquire) { return }
    #[cfg(not(test))]
    let mut buf = [0; crate::boot_journal::FATAL_BYTES];
    let cause = if let Some((vector, pc, address)) = crate::arch::terminal_exception() {
        TerminalCause::Exception { vector, pc, address }
    } else {
        #[cfg(test)]
        return;
        #[cfg(not(test))]
        {
            let len = crate::boot_journal::fatal_bytes(&mut buf);
            if len == 0 { return }
            TerminalCause::Fatal(&buf[..len])
        }
    };
    if CLAIMED.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire).is_err() { return }
    if persist_terminal(thread, cause).is_ok() {
        PERSISTED.store(true, Ordering::Release);
    } else {
        CLAIMED.store(false, Ordering::Release);
    }
}
enum TerminalCause<'a> {
    Exception { vector: u64, pc: u64, address: u64 },
    Fatal(&'a [u8]),
}
impl TerminalCause<'_> {
    fn write_header(self, record: &mut Record) {
        match self {
            TerminalCause::Exception { vector, pc, address } => {
                let _ = write!(record, "terminal exception vector={vector:#x} pc={pc:#x} addr={address:#x}");
                crate::arch::describe_terminal_frame(record);
                crate::win64_runtime::describe_terminal_win64(pc, crate::arch::terminal_frame_sp(), record);
            }
            TerminalCause::Fatal(bytes) => {
                let _ = record.write_str("terminal fatal: ");
                for chunk in bytes.utf8_chunks() {
                    let _ = record.write_str(chunk.valid());
                    if !chunk.invalid().is_empty() { let _ = record.write_char(char::REPLACEMENT_CHARACTER); }
                }
            }
        }
    }
}
#[cold]
#[inline(never)]
fn persist_terminal(thread: &dyn Thread, cause: TerminalCause<'_>) -> Result<(), Error> {
    let mut record = Record { bytes: [0; SIZE], used: HEADER };
    cause.write_header(&mut record);
    let _ = writeln!(record, "\njournal:");
    let start = record.used;
    if let Some(len) = crate::boot_console::try_snapshot(&mut record.bytes[start..]) {
        record.used += len;
    }
    flush(thread, record)
}
struct Writer;
impl Drop for Writer {
    fn drop(&mut self) { WRITING.store(false, Ordering::Release); }
}
/// Claim the failed task's snapshot before releasing its CPU boundary.
pub(crate) fn take() -> Result<Record, Error> {
    let cpu = crate::arch::runtime::current_cpu_index().ok_or(Error::State)?;
    let mut record = RECORDS[cpu].try_lock().ok_or(Error::State)?;
    if record.used == HEADER { return Err(Error::State) }
    Ok(core::mem::replace(&mut *record, Record { bytes: [0; SIZE], used: HEADER }))
}
pub(crate) fn flush(thread: &dyn Thread, record: Record) -> Result<(), Error> {
    let channel = ROOT.get().ok_or(Error::State)?;
    let Record { mut bytes, used } = record;
    while WRITING.compare_exchange(false,true,Ordering::Acquire,Ordering::Relaxed).is_err() {
        thread.yield_now();
    }
    let _writer = Writer;
    let root = channel.open_owned(thread, "/", true)?;
    let file = match root.open_relative_options("kernel-faults", false, false) {
        Ok(file) => file,
        Err(Error::NotFound) => root.create_open("kernel-faults", CreateOptions {
            mode: 0o100600, uid: 0, gid: 0, generation: 1, seconds: 0, nanoseconds: 0,
        })?,
        Err(error) => return Err(error),
    };
    let mut latest = 0u64;
    let metadata = file.opened_metadata();
    if metadata.uid != 0 || metadata.mode != 0o100600 || metadata.links != 1
        || metadata.size > (SIZE * SLOTS) as u64 {
        return Err(Error::Denied);
    }
    let length = metadata.size;
    for slot in 0..SLOTS {
        let offset = (slot * SIZE) as u64;
        if offset + SIZE as u64 > length { break }
        let mut previous = [0; SIZE];
        if file.read_at(offset, &mut previous)? != SIZE { return Err(Error::Corrupt) }
        if let Some(seq) = valid_sequence(&previous, slot) { latest = latest.max(seq); }
    }
    let sequence = latest.checked_add(1).ok_or(Error::State)?;
    let slot = (latest % SLOTS as u64) * SIZE as u64;
    bytes[..8].copy_from_slice(MAGIC);
    bytes[8..16].copy_from_slice(&sequence.to_le_bytes());
    bytes[16..20].copy_from_slice(&((used - HEADER) as u32).to_le_bytes());
    let crc = checksum(sequence, &bytes[HEADER..used]);
    bytes[20..24].copy_from_slice(&crc.to_le_bytes());
    bytes[used..].fill(0);
    file.write(Some(slot), &bytes, 0, 0)?;
    file.sync(false)?;
    root.sync(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fatal_header_preserves_text_and_replaces_truncated_utf8() {
        let mut record = Record { bytes: [0; SIZE], used: HEADER };
        TerminalCause::Fatal(b"OOM \xe2\x82\xac \xf0\x9f").write_header(&mut record);
        assert_eq!(&record.bytes[HEADER..record.used], "terminal fatal: OOM € �".as_bytes());
    }
}
