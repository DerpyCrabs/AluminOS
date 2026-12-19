#[allow(unsafe_code)]
mod ffi {
    include!(concat!(env!("OUT_DIR"), "/block_sched_ffi.rs"));
}

pub(crate) use ffi::*;
