//! GPU publications carry metadata and a lifetime lease, never CPU pixels.
use crate::{DamageRect, PixelFormat, Result, scene_ffi as ffi};
use alloc::sync::Arc;

#[derive(Debug)]
pub struct GpuImageDomain(ffi::Pool);

impl Default for GpuImageDomain {
    fn default() -> Self {
        Self(ffi::Pool::new(0).expect("GPU image domain"))
    }
}

impl GpuImageDomain {
    pub fn publish(
        &mut self,
        width: u32,
        height: u32,
        format: PixelFormat,
    ) -> Result<(GpuImage, GpuImageRetirement)> {
        let lease = self.0.publish(width, height, format)?;
        let retirement = GpuImageRetirement(lease.item().publication);
        Ok((GpuImage(Arc::new(lease)), retirement))
    }

    pub fn owns(&self, image: &GpuImage) -> bool {
        self.0.owns(image.0.item().domain)
    }
}

#[derive(Clone, Debug)]
pub struct GpuImage(Arc<ffi::Lease>);

impl PartialEq for GpuImage {
    fn eq(&self, other: &Self) -> bool {
        self.0.item() == other.0.item()
    }
}
impl Eq for GpuImage {}

impl GpuImage {
    pub(crate) fn handle(&self) -> u64 {
        self.0.id()
    }

    pub fn with_opaque_alpha(self) -> Self {
        let im = self.0.item();
        if im.opaque != 0 {
            return self;
        }
        let area = DamageRect::new(0, 0, im.region.width, im.region.height);
        Self(Arc::new(self.0.region(area, true).expect("opaque GPU view")))
    }

    pub fn is_opaque(&self) -> bool {
        self.0.item().opaque != 0
    }
    pub fn serial(&self) -> u64 {
        self.0.item().serial
    }
    pub fn width(&self) -> u32 {
        self.0.item().region.width
    }
    pub fn height(&self) -> u32 {
        self.0.item().region.height
    }
    pub fn format(&self) -> PixelFormat {
        PixelFormat::decode(self.0.item().format)
    }
    pub fn origin(&self) -> (u32, u32) {
        let area = self.0.item().region;
        (area.x, area.y)
    }

    pub fn region(&self, x: u32, y: u32, width: u32, height: u32) -> Result<Self> {
        Ok(Self(Arc::new(
            self.0.region(DamageRect::new(x, y, width, height), false)?,
        )))
    }
}

/// The backend must also retire any work already submitted to the device.
#[derive(Debug)]
pub struct GpuImageRetirement(u64);

impl GpuImageRetirement {
    pub fn retired(&self) -> bool {
        ffi::sg_retired(self.0)
    }
}
