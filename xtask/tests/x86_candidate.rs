use xtask::x86_candidate::{select,freezer,CANDIDATE,CPU_PRESENTATION_CANDIDATE,HANDOFF_CANDIDATE,CONTEXT_CANDIDATE,ORIGINAL};
#[test]
fn browser_close_candidate_is_exact_and_explicit_for_x86_desktop() {
    use xtask::{Arch,desktop_media::{Selection,AUDIO_SHA,X86_AUDIO_SHA,ORIGIN}};
    use xtask::x86_candidate::{BROWSER_CLOSE_CANDIDATE,IMAGE_REQUEST_CANDIDATE};
    for candidate in [BROWSER_CLOSE_CANDIDATE,IMAGE_REQUEST_CANDIDATE] {
    let store=std::path::Path::new(env!("CARGO_MANIFEST_DIR")).canonicalize().unwrap();
    assert!(select(true,false,Some(candidate.into()),Some(store)).unwrap().is_some());
    assert!(select(true,false,Some(candidate.into()),None).is_err());
    assert!(freezer(&format!("{}@{}",candidate.split('@').next().unwrap(),"0".repeat(64))).is_err());
    assert_eq!(freezer(candidate).unwrap(),"toolchains/cxx/x86-browser-close/inputs.py");
    let inputs=|key:&str|match key {
        "ALUMINOS_DERP_ORIGIN"=>Some(ORIGIN.into()),
        "ALUMINOS_AUDIO_PLATFORM"=>Some(format!("/owned/audio.o@{X86_AUDIO_SHA}")),
        "ALUMINOS_X86_BROWSER_CANDIDATE"=>Some(candidate.into()),
        "ALUMINOS_X86_TRIAL_STORE"=>Some("/owned/store".into()),
        "ALUMINOS_SHELL_COMPILE_COMMANDS"=>Some("/owned/commands.json".into()),
        "ALUMINOS_SHELL_ASSETS"=>Some("/owned/assets".into()),_=>None,
    };
    Selection::from_lookup_for_arch(Arch::X86_64,inputs).unwrap();
    assert!(Selection::from_lookup_for_arch(Arch::Aarch64,|key|match key {
        "ALUMINOS_AUDIO_PLATFORM"=>Some(format!("/owned/audio.o@{AUDIO_SHA}")),
        "ALUMINOS_ARM_BROWSER_CANDIDATE"=>Some(candidate.into()),
        "ALUMINOS_ARM_TRIAL_STORE"=>Some("/owned/store".into()),_=>inputs(key),
    }).is_err());
    }
}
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
