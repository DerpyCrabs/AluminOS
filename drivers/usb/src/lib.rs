#![no_std]
#![deny(unsafe_code)]
//! USB protocol state independent of native PCI, MMIO and DMA authority.
extern crate alloc;
mod usbp_ffi;
pub mod descriptors;
pub mod configuration;
pub mod control;
pub mod bot;
pub mod uas;
pub mod scsi;
pub mod ethernet;
pub mod audio;
pub mod isochronous;
pub mod storage_service;
pub mod storage_directory;
pub mod storage_diagnostic;
pub mod hid;
pub mod input_queue;
pub mod hub;
pub mod topology;
pub mod wacom;
pub mod ring;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error { Bounds, Descriptor, Unsupported, Busy, Completion, IsochronousTransaction, Stall, Cancelled, Disconnected, Timeout, HardwareTimeout(&'static str,usize,u32), Controller, Backend, Adapter(&'static str,usize) }
pub type Result<T> = core::result::Result<T, Error>;

pub mod controller;
pub mod video;
