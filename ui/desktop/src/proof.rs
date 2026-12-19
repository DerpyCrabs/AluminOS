//! Sampled body and shell attestations.
use crate::{Desktop, Frame, Image, Rect, WindowId, dwm_ffi as ffi};
use alloc::vec::Vec;
#[derive(Debug)]
pub struct BodyProof {
    pub source: u64,
    pub output: u64,
    pub samples: u32,
    pub nonuniform: bool,
    pub regions: Vec<Rect>,
}
impl Desktop {
    fn attest(&self, id: u64, token: u64, image: &Image, frame: &Frame) -> Option<BodyProof> {
        let p = ffi::proof(self.handle, id, token, image, frame);
        if p.samples == 0 {
            return None;
        }
        Some(BodyProof {
            source: p.source,
            output: p.output,
            samples: p.samples,
            nonuniform: p.nonuniform,
            regions: ffi::regions(self.handle, id, 2).ok()?,
        })
    }
    pub fn body_proof(&self, id: WindowId, frame: &Frame) -> Option<BodyProof> {
        let image = self.body_image(id)?;
        self.attest(id.raw(), self.info(id).image.token, image, frame)
    }
    pub fn overlay_proof(&self, frame: &Frame) -> Option<BodyProof> {
        self.attest(
            0,
            ffi::dwm_summary(self.handle).shell.token,
            self.shell_image.as_ref()?.cpu()?,
            frame,
        )
    }
}
