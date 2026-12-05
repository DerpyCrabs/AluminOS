//! Immutable completed I/O, either uniquely owned, shared heap-backed, or
//! backed by physically contiguous DMA-capable pages.
//! There is deliberately no mutable slice on `ReadBuffer`: writers must obtain
//! a private `Vec`, while DMA transports accept an exclusively owned
//! `DmaPageSpan` and promote it to a zero-copy `ReadBuffer` upon completion.
use alloc::{boxed::Box, sync::Arc, vec::Vec};
use core::{
    fmt,
    ops::{Deref, Range},
};
use crate::{Error, SECTOR_BYTES};

/// Standard 4 KiB page alignment required for direct physical DMA spans.
pub const DMA_PAGE_BYTES: usize = 4096;

/// Immutable page-backed byte buffer shared across block cache, filesystem
/// page cache, and callers without copying payload bytes.
pub trait SharedPages: Send + Sync {
    /// Immutable CPU-visible byte view of the backing pages.
    fn as_bytes(&self) -> &[u8];
    /// Complete retained byte capacity accounted against cache budgets.
    fn capacity_bytes(&self) -> usize {
        self.as_bytes().len()
    }
    /// Base physical address if backed by physically contiguous RAM pages.
    fn phys_addr(&self) -> Option<u64> {
        None
    }
}

/// Exclusively owned, physically contiguous 4 KiB-aligned page backing that
/// can receive direct hardware DMA writes (e.g. NVMe PRP) and then transition
/// into an immutable shared `ReadBuffer` upon completion without copying.
pub trait DmaTarget: SharedPages {
    /// Non-zero, 4 KiB page-aligned base physical address of the backing.
    fn dma_phys_addr(&self) -> u64;
    /// Mutable CPU slice valid only while exclusively owned before DMA
    /// publication or inside software/mock transports.
    fn as_bytes_mut(&mut self) -> &mut [u8];
    /// Promote exclusive ownership into shared immutable ownership for
    /// zero-copy `ReadBuffer` completion handoff.
    fn into_shared(self: Box<Self>) -> Arc<dyn SharedPages>;
}

/// Validated, page-aligned physical span handed to `BlockDevice::try_read_into`.
///
/// Ownership moves into the transport while DMA is in flight so no CPU code can
/// alias or release the physical pages before hardware completion. Upon
/// completion, the transport promotes this span to a `ReadBuffer` with zero
/// payload copy via `into_read_buffer()`.
pub struct DmaPageSpan {
    target: Box<dyn DmaTarget>,
    offset: usize,
    len: usize,
}

impl fmt::Debug for DmaPageSpan {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DmaPageSpan")
            .field("phys_addr", &self.phys_addr())
            .field("offset", &self.offset)
            .field("len", &self.len)
            .field("capacity", &self.capacity())
            .finish()
    }
}

impl DmaPageSpan {
    /// Construct a validated direct-DMA target spanning `[0..len)` of `target`.
    pub fn new(target: Box<dyn DmaTarget>, len: usize) -> Result<Self, Error> {
        Self::with_offset(target, 0, len)
    }

    /// Construct a validated direct-DMA target spanning `[offset..offset+len)`
    /// of `target`. Both base physical address and `offset` must be 4 KiB
    /// page-aligned, and `len` must be a non-empty multiple of `SECTOR_BYTES`.
    pub fn with_offset(
        target: Box<dyn DmaTarget>,
        offset: usize,
        len: usize,
    ) -> Result<Self, Error> {
        let phys = target.dma_phys_addr();
        if phys == 0 || phys % DMA_PAGE_BYTES as u64 != 0 {
            return Err(Error::Bounds);
        }
        if offset % DMA_PAGE_BYTES != 0 || len == 0 || len % SECTOR_BYTES != 0 {
            return Err(Error::Bounds);
        }
        let Some(end) = offset.checked_add(len) else {
            return Err(Error::Bounds);
        };
        if end > target.as_bytes().len() {
            return Err(Error::Bounds);
        }
        if phys.checked_add(end as u64).is_none() {
            return Err(Error::Bounds);
        }
        if u32::try_from(len / SECTOR_BYTES).is_err() {
            return Err(Error::Bounds);
        }
        Ok(Self {
            target,
            offset,
            len,
        })
    }

    /// Physical address of the first byte of this DMA span (4 KiB-aligned).
    #[inline]
    pub fn phys_addr(&self) -> u64 {
        self.target.dma_phys_addr() + self.offset as u64
    }

    /// Byte offset inside the underlying `DmaTarget`.
    #[inline]
    pub fn offset(&self) -> usize {
        self.offset
    }

