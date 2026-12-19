#[allow(unsafe_code)]
mod ffi {
    include!(concat!(env!("OUT_DIR"), "/hda_codec_ffi.rs"));
}

#[allow(unused_imports)]
pub(crate) use ffi::*;
