// SPDX-License-Identifier: GPL-2.0
//! GPU chipset capability table for Linux Nova (Ampere GA106 + static Ada AD102 readiness).
//!
//! GA106 (RTX A2000, PCI 0x2531) is hardware-verified on Mind.
//! AD102 (RTX 4090 / RTX 4090D / RTX 6000 Ada, PCI 0x2684 / 0x2685 / 0x26b1)
//! class/capability entries are static and UNTESTED on physical Ada hardware.
#![forbid(unsafe_code)]

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Arch {
    Ampere,
    Ada,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ChipsetCaps {
    pub(crate) name: &'static str,
    pub(crate) arch: Arch,
    pub(crate) sm: u32,
    pub(crate) max_heads: u32,
    pub(crate) max_vram_gib: u32,
    pub(crate) disp_class: u32,
    pub(crate) disp_core: u32,
    pub(crate) disp_window: u32,
    pub(crate) disp_cursor: u32,
    pub(crate) gr_3d: u32,
    pub(crate) gr_compute: u32,
    pub(crate) copy_engine: u32,
    pub(crate) gpfifo: u32,
    pub(crate) nvdec: u32,
    pub(crate) nvenc: u32,
    pub(crate) ofa: u32,
    pub(crate) hw_verified: bool,
}

pub(crate) const GA106: ChipsetCaps = ChipsetCaps {
    name: "GA106",
    arch: Arch::Ampere,
    sm: 86,
    max_heads: 4,
    max_vram_gib: 16,
    disp_class: 0xc670,
    disp_core: 0xc67d,
    disp_window: 0xc67e,
    disp_cursor: 0xc67a,
    gr_3d: 0xc797,
    gr_compute: 0xc7c0,
    copy_engine: 0xc7b5,
    gpfifo: 0xc56f,
    nvdec: 0xc7b0,
    nvenc: 0xc7b7,
    ofa: 0xc7fa,
    hw_verified: true,
};

/// Static Ada Lovelace AD102 capability descriptor (UNTESTED on hardware).
pub(crate) const AD102: ChipsetCaps = ChipsetCaps {
    name: "AD102",
    arch: Arch::Ada,
    sm: 89,
    max_heads: 4,
    max_vram_gib: 128,
    disp_class: 0xc770,
    disp_core: 0xc77d,
    disp_window: 0xc77e,
    disp_cursor: 0xc77a,
    gr_3d: 0xc997,
    gr_compute: 0xc9c0,
    copy_engine: 0xc8b5,
    gpfifo: 0xc86f,
    nvdec: 0xc9b0,
    nvenc: 0xc9b7,
    ofa: 0xc9fa,
    hw_verified: false,
};

pub(crate) const fn for_pci_device(device_id: u16) -> Option<&'static ChipsetCaps> {
    match device_id {
        0x2503 | 0x2504 | 0x2531 | 0x2571 => Some(&GA106),
        0x2684 | 0x2685 | 0x26b1 => Some(&AD102),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ga106_rtx_a2000_is_verified() {
        let c = for_pci_device(0x2531).unwrap();
        assert_eq!(c.name, "GA106");
        assert_eq!(c.arch, Arch::Ampere);
        assert_eq!(c.sm, 86);
        assert_eq!((c.disp_core, c.disp_window, c.disp_cursor), (0xc67d, 0xc67e, 0xc67a));
        assert_eq!((c.nvdec, c.nvenc, c.ofa), (0xc7b0, 0xc7b7, 0xc7fa));
        assert!(c.hw_verified);
    }

    #[test]
    fn ad102_rtx_4090_is_static_and_marked_untested() {
        for id in [0x2684u16, 0x2685, 0x26b1] {
            let c = for_pci_device(id).unwrap();
            assert_eq!(c.name, "AD102");
            assert_eq!(c.arch, Arch::Ada);
            assert_eq!(c.sm, 89);
            assert_eq!((c.disp_core, c.disp_window, c.disp_cursor), (0xc77d, 0xc77e, 0xc77a));
            assert_eq!((c.gr_3d, c.gr_compute, c.copy_engine, c.gpfifo), (0xc997, 0xc9c0, 0xc8b5, 0xc86f));
            assert_eq!((c.nvdec, c.nvenc, c.ofa), (0xc9b0, 0xc9b7, 0xc9fa));
            assert!(!c.hw_verified);
        }
        assert!(for_pci_device(0x0000).is_none());
    }
}
