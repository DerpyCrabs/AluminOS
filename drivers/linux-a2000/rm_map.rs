// SPDX-License-Identifier: GPL-2.0
//! Linux R615 NVOS33 (+ fd) and NVOS34, for GA106 USERMODE_A and RUSD.
//! Sources: escape.c, nvos.h, usermode_api.c, kfifoConstructUsermodeMemdescs_TU102.
#![forbid(unsafe_code)]

pub(crate) const MAP: u8 = 0x4e;
pub(crate) const UNMAP: u8 = 0x4f;
pub(crate) const USERMODE: u32 = 0xc361;
pub(crate) const OFFSET: u64 = 0xbb_0000;
pub(crate) const SIZE: usize = 0x1_0000;
const DEFAULT_CACHING: u32 = 6 << 23;
const INVALID_ARGUMENT: u32 = 0x1f;
const INVALID_FLAGS: u32 = 0x29;
const INVALID_LIMIT: u32 = 0x2e;
const INVALID_OFFSET: u32 = 0x37;

fn word(data: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(data[at..at + 4].try_into().unwrap())
}

fn wide(data: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(data[at..at + 8].try_into().unwrap())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Key {
    pub(crate) client: u32,
    pub(crate) device: u32,
    pub(crate) memory: u32,
}

impl Key {
    pub(crate) fn parse(data: &[u8]) -> Result<Self, u32> {
        if data.len() < 12 {
            return Err(INVALID_ARGUMENT);
        }
        let key = Self {
            client: word(data, 0),
            device: word(data, 4),
            memory: word(data, 8),
        };
        if key.client == 0 || key.device == 0 || key.memory == 0 {
            return Err(INVALID_ARGUMENT);
        }
        Ok(key)
    }
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct Request {
    pub(crate) shared_data: bool,
    pub(crate) key: Key,
    pub(crate) fd: u32,
}

/// One grant per open file. A revoked VMA must never gain access through a
/// second authorization on the same file, even if an RM handle is reused.
pub(crate) enum Grant<T> {
    Pending,
    Active(T),
    Revoked,
}

impl<T> Grant<T> {
    pub(crate) fn activate(&mut self, pin: T) -> bool {
        if !matches!(self, Self::Pending) {
            return false;
        }
        *self = Self::Active(pin);
        true
    }

    pub(crate) fn revoke(&mut self) -> Option<T> {
        match core::mem::replace(self, Self::Revoked) {
            Self::Active(pin) => Some(pin),
            _ => None,
        }
    }
}

impl Request {
    pub(crate) fn parse(data: &[u8]) -> Result<Self, u32> {
        if data.len() != 56 {
            return Err(INVALID_ARGUMENT);
        }
        let key = Key::parse(data)?;
        let fd = word(data, 48);
        if fd > i32::MAX as u32 || wide(data, 32) != 0 {
            return Err(INVALID_ARGUMENT);
        }
        if wide(data, 16) != 0 {
            return Err(INVALID_OFFSET);
        }
        let shared_data = match (wide(data, 24), word(data, 44)) {
            // The Linux user library reserves its VA on unmap. RM
            // revocation zaps the mapping without unmapping the VMA.
            (0x10000, 0 | 0x80002) => false,
            (0xc70, 1 | 0x80001) => true, // sizeof(NV00DE_SHARED_DATA), READ_ONLY
            (0x10000 | 0xc70, _) => return Err(INVALID_FLAGS),
            _ => return Err(INVALID_LIMIT),
        };
        Ok(Self {
            key,
            fd,
            shared_data,
        })
    }

    pub(crate) fn rusd_reply(&self, data: &mut [u8]) -> Result<(), u32> {
        if !self.shared_data || Self::parse(data)? != *self {
            return Err(INVALID_ARGUMENT);
        }
        // The Linux RM cookie is opaque. mmap takes offset zero and a
        // dedicated fd. Never disclose a kernel pointer or system PFN.
        let token = u64::from(self.key.memory) << 12;
        data[32..40].copy_from_slice(&token.to_le_bytes());
        data[40..44].fill(0);
        let flags = word(data, 44) | DEFAULT_CACHING | (1 << 15);
        data[44..48].copy_from_slice(&flags.to_le_bytes());
        Ok(())
    }
}

/// This value can only be constructed from the registered PCI resource.
/// The returned physical address is an RM token. It is never mmap input.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Window(u64);

impl Window {
    pub(crate) fn new(vendor: u16, device: u16, base: u64, size: u64) -> Option<Self> {
        if (vendor, device) != (0x10de, 0x2531)
            || base == 0
            || base % SIZE as u64 != 0
            || size < OFFSET + SIZE as u64
            || base.checked_add(size).is_none()
        {
            return None;
        }
        Some(Self(base + OFFSET))
    }

    pub(crate) fn reply(self, data: &mut [u8]) -> Result<(), u32> {
        if data.len() != 56 {
            return Err(INVALID_ARGUMENT);
        }
        data[32..40].copy_from_slice(&self.0.to_le_bytes());
        data[40..44].fill(0);
        let flags = word(data, 44) | DEFAULT_CACHING;
        data[44..48].copy_from_slice(&flags.to_le_bytes());
        Ok(())
    }

    pub(crate) fn unmap(self, data: &[u8]) -> Result<Key, u32> {
        if data.len() != 32 || wide(data, 16) != self.0 {
            return Err(INVALID_ARGUMENT);
        }
        if !matches!(
            word(data, 28),
            0 | DEFAULT_CACHING | 0x80000 | 0x80002 | 0x3080002
        ) {
            return Err(INVALID_FLAGS);
        }
        Key::parse(data)
    }

    /// vm_fault.pgoff is relative to the original file, including splits.
    pub(crate) fn pfn(self, offset: usize, page_size: usize) -> Option<usize> {
        if !page_size.is_power_of_two() || offset >= SIZE / page_size {
            return None;
        }
        usize::try_from(self.0)
            .ok()?
            .checked_div(page_size)?
            .checked_add(offset)
    }
}

/// NVOS56 changes only the client-visible address of a reflected
/// mapping. Neither field in this request is a source of physical pages.
pub(crate) const UPDATE: u8 = 0x5e;

/// R615 cl00de.h `NV00DE_SHARED_DATA` non-polled seqlock base and offsets.
/// Sequence numbers at or above `RUSD_SEQ_START` are non-polled: odd means a
/// write is in progress and even means committed valid data. Leaving the page
/// all zeros (`0 == RUSD_TIMESTAMP_INVALID`) causes `libnvidia-eglcore.so` to
/// spin 100,000 iterations on every VRAM/BAR1 budget query before falling back
/// to an RM ioctl.
pub(crate) const RUSD_SEQ_START: u64 = 0xff00_0000_0000_0000;
pub(crate) const RUSD_BAR1_OFF: usize = 0;
pub(crate) const RUSD_PMA_OFF: usize = 16;
pub(crate) const RUSD_SHADOW_ERR_OFF: usize = 40;
pub(crate) const RUSD_GR_OFF: usize = 56;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct RusdSnapshot {
    pub(crate) bar1_kib: u32,
    pub(crate) bar1_avail_kib: u32,
    pub(crate) total_pma: u64,
    pub(crate) free_pma: u64,
}

impl RusdSnapshot {
    pub(crate) fn from_bytes(
        bar1_bytes: u64,
        visible_avail_bytes: u64,
        total_pma_bytes: u64,
        free_pma_bytes: u64,
    ) -> Self {
        let bar1_avail = visible_avail_bytes.min(bar1_bytes);
        Self {
            bar1_kib: (bar1_bytes >> 10).min(u64::from(u32::MAX)) as u32,
            bar1_avail_kib: (bar1_avail >> 10).min(u64::from(u32::MAX)) as u32,
            total_pma: total_pma_bytes,
            free_pma: free_pma_bytes.min(total_pma_bytes),
        }
    }
}

/// R615 `gpu_user_shared_data.c` `_gpushareddataUpdateSeqOpen` / `Close`.
/// Returns `(in_progress_odd, committed_even)` for the next write transaction.
pub(crate) fn rusd_next_seq(current: u64) -> (u64, u64) {
    if current < RUSD_SEQ_START {
        (RUSD_SEQ_START + 1, RUSD_SEQ_START + 2)
    } else if current & 1 == 0 {
        let odd = current.checked_add(1).unwrap_or(RUSD_SEQ_START + 1);
        let even = odd.checked_add(1).unwrap_or(RUSD_SEQ_START + 2);
        (odd, even)
    } else {
        let even = current.checked_add(1).unwrap_or(RUSD_SEQ_START + 2);
        (current, even)
    }
}
pub(crate) fn update(data: &[u8], key: Key, token: u64, address: usize) -> bool {
    data.len() == 40
        && Key::parse(data) == Ok(key)
        && token != 0
        && address != 0
        && wide(data, 16) == token
        && wide(data, 24) == address as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn example() -> [u8; 56] {
        let mut data = [0; 56];
        for (i, v) in [
            (0, 0xc1d0_0014u32),
            (4, 0xbeef_0004),
            (8, 0xbeef_c360),
            (24, 65536),
            (48, 15),
        ] {
            data[i..i + 4].copy_from_slice(&v.to_le_bytes());
        }
        data
    }

    fn window() -> Window {
        Window::new(0x10de, 0x2531, 0x8000_0000, 0x100_0000).unwrap()
    }

    #[test]
    fn r615_user_mapping_and_exact_unmap_token() {
        assert_eq!((MAP, UNMAP, USERMODE), (0x4e, 0x4f, 0xc361));
        let mut data = example();
        let request = Request::parse(&data).unwrap();
        assert_eq!(request.fd, 15);
        assert_eq!(request.key.memory, 0xbeef_c360);
        let w = window();
        w.reply(&mut data).unwrap();
        assert_eq!(wide(&data, 32), 0x80bb_0000);
        assert_eq!(word(&data, 44), 0x0300_0000);
        let mut free = [0; 32];
        free[..12].copy_from_slice(&data[..12]);
        free[16..24].copy_from_slice(&data[32..40]);
        for flags in [0u32, DEFAULT_CACHING] {
            free[28..].copy_from_slice(&flags.to_le_bytes());
            assert_eq!(w.unmap(&free), Ok(request.key));
        }
        free[28] = 1;
        assert_eq!(w.unmap(&free), Err(INVALID_FLAGS));
        free[28..].fill(0);
        for i in 16..24 {
            free[i] ^= 1;
            assert!(w.unmap(&free).is_err());
            free[i] ^= 1;
        }
    }

    #[test]
    fn cuda_preserves_reserve_on_unmap_and_access_flags() {
        for (size, flags, expected) in [
            (0x10000u64, 0x80002u32, 0x3080002),
            (0xc70, 0x80001, 0x3088001),
        ] {
            let mut data = example();
            data[24..32].copy_from_slice(&size.to_le_bytes());
            data[44..48].copy_from_slice(&flags.to_le_bytes());
            let req = Request::parse(&data).unwrap();
            if req.shared_data {
                req.rusd_reply(&mut data).unwrap();
            } else {
                window().reply(&mut data).unwrap();
            }
            assert_eq!(word(&data, 44), expected);
        }
    }

    #[test]
    fn rusd_requires_exact_structure_and_read_only_grant() {
        let mut data = example();
        data[24..32].copy_from_slice(&0xc70u64.to_le_bytes());
        assert_eq!(Request::parse(&data), Err(INVALID_FLAGS));
        data[44] = 1;
        let req = Request::parse(&data).unwrap();
        assert!(req.shared_data);
        let mut short = data;
        short[24] -= 1;
        assert!(req.rusd_reply(&mut short).is_err());
        req.rusd_reply(&mut data).unwrap();
        assert_eq!(wide(&data, 32), 0xbeef_c360000);
        assert_eq!(word(&data, 44), 0x3008001);
        assert!(Request::parse(&data).is_err());
    }

    #[test]
    fn revoke_before_and_after_mmap_is_final() {
        let mut pending = Grant::Pending;
        assert_eq!(pending.revoke(), None);
        assert!(!pending.activate(1));
        let mut active = Grant::Pending;
        assert!(active.activate(1));
        assert!(!active.activate(2));
        assert_eq!(active.revoke(), Some(1));
        assert_eq!(active.revoke(), None);
        assert!(!active.activate(2));
    }

    #[test]
    fn no_partial_offsets_address_inputs_or_nondefault_flags() {
        for i in (16..40).chain(44..48) {
            let mut data = example();
            data[i] ^= 1;
            assert!(Request::parse(&data).is_err());
        }
        let mut data = example();
        for n in 0..56 {
            assert!(Request::parse(&data[..n]).is_err());
            assert!(window().unmap(&data[..n]).is_err());
        }
        data[51] = 0x80;
        assert_eq!(Request::parse(&data), Err(INVALID_ARGUMENT));
    }

    #[test]
    fn only_ga106_complete_window_and_in_bounds_faults() {
        for (vendor, device, base, size) in [
            (1, 0x2531, 0x8000_0000, 0x100_0000),
            (0x10de, 1, 0x8000_0000, 0x100_0000),
            (0x10de, 0x2531, 0, 0x100_0000),
            (0x10de, 0x2531, 0x8000_1000, 0x100_0000),
            (0x10de, 0x2531, 0x8000_0000, 0xbb_ffff),
            (0x10de, 0x2531, u64::MAX - 0xffff, 0x100_0000),
        ] {
            assert!(Window::new(vendor, device, base, size).is_none());
        }
        let w = window();
        assert_eq!(w.pfn(0, 4096), Some(0x80bb0));
        assert_eq!(w.pfn(15, 4096), Some(0x80bbf));
        for (off, page) in [
            (16, 4096),
            (usize::MAX, 4096),
            (0, 0),
            (0, 8193),
            (0, 131072),
        ] {
            assert_eq!(w.pfn(off, page), None);
        }
    }
}

#[test]
fn update_accepts_only_the_existing_bar1_mapping() {
    let mut d = [0u8; 40];
    for (i, v) in [
        (0, 1u32),
        (4, 2),
        (8, 3),
        (16, 0x190000),
        (20, 0x380),
        (24, 0x12340000),
    ] {
        d[i..i + 4].copy_from_slice(&v.to_le_bytes());
    }
    let key = Key::parse(&d).unwrap();
    assert!(update(&d, key, 0x38000190000, 0x12340000));
    for at in [0, 4, 8, 16, 20, 24, 28] {
        let mut bad = d;
        bad[at] ^= 1;
        assert!(!update(&bad, key, 0x38000190000, 0x12340000));
    }
    assert!(!update(&d[..32], key, 0x38000190000, 0x12340000));
}

#[test]
fn rusd_seqlock_and_snapshot_match_cl00de() {
    let (odd0, even0) = rusd_next_seq(0);
    assert_eq!((odd0, even0), (RUSD_SEQ_START + 1, RUSD_SEQ_START + 2));
    assert_eq!(odd0 & 1, 1);
    assert_eq!(even0 & 1, 0);
    let (odd1, even1) = rusd_next_seq(even0);
    assert_eq!((odd1, even1), (RUSD_SEQ_START + 3, RUSD_SEQ_START + 4));
    assert_eq!(rusd_next_seq(u64::MAX - 1), (u64::MAX, RUSD_SEQ_START + 2));
    let s = RusdSnapshot::from_bytes(256 << 20, 300 << 20, 6000 << 20, 7000 << 20);
    assert_eq!(s.bar1_kib, 256 << 10);
    assert_eq!(s.bar1_avail_kib, 256 << 10);
    assert_eq!(s.total_pma, 6000 << 20);
    assert_eq!(s.free_pma, 6000 << 20);
}
