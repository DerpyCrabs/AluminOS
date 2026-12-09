#![no_std]
#![forbid(unsafe_code)]
//! Intel Wi-Fi firmware inputs.

extern crate alloc;

pub mod firmware;
pub mod context;

/// Supported Intel CNVi Wi-Fi MAC/radio families.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceKind {
    /// Arrow Lake CNVi (BZ) with the AX211 GF radio subsystem.
    Ax211Bz,
    /// Panther Lake CNVi (SC) with the Wi-Fi 7 BE211 WH radio subsystem.
    Be211Sc,
}

pub fn device_kind(
    class: u8,
    subclass: u8,
    vendor: u16,
    device: u16,
    subsystem: Option<(u16, u16)>,
) -> Option<DeviceKind> {
    match (class, subclass, vendor, device, subsystem) {
        (2, 0x80, 0x8086, 0x7740, Some((0x8086, 0x0094))) => Some(DeviceKind::Ax211Bz),
        (2, 0x80, 0x8086, 0xe440, Some((0x8086, 0x0114))) => Some(DeviceKind::Be211Sc),
        _ => None,
    }
}

pub fn supports(class: u8, subclass: u8, vendor: u16, device: u16, subsystem: Option<(u16, u16)>) -> bool {
    device_kind(class, subclass, vendor, device, subsystem).is_some()
}
pub mod nvm;
pub mod station;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_kind_matches_ax211_bz_and_be211_sc_only() {
        assert_eq!(
            device_kind(2, 0x80, 0x8086, 0x7740, Some((0x8086, 0x0094))),
            Some(DeviceKind::Ax211Bz)
        );
        assert_eq!(
            device_kind(2, 0x80, 0x8086, 0xe440, Some((0x8086, 0x0114))),
            Some(DeviceKind::Be211Sc)
        );
        assert!(supports(2, 0x80, 0x8086, 0xe440, Some((0x8086, 0x0114))));
        assert_eq!(device_kind(2, 0x80, 0x8086, 0xe440, Some((0x8086, 0x0094))), None);
        assert_eq!(device_kind(2, 0x00, 0x8086, 0xe440, Some((0x8086, 0x0114))), None);
    }
}
