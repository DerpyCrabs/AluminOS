// SPDX-License-Identifier: GPL-2.0
//! R615 GEM_IMPORT_NVKMS_MEMORY. Same-device PRIME reuses the typed GEM
//! object, so the DMA-BUF holds the original allocation past GEM_CLOSE.
//! A foreign attachment or a CPU mapping must never receive shmem pages.
#[cfg(not(test))]
use super::*;

const PRIVATE_BYTES: usize = 28;

// NvKmsKapiPrivImportMemoryParams, nvkms-kapi-private.h. NvBool is a
// single byte with trailing ABI padding, not a four-byte flag.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Layout {
    Pitch,
    Block {
        log_y: u32,
        pitch: u32,
        generic: bool,
    },
}

fn request(req: &[u64; 4]) -> Option<usize> {
    let [bytes, ptr, len, out] = *req;
    if bytes == 0 || bytes & 4095 != 0 || ptr == 0 || len != PRIVATE_BYTES as u64 || out >> 32 != 0
    {
        return None;
    }
    usize::try_from(ptr).ok()?.checked_add(PRIVATE_BYTES)?;
    usize::try_from(bytes).ok()
}

fn descriptor(p: &[u8; PRIVATE_BYTES]) -> Option<u32> {
    let fd = u32::from_le_bytes(p[..4].try_into().ok()?);
    (fd <= i32::MAX as u32).then_some(fd)
}

fn layout(p: &[u8; PRIVATE_BYTES], bytes: u64, size: u64, kind: u8) -> Option<Layout> {
    if bytes != size || !matches!(kind, 0 | 6) {
        return None;
    }
    let word = |n: usize| u32::from_le_bytes(p[n..n + 4].try_into().unwrap());
    // R615 NvKmsSurfaceMemoryLayoutBlockLinear=0, Pitch=1. The block
    // substructure of a pitch surface is inactive. Explicit DRM layout
    // can also omit the private geometry; preserve the physical kind.
    match word(4) {
        1 if kind == 0 => Some(Layout::Pitch),
        0 if kind == 0 && p[8..25].iter().all(|&b| b == 0) => Some(Layout::Pitch),
        0 if kind == 6 => {
            let (log_y, pitch) = (word(12), word(20));
            if word(8) != 0 || word(16) != 0 || log_y > 5 || p[24] > 1 {
                return None;
            }
            // A 2D GA106 block contains 2^y 64x8 byte GOBs.
            if u64::from(pitch) * (512 << log_y) > bytes {
                return None;
            }
            Some(Layout::Block {
                log_y,
                pitch,
                generic: p[24] != 0,
            })
        }
        _ => None,
    }
}

#[cfg(not(test))]
type Gem = drm::gem::shmem::Object<super::super::NovaObject>;

#[cfg(not(test))]
pub(crate) struct Imported {
    memory: Arc<dyn client::MemoryObject>,
    layout: Layout,
}

#[cfg(not(test))]
impl Imported {
    pub(super) fn tiled(memory: Arc<dyn client::MemoryObject>) -> Self {
        // DRM supplies geometry in the framebuffer. The underlying allocation
        // is generic block-linear storage, just as with an omitted layout.
        Self {
            memory,
            layout: Layout::Block {
                log_y: 0,
                pitch: 0,
                generic: false,
            },
        }
    }

    pub(super) fn class(&self) -> u32 {
        self.memory.class()
    }

    pub(super) fn heap(&self) -> Option<&PhysicalHeap> {
        self.memory.backing()
    }

    pub(super) fn page_kind(&self) -> u8 {
        match self.layout {
            Layout::Block { .. } => 6,
            Layout::Pitch => 0,
        }
    }

    /// Expose the underlying DMA backing for same-device cross-ICD EXEC
    /// (e.g. Mesa NVK importing an R615 VRAM/sysmem PRIME dma-buf).
    pub(crate) fn dma_backing(&self) -> Option<DmaBacking<'_>> {
        let heap = self.heap()?;
        if !matches!(heap.allocation.page_kind, 0 | 6) {
            return None;
        }
        match &heap.storage {
            Storage::Vram(lease) => Some(DmaBacking::Vram(lease)),
            Storage::System(sg) => Some(DmaBacking::System(sg)),
        }
    }
}

