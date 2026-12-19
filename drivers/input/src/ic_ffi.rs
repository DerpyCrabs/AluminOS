#[allow(unsafe_code)]
mod ffi {
    include!(concat!(env!("OUT_DIR"), "/input_codecs_ffi.rs"));
}

#[allow(unused_imports)]
pub(crate) use ffi::*;
