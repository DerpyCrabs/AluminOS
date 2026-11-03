#[path="../../../kernel/src/nvidia_gpu_vram.rs"]
mod vram;
use crate::nvidia_gpu_va::Error;
fn ranges()->[(u64,u64);16] {let mut r=[(0,0);16];r[0]=(1<<20,2<<20);r[1]=(4<<20,6<<20);r}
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
    let mut r=ranges();r[1]=(1<<20,3<<20);assert!(vram::Arena::new(r).is_err());
    r=ranges();r[0].0+=1;assert!(vram::Arena::new(r).is_err());
    r=ranges();r[1].1=1<<38;assert!(vram::Arena::new(r).is_err());
    let mut a=vram::Arena::new(ranges()).unwrap();
    for (size,alignment) in [(0,4096),(1,4096),(4096,0),(4096,12288),(u64::MAX-4095,4096)] {
        assert!(a.allocate(size,alignment).is_err());assert_eq!(a.capacity(),(3<<20,3<<20));
    }
}
