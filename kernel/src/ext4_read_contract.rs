//! Deterministic ordinary root-file fixture contract; no image variant.
pub const PATH:&str="/aluminos-ext4-read-pattern-v1";
pub const LENGTH:usize=131101;
pub fn requested(bytes:Option<&[u8]>)->Option<bool>{match bytes{None=>Some(false),Some(b"pattern-v1\n")=>Some(true),_=>None}}
pub fn pattern(offset:usize)->u8 {(((offset%251)*37+11)%251) as u8}
pub fn verify(offset:usize,bytes:&[u8])->bool {
    !bytes.is_empty() && offset.checked_add(bytes.len()).is_some_and(|end|end<=LENGTH)
        && bytes.iter().enumerate().all(|(i,&v)|v==pattern(offset+i))
}
#[cfg(test)] mod tests {
    use super::*;
    #[test] fn fixture_name_matches_host_preparation() {
        let host = include_str!("../../scripts/ext4_read_diagnostic.py");
        let name = PATH.strip_prefix('/').unwrap();
        assert!(host.lines().any(|line| line == alloc::format!("NAME='{name}'")));
    }
    #[test] fn request_is_exact_and_optional(){assert_eq!(requested(None),Some(false));assert_eq!(requested(Some(b"pattern-v1\n")),Some(true));for bad in [b"".as_slice(),b"pattern-v1",b"pattern-v2\n",b"pattern-v1\n\0"]{assert_eq!(requested(Some(bad)),None);}}
    #[test] fn chunks_are_independently_positioned_and_bounded(){let bytes:alloc::vec::Vec<_>=(8190..16381).map(pattern).collect();assert!(verify(8190,&bytes));assert!(!verify(8191,&bytes));assert!(!verify(0,&[]));assert!(!verify(usize::MAX,&bytes));assert!(!verify(LENGTH,&[pattern(LENGTH)]));let mut corrupt=bytes;corrupt[4096]^=1;assert!(!verify(8190,&corrupt));}
}

/// Admit a bounded prefix; callers retain and release every admitted worker.
pub fn admit(mut create:impl FnMut(usize)->bool)->usize {
    let mut count=0;for index in 0..2 {if !create(index){break;}count+=1;}count
}
/// A rejected join must not prevent attempting the remaining admitted handles.
pub fn join_all(count:usize,mut join:impl FnMut(usize)->bool)->usize {
    let mut joined=0;for index in 0..count {if join(index){joined+=1;}}joined
}
#[cfg(test)] mod lifecycle_tests {
    use super::*;
    #[test] fn every_spawn_failure_joins_only_admitted_prefix(){
        for fail in 0..=2 {let mut attempts=alloc::vec::Vec::new();let count=admit(|i|{attempts.push(i);i!=fail});let mut joins=alloc::vec::Vec::new();assert_eq!(join_all(count,|i|{joins.push(i);true}),count);assert_eq!(count,fail);assert_eq!(joins,(0..fail).collect::<alloc::vec::Vec<_>>());assert_eq!(attempts.len(),(fail+1).min(2));}
    }
    #[test] fn failed_join_does_not_retry_or_skip_other_worker(){let mut attempts=alloc::vec::Vec::new();assert_eq!(join_all(2,|i|{attempts.push(i);i!=0}),1);assert_eq!(attempts,alloc::vec![0,1]);}
}
