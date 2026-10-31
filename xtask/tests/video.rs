use xtask::{Arch,ImageCase};
fn inputs(key:&str)->Option<String>{match key {
    "ALUMINOS_ARM_BROWSER_CANDIDATE"=>Some(xtask::video::CANDIDATE.into()),
    "ALUMINOS_AUDIO_PLATFORM"=>Some(format!("/frozen/audio-v6.o@{}",xtask::desktop_media::AUDIO_SHA)),_=>None,
}}
#[test]
fn video_is_explicit_fixed_hardware_and_uses_normal_audio(){
    assert!(!ImageCase::ALL.contains(&ImageCase::BrowserVideo));
    assert_eq!(ImageCase::BrowserVideo.id(),"browser-video");
    assert_eq!(ImageCase::BrowserVideo.feature(),Some("test-browser-audio-large"));
    assert!(ImageCase::BrowserVideo.uses_browser_audio());
    let mut args=xtask::qemu_args_for_case(Arch::Aarch64,std::path::Path::new("/fat"),std::path::Path::new("/code"),std::path::Path::new("/vars"),ImageCase::BrowserVideo);
    assert!(xtask::launch::validate_network_for_case(Arch::Aarch64,ImageCase::BrowserVideo,&args).is_ok());
    let memory=args.iter().position(|value|value=="-m").unwrap();args[memory+1]="2048M".into();
    assert!(xtask::launch::validate_network_for_case(Arch::Aarch64,ImageCase::BrowserVideo,&args).is_err());
    assert_eq!(xtask::launch::network_contract_for_case(Arch::Aarch64,ImageCase::BrowserVideo),include_bytes!("../../board/qemu-virt/browser-audio-large-launch-contract.txt"));
    assert!(xtask::video::validate_selection(inputs).is_ok());
    assert!(xtask::video::validate_selection(|key|if key=="ALUMINOS_ARM_BROWSER_CANDIDATE"{Some(xtask::desktop_media::CANDIDATE.into())}else{inputs(key)}).is_ok());
}
#[test]
fn video_rejects_other_candidates_platforms_memory_and_ambient_diagnostics(){
    for (key,value) in [("ALUMINOS_ARM_BROWSER_CANDIDATE","another@0000"),("ALUMINOS_AUDIO_PLATFORM","/diagnostic.o@0000"),
        ("ALUMINOS_AUDIO_BROWSER_MEMORY","2048"),("ALUMINOS_AUDIO_CONTROL_TEST","1"),("ALUMINOS_DERP_ORIGIN","http://127.0.0.1:9"),
        ("ALUMINOS_SHELL","1"),("ALUMINOS_AUDIO_CODEC","wav"),("ALUMINOS_NATIVE_IDLE_POLICY","deadline")] {
        assert!(xtask::video::validate_selection(|name|if name==key{Some(value.into())}else{inputs(name)}).is_err(),"{key}");
    }
    assert!(xtask::video::validate_selection(|_|None).is_err());
}
