//! Modern Intel offscreen GPU admission. Inventory is not DMA authority.
//! Only the physically qualified 255H GPU is admitted until another generation
//! has its own verified firmware, reset, memory and submission contracts.
#![forbid(unsafe_code)]

use aluminos_pci::Function;

pub const LAUNCH_PERMISSION: &[u8] = b"intel-gpu=8086:7d51@0000:00:06.0-flr-headless-v1";
pub const REQUEST: &[u8] = b"AluminOS Intel GPU v1\npci=0000:00:06.0\nid=8086:7d51\nmode=offscreen\n";
const INTEL_CONTRACT: &[u8] = include_bytes!("../../board/qemu-q35/intel-launch-contract.txt");
const NVIDIA_CONTRACT: &[u8] = include_bytes!("../../board/qemu-q35/browser-nvidia-launch-contract.txt");

/// Both fixed contracts are compiled into the same system image. An Intel
/// runtime request cannot authenticate modified pins or a different board.
pub fn authenticate(default: &[u8], observed: &[u8], request: Option<&[u8]>) -> Option<bool> {
    if request.is_none() {return (observed==default).then_some(false);}
    if default!=NVIDIA_CONTRACT || observed!=INTEL_CONTRACT {return None;}
    requested(observed,request)
}

/// Exact optional runtime selection under an authenticated board contract.
pub fn requested(contract: &[u8], request: Option<&[u8]>) -> Option<bool> {
    match request {
        None => Some(false),
        Some(bytes) if bytes == REQUEST && contract.split(|b| *b == b'\n').any(|line| line == LAUNCH_PERMISSION) => Some(true),
        _ => None,
    }
}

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
