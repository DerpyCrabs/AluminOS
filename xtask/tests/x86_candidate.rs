use xtask::x86_candidate::{select,freezer,CANDIDATE,CPU_PRESENTATION_CANDIDATE,ORIGINAL};
#[test]
fn candidate_never_reuses_arm_selection_or_silently_ignores_original_inputs() {
    let store=std::path::Path::new(env!("CARGO_MANIFEST_DIR")).canonicalize().unwrap();
    assert!(select(true,false,Some(CANDIDATE.into()),Some(store.clone())).unwrap().is_some());
    assert!(select(true,false,Some(CPU_PRESENTATION_CANDIDATE.into()),Some(store.clone())).unwrap().is_some());
    assert_eq!(freezer(CANDIDATE).unwrap(),"toolchains/cxx/native-capacity/package.py");
    assert_eq!(freezer(CPU_PRESENTATION_CANDIDATE).unwrap(),"toolchains/cxx/cpu-video/x86_candidate.py");
    assert!(freezer("unreviewed@unverified").is_err());
    assert!(select(true,true,Some(ORIGINAL.into()),None).unwrap().is_none());
    assert!(select(false,false,None,None).unwrap().is_none());
    for (allowed,overrides,value,path) in [
        (false,false,CANDIDATE,Some(store.clone())),(true,true,CANDIDATE,Some(store.clone())),
        (true,false,xtask::video::CANDIDATE,Some(store.clone())),(true,false,CANDIDATE,None),
        (true,false,ORIGINAL,Some(store.clone()))] {
        assert!(select(allowed,overrides,Some(value.into()),path).is_err());
    }
    assert!(select(true,false,None,Some(store)).is_err());
}
