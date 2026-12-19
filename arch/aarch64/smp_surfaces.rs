//! Exercise shared surface ownership with admitted CPU identities.
#[path = "surface_registry.rs"]
mod registry;
use alloc::sync::Arc;
use core::sync::atomic::{AtomicU64, Ordering};
use registry::{Registry, WriteView, Layout, Prepared, Error};
use crate::arch::smp_frames::{barrier, ROUNDS};
use aluminos_scene::SurfaceError;
static REGISTRY: spin::Mutex<Option<Arc<Registry<usize>>>> = spin::Mutex::new(None);
static ADDRESSES: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
static COMPLETED: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
pub(crate) fn initialize() {
    *REGISTRY.lock() = Some(Arc::new(Registry::new()));
}
pub(crate) fn finish() -> bool {
    let registry = REGISTRY.lock().take();
    let valid = registry.as_ref().is_some_and(|r| Arc::strong_count(r) == 1 && (0..4).all(|id| r.image(id as u64, ADDRESSES[id].load(Ordering::Acquire) as usize).is_err()));
    drop(registry);
    valid
}
pub(crate) fn rounds(id: usize) -> u64 { COMPLETED[id].load(Ordering::Acquire) }
pub(crate) fn exercise(id: usize, ticks: fn() -> u64, frequency: u64) -> Result<(), &'static str> {
    let registry = REGISTRY.lock().clone().ok_or("surface registry absent")?;
    let layout = Layout { width: 16, height: 16, x: 0, y: 0 };
    let prepared = Prepared::new(16, 16, layout).map_err(|_| "surface allocation")?;
    let view = registry.install(id as u64, prepared, id).map_err(|_| "surface create")?;
    registry.bind(view.handle, id + 1, id).map_err(|_| "surface bind")?;
    ADDRESSES[id].store(view.pixels as u64, Ordering::Release);
    for round in 0..ROUNDS {
        let write = if round == 0 { view } else { registry.begin(id + 1, id).map_err(|_| "surface begin")? };
        if write.pixels != view.pixels { return Err("surface allocation changed"); }
        // SAFETY: authentic registry grants this CPU the sole writer interval;
        // no Image or Rust byte reference exists until this CPU calls finish.
        unsafe { paint(write, (id + 1) as u8); }
        if registry.finish(view.handle, (id + 1) % 4).is_ok() { return Err("surface wrong writer admitted"); }
        registry.finish(view.handle, id).map_err(|_| "surface finish")?;
        let own = registry.image(id as u64, view.pixels as usize).map_err(|_| "surface own reader")?;
        let phase = 11 * ROUNDS + 3 * round;
        barrier(id, phase + 1, ticks, frequency)?;
        if !matches!(registry.begin(id + 1, id), Err(Error::Surface(SurfaceError::RetainedReaders))) {
            return Err("surface retained writer admitted");
        }
        for peer in 0..4 {
            let image = registry.image(peer as u64, ADDRESSES[peer].load(Ordering::Acquire) as usize)
                .map_err(|_| "surface peer reader")?;
            if image.bytes().chunks_exact(4).any(|pixel| pixel != [peer as u8 + 1, 0, 0, 255]) {
                return Err("surface peer contents");
            }
        }
        barrier(id, phase + 2, ticks, frequency)?;
        drop(own);
        barrier(id, phase + 3, ticks, frequency)?;
        COMPLETED[id].fetch_add(1, Ordering::Release);
    }
    let last = registry.image(id as u64, view.pixels as usize).map_err(|_| "surface final reader")?;
    registry.release(view.handle).map_err(|_| "surface release")?;
    if last.bytes()[0] != id as u8 + 1 { return Err("surface released reader invalid"); }
    drop(last);
    Ok(())
}
unsafe fn paint(view: WriteView, value: u8) {
    // SAFETY: caller holds the authentic exclusive foreign write interval; this
    // exact stride/height belongs to that stable allocation. Borrow ends here.
    let bytes = unsafe { core::slice::from_raw_parts_mut(view.pixels, view.stride * view.height as usize) };
    for pixel in bytes.chunks_exact_mut(4) { pixel.copy_from_slice(&[value, 0, 0, 255]); }
}
