//! Bounded Intel architectural MTRR interpretation (no register access).
#![forbid(unsafe_code)]

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Range {
    pub start: u64,
    pub end: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Unsupported,
    InvalidRange,
    Malformed,
    UndefinedOverlap { start: u64, end: u64, types: u8 },
    NonWb { start: u64, end: u64, types: u8 },
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mtrrs {
    pub bits: u8,
    pub cap: u64,
    pub default: u64,
    pub fixed: [u64; 11],
    pub variable: [(u64, u64); 16],
}
pub(crate) fn supports_ranges(cap: u64) -> bool {
    (cap & 255) <= 16 && cap & (1 << 8) != 0
}

impl Mtrrs {
    /// At most 4096 input ranges, 16 variable pairs and 88 fixed cells.
    /// Only WB is accepted. All non-WB/undefined intersections are returned,
    /// never coerced to WB. `types` is a bitset of matching MTRR type codes.
    pub fn verify(&self, ranges: &[Range]) -> Result<(), Error> {
        self.verify_ranges(ranges, false)
    }
    /// PAT slot 5 must independently be proven WC. Intel SDM vol. 3A table
    /// 13-7 combines PAT WC with every supported resolved MTRR type as WC.
    /// Undefined variable overlaps are rejected before that combination.
    pub fn verify_framebuffer(&self, ranges: &[Range]) -> Result<(), Error> {
        self.verify_ranges(ranges, true)
    }
    fn verify_ranges(&self, ranges: &[Range], framebuffer: bool) -> Result<(), Error> {
        let default_type = self.default & 0xff;
        if !(32..=52).contains(&self.bits)
            || ranges.len() > 4096
            || !supports_ranges(self.cap)
            || (self.default & !0xff) != 0xc00
            || !matches!(default_type, 0 | 6)
        {
            return Err(Error::Unsupported);
        }
        let limit = 1u64 << self.bits;
        let address_mask = (limit - 1) & !4095;
        let count = (self.cap & 255) as usize;
        let valid_type =
            |t: u64| matches!(t, 0 | 4 | 5 | 6) || (t == 1 && self.cap & (1 << 10) != 0);
        // Only VCNT, FIX and WC describe the ordinary MTRRs decoded here.
        // Additional capabilities (including SMRR for SMM) can coexist with them.
        for value in self.fixed {
            for byte in value.to_le_bytes() {
                if !valid_type(byte as u64) {
                    return Err(Error::Malformed);
                }
            }
        }
        let mut decoded = [(Range { start: 0, end: 0 }, 0u8); 16];
        for (i, &(base, mask)) in self.variable[..count].iter().enumerate() {
            // Disabled pairs do not participate; their address/type fields are ignored.
            if mask & (1 << 11) == 0 {
                continue;
            }
            if base & !(address_mask | 255) != 0
                || mask & !(address_mask | (1 << 11)) != 0
                || !valid_type(base & 255)
            {
                return Err(Error::Malformed);
            }
            let size = ((!mask & address_mask) | 4095) + 1;
            let start = base & address_mask;
            if !size.is_power_of_two()
                || start & (size - 1) != 0
                || start.checked_add(size).is_none_or(|end| end > limit)
            {
                return Err(Error::Malformed);
            }
            decoded[i] = (
                Range {
                    start,
                    end: start + size,
                },
                (base & 255) as u8,
            );
        }
        for range in ranges {
            if range.start >= range.end
                || (range.start | range.end) & 4095 != 0
                || range.end > limit
            {
                return Err(Error::InvalidRange);
            }
            let mut cursor = range.start;
            // Every iteration reaches the next fixed or variable boundary.
            // Runtime is independent of physical range length (no page loop).
            while cursor < range.end {
                let mut end = range.end;
                let types;
                if cursor < 0x100000 {
                    let (reg, cell, step, origin) = if cursor < 0x80000 {
                        (0, (cursor / 0x10000) as usize, 0x10000, 0)
                    } else if cursor < 0xc0000 {
                        (
                            1 + ((cursor - 0x80000) / 0x20000) as usize,
                            ((cursor % 0x20000) / 0x4000) as usize,
                            0x4000,
                            cursor & !0x1ffff,
                        )
                    } else {
                        (
                            3 + ((cursor - 0xc0000) / 0x8000) as usize,
                            ((cursor % 0x8000) / 0x1000) as usize,
                            0x1000,
                            cursor & !0x7fff,
                        )
                    };
                    end = end.min(origin + (cell as u64 + 1) * step);
                    types = 1u8 << ((self.fixed[reg] >> (8 * cell)) & 255);
                } else {
                    let mut matches = 0u8;
                    for &(r, t) in &decoded[..count] {
                        if r.start == r.end {
                            continue;
                        }
                        if cursor < r.start {
                            end = end.min(r.start);
                        } else if cursor < r.end {
                            end = end.min(r.end);
                            matches |= 1u8 << t;
                        }
                    }
                    types = if matches == 0 { 1u8 << default_type } else { matches };
                }
                // With PAT=WB, only an all-WB MTRR match is effective WB.
                // UC dominance, WB+WT=>WT, and undefined mixtures all fail.
                if framebuffer {
                    // MTRR resolution: UC dominates; identical types collapse;
                    // WB+WT resolves WT. Every other mixture is undefined.
                    let defined = types & 1 != 0 || types.is_power_of_two()
                        || types == ((1 << 6) | (1 << 4));
                    if !defined {
                        return Err(Error::UndefinedOverlap { start: cursor, end, types });
                    }
                } else if types != 1 << 6 {
                    return Err(Error::NonWb {
                        start: cursor,
                        end,
                        types,
                    });
                }
                cursor = end;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn observed() -> Mtrrs {
        let mut m = Mtrrs {
            bits: 40,
            cap: 0x508,
            default: 0xc06,
            fixed: [0; 11],
            variable: [(0, 0); 16],
        };
        m.fixed[0] = 0x0606060606060606;
        m.fixed[1] = 0x0606060606060606;
        m.variable[0] = (0x80000000, 0xff80000800);
        m.variable[1] = (0xc000000000, 0xe000000800);
        m
    }
    fn r(start: u64, end: u64) -> Range {
        Range { start, end }
    }
    #[test]
    fn actual_fixed_uc_hole_is_rejected() {
        assert!(matches!(
            observed().verify(&[r(0x90000, 0x100000)]),
            Err(Error::NonWb { start: 0xa0000, .. })
        ));
    }
    #[test]
    fn actual_variable_uc_holes_are_rejected() {
        for region in [r(0x7ffff000, 0x80001000), r(0xc000000000, 0xc000001000)] {
            assert!(matches!(
                observed().verify(&[region]),
                Err(Error::NonWb { .. })
            ));
        }
    }
    #[test]
    fn retained_ram_excluding_holes_is_wb() {
        assert_eq!(
            observed().verify(&[
                r(0, 0xa0000),
                r(0x100000, 0x80000000),
                r(0x100000000, 0x100001000)
            ]),
            Ok(())
        );
    }
    #[test]
    fn additional_capabilities_preserve_ram_cache_checks() {
        let mut m = observed();
        m.bits = 42;
        m.cap = 0x5d0a;
        m.variable[0] = (0x80000000, 0x3ff80000800);
        m.variable[1] = (0, 0);
        assert_eq!(m.verify(&[r(0x100000, 0x101000)]), Ok(()));
        assert!(matches!(m.verify(&[r(0x80000000, 0x80001000)]), Err(Error::NonWb { .. })));
    }
    #[test]
    fn default_uc_with_explicit_wb_variable_mtrr_covers_ram_and_rejects_uncovered_uc() {
        let mut m = observed();
        m.bits = 46;
        m.cap = 0x5d0a;
        m.default = 0xc00;
        m.fixed[2] = 0; // 0xa0000..0xc0000 UC hole
        for slot in &mut m.fixed[3..] {
            *slot = 0x0606060606060606;
        }
        m.variable = [(0, 0); 16];
        m.variable[0] = (0x0000_0000_0000_0006, 0x0000_3fe0_0000_0800); // 0..128 GiB WB
        m.variable[1] = (0x0000_0000_7c00_0000, 0x0000_3fff_fc00_0800); // 64 MiB UC hole
        m.variable[2] = (0x0000_0000_8000_0000, 0x0000_3fff_8000_0800); // 2 GiB UC hole
        m.variable[3] = (0x0000_0010_7f80_0000, 0x0000_3fff_ff80_0800); // 8 MiB UC hole
        m.variable[4] = (0x0000_0080_0000_0001, 0x0000_3fff_ff00_0800); // 16 MiB WC PCIe window
        assert_eq!(
            m.verify(&[
                r(0x1000, 0x9f000),
                r(0x100000, 0x6e000000),
                r(0x1_0840_0000, 0x10_7f80_0000),
            ]),
            Ok(())
        );
        // Uncovered region above 128 GiB resolves to default UC and is rejected for RAM.
        assert!(matches!(
            m.verify(&[r(0x20_0000_0000, 0x20_0000_1000)]),
            Err(Error::NonWb { types: 1, .. })
        ));
        // UC holes inside 0..128 GiB are rejected for RAM.
        assert!(matches!(
            m.verify(&[r(0x10_7f80_0000, 0x10_7f80_1000)]),
            Err(Error::NonWb { .. })
        ));
        // Device / framebuffer checks accept both WC PCIe window and default-UC MMIO.
        assert_eq!(
            m.verify_framebuffer(&[
                r(0x80_0000_0000, 0x80_0100_0000),
                r(0x80_7100_0000, 0x80_7120_0000),
            ]),
            Ok(())
        );
    }
    #[test]
    fn malformed_and_unsupported_fail_closed() {
        let mut m = observed();
        m.cap = 0x511;
        assert_eq!(m.verify(&[r(0x100000, 0x101000)]), Err(Error::Unsupported));
        let mut m = observed();
        m.variable[0].1 ^= 1 << 20;
        assert_eq!(m.verify(&[r(0x100000, 0x101000)]), Err(Error::Malformed));
        let mut m = observed();
        m.default &= !(1 << 11);
        assert_eq!(m.verify(&[r(0x100000, 0x101000)]), Err(Error::Unsupported));
    }
    #[test]
    fn ranges_are_checked() {
        for region in [
            r(1, 4096),
            r(0, 0),
            r(4096, 0),
            r(1 << 40, (1 << 40) + 4096),
        ] {
            assert_eq!(observed().verify(&[region]), Err(Error::InvalidRange));
        }
    }
    #[test]
    fn overlap_types_and_fixed_precedence() {
        for kind in [0, 1, 4, 5, 6] {
            let mut m = observed();
            m.variable[2] = (0x200000 | kind, 0xfffffff800);
            assert_eq!(m.verify(&[r(0x200000, 0x201000)]).is_ok(), kind == 6);
        }
        let mut m = observed();
        m.variable[2] = (0, 0xfffffff800);
        assert_eq!(m.verify(&[r(0, 4096)]), Ok(()));
        let mut m = observed();
        m.variable[2] = (0x200001, 0xfffffff800);
        m.variable[3] = (0x200005, 0xfffffff800);
        assert!(matches!(
            m.verify(&[r(0x200000, 0x201000)]),
            Err(Error::NonWb { types: 34, .. })
        ));
    }
    #[test]
    fn all_fixed_cells_and_exact_range_ends() {
        for reg in 0..11 {
            let (base, step) = match reg {
                0 => (0, 0x10000),
                1..=2 => (0x80000 + (reg as u64 - 1) * 0x20000, 0x4000),
                _ => (0xc0000 + (reg as u64 - 3) * 0x8000, 0x1000),
            };
            for cell in 0..8 {
                let mut m = observed();
                m.fixed = [0x0606060606060606; 11];
                m.fixed[reg] &= !(255 << (8 * cell));
                let start = base + cell * step;
                assert!(
                    matches!(m.verify(&[r(start,start+step)]),Err(Error::NonWb { start:s,end:e,types:1 }) if s==start && e==start+step)
                );
                if start > 0 {
                    assert_eq!(m.verify(&[r(0, start)]), Ok(()));
                }
            }
        }
    }
    #[test]
    fn reserved_fields_noncontiguous_masks_and_overlap_edges() {
        for (base, mask) in [
            (0x200006, 0xffffffe800),
            (0x200002, 0xfffffff800),
            (0x201006, 0xffffffe800),
            (0x200006, 0xfffffff801),
        ] {
            let mut m = observed();
            m.variable[2] = (base, mask);
            // First is valid 8KiB WB; others invalid type/alignment/reserved bits.
            assert_eq!(
                m.verify(&[r(0x200000, 0x202000)]).is_ok(),
                base == 0x200006 && mask == 0xffffffe800
            );
        }
        let mut m = observed();
        m.variable[2] = (0x201004, 0xfffffff800);
        assert!(matches!(
            m.verify(&[r(0x200000, 0x203000)]),
            Err(Error::NonWb {
                start: 0x201000,
                end: 0x202000,
                types: 16
            })
        ));
        assert_eq!(
            m.verify(&[r(0x200000, 0x201000), r(0x202000, 0x203000)]),
            Ok(())
        );
    }
}
