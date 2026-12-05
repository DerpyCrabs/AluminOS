use aluminos_block::{DMA_PAGE_BYTES, DmaPageSpan, DmaTarget, Error, ReadBuffer, SharedPages};
use std::sync::Arc;

struct MockFolio {
    phys: u64,
    bytes: Vec<u8>,
}

impl SharedPages for MockFolio {
    fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }
    fn capacity_bytes(&self) -> usize {
        self.bytes.len()
    }
    fn phys_addr(&self) -> Option<u64> {
        Some(self.phys)
    }
}

impl DmaTarget for MockFolio {
    fn dma_phys_addr(&self) -> u64 {
        self.phys
    }
    fn as_bytes_mut(&mut self) -> &mut [u8] {
        &mut self.bytes
    }
    fn into_shared(self: Box<Self>) -> Arc<dyn SharedPages> {
        let arc: Arc<Self> = Arc::from(self);
        arc
    }
}

#[test]
fn shared_pages_and_dma_span_preserve_pointer_and_phys_identity() {
    let mut folio = Box::new(MockFolio {
        phys: 0x2000_0000,
        bytes: vec![0u8; 2 * DMA_PAGE_BYTES],
    });
    let orig_ptr = folio.bytes.as_ptr();
    folio.bytes[..4096].fill(0xA5);
    folio.bytes[4096..].fill(0x5A);

    let mut span = DmaPageSpan::new(folio, 2 * DMA_PAGE_BYTES).unwrap();
    assert_eq!(span.phys_addr(), 0x2000_0000);
    assert_eq!(span.sectors(), 16);
    assert_eq!(span.page_count(), 2);
    assert_eq!(span.page_phys_addr(0), Some(0x2000_0000));
    assert_eq!(span.page_phys_addr(1), Some(0x2000_1000));
    assert_eq!(span.page_phys_addr(2), None);
    span.as_bytes_mut()[0] = 0xFF;

    let mut rb = span.into_read_buffer().unwrap();
    assert!(rb.is_page_backed());
    assert_eq!(rb.as_ptr(), orig_ptr);
    assert_eq!(rb.phys_addr(), Some(0x2000_0000));
    assert_eq!(rb.strong_count(), 1);
    assert_eq!(rb[0], 0xFF);
    assert_eq!(rb[4096], 0x5A);

    let sub = rb.slice(512..4608).unwrap();
    assert_eq!(sub.as_ptr(), orig_ptr.wrapping_add(512));
    assert_eq!(sub.phys_addr(), Some(0x2000_0200));
    assert_eq!(sub.backing_range(), 512..4608);
    assert_eq!(rb.strong_count(), 2);
    assert_eq!(sub.strong_count(), 2);

    // Converting a shared page-backed buffer to Vec copies without mutating pages.
    let mut owned = sub.into_vec().unwrap();
    assert_eq!(rb.strong_count(), 1);
    owned[0] = 0x11;
    assert_eq!(rb[512], 0xA5);
}

#[test]
fn dma_page_span_rejects_unaligned_or_invalid_bounds() {
    let mk = |phys, len| Box::new(MockFolio { phys, bytes: vec![0u8; len] });
    assert_eq!(DmaPageSpan::new(mk(0, 4096), 4096).unwrap_err(), Error::Bounds);
    assert_eq!(DmaPageSpan::new(mk(0x1001, 4096), 4096).unwrap_err(), Error::Bounds);
    assert_eq!(DmaPageSpan::new(mk(0x1000, 4096), 0).unwrap_err(), Error::Bounds);
    assert_eq!(DmaPageSpan::new(mk(0x1000, 4096), 513).unwrap_err(), Error::Bounds);
    assert_eq!(DmaPageSpan::new(mk(0x1000, 4096), 8192).unwrap_err(), Error::Bounds);
    assert_eq!(
        DmaPageSpan::with_offset(mk(0x1000, 8192), 512, 4096).unwrap_err(),
        Error::Bounds
    );
    let ok = DmaPageSpan::with_offset(mk(0x1000, 8192), 4096, 4096).unwrap();
    assert_eq!(ok.phys_addr(), 0x2000);
    assert_eq!(ok.offset(), 4096);
}

#[test]
fn shared_subviews_retain_capacity_and_private_mutation_is_isolated(){
    let mut bytes=Vec::with_capacity(8192);bytes.extend(0..128u8);
    let capacity=bytes.capacity();let pointer=bytes.as_ptr();
    let mut full=ReadBuffer::from(bytes);
    let mut middle=full.slice(16..80).unwrap();
    let tail=middle.slice(8..32).unwrap();
    assert_eq!(full.as_ptr(),pointer);
    assert_eq!(middle.as_ptr(),pointer.wrapping_add(16));
    assert_eq!(tail.as_ref(),&(24..48u8).collect::<Vec<_>>());
    assert_eq!(tail.capacity(),capacity);
    let mut private=middle.into_vec().unwrap();private.fill(255);
    assert_eq!(full[16],16);assert_eq!(tail[0],24);
    drop(full);assert_eq!(tail.into_vec().unwrap(),(24..48u8).collect::<Vec<_>>());
}

#[test]
fn sole_owner_reclaims_allocation_after_other_views_drop(){
    let mut original=ReadBuffer::from(vec![7;4096]);let pointer=original.as_ptr();
    let other=original.share().unwrap();drop(original);
    let bytes=other.into_vec().unwrap();assert_eq!(bytes.as_ptr(),pointer);
    let pointer=bytes.as_ptr();let view=ReadBuffer::from(bytes).view(32..48).unwrap();
    let bytes=view.into_vec().unwrap();assert_eq!(bytes.as_ptr(),pointer);assert_eq!(bytes,vec![7;16]);
}

#[test]
fn invalid_ranges_preserve_original_and_truncation_is_view_local(){
    let mut bytes=ReadBuffer::from(vec![3;128]);
    assert_eq!(bytes.slice(100..129),Err(Error::Bounds));
    assert_eq!(bytes.slice(10..9),Err(Error::Bounds));
    let mut view=bytes.slice(32..64).unwrap();view.truncate(4);
    assert_eq!(view.len(),4);assert_eq!(bytes.len(),128);
    assert_eq!(view.capacity(),bytes.capacity());
    assert!(bytes.slice(128..128).unwrap().is_empty());
}
