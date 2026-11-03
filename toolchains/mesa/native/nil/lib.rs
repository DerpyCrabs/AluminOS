// SPDX-License-Identifier: MIT
#![no_std]
#![allow(non_camel_case_types, non_snake_case, non_upper_case_globals, unused_unsafe, improper_ctypes, unnecessary_transmutes)]
include!(concat!(env!("OUT_DIR"), "/lib.rs"));

#[cfg(feature = "qualification")]
pub mod qualification;
