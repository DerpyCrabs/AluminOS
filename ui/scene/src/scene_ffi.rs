#![allow(unsafe_code)]

use crate::{Error, PixelFormat, Result, SurfaceError};
use alloc::{sync::Arc, vec::Vec};

mod abi {
    include!(concat!(env!("OUT_DIR"), "/scene_graph_ffi.rs"));
}

pub use abi::{Area, Rect};
pub(crate) use abi::{
    Draw, Entry, Geometry, Node, Placement, Region, Rows, sg_band, sg_clone, sg_create, sg_damage_add,
    sg_damage_bounds, sg_damage_clip, sg_damage_include, sg_damage_rows, sg_destroy, sg_get, sg_has_gpu,
    sg_hold_frame, sg_insert, sg_raise, sg_remove, sg_retired, sg_rounded_contains, sg_rows_clip,
    sg_rows_include, sg_rows_range, sg_set_root_opacity, sg_style, sg_update,
};

pub const NONE: u64 = u64::MAX;

pub fn status(code: u32) -> Result<()> {
    Err(match code {
        0 => return Ok(()),
        1 => Error::InvalidNode,
        2 => Error::IdExhausted,
        3 => Error::InvalidFrame,
        4 => Error::GpuImageRequiresBackend,
        5 => Error::InvalidPremultipliedPixel,
        6 => Error::NoSpace,
        _ => panic!("unexpected scene status {code}"),
    })
}

pub fn issued(value: abi::Issued) -> Result<u64> {
    status(value.status)?;
    Ok(value.id)
}

type SurfaceResult<T> = core::result::Result<T, SurfaceError>;

fn surface_status(code: u32) -> SurfaceResult<()> {
    Err(match code {
        2 => SurfaceError::IdExhausted,
        7 => SurfaceError::InvalidSurface,
        8 => SurfaceError::InvalidPhase,
        9 => SurfaceError::RetainedReaders,
        10 => SurfaceError::Capacity,
        _ => return status(code).map_err(SurfaceError::Frame),
    })
}

impl Geometry {
    pub fn new(width: u32, height: u32, stride: usize, format: PixelFormat) -> Self {
        Self {
            width,
            height,
            stride,
            format: format as u32,
        }
    }
}

#[derive(Debug)]
pub struct Pool(u64);

impl Pool {
    pub fn new(capacity: usize) -> Result<Self> {
        issued(abi::sg_pool_create(capacity)).map(Self)
    }

    pub fn publish(&self, width: u32, height: u32, format: PixelFormat) -> Result<Lease> {
        Lease::new(abi::sg_gpu_publish(self.0, width, height, format as u32, false))
    }

    pub fn owns(&self, domain: u64) -> bool {
        self.0 == domain
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        abi::sg_pool_destroy(self.0);
    }
}

/// The surface moves with the frame, even when a caller swaps two writers.
/// Its pool and allocation stay live until the surface itself is released.
#[derive(Debug)]
pub struct Surface {
    pool: Arc<Pool>,
    id: u64,
    mapping: Option<(usize, usize)>,
}

impl Surface {
    pub fn create(pool: Arc<Pool>, g: Geometry, writing: bool) -> SurfaceResult<Self> {
        let v = abi::sg_surface_create(pool.0, g, writing);
        surface_status(v.status)?;
        let mut surface = Self {
            pool,
            id: v.id,
            mapping: None,
        };
        if writing {
            surface.map(false)?;
        }
        Ok(surface)
    }

    pub fn adopt(pool: Arc<Pool>, lease: &mut Lease) -> SurfaceResult<Self> {
        let v = abi::sg_adopt_writer(pool.0, lease.0);
        surface_status(v.status)?;
        lease.0 = 0;
        let mut surface = Self {
            pool,
            id: v.id,
            mapping: None,
        };
        surface.map(false).expect("adopted writer");
        Ok(surface)
    }

    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn map(&mut self, begin: bool) -> SurfaceResult<()> {
        if begin && self.writing() {
            return Err(SurfaceError::InvalidPhase);
        }
        // SAFETY: this is the unique owner. The registry checks phase and readers
        // before granting access to the fixed-size pixel allocation.
        let w = unsafe { abi::sg_write(self.pool.0, self.id, begin) };
        surface_status(w.status)?;
        self.mapping = Some((w.data.expose_provenance(), w.length));
        Ok(())
    }

    pub fn writing(&self) -> bool {
        self.mapping.is_some()
    }

    pub fn finish(&mut self) -> SurfaceResult<()> {
        self.mapping = None;
        let result = surface_status(abi::sg_finish(self.pool.0, self.id, false));
        if result.is_err() {
            self.map(false)?;
        }
        result
    }

    pub fn read(&self) -> SurfaceResult<Lease> {
        if self.writing() {
            return Err(SurfaceError::InvalidPhase);
        }
        let v = abi::sg_read(self.pool.0, self.id);
        surface_status(v.status)?;
        Ok(Lease(v.id))
    }

    pub fn render(&mut self, scene: u64, mode: u32, damage: &[Rect]) -> Result<u32> {
        self.mapping = None;
        // SAFETY: the writer is exclusive and the input is borrowed only for this call.
        let code = unsafe {
            abi::sg_render_surface(scene, self.pool.0, self.id, mode, damage.as_ptr(), damage.len())
        };
        let proof = abi::sg_frame_proof(self.pool.0, self.id);
        // Rendering ends the previous mapping. Take the proof before remapping.
        self.map(false).expect("rendered writer");
        status(code)?;
        Ok(proof)
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        abi::sg_surface_release(self.pool.0, self.id);
    }
}

