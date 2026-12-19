//! xHCI route strings with up to five hub levels.
use crate::{Error, Result, usbp_ffi as ffi};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Route(ffi::UsbRoute);

impl Route {
    fn valid(r: ffi::UsbRoute) -> Result<Self> {
        (r.root != 0).then_some(Self(r)).ok_or(Error::Bounds)
    }

    pub fn root(slot: u8) -> Result<Self> {
        Self::valid(ffi::usbp_route(Default::default(), 0, slot))
    }
    pub fn child(self, slot: u8) -> Result<Self> {
        Self::valid(ffi::usbp_route(self.0, 1, slot))
    }
    pub fn root_port(self) -> u8 {
        self.0.root
    }
    pub fn depth(self) -> u8 {
        self.0.depth
    }
    pub fn port(self) -> u8 {
        self.0.slot
    }
    pub fn parent(self) -> Option<Self> {
        Self::valid(ffi::usbp_route(self.0, 2, 0)).ok()
    }
    pub fn string(self) -> u32 {
        self.0.path
    }
    pub fn below(self, ancestor: Self) -> bool {
        ffi::usbp_below(self.0, ancestor.0)
    }
}
