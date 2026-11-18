//! Modern Intel offscreen GPU admission. Inventory is not DMA authority.
//! Only the physically qualified 255H GPU is admitted until another generation
//! has its own verified firmware, reset, memory and submission contracts.
#![forbid(unsafe_code)]

use aluminos_pci::Function;

pub fn supported(f: &Function) -> bool {
    f.vendor_id == 0x8086 && f.device_id == 0x7d51
        && f.class == 3 && f.subclass == 0 && f.programming_interface == 0
        && f.header_type == 0 && !f.multifunction && f.bridge.is_none() && f.bar_count == 6
        && f.address.segment == 0 && f.address.bus == 0
        && f.address.device() == 6 && f.address.function() == 0
}

pub fn discover(functions: &[Function]) -> Option<Function> {
    let mut matches = functions.iter().filter(|f| f.vendor_id == 0x8086 && f.device_id == 0x7d51);
    let f = matches.next()?;
    if matches.next().is_some() || !supported(f) { return None; }
    Some(*f)
}
