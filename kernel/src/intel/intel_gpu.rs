//! Modern Intel offscreen/display GPU admission. Inventory is not DMA authority.
//! Admits physically qualified Arrow Lake-H (8086:7d51, Xe-LPG+) and Panther Lake
//! (8086:b080, Xe3) devices, each with verified firmware, reset, memory, and
//! submission contracts.
#![forbid(unsafe_code)]

use aluminos_pci::Function;

pub const DEVICE_ARL_H: u16 = 0x7d51;
pub const DEVICE_PTL: u16 = 0xb080;

pub fn is_supported_device_id(device_id: u16) -> bool {
    matches!(device_id, DEVICE_ARL_H | DEVICE_PTL)
}

pub fn is_panther_lake(device_id: u16) -> bool {
    device_id == DEVICE_PTL
}

pub fn supported(f: &Function) -> bool {
    f.vendor_id == 0x8086 && is_supported_device_id(f.device_id)
        && f.class == 3 && f.subclass == 0 && f.programming_interface == 0
        && f.header_type == 0 && !f.multifunction && f.bridge.is_none() && f.bar_count == 6
        && f.address.segment == 0 && f.address.bus == 0
        && f.address.function() == 0
}

pub fn discover(functions: &[Function]) -> Option<Function> {
    let mut matches = functions.iter().filter(|f| f.vendor_id == 0x8086 && is_supported_device_id(f.device_id));
    let f = matches.next()?;
    if matches.next().is_some() || !supported(f) { return None; }
    Some(*f)
}
