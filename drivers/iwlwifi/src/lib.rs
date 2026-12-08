#![no_std]
#![forbid(unsafe_code)]
//! Intel Wi-Fi firmware inputs.

extern crate alloc;

pub mod firmware;
pub mod context;

/// Arrow Lake CNVi with the AX211 GF radio subsystem.
pub fn supports(class: u8, subclass: u8, vendor: u16, device: u16, subsystem: Option<(u16, u16)>) -> bool {
    (class, subclass, vendor, device, subsystem) == (2, 0x80, 0x8086, 0x7740, Some((0x8086, 0x0094)))
}
pub mod nvm;
pub mod station;