/// # Safety
/// The object must be newly created and not yet shared with anyone.
#[cfg(not(test))]
pub(super) unsafe fn restrict_gem(obj: &Gem) {
    use drm::gem::IntoGEMObject;
    // SAFETY: The caller owns the unpublished object. Keep the typed free
    // callback but never expose unrelated shmem pages via mmap, vmap or SG.
    unsafe { (*obj.as_raw()).funcs = &Gem::PRIVATE_VTABLE };
}

// Caller validates both control files against the current mm and holds
// the adapter registry lock. Do not follow a heap handle across devices.
#[cfg(not(test))]
pub(super) fn export(
    clients: &client::Clients,
    owner: usize,
    root: u32,
    key: system::Export,
) -> Option<Exported> {
    if let Some(page) = clients.system_memory(owner, root, key.object) {
        return Some(Exported::Page { _pin: page });
    }
    let pin = if key.device == 0 {
        clients.heap_object(owner, root, key.object)?
    } else {
        clients.heap(owner, root, key.device, key.object)?
    };
    // Only the driver's own allocations. Exclude imported user pages,
    // foreign GEM handles and recursive chains of RM imports.
    let heap = pin.backing()?;
    matches!(heap.allocation.page_kind, 0 | 6).then_some(Exported::Heap(pin))
}

#[cfg(not(test))]
pub(super) unsafe extern "C" fn surface(
    raw: *mut b::drm_device,
    data: *mut core::ffi::c_void,
    file: *mut b::drm_file,
) -> i32 {
    use drm::gem::BaseObject;
    // SAFETY: DRM pins this Nova device and file and passes the exclusive
    // 32-byte kernel buffer registered for slot 1.
    let (dev, file, req) = unsafe {
        (
            NovaDevice::<drm::Ioctl>::from_raw(raw),
            drm::File::<crate::file::File>::from_raw(file),
            &mut *data.cast::<[u64; 4]>(),
        )
    };
    let result = (|| -> Result {
        let guard = dev.registration_guard().ok_or(ENODEV)?;
        let bytes = request(req).ok_or(EINVAL)?;
        let mut p = [0u8; PRIVATE_BYTES];
        UserSlice::new(UserPtr::from_addr(req[1] as usize), p.len())
            .reader()
            .read_slice(&mut p)?;
        let fd = LocalFile::fget(descriptor(&p).ok_or(EINVAL)?)?;
        let mm = kernel::current!().mm().ok_or(ENODEV)?.as_raw();
        let gpu = chr::adapter(raw)?;
        // fget pins the descriptor across lookup. Clone the memory, then
        // drop the registry lock before GEM allocation or file release.
        let memory = {
            let reg = gpu.registry.lock();
            let entry = reg
                .files
                .iter()
                .find(|e| e.key == fd.as_ptr() as usize && e.control && e.opener.as_raw() == mm)
                .ok_or(EINVAL)?;
            let Some(Exported::Heap(pin)) = entry.exported.as_ref().and_then(ExportBag::single) else {
                return Err(EINVAL);
            };
            pin.clone()
        };
        let kind = memory.backing().ok_or(EINVAL)?.allocation.page_kind;
        let Some(layout) = layout(&p, req[0], memory.size(), kind) else {
            pr_info!(
                "GA106 R615 NVKMS rejected size={} heap={} kind={} params={:x?}\n",
                bytes,
                memory.size(),
                kind,
                &p[4..25]
            );
            return Err(EINVAL);
        };
        let imported = Imported { memory, layout };
        let obj = Gem::new(
            &guard,
            bytes,
            Default::default(),
            (imported.page_kind() == 6, Some(imported), None),
        )?;
        // SAFETY: No handle, DMA-BUF, or other reference has escaped.
        unsafe { restrict_gem(&obj) };
        req[3] = u64::from(obj.create_handle(file)?);
        pr_info!(
            "GA106 R615 NVKMS import bytes={} layout={:?}\n",
            bytes,
            layout
        );
        Ok(())
    })();
    result.map_or_else(|e| e.to_errno(), |_| 0)
}

