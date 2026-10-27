//! Authenticate the boot resource module against the exact frozen build input.
//! The accepted token borrows only image-owned read-only bytes, never bootloader
//! module storage, so the existing takeover may omit module mappings unchanged.
#![forbid(unsafe_code)]

static IMAGE_BYTES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/browser-resources.tar"));

pub struct Verified(());

/// The build input comes from the pinned browser provisioner. Equality binds the
/// separately delivered module to that input without retaining its address.
pub fn authenticate(module: &[u8]) -> Option<Verified> {
    (module == IMAGE_BYTES).then_some(Verified(()))
}
impl Verified {
    pub fn bytes(&self) -> &'static [u8] { IMAGE_BYTES }
}