    /// Transfer byte length (always a non-zero multiple of `SECTOR_BYTES`).
    #[inline]
    pub fn len(&self) -> usize {
        self.len
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Transfer length in 512-byte protocol sectors.
    #[inline]
    pub fn sectors(&self) -> u32 {
        (self.len / SECTOR_BYTES) as u32
    }

    /// Retained capacity of the underlying page backing.
    #[inline]
    pub fn capacity(&self) -> usize {
        self.target.capacity_bytes()
    }

    /// Number of 4 KiB pages covered by this span (for NVMe PRP setup).
    #[inline]
    pub fn page_count(&self) -> usize {
        self.len.div_ceil(DMA_PAGE_BYTES)
    }

    /// Physical address of the `page_index`-th 4 KiB page in this contiguous span.
    #[inline]
    pub fn page_phys_addr(&self, page_index: usize) -> Option<u64> {
        if page_index >= self.page_count() {
            return None;
        }
        self.phys_addr()
            .checked_add((page_index as u64).checked_mul(DMA_PAGE_BYTES as u64)?)
    }

    #[inline]
    pub fn as_bytes(&self) -> &[u8] {
        &self.target.as_bytes()[self.offset..self.offset + self.len]
    }

    #[inline]
    pub fn as_bytes_mut(&mut self) -> &mut [u8] {
        &mut self.target.as_bytes_mut()[self.offset..self.offset + self.len]
    }

    /// Promote this completed DMA span into an immutable, zero-copy `ReadBuffer`
    /// covering `[offset..offset+len)`.
    pub fn into_read_buffer(self) -> Result<ReadBuffer, Error> {
        let shared = self.target.into_shared();
        ReadBuffer::from_shared_pages_range(shared, self.offset..self.offset + self.len)
    }

    /// Recover the underlying `DmaTarget` without promoting it to a `ReadBuffer`.
    pub fn into_target(self) -> Box<dyn DmaTarget> {
        self.target
    }
}

#[derive(Clone)]
enum Backing {
    Owned(Vec<u8>),
    Shared(Arc<Vec<u8>>),
    Pages(Arc<dyn SharedPages>),
}

impl fmt::Debug for Backing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Backing::Owned(v) => f
                .debug_struct("Owned")
                .field("len", &v.len())
                .field("cap", &v.capacity())
                .finish(),
            Backing::Shared(v) => f
                .debug_struct("Shared")
                .field("len", &v.len())
                .field("cap", &v.capacity())
                .field("refs", &Arc::strong_count(v))
                .finish(),
            Backing::Pages(p) => f
                .debug_struct("Pages")
                .field("len", &p.as_bytes().len())
                .field("cap", &p.capacity_bytes())
                .field("phys_addr", &p.phys_addr())
                .field("refs", &Arc::strong_count(p))
                .finish(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct ReadBuffer {
    backing: Backing,
    start: usize,
    end: usize,
}

impl From<Vec<u8>> for ReadBuffer {
    fn from(bytes: Vec<u8>) -> Self {
        let end = bytes.len();
        Self {
            backing: Backing::Owned(bytes),
            start: 0,
            end,
        }
    }
}

impl From<Arc<Vec<u8>>> for ReadBuffer {
    fn from(bytes: Arc<Vec<u8>>) -> Self {
        Self::from_shared_vec(bytes)
    }
}

impl Deref for ReadBuffer {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        let bytes = match &self.backing {
            Backing::Owned(v) => v.as_slice(),
            Backing::Shared(v) => v.as_slice(),
            Backing::Pages(p) => p.as_bytes(),
        };
        &bytes[self.start..self.end]
    }
}

impl AsRef<[u8]> for ReadBuffer {
    fn as_ref(&self) -> &[u8] {
        self
    }
}

impl<T: AsRef<[u8]> + ?Sized> PartialEq<T> for ReadBuffer {
    fn eq(&self, other: &T) -> bool {
        self.as_ref() == other.as_ref()
    }
}

impl Eq for ReadBuffer {}

impl<const N: usize> TryFrom<ReadBuffer> for [u8; N] {
    type Error = core::array::TryFromSliceError;
    fn try_from(bytes: ReadBuffer) -> Result<Self, Self::Error> {
        bytes.as_ref().try_into()
    }
}

impl ReadBuffer {
    /// Wrap an already-shared heap vector with zero copy.
    pub fn from_shared_vec(bytes: Arc<Vec<u8>>) -> Self {
        let end = bytes.len();
        Self {
            backing: Backing::Shared(bytes),
            start: 0,
            end,
        }
    }

    /// Wrap shared page-backed storage with zero copy.
    pub fn from_shared_pages(pages: Arc<dyn SharedPages>) -> Self {
        let end = pages.as_bytes().len();
        Self {
            backing: Backing::Pages(pages),
            start: 0,
            end,
        }
    }

    /// Wrap a checked subrange of shared page-backed storage with zero copy.
    pub fn from_shared_pages_range(
        pages: Arc<dyn SharedPages>,
        range: Range<usize>,
    ) -> Result<Self, Error> {
        if range.start > range.end || range.end > pages.as_bytes().len() {
            return Err(Error::Bounds);
        }
        Ok(Self {
            backing: Backing::Pages(pages),
            start: range.start,
            end: range.end,
        })
    }

