// SPDX-License-Identifier: GPL-2.0
//! R615.78.08 GR_GET_INFO for GA106, ctrl0080gr.h and ctrl2080gr.h.
//! DRM owns uaccess and handle validation. Core validates the rebuilt
//! NV2080 V2 packet again before submitting it on its own subdevice.
#![forbid(unsafe_code)]

const DEVICE_INFO: u32 = 0x801104;
const SUBDEVICE_INFO: u32 = 0x20801201;
pub(crate) const V2: u32 = 0x20801228;
pub(crate) const V2_BYTES: usize = 528;
const MAX_COUNT: usize = 63;
const PAIR: usize = 8;
const INVALID_ARGUMENT: u32 = 0x1f;
const INVALID_DATA: u32 = 0x25;
const INVALID_PARAM_STRUCT: u32 = 0x3a;
const INVALID_POINTER: u32 = 0x3d;
const NOT_SUPPORTED: u32 = 0x56;

fn word(data: &[u8]) -> u32 {
    u32::from_le_bytes(data[..4].try_into().unwrap())
}

// Only named GR_INFO selectors in R615. In particular 0x02 is
// XBUF_MAX_PSETS_PER_BANK and 0x33 is LITTER_NUM_GFXC_SMC_ENGINES.
// Avoid undefined slots 0x2f..0x31 and the reserved final slot.
fn physical_index(i: u32) -> bool {
    matches!(i, 0..=0x2e | 0x32..=0x3d)
}

/// The Core allowlist accepts only active indices. All data words, unused
/// pairs, alignment bytes and the 16-byte GR route must start at zero.
pub(crate) fn gr_info_indices(data: &[u8]) -> bool {
    if data.len() != V2_BYTES {
        return false;
    }
    let count = word(data) as usize;
    if !(1..=MAX_COUNT).contains(&count) {
        return false;
    }
    let (active, rest) = data[4..].split_at(count * PAIR);
    rest.iter().all(|&b| b == 0)
        && active
            .chunks_exact(PAIR)
            .all(|p| physical_index(word(p)) && word(&p[4..]) == 0)
}

/// The nested list is both input and output. Use a single UserSlice
/// reader_writer and recheck the owning file and object after copy-in.
pub(crate) struct Request {
    pub(crate) ptr: u64,
    pub(crate) len: usize,
}

impl Request {
    pub(crate) fn parse(cmd: u32, params: &[u8]) -> Result<Self, u32> {
        let size = match cmd {
            DEVICE_INFO => 16,
            SUBDEVICE_INFO => 32,
            _ => return Err(NOT_SUPPORTED),
        };
        if params.len() != size {
            return Err(INVALID_PARAM_STRUCT);
        }
        let count = word(params) as usize;
        if !(1..=MAX_COUNT).contains(&count) {
            return Err(INVALID_ARGUMENT);
        }
        let len = count * PAIR;
        let ptr = u64::from_le_bytes(params[8..16].try_into().unwrap());
        // Upper bound even with LA57. Actual accessibility depends on the
        // current process and must still be checked by UserSlice.
        const USER_END: u64 = (1 << 56) - 4096;
        if ptr == 0 || ptr > USER_END - len as u64 {
            return Err(INVALID_POINTER);
        }
        // kgrmgrCtrlRouteKGRWithDevice in kernel_graphics_manager.c
        // unconditionally chooses GR0 on non-MIG hardware. Discard all
        // routing fields, including any client channel handles.
        Ok(Self { ptr, len })
    }

