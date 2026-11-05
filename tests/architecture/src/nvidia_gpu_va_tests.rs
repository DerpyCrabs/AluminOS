#[path="../../../kernel/src/nvidia_gpu_va.rs"]
mod va;
use va::{Space,Error};
const BASE:u64=0x200000;
#[test]
fn va_renew_preserves_reservation_and_revokes_previous_identity() {
    let mut s=Space::new(BASE..BASE+8192,[]).unwrap();
    let a=s.allocate(8192,4096,BASE..BASE+8192,None).unwrap();
    let b=s.renew(&a).unwrap();
    assert_ne!(a.identity(),b.identity());
    assert_eq!((a.address(),a.bytes()),(b.address(),b.bytes()));
    assert_eq!(s.subrange(&a,0,4096),Err(Error::Foreign));
    assert_eq!(s.release(&a),Err(Error::Foreign));
    assert!(matches!(s.renew(&a),Err(Error::Foreign)));
    assert!(matches!(s.allocate(4096,4096,BASE..BASE+8192,None),Err(Error::Exhausted)));
    assert_eq!(s.subrange(&b,0,8192),Ok(BASE..BASE+8192));
    s.release(&b).unwrap();
    assert_eq!(s.allocate(8192,4096,BASE..BASE+8192,None).unwrap().address(),BASE);
}
#[test]
fn va_excludes_context_windows_and_initial_mappings() {
    let mut s=Space::new(BASE..1<<49,[BASE..BASE+4096,1<<32..1<<38,1<<44..(1<<44)+(1<<33)]).unwrap();
    let a=s.allocate(8192,65536,BASE..1<<49,None).unwrap();
    assert_eq!(a.address(),BASE+65536);assert_eq!(a.bytes(),8192);
    let b=s.allocate(4096,4096,1<<32..1<<40,None).unwrap();
    assert_eq!(b.address(),1<<38);
    let c=s.allocate(4096,4096,1<<44..1<<49,None).unwrap();
    assert_eq!(c.address(),(1<<44)+(1<<33));
    assert!(matches!(s.allocate(4096,4096,BASE..1<<49,Some(BASE)),Err(Error::Overlap)));
    assert!(matches!(s.allocate(4096,4096,BASE..1<<49,Some(b.address())),Err(Error::Overlap)));
}
#[test]
fn va_reuses_holes_but_rejects_stale_and_foreign_leases() {
    let mut s=Space::new(BASE..BASE+4*4096,[]).unwrap();
    let mut other=Space::new(BASE..BASE+4*4096,[]).unwrap();
    let a=s.allocate(4096,4096,BASE..BASE+4*4096,None).unwrap();
    let foreign=other.allocate(4096,4096,BASE..BASE+4*4096,None).unwrap();
    assert_eq!(s.release(&foreign),Err(Error::Foreign));
    let b=s.allocate(3*4096,4096,BASE..BASE+4*4096,None).unwrap();
    assert!(matches!(s.allocate(4096,4096,BASE..BASE+4*4096,None),Err(Error::Exhausted)));
    s.release(&a).unwrap();
    let c=s.allocate(4096,4096,BASE..BASE+4*4096,None).unwrap();
    assert_eq!(c.address(),a.address());
    assert_eq!(s.release(&a),Err(Error::Foreign));
    s.release(&b).unwrap();s.release(&c).unwrap();
    assert_eq!(s.allocate(4*4096,4096,BASE..BASE+4*4096,None).unwrap().address(),BASE);
}
#[test]
fn va_bad_requests_do_not_consume_space() {
    assert!(matches!(Space::new(BASE..BASE+8192,[BASE..BASE+8192,BASE..BASE+4096]),Err(Error::Overlap)));
    assert!(Space::new(BASE..1<<50,[]).is_err());
    let mut s=Space::new(BASE..BASE+8192,[]).unwrap();
    for (bytes,alignment,fixed) in [(0,4096,None),(1,4096,None),(4096,0,None),
        (4096,12288,None),(4096,4096,Some(BASE+1)),(4096,4096,Some(BASE-4096)),
        (u64::MAX-4095,4096,None),(4096,4096,Some(BASE+8192))] {
        assert!(s.allocate(bytes,alignment,BASE..BASE+8192,fixed).is_err());
    }
    assert_eq!(s.allocate(8192,4096,BASE..BASE+8192,Some(BASE)).unwrap().address(),BASE);
}
#[test]
fn va_fragmented_first_fit_matches_page_occupancy() {
    let mut s=Space::new(BASE..BASE+64*4096,[BASE+16*4096..BASE+24*4096]).unwrap();
    let mut pages=[false;64];pages[16..24].fill(true);
    let mut leases=Vec::new();let mut state=123u64;
    for _ in 0..1000 {
        state=state.wrapping_mul(6364136223846793005).wrapping_add(1);
        if state&3==0 && !leases.is_empty() {
            let a:va::Lease=leases.swap_remove((state>>8) as usize%leases.len());
            let start=((a.address()-BASE)/4096) as usize;
            pages[start..start+(a.bytes()/4096) as usize].fill(false);s.release(&a).unwrap();
        }else {
            let count=((state>>8)%8+1) as usize;let alignment=1usize<<((state>>16)%4);
            let expected=(0..=64-count).find(|i|i%alignment==0 && !pages[*i..*i+count].iter().any(|v|*v));
            match (expected,s.allocate(count as u64*4096,alignment as u64*4096,BASE..BASE+64*4096,None)) {
                (Some(i),Ok(a))=>{assert_eq!(a.address(),BASE+i as u64*4096);pages[i..i+count].fill(true);leases.push(a);}
                (None,Err(Error::Exhausted))=>{},
                (a,b)=>panic!("occupancy mismatch {a:?} {b:?}"),
            }
        }
    }
}
#[test]
fn va_subranges_require_current_owner_and_checked_page_extents() {
    let mut s=Space::new(BASE..BASE+16384,[]).unwrap();
    let mut other=Space::new(BASE..BASE+16384,[]).unwrap();
    let lease=s.allocate(8192,4096,BASE..BASE+16384,None).unwrap();
    let foreign=other.allocate(8192,4096,BASE..BASE+16384,None).unwrap();
    assert_eq!(s.subrange(&lease,4096,4096),Ok(BASE+4096..BASE+8192));
    assert_eq!(s.subrange(&foreign,0,4096),Err(Error::Foreign));
    for (offset,bytes) in [(0,0),(1,4096),(0,1),(4096,8192),(8192,4096),(u64::MAX-4095,4096),(0,u64::MAX-4095)] {
        assert_eq!(s.subrange(&lease,offset,bytes),Err(Error::Invalid));
    }
    s.release(&lease).unwrap();
    let replacement=s.allocate(8192,4096,BASE..BASE+16384,None).unwrap();
    assert_eq!(lease.address(),replacement.address());
    assert_eq!(s.subrange(&lease,0,4096),Err(Error::Foreign));
    assert!(s.subrange(&replacement,0,8192).is_ok());
}