impl core::ops::Deref for Surface {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        let (addr, len) = self.mapping.expect("exclusive writer");
        if len == 0 {
            return &[];
        }
        // SAFETY: the surface owns this initialized allocation. Publication
        // and release both require ending all borrows of the writer.
        unsafe { core::slice::from_raw_parts(core::ptr::with_exposed_provenance(addr), len) }
    }
}

impl core::ops::DerefMut for Surface {
    fn deref_mut(&mut self) -> &mut [u8] {
        let (addr, len) = self.mapping.expect("exclusive writer");
        if len == 0 {
            return &mut [];
        }
        // SAFETY: the unique writer and mutable borrow exclude all other access.
        unsafe { core::slice::from_raw_parts_mut(core::ptr::with_exposed_provenance_mut(addr), len) }
    }
}

pub fn validate(g: Geometry, pixels: &[u8]) -> Result<()> {
    // SAFETY: the slice supplies the exact readable span.
    status(unsafe { abi::sg_validate(g, pixels.as_ptr(), pixels.len()) })
}

#[derive(Debug)]
pub struct Lease(u64);

impl Lease {
    fn new(v: abi::Issued) -> Result<Self> {
        issued(v).map(Self)
    }
    pub fn id(&self) -> u64 {
        self.0
    }

    fn leaf(&self) -> (abi::Image, &[u8]) {
        // SAFETY: the retained leaf pins its initialized span and excludes
        // writers. Empty and GPU images can have a null data pointer.
        unsafe {
            let im = abi::sg_item(self.0, 0).image;
            let bytes = if im.length == 0 {
                &[][..]
            } else {
                core::slice::from_raw_parts(im.data, im.length)
            };
            (im, bytes)
        }
    }

    pub fn item(&self) -> abi::Image {
        self.leaf().0
    }
    pub fn bytes(&self) -> &[u8] {
        self.leaf().1
    }

    pub fn region(&self, area: Area, opaque: bool) -> Result<Lease> {
        Self::new(abi::sg_region(self.0, 0, area, opaque))
    }

    pub fn recover(publication: u64, area: Area) -> Option<Lease> {
        let v = abi::sg_recover(publication, area);
        (v.status == 0).then(|| Self(v.id))
    }

    pub fn prepare(kind: u32, items: &[Placement]) -> Result<Lease> {
        // SAFETY: the registry copies placements and retains the images during this call.
        Self::new(unsafe { abi::sg_prepare(kind, items.as_ptr(), items.len()) })
    }

    pub fn bgrx(g: Geometry, pixels: &[u8]) -> Result<Self> {
        // SAFETY: the call copies from the supplied slice, including no trailing bytes.
        Self::new(unsafe { abi::sg_copy_rows(g, pixels.as_ptr(), pixels.len(), true) })
    }
}

impl Clone for Lease {
    fn clone(&self) -> Self {
        Self::new(abi::sg_clone_image(self.0)).expect("clone scene image")
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        if self.0 != 0 {
            abi::sg_drop_image(self.0);
        }
    }
}

pub struct Packet(u64);

impl Packet {
    pub fn capture(scene: u64, view: Rect, optimize: bool) -> Result<Self> {
        issued(abi::sg_capture(scene, view, optimize)).map(Self)
    }

    pub fn draws(&self) -> &[Draw] {
        // SAFETY: the immutable draw buffer lives through packet release.
        unsafe {
            let plan = abi::sg_plan(self.0);
            if plan.count == 0 {
                return &[];
            }
            core::slice::from_raw_parts(plan.draws, plan.count)
        }
    }

    pub fn scanout(&self, node: u64) -> bool {
        abi::sg_scanout(self.0, node)
    }
    pub fn info(&self, node: u64, slot: usize) -> abi::Info {
        abi::sg_info(self.0, node, slot)
    }
}

impl Drop for Packet {
    fn drop(&mut self) {
        abi::sg_drop_plan(self.0);
    }
}

// A short buffer receives only a count. Most updates fit the inline array.
fn areas(mut fill: impl FnMut(&mut [Area]) -> usize) -> Result<Vec<Area>> {
    let mut small = [Area::default(); 16];
    let count = fill(&mut small);
    let mut result = Vec::new();
    result.try_reserve_exact(count).map_err(|_| Error::NoSpace)?;
    if count <= small.len() {
        result.extend_from_slice(&small[..count]);
    } else {
        result.resize(count, Area::default());
        if fill(&mut result) != count {
            return Err(Error::NoSpace);
        }
    }
    Ok(result)
}

pub fn image_damage(previous: u64, current: u64) -> Result<Vec<Area>> {
    // SAFETY: the output slice is exclusive and its capacity is in elements.
    areas(|out| unsafe { abi::sg_image_damage(previous, current, out.as_mut_ptr(), out.len()) })
}

pub fn disjoint(region: Region, w: u32, h: u32) -> Vec<Area> {
    // SAFETY: the output slice is exclusive and its capacity is in elements.
    areas(|out| unsafe { abi::sg_damage_disjoint(region, w, h, out.as_mut_ptr(), out.len()) })
        .expect("disjoint damage")
}