#[cfg(not(test))]
pub(super) fn surface_info(
    pairs: &mut [u8],
    memory: &dyn client::MemoryObject,
) -> core::result::Result<(), u32> {
    let heap = if let Some(surface) = (memory as &dyn core::any::Any).downcast_ref::<Surface>() {
        let Some(imported) = &surface.0.imported else {
            return system::surface_info(pairs, memory.size(), surface.0.block_linear);
        };
        imported.heap()
    } else {
        memory.backing()
    }
    .ok_or(0x56u32)?;
    let a = heap.allocation;
    system::surface_info(pairs, memory.size(), a.page_kind != 0)?;
    let space = match &heap.storage {
        Storage::Vram(_) => system::VIDMEM,
        Storage::System(_) => system::SYSMEM,
    };
    for pair in pairs.chunks_exact_mut(8) {
        let value = match u32::from_le_bytes(pair[..4].try_into().unwrap()) {
            8 => a.attr,
            9 => space,
            _ => continue,
        };
        pair[4..].copy_from_slice(&value.to_le_bytes());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    const SIZE: u64 = 4 << 20;
    fn params(words: [u32; 7]) -> [u8; PRIVATE_BYTES] {
        let mut p = [0; PRIVATE_BYTES];
        for (out, x) in p.chunks_exact_mut(4).zip(words) {
            out.copy_from_slice(&x.to_le_bytes());
        }
        p
    }

    #[test]
    fn exact_private_size_checked_pointer_and_padding() {
        let r = [SIZE, 0x3000, 28, 0xfedcba98];
        assert_eq!(request(&r), Some(SIZE as usize));
        for (i, v) in [
            (0, 0),
            (0, SIZE + 1),
            (1, 0),
            (1, u64::MAX - 4),
            (2, 24),
            (2, 32),
            (3, 1 << 32),
        ] {
            let mut bad = r;
            bad[i] = v;
            assert_eq!(request(&bad), None);
        }
    }

    #[test]
    fn fd_and_pitch_layout_ignore_only_inactive_fields() {
        let mut p = params([0, 1, 3, 12, 72, u32::MAX, 2]);
        assert_eq!(descriptor(&p), Some(0));
        assert_eq!(layout(&p, SIZE, SIZE, 0), Some(Layout::Pitch));
        assert_eq!(layout(&p, SIZE, SIZE, 6), None);
        p[..4].copy_from_slice(&(-1i32).to_le_bytes());
        assert_eq!(descriptor(&p), None);
        p[4] = 2;
        assert_eq!(layout(&p, SIZE, SIZE, 0), None);
    }

    #[test]
    fn block_layout_cannot_retype_or_resize_the_allocation() {
        let p = params([43, 0, 0, 4, 0, 80, 0xcccccc01]);
        assert_eq!(descriptor(&p), Some(43));
        assert_eq!(
            layout(&p, SIZE, SIZE, 6),
            Some(Layout::Block {
                log_y: 4,
                pitch: 80,
                generic: true
            })
        );
        for kind in [0, 1, 5, 8, 255] {
            assert_eq!(layout(&p, SIZE, SIZE, kind), None);
        }
        for size in [SIZE - 4096, SIZE + 4096] {
            assert_eq!(layout(&p, size, SIZE, 6), None);
        }
        for (off, value) in [
            (8, 1u32),
            (12, 6),
            (16, 1),
            (20, 513),
            (20, u32::MAX),
            (24, 2),
        ] {
            let mut bad = p;
            bad[off..off + 4].copy_from_slice(&value.to_le_bytes());
            assert_eq!(layout(&bad, SIZE, SIZE, 6), None);
        }
    }

    #[test]
    fn omitted_private_geometry_preserves_physical_kind() {
        let p = params([11, 0, 0, 0, 0, 0, 0]);
        assert_eq!(layout(&p, SIZE, SIZE, 0), Some(Layout::Pitch));
        assert_eq!(
            layout(&p, SIZE, SIZE, 6),
            Some(Layout::Block {
                log_y: 0,
                pitch: 0,
                generic: false
            })
        );
    }
}
