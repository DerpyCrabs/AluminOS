// SPDX-License-Identifier: GPL-2.0
//! GA106 NV2080 FB_GET_INFO, R615.78.08 ctrl2080fb.h,
//! rmapi_deprecated_control.c and kern_mem_sys_ctrl.c.
//! The frontend owns user copies and validates the live SUBDEVICE handle.
#![forbid(unsafe_code)]

const LEGACY: u32 = 0x20801301;
pub(crate) const V2: u32 = 0x20801303;
const PAIR: usize = 8;
const MAX_COUNT: usize = 128;
const LAST_INDEX: u32 = 0x44;
pub(crate) const V2_BYTES: usize = 4 + MAX_COUNT * PAIR;
const INVALID_ARGUMENT: u32 = 0x1f;
const INVALID_DATA: u32 = 0x25;
const INVALID_PARAM_STRUCT: u32 = 0x3a;
const INVALID_POINTER: u32 = 0x3d;
const NOT_SUPPORTED: u32 = 0x56;

fn word(data: &[u8]) -> u32 {
    u32::from_le_bytes(data[..4].try_into().unwrap())
}

// _kmemsysGetFbInfos sends only the still-unset indices to the physical
// RM, with no forwarding bit. These are the R615 PF selectors for DRAM,
// partition geometry, cache topology, vendor ID, ECC size and mask words.
fn physical_index(i: u32) -> bool {
    matches!(
        i,
        0x01 | 0x02 | 0x04 | 0x0b..=0x0d | 0x14 | 0x19..=0x1c | 0x21..=0x23
        | 0x25 | 0x2b | 0x35 | 0x37 | 0x38 | 0x3c..=0x43
    )
}

