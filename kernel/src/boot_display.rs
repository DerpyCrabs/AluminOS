//! Copies firmware scalar metadata; never exposes framebuffer memory.
use aluminos_display::{RawFramebuffer, ValidatedBootDisplay};
use aluminos_memory::{PhysAddr, PhysRange};

pub fn discover(
    request: &limine::request::FramebufferRequest,
    hhdm: u64,
    entries: &[&limine::memmap::Entry],
) -> Result<ValidatedBootDisplay, &'static str> {
    let response = request.response().ok_or("missing framebuffer response")?;
    for fb in response.framebuffers() {
        if fb.width != 1024 || fb.height != 768 {
            continue;
        }
        let raw = RawFramebuffer {
            base: fb.address() as u64,
            width: fb.width,
            height: fb.height,
            pitch: fb.pitch,
            bpp: fb.bpp,
            memory_model: fb.memory_model,
            red_size: fb.red_mask_size,
            red_shift: fb.red_mask_shift,
            green_size: fb.green_mask_size,
            green_shift: fb.green_mask_shift,
            blue_size: fb.blue_mask_size,
            blue_shift: fb.blue_mask_shift,
        };
        for entry in entries {
            if entry.type_ != limine::memmap::MEMMAP_FRAMEBUFFER {
                continue;
            }
            let Ok(region) = PhysRange::new(PhysAddr::new(entry.base), entry.length) else {
                continue;
            };
            if let Ok(display) = ValidatedBootDisplay::new(raw, hhdm, region) {
                return Ok(display);
            }
        }
    }
    Err("no supported 1024x768 framebuffer in authenticated memory map")
}
