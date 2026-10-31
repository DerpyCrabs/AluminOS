use xtask::x86_candidate::{select,freezer,CANDIDATE,CPU_PRESENTATION_CANDIDATE,HANDOFF_CANDIDATE,CONTEXT_CANDIDATE,ORIGINAL};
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

#[test]
fn presentation_derivative_is_exact_opt_in_without_changing_default_or_other_profiles() {
    let store=std::path::Path::new(env!("CARGO_MANIFEST_DIR")).canonicalize().unwrap();
    assert!(select(true,false,Some(HANDOFF_CANDIDATE.into()),Some(store.clone())).unwrap().is_some());
    assert_eq!(freezer(HANDOFF_CANDIDATE).unwrap(),"toolchains/cxx/x86-presentation/package.py");
    assert_eq!(CANDIDATE,"native-capacity-x86-02@825f8ca0b46eabaf84f088564397a98c2cf04f16c7c7c403b532594672c9dabe");
    for (allowed,overrides,path) in [(false,false,Some(store.clone())),(true,true,Some(store)),(true,false,None)] {
        assert!(select(allowed,overrides,Some(HANDOFF_CANDIDATE.into()),path).is_err());
    }
    for malformed in [HANDOFF_CANDIDATE.replace("2e4d7def","00000000"),HANDOFF_CANDIDATE.replace('@',""),
                      "presentationhandoff-x86-01@2e4d".into(),format!("{HANDOFF_CANDIDATE}@extra")] {
        assert!(freezer(&malformed).is_err());
    }
    assert!(select(true,false,None,None).unwrap().is_none());
}

#[test]
fn initialized_context_is_explicit_exact_and_keeps_the_default() {
    let store=std::path::Path::new(env!("CARGO_MANIFEST_DIR")).canonicalize().unwrap();
    assert!(select(true,false,Some(CONTEXT_CANDIDATE.into()),Some(store.clone())).unwrap().is_some());
    assert_eq!(freezer(CONTEXT_CANDIDATE).unwrap(),"toolchains/cxx/x86-context/package.py");
    assert_eq!(CANDIDATE,"native-capacity-x86-02@825f8ca0b46eabaf84f088564397a98c2cf04f16c7c7c403b532594672c9dabe");
    assert!(select(true,false,None,None).unwrap().is_none());
    for (allowed,overrides,path) in [(false,false,Some(store.clone())),(true,true,Some(store)),(true,false,None)] {
        assert!(select(allowed,overrides,Some(CONTEXT_CANDIDATE.into()),path).is_err());
    }
    for malformed in [CONTEXT_CANDIDATE.replace("00086717","ffffffff"),CONTEXT_CANDIDATE.replace('@',""),
                      "contextinitialized-x86-01@000867".into(),format!("{CONTEXT_CANDIDATE}@extra")] {
        assert!(freezer(&malformed).is_err());
    }
}