/// Recheck the entire V2 input in Core. Never accept user data words,
/// inactive entries, CPU-owned selectors or private control flags.
pub(crate) fn fb_info_indices(data: &[u8]) -> bool {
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

/// One snapshot, all quantities in bytes. Use total_fb_end for the
/// physical size, vram_size() for the delegated regions, and the actual
/// managed buddy for the heap. The BAR pool is part of that heap, so its
/// unused suballocations count towards heap_free exactly once.
pub(crate) struct Memory {
    pub(crate) total: u64,
    pub(crate) usable: u64,
    pub(crate) heap_base: Option<u64>,
    pub(crate) heap_size: Option<u64>,
    pub(crate) heap_free: Option<u64>,
    pub(crate) mappable: Option<u64>,
    pub(crate) bar1: u64,
}

impl Memory {
    fn valid(&self) -> bool {
        let limit = self.heap_size.unwrap_or(self.usable);
        self.total != 0
            && self.total >> 10 <= u64::from(u32::MAX)
            && self.usable != 0
            && self.usable <= self.total
            && limit != 0
            && limit <= self.usable
            && self.heap_base.is_none_or(|base| {
                base < self.total && self.heap_size.is_none_or(|size| size <= self.total - base)
            })
            && self.heap_free.is_none_or(|free| free <= limit)
            && self
                .mappable
                .is_none_or(|size| size <= limit && size <= self.bar1)
            && self.bar1 != 0
            && self.bar1 >> 10 <= u64::from(u32::MAX)
    }

    fn host(&self, index: u32) -> Option<u32> {
        let kib = |n: u64| (n >> 10) as u32;
        Some(match index {
            0 | 3 | 0x0f => 0, // obsolete tiling and overlay queries
            5 => kib(self.bar1),
            6 => 65536, // BAR1 big-page alignment, in bytes (GA106 dual PDE)
            7 | 8 => kib(self.total), // dedicated FB, no MIG or size override
            9 => kib(self.heap_size?),
            0x0a | 0x1d => kib(self.mappable?),
            0x0e => 1, // BANK_COUNT, fixed in kern_mem_sys_ctrl.c
            0x10 => 0, // FB tax applies only to a virtual function
            0x11 | 0x1e => kib(self.heap_base?),
            0x15 => 0, // no UVM/Vista heap reservation in Nova
            0x16 => kib(self.heap_free?),
            0x17 => 0, // RAM_LOCATION_GPU_DEDICATED
            // Only a live adapter which successfully initialized local VRAM
            // is published. Nova has no broken-FB (system-only) probe path.
            0x18 => 0,
            0x20 => kib(self.usable),
            0x24 | 0x36 => 0, // actual local memory, no cache-only/zero-FB mode
            0x26 | 0x28 | 0x29 => 0, // no smoothdisp/1:1 comptag/suspend-resume reserve
            0x27 | 0x2a | 0x2c | 0x2d | 0x2e => 0, // no page retirement, poison fuse or FBPA ECC
            0x2f => 0,        // BarUser maps small pages as well
            0x30..=0x32 => 0, // no P2P mailbox client
            0x33 | 0x34 => 0, // no confidential-computing heap on GA106
            0x39 => 0,        // no UVM access-counter buffers
            0x3b => u32::MAX, // NV0000_CTRL_NO_NUMA_NODE, no coherent NUMA aperture
            0x3a => 0,        // discrete PCIe FB, not fully coherent
            0x44 => 0,        // HEAP_RECLAIMABLE: no reclaimable swap/eviction pool in Nova
            // In particular BAR1 free space and the largest free blocks
            // cannot be inferred from total aperture or heap capacity.
            _ => return None,
        })
    }
}

pub(crate) struct Request {
    pub(crate) ptr: u64,
    pub(crate) len: usize,
}

impl Request {
    pub(crate) fn inline(params: &[u8]) -> Result<Self, u32> {
        if params.len() != V2_BYTES {
            return Err(INVALID_PARAM_STRUCT);
        }
        let count = word(params) as usize;
        if !(1..=MAX_COUNT).contains(&count) {
            return Err(INVALID_ARGUMENT);
        }
        Ok(Self { ptr: 0, len: count * PAIR })
    }

    pub(crate) fn parse(cmd: u32, params: &[u8]) -> Result<Self, u32> {
        if cmd != LEGACY {
            return Err(NOT_SUPPORTED);
        }
        if params.len() != 16 {
            return Err(INVALID_PARAM_STRUCT);
        }
        let count = word(params) as usize;
        if !(1..=MAX_COUNT).contains(&count) {
            return Err(INVALID_ARGUMENT);
        }
        let len = count * PAIR;
        let ptr = u64::from_le_bytes(params[8..].try_into().unwrap());
        // The final per-task access check is performed by UserSlice.
        const USER_END: u64 = (1 << 56) - 4096;
        if ptr == 0 || ptr > USER_END - len as u64 {
            return Err(INVALID_POINTER);
        }
        Ok(Self { ptr, len })
    }

    /// Keep the caller's list unchanged on any error. The callback must
    /// confirm a matched, successful V2 reply of exactly V2_BYTES bytes.
    #[inline(never)]
    pub(crate) fn query(
        &self,
        pairs: &mut [u8],
        memory: &Memory,
        physical: impl FnOnce(u32, &mut [u8]) -> bool,
    ) -> u32 {
        if pairs.len() != self.len
            || !(PAIR..=MAX_COUNT * PAIR).contains(&self.len)
            || !self.len.is_multiple_of(PAIR)
        {
            return INVALID_PARAM_STRUCT;
        }
        if !memory.valid() {
            return INVALID_DATA;
        }
        let mut wire = [0; V2_BYTES];
        let mut count = 0;
        for pair in pairs.chunks_exact(PAIR) {
            let index = word(pair);
            if index > LAST_INDEX {
                return INVALID_ARGUMENT;
            }
            if physical_index(index) {
                let offset = 4 + count * PAIR;
                wire[offset..offset + 4].copy_from_slice(&index.to_le_bytes());
                count += 1;
            } else if memory.host(index).is_none() {
                return NOT_SUPPORTED;
            }
        }
        if count != 0 {
            wire[..4].copy_from_slice(&(count as u32).to_le_bytes());
            if !fb_info_indices(&wire) || !physical(V2, &mut wire) {
                return NOT_SUPPORTED;
            }
            // Validate every active response before publishing even the
            // first local value. Ignore any uncounted firmware output.
            let indices = pairs
                .chunks_exact(PAIR)
                .map(word)
                .filter(|&i| physical_index(i));
            if word(&wire) as usize != count
                || indices
                    .zip(wire[4..].chunks_exact(PAIR))
                    .any(|(i, p)| i != word(p))
            {
                return INVALID_DATA;
            }
        }
        let mut offset = 8;
        for pair in pairs.chunks_exact_mut(PAIR) {
            let data = memory.host(word(pair)).unwrap_or_else(|| {
                let value = word(&wire[offset..]);
                offset += PAIR;
                value
            });
            pair[4..].copy_from_slice(&data.to_le_bytes());
        }
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn memory() -> Memory {
        Memory {
            total: 6144 << 20,
            usable: 6000 << 20,
            bar1: 256 << 20,
            heap_base: None,
            heap_size: None,
            heap_free: None,
            mappable: None,
        }
    }

    fn header(count: u32, ptr: u64) -> [u8; 16] {
        let mut bytes = [0; 16];
        bytes[..4].copy_from_slice(&count.to_le_bytes());
        bytes[8..].copy_from_slice(&ptr.to_le_bytes());
        bytes
    }

    fn request(indices: &[u32]) -> (Request, Vec<u8>) {
        let req = Request::parse(LEGACY, &header(indices.len() as u32, 0x1000)).unwrap();
        let mut pairs = vec![0xa5; req.len];
        for (pair, index) in pairs.chunks_exact_mut(PAIR).zip(indices) {
            pair[..4].copy_from_slice(&index.to_le_bytes());
        }
        (req, pairs)
    }

    #[test]
    fn inline_fb_query_bounds() {
        assert_eq!(memory().host(0x3b), Some(u32::MAX));
        let mut p = [0; V2_BYTES];
        assert_eq!(Request::inline(&p).err(), Some(INVALID_ARGUMENT));
        p[0] = 128;
        assert_eq!(Request::inline(&p).unwrap().len, 1024);
        p[0] = 129;
        assert_eq!(Request::inline(&p).err(), Some(INVALID_ARGUMENT));
        assert_eq!(Request::inline(&p[..12]).err(), Some(INVALID_PARAM_STRUCT));
    }

    #[test]
    fn first_icd_fb_query() {
        let indices = [0x0b, 0x18, 0x36, 0x24, 0x1b, 7];
        let (req, mut pairs) = request(&indices);
        assert_eq!(req.ptr, 0x1000);
        assert_eq!(
            req.query(&mut pairs, &memory(), |cmd, wire| {
                assert_eq!(cmd, V2);
                assert!(fb_info_indices(wire));
                assert_eq!(word(wire), 2);
                assert_eq!(word(&wire[4..]), 0x0b);
                assert_eq!(word(&wire[12..]), 0x1b);
                wire[8..12].copy_from_slice(&192u32.to_le_bytes());
                wire[16..20].copy_from_slice(&(3u32 << 20).to_le_bytes());
                wire[20..].fill(0xdd);
                true
            }),
            0
        );
        let values = [192, 0, 0, 0, 3 << 20, 6144 << 10];
        for (pair, (index, value)) in pairs
            .chunks_exact(PAIR)
            .zip(indices.into_iter().zip(values))
        {
            assert_eq!((word(pair), word(&pair[4..])), (index, value));
        }
    }

    #[test]
    fn cpu_only_and_missing_or_impossible_counters() {
        let (req, mut pairs) = request(&[5, 8, 0x20, 9, 0x11, 0x16, 0x0a, 0x1d]);
        let mut m = memory();
        let original = pairs.clone();
        assert_eq!(
            req.query(&mut pairs, &m, |_, _| unreachable!()),
            NOT_SUPPORTED
        );
        m.heap_base = Some(2 << 20);
        m.heap_size = Some(5400 << 20);
        m.heap_free = Some(2800 << 20);
        m.mappable = Some(257 << 20);
        assert_eq!(
            req.query(&mut pairs, &m, |_, _| unreachable!()),
            INVALID_DATA
        );
        m.mappable = Some(128 << 20);
        m.heap_base = Some(u64::MAX);
        assert_eq!(
            req.query(&mut pairs, &m, |_, _| unreachable!()),
            INVALID_DATA
        );
        assert_eq!(pairs, original);
        m.heap_base = Some(2 << 20);
        assert_eq!(req.query(&mut pairs, &m, |_, _| unreachable!()), 0);
        for (p, mib) in pairs
            .chunks_exact(PAIR)
            .zip([256, 6144, 6000, 5400, 2, 2800, 128, 128])
        {
            assert_eq!(word(&p[4..]), mib << 10);
        }
    }

    #[test]
    fn bounded_struct_and_selectors() {
        assert_eq!(
            Request::parse(LEGACY, &[0; 15]).err(),
            Some(INVALID_PARAM_STRUCT)
        );
        for n in [0, 129, u32::MAX] {
            assert_eq!(
                Request::parse(LEGACY, &header(n, 1)).err(),
                Some(INVALID_ARGUMENT)
            );
        }
        for ptr in [0, (1 << 56) - 4103, u64::MAX] {
            assert_eq!(
                Request::parse(LEGACY, &header(1, ptr)).err(),
                Some(INVALID_POINTER)
            );
        }
        for index in [0x12, 0x1d, 0x45, 0x80000004] {
            let (req, mut pairs) = request(&[4, index]);
            let original = pairs.clone();
            let expected = if index > LAST_INDEX {
                INVALID_ARGUMENT
            } else {
                NOT_SUPPORTED
            };
            assert_eq!(
                req.query(&mut pairs, &memory(), |_, _| unreachable!()),
                expected
            );
            assert_eq!(pairs, original);
        }
    }

    #[test]
    fn no_partial_results_on_failure_or_bad_echo() {
        let (req, mut pairs) = request(&[7, 4, 4]);
        let original = pairs.clone();
        for pos in [None, Some(0), Some(12)] {
            let status = req.query(&mut pairs, &memory(), |_, wire| {
                assert_eq!(word(wire), 2);
                wire[8] = 15;
                if let Some(i) = pos {
                    wire[i] ^= 1;
                }
                pos.is_some()
            });
            assert_eq!(
                status,
                if pos.is_some() {
                    INVALID_DATA
                } else {
                    NOT_SUPPORTED
                }
            );
            assert_eq!(pairs, original);
        }
    }

    #[test]
    fn core_rejects_noncanonical_packets_and_allows_full_capacity() {
        let mut wire = [0; V2_BYTES];
        wire[0] = 1;
        wire[4] = 4;
        assert!(fb_info_indices(&wire));
        for (offset, value) in [
            (0, 0),
            (0, 129),
            (4, 7),
            (7, 128),
            (8, 9),
            (V2_BYTES - 1, 1),
        ] {
            let mut bad = wire;
            bad[offset] = value;
            assert!(!fb_info_indices(&bad));
        }
        let (req, mut pairs) = request(&[4; MAX_COUNT]);
        assert_eq!(
            req.query(&mut pairs, &memory(), |_, w| {
                assert_eq!(word(w), 128);
                w[V2_BYTES - 4] = 0x71;
                true
            }),
            0
        );
        assert_eq!(word(&pairs[req.len - 4..]), 0x71);
    }
}