    /// Submit only the indices, preserving duplicate selectors and order.
    /// On any failure leave the whole original list untouched. A successful
    /// callback means a matched reply of exactly V2_BYTES with NV_OK status.
    #[inline(never)]
    pub(crate) fn query(
        &self,
        pairs: &mut [u8],
        physical: impl FnOnce(u32, &mut [u8]) -> bool,
    ) -> u32 {
        if pairs.len() != self.len
            || !(PAIR..=MAX_COUNT * PAIR).contains(&self.len)
            || self.len % PAIR != 0
        {
            return INVALID_PARAM_STRUCT;
        }
        // A bulk GET_INFO can enumerate the entire namespace, including
        // holes. Compact named indices for GSP, then scatter its answers
        // back in order. Reserved output words are zero.
        let mut wire = [0; V2_BYTES];
        let mut count = 0usize;
        for src in pairs.chunks_exact(PAIR) {
            let index = word(src);
            if index >= MAX_COUNT as u32 {
                return INVALID_ARGUMENT;
            }
            if physical_index(index) {
                let at = 4 + count * PAIR;
                wire[at..at + 4].copy_from_slice(&index.to_le_bytes());
                count += 1;
            }
        }
        wire[..4].copy_from_slice(&(count as u32).to_le_bytes());
        if !gr_info_indices(&wire) || !physical(V2, &mut wire) {
            return NOT_SUPPORTED;
        }
        let active = &wire[4..4 + count * PAIR];
        if word(&wire) as usize != count
            || pairs
                .chunks_exact(PAIR)
                .filter(|p| physical_index(word(p)))
                .zip(active.chunks_exact(PAIR))
                .any(|(a, b)| word(a) != word(b))
        {
            return INVALID_DATA;
        }
        let mut replies = active.chunks_exact(PAIR);
        for dst in pairs.chunks_exact_mut(PAIR) {
            if physical_index(word(dst)) {
                dst[4..].copy_from_slice(&replies.next().unwrap()[4..]);
            } else {
                dst[4..].fill(0);
            }
        }
        0
    }
}

