use aluminos_block::{ReadBuffer,Error};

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
