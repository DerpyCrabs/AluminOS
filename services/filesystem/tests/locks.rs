use aluminos_filesystem::locks::{Error,File,Kind,Range,Table};
const FILE:File=File{storage:1,object:17};
fn range(first:u64,length:u64)->Range{Range::new(first,length).unwrap()}
#[test]
fn conflicts_identity_and_owner_release(){
    let mut t=Table::<8>::default();
    t.set(FILE,1,range(10,10),Some(Kind::Read)).unwrap();
    t.set(FILE,2,range(10,10),Some(Kind::Read)).unwrap();
    assert!(t.conflict(FILE,1,range(10,1),Kind::Read).is_none());
    assert_eq!(t.conflict(FILE,1,range(10,1),Kind::Write).unwrap().owner,2);
    assert!(matches!(t.set(FILE,3,range(19,1),Some(Kind::Write)),Err(Error::Conflict(_))));
    t.set(FILE,3,range(20,1),Some(Kind::Write)).unwrap();
    let other=File{storage:2,..FILE};t.set(other,3,range(10,10),Some(Kind::Write)).unwrap();
    t.release_file(FILE,3);assert!(t.conflict(other,4,range(10,1),Kind::Read).is_some());
    t.release_owner(3);assert!(t.conflict(other,4,range(10,1),Kind::Read).is_none());
    assert_eq!(t.entries().count(),2);
}
#[test]
fn capacity_failure_is_atomic_and_merging_needs_no_extra_slot(){
    let mut t=Table::<1>::default();
    t.set(FILE,1,range(0,0),Some(Kind::Write)).unwrap();
    let before=t.entries().collect::<Vec<_>>();
    assert_eq!(t.set(FILE,1,range(1,1),None),Err(Error::Capacity));
    assert_eq!(t.entries().collect::<Vec<_>>(),before);
    assert_eq!(t.set(FILE,1,range(1,1),Some(Kind::Read)),Err(Error::Capacity));
    assert_eq!(t.entries().collect::<Vec<_>>(),before);
    t.set(FILE,1,range(0,0),Some(Kind::Read)).unwrap();
    t.set(FILE,1,range(3,9),Some(Kind::Read)).unwrap();
    assert_eq!(t.entries().next().unwrap().range,range(0,0));
    t.set(FILE,1,range(0,0),None).unwrap();assert_eq!(t.entries().count(),0);
    t.set(FILE,1,range(0,1),Some(Kind::Read)).unwrap();
    t.set(FILE,1,range(1,1),Some(Kind::Read)).unwrap();
    assert_eq!(t.entries().next().unwrap().range,range(0,2));
}
#[test]
fn eof_and_maximum_byte_never_wrap(){
    assert!(Range::new(u64::MAX,2).is_none());
    let mut t=Table::<4>::default();
    t.set(FILE,1,range(10,0),Some(Kind::Write)).unwrap();
    t.set(FILE,1,range(u64::MAX,1),None).unwrap();
    assert!(t.conflict(FILE,2,range(u64::MAX,1),Kind::Write).is_none());
    assert_eq!(t.conflict(FILE,2,range(u64::MAX-1,1),Kind::Read).unwrap().range.last(),u64::MAX-1);
    t.set(FILE,1,range(u64::MAX,1),Some(Kind::Write)).unwrap();
    assert_eq!(t.entries().next().unwrap().range,range(10,0));
}
#[test]
fn bounded_exhaustive_sequences_match_independent_byte_model(){
    // Exhaust all two-operation combinations with two owners and all ranges
    // on four bytes; then probe every byte for both read and write conflicts.
    let ops:Vec<_>=(0..4).flat_map(|start|(start+1..=4).flat_map(move|end|
        [None,Some(Kind::Read),Some(Kind::Write)].into_iter().flat_map(move|kind|
            [1u64,2].into_iter().map(move|owner|(start,end,kind,owner))))).collect();
    for a in &ops{for b in &ops{
        let mut t=Table::<16>::default();let mut model=[[None;4];2];
        for &(start,end,kind,owner) in [a,b]{
            let who=owner as usize-1;
            let conflict=kind.is_some_and(|k|(start..end).any(|i|model[1-who][i].is_some_and(|old|k==Kind::Write||old==Kind::Write)));
            let result=t.set(FILE,owner,range(start as u64,(end-start) as u64),kind);
            if conflict{assert!(matches!(result,Err(Error::Conflict(_))))}else{result.unwrap();model[who][start..end].fill(kind)}
            for i in 0..4{for owner in 1..=2{for kind in [Kind::Read,Kind::Write]{
                let expected=model[2-owner][i].is_some_and(|old|kind==Kind::Write||old==Kind::Write);
                assert_eq!(t.conflict(FILE,owner as u64,range(i as u64,1),kind).is_some(),expected);
            }}}
            for who in 0..2{for i in 0..4{
                let held:Vec<_>=t.entries().filter(|e|e.owner==who as u64+1 && e.range.first()<=i as u64 && e.range.last()>=i as u64).collect();
                assert!(held.len()<=1);assert_eq!(held.first().map(|e|e.kind),model[who][i]);
            }}
        }
    }}
}