// ctrl2080internal.h has eight engines. The public route follows two
// counts and four bytes of padding. Only GR0 is active on this device.
const ORDER_COUNTS: usize = 512 * 20;
pub(crate) const ORDER_WIRE: usize = 8 * (ORDER_COUNTS + 4);
pub(crate) const ORDER_BYTES: usize = ORDER_COUNTS + 24;
pub(crate) fn order(out: &mut [u8], reply: &[u8]) -> bool {
    if reply.len() != ORDER_WIRE || out.len() != ORDER_BYTES {
        return false;
    }
    let counts = word(&reply[ORDER_COUNTS..]);
    let sm = (counts & 0xffff) as usize;
    let tpc = (counts >> 16) as usize;
    if !(1..=512).contains(&sm) || tpc * 2 != sm {
        return false;
    }
    out[..ORDER_COUNTS].fill(0);
    out[..sm * 20].copy_from_slice(&reply[..sm * 20]);
    out[ORDER_COUNTS..ORDER_COUNTS + 4].copy_from_slice(&counts.to_le_bytes());
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn descriptor(count: u32, ptr: u64) -> [u8; 32] {
        let mut p = [0xab; 32];
        p[..4].copy_from_slice(&count.to_le_bytes());
        p[8..16].copy_from_slice(&ptr.to_le_bytes());
        p
    }

    #[test]
    fn device_and_subdevice_return_only_requested_gr0_data() {
        let desc = descriptor(3, 0x7fff_1abc_0023);
        for (cmd, n) in [(0x801104, 16), (0x20801201, 32)] {
            let req = Request::parse(cmd, &desc[..n]).unwrap();
            assert_eq!((req.ptr, req.len), (0x7fff_1abc_0023, 24));
            let mut list = [0xee; 24];
            let mut expected = [0; 528];
            expected[0] = 3;
            for (i, index) in [0x0cu32, 0x20, 0x0c].iter().enumerate() {
                list[i * 8..i * 8 + 4].copy_from_slice(&index.to_le_bytes());
                expected[4 + i * 8..8 + i * 8].copy_from_slice(&index.to_le_bytes());
            }
            let status = req.query(&mut list, |v2, wire| {
                assert_eq!(v2, 0x20801228);
                assert_eq!(wire, expected);
                for (i, value) in [0x806u32, 2, 0x806].iter().enumerate() {
                    wire[8 + i * 8..12 + i * 8].copy_from_slice(&value.to_le_bytes());
                }
                wire[28..].fill(0xdd);
                true
            });
            assert_eq!(status, 0);
            for (pair, (index, value)) in
                list.chunks_exact(8)
                    .zip([(12, 0x806), (32, 2), (12, 0x806)])
            {
                assert_eq!((word(pair), word(&pair[4..])), (index, value));
            }
        }
    }

    #[test]
    fn rejects_bad_envelopes_selectors_and_nested_sizes_before_rpc() {
        let p = descriptor(1, 0x1000);
        assert_eq!(Request::parse(V2, &p).err(), Some(NOT_SUPPORTED));
        assert_eq!(
            Request::parse(DEVICE_INFO, &p).err(),
            Some(INVALID_PARAM_STRUCT)
        );
        assert_eq!(
            Request::parse(SUBDEVICE_INFO, &p[..16]).err(),
            Some(INVALID_PARAM_STRUCT)
        );
        for n in [0, 64, u32::MAX] {
            assert_eq!(
                Request::parse(SUBDEVICE_INFO, &descriptor(n, 0x1000)).err(),
                Some(INVALID_ARGUMENT)
            );
        }
        for addr in [0, (1 << 56) - 4096 - 7, 1 << 63, u64::MAX - 4] {
            assert_eq!(
                Request::parse(SUBDEVICE_INFO, &descriptor(1, addr)).err(),
                Some(INVALID_POINTER)
            );
        }
        let req = Request::parse(SUBDEVICE_INFO, &p).unwrap();
        for size in [0, 7, 9, 16] {
            assert_eq!(
                req.query(&mut [0; 16][..size], |_, _| unreachable!()),
                INVALID_PARAM_STRUCT
            );
        }
        for (idx, status) in [
            (0x2fu32, NOT_SUPPORTED),
            (0x31, NOT_SUPPORTED),
            (0x3e, NOT_SUPPORTED),
            (0x3f, INVALID_ARGUMENT),
            (0x8000000c, INVALID_ARGUMENT),
        ] {
            let mut pair = [0xff; 8];
            pair[..4].copy_from_slice(&idx.to_le_bytes());
            let old = pair;
            assert_eq!(req.query(&mut pair, |_, _| unreachable!()), status);
            assert_eq!(pair, old);
        }
    }

    #[test]
    fn bulk_gr_discovery_compacts_reserved_selectors() {
        let req = Request::parse(SUBDEVICE_INFO, &descriptor(63, 0x1000)).unwrap();
        let mut pairs = [0xff; 63 * 8];
        for (i, p) in pairs.chunks_exact_mut(8).enumerate() {
            p[..4].copy_from_slice(&(i as u32).to_le_bytes());
        }
        assert_eq!(
            req.query(&mut pairs, |_, data| {
                assert!(gr_info_indices(data));
                assert_eq!(word(data), 59);
                for p in data[4..4 + 59 * 8].chunks_exact_mut(8) {
                    let v = word(p) + 10;
                    p[4..].copy_from_slice(&v.to_le_bytes());
                }
                true
            }),
            0
        );
        for (i, p) in pairs.chunks_exact(8).enumerate() {
            assert_eq!(word(p), i as u32);
            assert_eq!(
                word(&p[4..]),
                if matches!(i, 0x2f..=0x31 | 0x3e) {
                    0
                } else {
                    i as u32 + 10
                }
            );
        }
    }

    #[test]
    fn core_validates_the_entire_fixed_packet() {
        let mut packet = [0; 528];
        packet[0] = 1;
        packet[4] = 0x0c;
        assert!(gr_info_indices(&packet));
        assert!(!gr_info_indices(&packet[..527]));
        for (at, value) in [
            (0, 0),
            (0, 64),
            (3, 1),
            (4, 0x30),
            (4, 0x3f),
            (7, 0x80),
            (8, 1),
            (12, 1),
            (508, 1),
            (512, 1),
            (527, 1),
        ] {
            let mut bad = packet;
            bad[at] = value;
            assert!(!gr_info_indices(&bad));
        }
        let req = Request::parse(SUBDEVICE_INFO, &descriptor(63, 0x1000)).unwrap();
        let mut list = [0; 504];
        list[496] = 0x3d;
        assert_eq!(
            req.query(&mut list, |_, wire| {
                assert!(gr_info_indices(wire));
                wire[507] = 1;
                true
            }),
            0
        );
        assert_eq!(list[503], 1);
    }

    #[test]
    fn failures_leave_every_pair_unchanged() {
        let req = Request::parse(SUBDEVICE_INFO, &descriptor(2, 0x1000)).unwrap();
        for (offset, expected) in [
            (None, NOT_SUPPORTED),
            (Some(0), INVALID_DATA),
            (Some(12), INVALID_DATA),
        ] {
            let mut list = [0; 16];
            list[8] = 0x20;
            let old = list;
            assert_eq!(
                req.query(&mut list, |_, wire| {
                    wire[8] = 0xfb;
                    if let Some(i) = offset {
                        wire[i] ^= 1;
                    }
                    offset.is_some()
                }),
                expected
            );
            assert_eq!(list, old);
        }
    }
}

