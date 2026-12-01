//! Concurrent production file-store operations without foreign runtime entry.
#![forbid(unsafe_code)]
use alloc::sync::Arc;
use crate::personality_backend::{SharedFiles, FileStore, PermissionPolicy};
use aluminos_native_services::{Timestamp, Permissions, OpenOptions, Access, WritePosition};
use core::sync::atomic::{AtomicU64, Ordering};
use crate::arch::smp_frames::{barrier, ROUNDS};
static FILES: spin::Mutex<Option<Arc<SharedFiles>>> = spin::Mutex::new(None);
static COMPLETED: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
static ELAPSED: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
fn now() -> Timestamp { Timestamp { seconds: 1, nanos: 0 } }
pub(crate) fn initialize() -> Result<(), &'static str> {
    fn shared<T: Send + Sync>() {}
    shared::<SharedFiles>();
    let permissions = Permissions { read: true, write: true, execute: true };
    let mut store = FileStore::new(16384, PermissionPolicy { root: permissions, maximum_created: permissions, allow_create: true }, now())
        .map_err(|_| "file store construction")?;
    let index = store.open("/shared", OpenOptions { access: Access::ReadWrite, create: true,
        exclusive: true, truncate: false, directory: false, follow_links: true, permissions:permissions.into() }, now()).map_err(|_| "file create")?;
    if index != 1 { return Err("file identity"); }
    *FILES.lock() = Some(Arc::new(SharedFiles { store: spin::Mutex::new(store) }));
    Ok(())
}
pub(crate) fn elapsed(id: usize) -> u64 { ELAPSED[id].load(Ordering::Acquire) }
pub(crate) fn exercise(id: usize, ticks: fn() -> u64, frequency: u64) -> Result<(), &'static str> {
    let files = FILES.lock().clone().ok_or("file service absent")?;
    let start = ticks();
    for round in 0..ROUNDS {
        let bytes = [id as u8, round as u8, (round >> 8) as u8, 0xa5, !(id as u8), !(round as u8), !((round >> 8) as u8), 0x5a];
        let written = files.store.lock().write(1, WritePosition::Append, &bytes, now()).map_err(|_| "concurrent append")?;
        if written.bytes != 8 || written.next % 8 != 0 { return Err("append extent"); }
        barrier(id, 24 * ROUNDS + round + 1, ticks, frequency)?;
        let metadata = files.store.lock().metadata(1).map_err(|_| "concurrent metadata")?;
        if metadata.length < (round + 1) * 32 { return Err("append publication"); }
        COMPLETED[id].fetch_add(1, Ordering::Release);
    }
    ELAPSED[id].store(ticks().wrapping_sub(start), Ordering::Release);
    Ok(())
}
pub(crate) fn finish() -> Result<(), &'static str> {
    let files = FILES.lock().take().ok_or("file service absent")?;
    if Arc::strong_count(&files) != 1 || (0..4).any(|id| COMPLETED[id].load(Ordering::Acquire) != ROUNDS) {
        return Err("file producer retirement");
    }
    {
        let mut store = files.store.lock();
        let mut bytes = [0; 8192];
        if store.metadata(1).map_err(|_| "file final metadata")?.length != bytes.len() as u64
            || store.read(1, 0, &mut bytes, now()).map_err(|_| "file final read")? != bytes.len() { return Err("append final length"); }
        let mut seen = [[false; 256]; 4];
        for record in bytes.chunks_exact(8) {
            let id = record[0] as usize;
            let round = u16::from_le_bytes([record[1], record[2]]) as usize;
            if id >= 4 || round >= 256 || seen[id][round] || record[3] != 0xa5 || record[7] != 0x5a
                || record[4] != !record[0] || record[5] != !record[1] || record[6] != !record[2] { return Err("torn/lost/duplicate append"); }
            seen[id][round] = true;
        }
        if seen.iter().flatten().any(|&value| !value) { return Err("missing append"); }
    }
    drop(files);
    Ok(())
}
