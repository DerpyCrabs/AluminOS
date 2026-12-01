#[path="../../../kernel/src/nvidia/nvidia_gpu_vram.rs"]
mod vram;
use crate::nvidia_gpu_va::Error;
fn ranges()->[(u64,u64,bool);16] {let mut r=[(0,0,false);16];r[0]=(1<<20,2<<20,false);r[1]=(4<<20,6<<20,true);r}
#[test]
fn physical_vram_preserves_gaps_alignment_capacity_and_lease_identity() {
    let mut a=vram::Arena::new(ranges()).unwrap();let mut b=vram::Arena::new(ranges()).unwrap();
    assert_eq!(a.capacity(),(3<<20,3<<20));
    let first=a.allocate(4096,4096).unwrap();assert_eq!((first.address(),first.bytes()),(1<<20,65536));
    let second=a.allocate(1<<20,1<<20).unwrap();assert_eq!(second.address(),4<<20);
    assert_eq!(a.capacity(),(3<<20,(2<<20)-65536));
    assert_eq!(b.release(&first),Err(Error::Foreign));
    a.release(&first).unwrap();assert_eq!(a.release(&first),Err(Error::Foreign));
    let reused=a.allocate(65536,65536).unwrap();assert_eq!(reused.address(),first.address());
    assert_ne!(reused.identity(),first.identity());
    assert!(a.allocate(3<<20,65536).is_err());
    a.release(&second).unwrap();a.release(&reused).unwrap();assert_eq!(a.capacity(),(3<<20,3<<20));
}
#[test]
fn physical_vram_rejects_invalid_regions_and_requests_without_consuming_space() {
    let mut r=ranges();r[1]=(1<<20,3<<20,false);assert!(vram::Arena::new(r).is_err());
    r=ranges();r[0].0+=1;assert!(vram::Arena::new(r).is_err());
    r=ranges();r[1].1=1<<38;assert!(vram::Arena::new(r).is_err());
    let mut a=vram::Arena::new(ranges()).unwrap();
    for (size,alignment) in [(0,4096),(1,4096),(4096,0),(4096,12288),(u64::MAX-4095,4096)] {
        assert!(a.allocate(size,alignment).is_err());assert_eq!(a.capacity(),(3<<20,3<<20));
    }
}

#[test]
fn capability_survives_split_coalesce_and_shared_lease_accounting() {
    let mut a=vram::Arena::new(ranges()).unwrap();
    let plain=a.allocate(65536,4096).unwrap();
    assert_eq!(plain.address(),1<<20);
    let first=a.allocate_compression_capable(4096,4096).unwrap();
    let second=a.allocate_compression_capable(65536,65536).unwrap();
    assert_eq!((first.address(),first.bytes()),(4<<20,65536));
    assert_eq!(second.address(),(4<<20)+65536);
    let tail=a.allocate_compression_capable((2<<20)-131072,65536).unwrap();
    let before=a.capacity();
    assert!(matches!(a.allocate_compression_capable(65536,65536),Err(Error::Exhausted)));
    assert_eq!(a.capacity(),before); // ordinary region still has free storage
    a.release(&second).unwrap();a.release(&first).unwrap();a.release(&tail).unwrap();
    let whole=a.allocate_compression_capable(2<<20,1<<20).unwrap();
    assert_eq!(whole.address(),4<<20);
    assert_eq!(a.release(&first),Err(Error::Foreign));
    a.release(&whole).unwrap();a.release(&plain).unwrap();
    assert_eq!(a.capacity(),(3<<20,3<<20));
    let mut r=ranges();r[1].2=false;
    let mut a=vram::Arena::new(r).unwrap();let before=a.capacity();
    assert!(matches!(a.allocate_compression_capable(65536,65536),Err(Error::Exhausted)));
    assert_eq!(a.capacity(),before);
}