    /// Charge the complete retained allocation, even for a small view.
    pub fn capacity(&self) -> usize {
        match &self.backing {
            Backing::Owned(v) => v.capacity(),
            Backing::Shared(v) => v.capacity(),
            Backing::Pages(p) => p.capacity_bytes(),
        }
    }

    /// True if backed by shared physical pages rather than a heap `Vec<u8>`.
    #[inline]
    pub fn is_page_backed(&self) -> bool {
        matches!(self.backing, Backing::Pages(_))
    }

    /// Physical address of the first byte of this view if page-backed.
    pub fn phys_addr(&self) -> Option<u64> {
        match &self.backing {
            Backing::Pages(p) => p.phys_addr()?.checked_add(self.start as u64),
            Backing::Owned(_) | Backing::Shared(_) => None,
        }
    }

    /// Byte range `[start..end)` of this view inside its backing allocation.
    #[inline]
    pub fn backing_range(&self) -> Range<usize> {
        self.start..self.end
    }

    /// Borrow a cloned `Arc<dyn SharedPages>` handle with zero copy if page-backed.
    pub fn shared_pages(&self) -> Option<Arc<dyn SharedPages>> {
        match &self.backing {
            Backing::Pages(p) => Some(Arc::clone(p)),
            Backing::Owned(_) | Backing::Shared(_) => None,
        }
    }

    /// Borrow a cloned `Arc<Vec<u8>>` handle with zero copy if shared heap-backed.
    pub fn shared_vec(&self) -> Option<Arc<Vec<u8>>> {
        match &self.backing {
            Backing::Shared(v) => Some(Arc::clone(v)),
            Backing::Owned(_) | Backing::Pages(_) => None,
        }
    }

    /// Current reference count of the underlying backing (1 if uniquely owned).
    pub fn strong_count(&self) -> usize {
        match &self.backing {
            Backing::Owned(_) => 1,
            Backing::Shared(v) => Arc::strong_count(v),
            Backing::Pages(p) => Arc::strong_count(p),
        }
    }

    pub fn truncate(&mut self, length: usize) {
        self.end = self.start + length.min(self.len());
    }

    /// Transfer an immutable subview without allocating another owner record.
    pub fn view(mut self, range: Range<usize>) -> Result<Self, Error> {
        if range.start > range.end || range.end > self.len() {
            return Err(Error::Bounds);
        }
        self.end = self.start + range.end;
        self.start += range.start;
        Ok(self)
    }

    /// Allocation failure leaves the original owned transfer intact.
    pub fn share(&mut self) -> Result<Self, Error> {
        self.slice(0..self.len())
    }

    /// Produce an immutable shared subview without copying payload bytes.
    /// Already-shared heap and page-backed buffers never allocate.
    pub fn slice(&mut self, range: Range<usize>) -> Result<Self, Error> {
        if range.start > range.end || range.end > self.len() {
            return Err(Error::Bounds);
        }
        let start = self.start + range.start;
        let end = self.start + range.end;
        match &mut self.backing {
            Backing::Owned(bytes) => {
                let mut owner = Arc::try_new(Vec::new()).map_err(|_| Error::Resources)?;
                *Arc::get_mut(&mut owner).expect("fresh read owner") = core::mem::take(bytes);
                let clone = Arc::clone(&owner);
                self.backing = Backing::Shared(owner);
                Ok(Self {
                    backing: Backing::Shared(clone),
                    start,
                    end,
                })
            }
            Backing::Shared(owner) => Ok(Self {
                backing: Backing::Shared(Arc::clone(owner)),
                start,
                end,
            }),
            Backing::Pages(pages) => Ok(Self {
                backing: Backing::Pages(Arc::clone(pages)),
                start,
                end,
            }),
        }
    }

    /// Reuse exclusive heap backing; copy only when shared or page-backed.
    pub fn into_vec(self) -> Result<Vec<u8>, Error> {
        let mut bytes = match self.backing {
            Backing::Owned(v) => v,
            Backing::Shared(owner) => match Arc::try_unwrap(owner) {
                Ok(v) => v,
                Err(owner) => return copy(&owner[self.start..self.end]),
            },
            Backing::Pages(pages) => return copy(&pages.as_bytes()[self.start..self.end]),
        };
        if self.start != 0 {
            bytes.copy_within(self.start..self.end, 0);
        }
        bytes.truncate(self.end - self.start);
        Ok(bytes)
    }
}

fn copy(bytes: &[u8]) -> Result<Vec<u8>, Error> {
    let mut result = Vec::new();
    result
        .try_reserve_exact(bytes.len())
        .map_err(|_| Error::Resources)?;
    result.extend_from_slice(bytes);
    Ok(result)
}
