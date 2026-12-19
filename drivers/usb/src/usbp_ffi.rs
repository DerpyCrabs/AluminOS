#[allow(unsafe_code)]
mod ffi {
    include!(concat!(env!("OUT_DIR"), "/usb_protocols_ffi.rs"));
}

#[allow(unused_imports)]
pub(crate) use ffi::*;

pub(crate) fn check(error: u32) -> crate::Result<()> {
    use crate::Error;
    match error {
        0 => Ok(()),
        1 => Err(Error::Bounds),
        2 => Err(Error::Descriptor),
        3 => Err(Error::Unsupported),
        4 => Err(Error::Busy),
        _ => Err(Error::Completion),
    }
}
