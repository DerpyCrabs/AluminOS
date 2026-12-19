#[allow(unsafe_code)]
mod ffi {
    include!(concat!(env!("OUT_DIR"), "/net_protocols_ffi.rs"));
}

pub(crate) use ffi::*;
