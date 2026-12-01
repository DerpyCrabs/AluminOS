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
        let image=GpuImage { publication:Arc::new(Publication { domain:self.identity.clone(), serial, format }), x:0, y:0, width, height, opaque:false };
        let retirement=GpuImageRetirement(Arc::downgrade(&image.publication));
        Ok((image,retirement))
    }
    pub fn owns(&self, image: &GpuImage) -> bool { Arc::ptr_eq(&self.identity,&image.publication.domain) }
}
#[derive(Debug)]
struct Publication { domain:Arc<()>, serial:u64, format:PixelFormat }
/// Cloning retains the same immutable publication. No arbitrary callback runs
/// when the last lease is dropped under a scene/UI lock.
#[derive(Clone, Debug)]
pub struct GpuImage { publication:Arc<Publication>, x:u32, y:u32, width:u32, height:u32, opaque:bool }
impl PartialEq for GpuImage {
    fn eq(&self,other:&Self)->bool { Arc::ptr_eq(&self.publication,&other.publication) && self.opaque==other.opaque && (self.x,self.y,self.width,self.height)==(other.x,other.y,other.width,other.height) }
}
impl Eq for GpuImage {}
impl GpuImage {
    /// Use when the backend samples alpha as one for the entire image.
    pub fn with_opaque_alpha(mut self) -> Self { self.opaque=true; self }
    pub fn is_opaque(&self) -> bool { self.opaque }
    /// Valid only after the backend checks its domain with GpuImageDomain::owns.
    pub fn serial(&self)->u64 {self.publication.serial}
    pub fn width(&self)->u32 {self.width}
    pub fn height(&self)->u32 {self.height}
    pub fn format(&self)->PixelFormat {self.publication.format}
    /// Offset of this view within the backend's immutable publication.
    pub fn origin(&self)->(u32,u32) {(self.x,self.y)}
    /// Retain a subrectangle without copying pixels or allocating a GPU image.
    /// Coordinates are relative to this view; nested regions cannot escape it.
    pub fn region(&self,x:u32,y:u32,width:u32,height:u32)->Result<Self> {
        if width==0 || height==0 || x>self.width || y>self.height
            || width>self.width-x || height>self.height-y {return Err(Error::InvalidFrame);}
        Ok(Self {publication:self.publication.clone(),x:self.x+x,y:self.y+y,width,height,opaque:self.opaque})
    }
}
/// Weak metadata cannot keep the image alive or acquire a new reader after
/// retirement. The backend must additionally retire all submitted GPU work.
#[derive(Debug)]
pub struct GpuImageRetirement(Weak<Publication>);
impl GpuImageRetirement {
    pub fn retired(&self)->bool {self.0.strong_count()==0}
}