#[test]
fn copies_only_active_sm_entries_and_preserves_route() {
    let mut reply = vec![0xaau8; ORDER_WIRE];
    let mut out = vec![0xbbu8; ORDER_BYTES];
    for counts in [0u32, 0x000d0019, 0x01010202] {
        reply[ORDER_COUNTS..ORDER_COUNTS + 4].copy_from_slice(&counts.to_le_bytes());
        assert!(!order(&mut out, &reply));
        assert!(out.iter().all(|&b| b == 0xbb));
    }
    reply[ORDER_COUNTS..ORDER_COUNTS + 4].copy_from_slice(&0x000d001au32.to_le_bytes());
    assert!(!order(&mut out, &reply[..ORDER_WIRE - 1]));
    assert!(order(&mut out, &reply));
    assert!(out[..520].iter().all(|&b| b == 0xaa));
    assert!(out[520..ORDER_COUNTS].iter().all(|&b| b == 0));
    assert_eq!(word(&out[ORDER_COUNTS..]), 0x000d001a);
    assert!(out[ORDER_COUNTS + 4..].iter().all(|&b| b == 0xbb));
}

// ctrl2080grmgr.h, R615. On a non-partitioned GPU only the logical
// GPC requests take an input. Never transmit caller padding, statuses,
// stale union words, or records past numQueries to the physical client.
pub(crate) const FS_INFO: u32 = 0x20803801;
pub(crate) const FS_BYTES: usize = 8 + 96 * 20;

pub(crate) fn prepare_fs(p: &mut [u8]) -> bool {
    if p.len() != FS_BYTES {
        return false;
    }
    let count = u16::from_le_bytes([p[0], p[1]]) as usize;
    if !(1..=96).contains(&count) {
        return false;
    }
    p[2..8].fill(0);
    for q in p[8..8 + 20 * count].chunks_exact_mut(20) {
        let start = match u16::from_le_bytes([q[0], q[1]]) {
            1 | 6 | 9 | 11 => 8,
            2..=4 | 10 if word(&q[8..]) < 32 => 12,
            _ => return false,
        };
        q[2..8].fill(0);
        q[start..].fill(0);
    }
    p[8 + 20 * count..].fill(0);
    true
}

#[test]
fn fs_only_sends_active_non_partitioned_queries() {
    let mut p = [0xff; FS_BYTES];
    assert!(!prepare_fs(&mut p));
    p[..2].copy_from_slice(&2u16.to_le_bytes());
    p[8..10].copy_from_slice(&1u16.to_le_bytes());
    p[28..30].copy_from_slice(&3u16.to_le_bytes());
    p[36..40].copy_from_slice(&2u32.to_le_bytes());
    assert!(prepare_fs(&mut p));
    assert_eq!(p[10..28], [0; 18]);
    assert_eq!(word(&p[36..]), 2);
    assert!(p[40..].iter().all(|&b| b == 0));
    p[36] = 32;
    assert!(!prepare_fs(&mut p));
    p[28] = 5;
    p[36] = 0;
    assert!(!prepare_fs(&mut p));
}
