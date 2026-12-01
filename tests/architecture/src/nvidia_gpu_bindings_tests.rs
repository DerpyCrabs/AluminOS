#[path="../../../kernel/src/nvidia/nvidia_gpu_bindings.rs"]
mod bindings;
use bindings::{Bindings,Mapping};

#[test]
fn gpu_binding_replacement_preserves_offsets_and_live_references() {
    let mut ledger=Bindings::new(5*4096).unwrap();
    let plan=ledger.replace(0,5*4096,Some((1,4096,6*4096))).unwrap();ledger.commit(plan);
    let plan=ledger.replace(4096,2*4096,Some((2,0,2*4096))).unwrap();
    assert_eq!(plan.removed,vec![Mapping {offset:4096,bytes:8192,memory:1,memory_offset:8192}]);
    assert!(!ledger.references(2)); // planning alone does not publish a replacement
    ledger.commit(plan);
    assert_eq!(ledger.entries(),&[
        Mapping {offset:0,bytes:4096,memory:1,memory_offset:4096},
        Mapping {offset:4096,bytes:8192,memory:2,memory_offset:0},
        Mapping {offset:12288,bytes:8192,memory:1,memory_offset:16384}]);
    assert!(ledger.covers(4,5*4096-4));assert!(ledger.references(1)&&ledger.references(2));
    let plan=ledger.replace(8192,8192,None).unwrap();ledger.commit(plan);
    assert!(!ledger.covers(4096,8192));assert!(ledger.covers(4096,4096));assert!(ledger.covers(16384,4096));
    let plan=ledger.replace(0,5*4096,None).unwrap();ledger.commit(plan);
    assert!(!ledger.references(1)&&!ledger.references(2));assert!(ledger.entries().is_empty());
}
#[test]
fn gpu_binding_invalid_ranges_leave_existing_mappings_unchanged() {
    let mut ledger=Bindings::new(8192).unwrap();let plan=ledger.replace(0,4096,Some((7,0,4096))).unwrap();ledger.commit(plan);
    for (at,bytes,memory) in [(0,0,None),(1,4096,None),(0,4097,None),(8192,4096,None),(u64::MAX-4095,4096,None),
        (0,4096,Some((0,0,4096))),(0,4096,Some((7,1,8192))),(0,8192,Some((7,0,4096)))] {
        assert!(ledger.replace(at,bytes,memory).is_err());assert_eq!(ledger.entries().len(),1);assert!(ledger.references(7));
    }
    assert!(!ledger.covers(0,0));assert!(!ledger.covers(u64::MAX,1));assert!(!ledger.covers(4092,8));
}
#[test]
fn gpu_binding_random_replacements_match_page_ownership_model() {
    let mut ledger=Bindings::new(16*4096).unwrap();let mut pages=[None;16];let mut seed=19u64;
    for _ in 0..1000 {
        seed=seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        let start=(seed>>32) as usize%16;let count=1+((seed>>24) as usize%(16-start));
        let id=1+(seed>>48)%4;let mem_start=(seed>>40)%16;
        let memory=if seed&4==0 {None}else{Some((id,mem_start*4096,32*4096))};
        let plan=ledger.replace(start as u64*4096,count as u64*4096,memory).unwrap();ledger.commit(plan);
        for i in 0..count {pages[start+i]=memory.map(|_|(id,mem_start+i as u64));}
        for (i,expected) in pages.iter().enumerate() {
            let at=i as u64*4096;
            let actual=ledger.entries().iter().find(|m|m.offset<=at && at<m.offset+m.bytes)
                .map(|m|(m.memory,(m.memory_offset+at-m.offset)/4096));
            assert_eq!(actual,*expected);assert_eq!(ledger.covers(at,4096),expected.is_some());
        }
        for id in 1..=4 {assert_eq!(ledger.references(id),pages.iter().flatten().any(|p|p.0==id));}
    }
}
