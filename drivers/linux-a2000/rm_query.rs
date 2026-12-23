// SPDX-License-Identifier: GPL-2.0
//! Pointer-free, bounded inputs shared by the DRM frontend and Nova Core.
#![forbid(unsafe_code)]

pub(crate) fn physical_index(index: u32) -> bool {
    matches!(index, 0x11 | 0x23 | 0x24 | 0x27 | 0x29 | 0x38)
}

// NV2080_CTRL_GPU_GET_INFO_V2. Only physical queries with empty
// result slots are admitted here. CPU-owned indices stay in the frontend.
pub(crate) fn gpu_info_indices(data: &[u8]) -> bool {
    if data.len() != 4 + 72 * 8 {
        return false;
    }
    let count = u32::from_le_bytes(data[..4].try_into().unwrap()) as usize;
    if !(1..=72).contains(&count) {
        return false;
    }
    let (active, padding) = data[4..].split_at(count * 8);
    padding.iter().all(|&b| b == 0)
        && active.chunks_exact(8).all(|p| {
            let index = u32::from_le_bytes(p[..4].try_into().unwrap());
            physical_index(index ^ (1 << 31)) && p[4..] == [0; 4]
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_other_indices_results_and_trailing_input() {
        let mut p = [0u8; 580];
        p[0] = 1;
        p[4..8].copy_from_slice(&0x80000029u32.to_le_bytes());
        assert!(gpu_info_indices(&p));
        assert!(!gpu_info_indices(&p[..579]));
        for (off, value) in [(0, 0), (0, 73), (0, 2), (4, 0xff), (7, 0), (8, 1), (579, 1)] {
            let mut bad = p;
            bad[off] = value;
            assert!(!gpu_info_indices(&bad));
        }
    }
}

// R615 subdevice property byte table. Only forward in-range selectors.
// Padding, caller data and unused slots must never reach the GSP.
pub(crate) fn prepare_properties(p: &mut [u8]) -> bool {
    if p.len() != 332 {
        return false;
    }
    let count = u32::from_le_bytes(p[..4].try_into().unwrap()) as usize;
    if !(1..=41).contains(&count) {
        return false;
    }
    for pair in p[4..4 + count * 8].chunks_exact_mut(8) {
        if u32::from_le_bytes(pair[..4].try_into().unwrap()) >= 41 {
            return false;
        }
        pair[4..].fill(0);
    }
    p[4 + count * 8..].fill(0);
    true
}

fn word(p: &[u8], off: usize) -> u32 {
    u32::from_le_bytes(p[off..off + 4].try_into().unwrap())
}

// NV2080_CTRL_CMD_CLK_GET_PUBLIC_DOMAIN_INFO_V2 (0x20809064):
// flags (u32), count (u32, 1..=32), entries[32] x 16B (publicDomain, clkDomain, flags, freqAdjPct).
pub(crate) fn prepare_clk_public_domains(p: &mut [u8]) -> bool {
    if p.len() != 520 || word(p, 0) != 0 {
        return false;
    }
    let count = word(p, 4) as usize;
    if !(1..=32).contains(&count) {
        return false;
    }
    for entry in p[8..8 + count * 16].chunks_exact_mut(16) {
        if word(entry, 0) == 0 {
            return false;
        }
        entry[4..].fill(0);
    }
    p[8 + count * 16..].fill(0);
    true
}

// NV2080_CTRL_CMD_CLK_GET_DOMAINS (0x20809001): clkDomains (out u32), clkDomainsType (in 0..=2).
pub(crate) fn prepare_clk_domains(p: &mut [u8]) -> bool {
    if p.len() != 8 || word(p, 4) > 2 {
        return false;
    }
    p[..4].fill(0);
    true
}

// NV2080_CTRL_CMD_CLK_GET_INFO_V2 (0x20809004):
// flags (u32), count (u32, 1..=32), entries[32] x 48B (flags, clkDomain, outputs...).
pub(crate) fn prepare_clk_info_v2(p: &mut [u8]) -> bool {
    if p.len() != 1544 || word(p, 0) != 0 {
        return false;
    }
    let count = word(p, 4) as usize;
    if !(1..=32).contains(&count) {
        return false;
    }
    for entry in p[8..8 + count * 48].chunks_exact_mut(48) {
        if word(entry, 0) != 0 || word(entry, 4) == 0 {
            return false;
        }
        entry[8..].fill(0);
    }
    p[8 + count * 48..].fill(0);
    true
}

// NV2080_CTRL_CMD_PERF_GET_LEVEL_INFO_V2 (0x2080200b):
// level (u32), flags (u32), entries[32] x 24B (flags, domain, 4 freq outputs), count (u32).
pub(crate) fn prepare_perf_level_v2(p: &mut [u8]) -> bool {
    if p.len() != 780 || word(p, 4) != 0 {
        return false;
    }
    let count = word(p, 776) as usize;
    if !(1..=32).contains(&count) {
        return false;
    }
    for entry in p[8..8 + count * 24].chunks_exact_mut(24) {
        if word(entry, 0) != 0 || word(entry, 4) == 0 {
            return false;
        }
        entry[8..].fill(0);
    }
    p[8 + count * 24..776].fill(0);
    true
}

// NV2080_CTRL_CMD_PERF_GET_LEVEL_INFO (0x20802002):
// level (u32), flags (u32), ptr (u64), count (u32, 1..=32), pad (u32).
pub(crate) fn parse_perf_level_v1(p: &[u8]) -> Result<(u32, u64, usize), u32> {
    const USER_END: u64 = (1 << 56) - 4096;
    if p.len() != 24 {
        return Err(0x3a);
    }
    if word(p, 4) != 0 {
        return Err(0x1f);
    }
    let count = word(p, 16) as usize;
    if !(1..=32).contains(&count) {
        return Err(0x1f);
    }
    let len = count * 24;
    let ptr = u64::from_le_bytes(p[8..16].try_into().unwrap());
    if ptr == 0 || ptr > USER_END - len as u64 {
        return Err(0x3d);
    }
    Ok((word(p, 0), ptr, len))
}

#[test]
fn properties_filter_payload_and_out_of_range_selectors() {
    let mut p = [0xff; 332];
    assert!(!prepare_properties(&mut p));
    p[..4].copy_from_slice(&1u32.to_le_bytes());
    assert!(!prepare_properties(&mut p));
    p[4..8].copy_from_slice(&40u32.to_le_bytes());
    assert!(prepare_properties(&mut p));
    assert!(p[8..].iter().all(|&b| b == 0));
    p[4] = 41;
    assert!(!prepare_properties(&mut p));
}

#[test]
fn clk_and_perf_queries_validate_and_clear_outputs() {
    let mut pub_dom = [0xaa; 520];
    pub_dom[..4].copy_from_slice(&0u32.to_le_bytes());
    pub_dom[4..8].copy_from_slice(&2u32.to_le_bytes());
    pub_dom[8..12].copy_from_slice(&1u32.to_le_bytes());
    pub_dom[24..28].copy_from_slice(&4u32.to_le_bytes());
    assert!(prepare_clk_public_domains(&mut pub_dom));
    assert_eq!(&pub_dom[12..24], &[0; 12]);
    assert!(pub_dom[28..].iter().all(|&b| b == 0));
    pub_dom[24..28].fill(0);
    assert!(!prepare_clk_public_domains(&mut pub_dom));

    let mut doms = [0xff, 0xff, 0xff, 0xff, 2, 0, 0, 0];
    assert!(prepare_clk_domains(&mut doms));
    assert_eq!(&doms[..4], &[0; 4]);
    doms[4] = 3;
    assert!(!prepare_clk_domains(&mut doms));

    let mut clk = [0xaa; 1544];
    clk[..4].fill(0);
    clk[4..8].copy_from_slice(&1u32.to_le_bytes());
    clk[8..12].fill(0);
    clk[12..16].copy_from_slice(&0x10u32.to_le_bytes());
    assert!(prepare_clk_info_v2(&mut clk));
    assert!(clk[16..].iter().all(|&b| b == 0));

    let mut lvl = [0xaa; 780];
    lvl[..4].copy_from_slice(&2u32.to_le_bytes());
    lvl[4..8].fill(0);
    lvl[8..12].fill(0);
    lvl[12..16].copy_from_slice(&0x10u32.to_le_bytes());
    lvl[776..780].copy_from_slice(&1u32.to_le_bytes());
    assert!(prepare_perf_level_v2(&mut lvl));
    assert!(lvl[16..776].iter().all(|&b| b == 0));

    let mut v1 = [0u8; 24];
    v1[..4].copy_from_slice(&3u32.to_le_bytes());
    v1[8..16].copy_from_slice(&0x4000u64.to_le_bytes());
    v1[16..20].copy_from_slice(&2u32.to_le_bytes());
    assert_eq!(parse_perf_level_v1(&v1), Ok((3, 0x4000, 48)));
    v1[8..16].fill(0);
    assert_eq!(parse_perf_level_v1(&v1), Err(0x3d));
}
