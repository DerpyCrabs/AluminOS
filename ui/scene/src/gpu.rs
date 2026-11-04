//! GPU publications carry metadata and a lifetime lease, never CPU pixels or
//! foreign destructors. The owning backend observes retirement on its own task.
use alloc::sync::{Arc, Weak};
use crate::{Error, PixelFormat, Result};

/// One renderer/device namespace. Deliberately not Clone: publication serials
/// are issued by its sole owner and never reused, including after retirement.
#[derive(Debug)]
pub struct GpuImageDomain { identity: Arc<()>, next: u64 }
impl Default for GpuImageDomain {
    fn default() -> Self { Self { identity: Arc::new(()), next: 1 } }
}
impl GpuImageDomain {
    /// The caller owns a completed, immutable, premultiplied top-left image.
    /// Keep the backend resource until the returned retirement probe is true.
    pub fn publish(&mut self, width: u32, height: u32, format: PixelFormat) -> Result<(GpuImage, GpuImageRetirement)> {
        if width == 0 || height == 0 { return Err(Error::InvalidFrame); }
        let serial=self.next;
        self.next=self.next.checked_add(1).ok_or(Error::IdExhausted)?;
        let image=GpuImage(Arc::new(Publication { domain:self.identity.clone(), serial, width, height, format }));
        let retirement=GpuImageRetirement(Arc::downgrade(&image.0));
        Ok((image,retirement))
    }
    pub fn owns(&self, image: &GpuImage) -> bool { Arc::ptr_eq(&self.identity,&image.0.domain) }
}
#[derive(Debug)]
struct Publication { domain:Arc<()>, serial:u64, width:u32, height:u32, format:PixelFormat }
/// Cloning retains the same immutable publication. No arbitrary callback runs
/// when the last lease is dropped under a scene/UI lock.
#[derive(Clone, Debug)]
pub struct GpuImage(Arc<Publication>);
impl PartialEq for GpuImage {
    fn eq(&self,other:&Self)->bool { Arc::ptr_eq(&self.0,&other.0) }
}
impl Eq for GpuImage {}
impl GpuImage {
    /// Valid only after the backend checks its domain with GpuImageDomain::owns.
    pub fn serial(&self)->u64 {self.0.serial}
    pub fn width(&self)->u32 {self.0.width}
    pub fn height(&self)->u32 {self.0.height}
    pub fn format(&self)->PixelFormat {self.0.format}
}
/// Weak metadata cannot keep the image alive or acquire a new reader after
/// retirement. The backend must additionally retire all submitted GPU work.
#[derive(Debug)]
pub struct GpuImageRetirement(Weak<Publication>);
impl GpuImageRetirement {
    pub fn retired(&self)->bool {self.0.strong_count()==0}
}
