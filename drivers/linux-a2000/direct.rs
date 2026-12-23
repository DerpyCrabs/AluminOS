// SPDX-License-Identifier: GPL-2.0
//! Fixed temporary windows in the private small-page leaf containing the FIFO.
#![forbid(unsafe_code)]
pub(crate) const SRC: u64 = 0x300000;
pub(crate) const DST: u64 = 0x340000;
const PAGE: u64 = 4096;
const MAX: u32 = 128 << 10;
const PAGES: usize = (MAX as usize / PAGE as usize) + 1;

pub(crate) struct Span {
    pub(crate) va: u64,
    pages: [u64; PAGES],
    count: usize,
}

impl Span {
    pub(crate) fn new(
        base: u64,
        offset: u64,
        bytes: u32,
        segments: impl Iterator<Item = (u64, u32)>,
    ) -> Option<Self> {
        if !matches!(base, SRC | DST)
            || !(4..=MAX).contains(&bytes)
            || (offset | u64::from(bytes)) & 3 != 0
        {
            return None;
        }
        let end = offset.checked_add(u64::from(bytes))?;
        let mut skip = offset / PAGE;
        let count = usize::try_from(end.div_ceil(PAGE) - skip).ok()?;
        let mut span = Self {
            va: base + offset % PAGE,
            pages: [0; PAGES],
            count,
        };
        let mut i = 0;
        for (addr, len) in segments {
            if addr == 0
                || len == 0
                || (addr | u64::from(len)) & (PAGE - 1) != 0
                || addr.checked_add(u64::from(len))? > 1 << 40
            {
                return None;
            }
            let n = u64::from(len) / PAGE;
            if skip >= n {
                skip -= n;
                continue;
            }
            for j in skip..n {
                span.pages[i] = addr + j * PAGE;
                i += 1;
                if i == count {
                    return Some(span);
                }
            }
            skip = 0;
        }
        None
    }

    pub(crate) fn mappings(&self) -> impl Iterator<Item = (u64, u64)> + '_ {
        let start = self.va & !(PAGE - 1);
        self.pages[..self.count]
            .iter()
            .enumerate()
            .map(move |(i, addr)| (start + i as u64 * PAGE, *addr))
    }

    pub(crate) fn overlaps(&self, other: &Self) -> bool {
        self.pages[..self.count]
            .iter()
            .any(|a| other.pages[..other.count].contains(a))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unaligned_full_window_across_sg_entries() {
        let src = Span::new(
            SRC,
            8192 + 4092,
            MAX,
            [(0x8000, 12288), (0x60000, MAX)].into_iter(),
        )
        .unwrap();
        assert_eq!(src.va, SRC + 4092);
        assert_eq!(src.mappings().count(), 33);
        assert_eq!(src.mappings().next(), Some((SRC, 0xa000)));
        assert_eq!(src.mappings().last(), Some((SRC + 32 * PAGE, 0x7f000)));
        let dst = Span::new(DST, 4096, 4, [(0x7e000, 8192)].into_iter()).unwrap();
        assert!(src.overlaps(&dst));
        let next = Span::new(DST, 4096, 4, [(0x7f000, 8192)].into_iter()).unwrap();
        assert!(!src.overlaps(&next));
    }
    #[test]
    fn rejects_truncated_out_of_range_and_malformed_sg() {
        for (base, offset, bytes, dma, length) in [
            (0x220000, 0, 4, 4096, 4096),
            (SRC, 4092, 8, 4096, 4096),
            (SRC, u64::MAX - 3, 4, 4096, 4096),
            (DST, 0, MAX + 4, 4096, MAX + 4096),
            (DST, 0, 4, 4097, 4096),
            (DST, 0, 4, 4096, 4095),
            (SRC, 0, 4, 1 << 40, 4096),
            (SRC, 0, 4, (1 << 40) - 4096, 8192),
            (SRC, 0, 4, 0, 4096),
            (SRC, 1, 4, 4096, 4096),
        ] {
            assert!(Span::new(base, offset, bytes, [(dma, length)].into_iter()).is_none());
        }
    }
}
