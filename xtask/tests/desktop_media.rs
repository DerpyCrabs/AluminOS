use std::path::Path;
use xtask::{Arch,ImageCase};

#[test]
fn memory05_pair_is_exact_explicit_and_arm_only() {
    use xtask::desktop_media::{CANDIDATE,MEMORY_RUNTIME_CANDIDATE,MEMORY_RESERVE_CANDIDATE,Selection,validate_arm_candidate};
    assert_eq!(CANDIDATE,"osrasterinterface01@d9314e4d8d6812fa186f252c0279e688d87534f815feaf4d85e6ba00693b235c");
    for candidate in [MEMORY_RUNTIME_CANDIDATE,MEMORY_RESERVE_CANDIDATE] {
        validate_arm_candidate(candidate).unwrap();
        for bad in [candidate.to_uppercase(),format!("{}0",&candidate[..candidate.len()-1]),candidate.split('@').next().unwrap().into()] {
            assert!(validate_arm_candidate(&bad).is_err());
        }
        let inputs=|key:&str|match key {
            "ALUMINOS_DERP_ORIGIN"=>Some(xtask::desktop_media::ORIGIN.into()),
            "ALUMINOS_AUDIO_PLATFORM"=>Some(format!("/owned/normal.o@{}",xtask::desktop_media::AUDIO_SHA)),
            "ALUMINOS_ARM_BROWSER_CANDIDATE"=>Some(candidate.into()),
            "ALUMINOS_ARM_TRIAL_STORE"=>Some("/owned/store".into()),
            "ALUMINOS_SHELL_COMPILE_COMMANDS"=>Some("/owned/commands.json".into()),
            "ALUMINOS_SHELL_ASSETS"=>Some("/owned/assets".into()),
            _=>None,
        };
        Selection::from_lookup(inputs).unwrap();
        assert!(Selection::from_lookup(|key|if key=="ALUMINOS_ARM_TRIAL_STORE"{None}else{inputs(key)}).is_err());
        assert!(Selection::from_lookup_for_arch(Arch::X86_64,|key|match key {
            "ALUMINOS_DERP_ORIGIN"=>Some(xtask::desktop_media::ORIGIN.into()),
            "ALUMINOS_AUDIO_PLATFORM"=>Some(format!("/owned/x86.o@{}",xtask::desktop_media::X86_AUDIO_SHA)),
            "ALUMINOS_X86_BROWSER_CANDIDATE"=>Some(candidate.into()),
            _=>None,
        }).is_err());
    }
}

#[test]
fn idle_retirement_is_exact_explicit_and_preserves_defaults() {
    use xtask::desktop_media::{CANDIDATE,MEMORY_RESERVE_CANDIDATE,IDLE_RETIREMENT_CANDIDATE,Selection,validate_arm_candidate};
    assert_eq!(IDLE_RETIREMENT_CANDIDATE,"idle-retirement099-draft01@9671dfa1e2ff070f66ec3b0950ad9e519bdcc206639c6a277117bdc256302384");
    assert_eq!(CANDIDATE,"osrasterinterface01@d9314e4d8d6812fa186f252c0279e688d87534f815feaf4d85e6ba00693b235c");
    validate_arm_candidate(MEMORY_RESERVE_CANDIDATE).unwrap();
    validate_arm_candidate(IDLE_RETIREMENT_CANDIDATE).unwrap();
    for bad in [IDLE_RETIREMENT_CANDIDATE.to_uppercase(),IDLE_RETIREMENT_CANDIDATE.replace("draft01","draft02"),
                format!("{}0",&IDLE_RETIREMENT_CANDIDATE[..IDLE_RETIREMENT_CANDIDATE.len()-1]),
                IDLE_RETIREMENT_CANDIDATE.split('@').next().unwrap().into(),format!("{IDLE_RETIREMENT_CANDIDATE}@extra")] {
        assert!(validate_arm_candidate(&bad).is_err());
    }
    let inputs=|key:&str|match key {
        "ALUMINOS_DERP_ORIGIN"=>Some(xtask::desktop_media::ORIGIN.into()),
        "ALUMINOS_AUDIO_PLATFORM"=>Some(format!("/owned/normal.o@{}",xtask::desktop_media::AUDIO_SHA)),
        "ALUMINOS_ARM_BROWSER_CANDIDATE"=>Some(IDLE_RETIREMENT_CANDIDATE.into()),
        "ALUMINOS_ARM_TRIAL_STORE"=>Some("/owned/store".into()),
        "ALUMINOS_SHELL_COMPILE_COMMANDS"=>Some("/owned/commands.json".into()),
        "ALUMINOS_SHELL_ASSETS"=>Some("/owned/assets".into()),_=>None,
    };
    Selection::from_lookup(inputs).unwrap();
    for store in [None,Some("relative".into())] {
        assert!(Selection::from_lookup(|key|if key=="ALUMINOS_ARM_TRIAL_STORE"{store.clone()}else{inputs(key)}).is_err());
    }
    assert!(Selection::from_lookup_for_arch(Arch::X86_64,|key|match key {
        "ALUMINOS_AUDIO_PLATFORM"=>Some(format!("/owned/x86.o@{}",xtask::desktop_media::X86_AUDIO_SHA)),
        "ALUMINOS_X86_BROWSER_CANDIDATE"=>Some(IDLE_RETIREMENT_CANDIDATE.into()),_=>inputs(key),
    }).is_err());
}

#[test]
fn teardown_candidates_are_exact_explicit_and_preserve_defaults() {
    use xtask::desktop_media::{CANDIDATE,MEMORY_RESERVE_CANDIDATE,DOCUMENT_JOIN_CANDIDATE,PARSER_ABORT_CANDIDATE,GC_ENUMERATION_CANDIDATE,Selection,validate_arm_candidate};
    assert_eq!(DOCUMENT_JOIN_CANDIDATE,"document-join9671-draft01@745cf09858e838b50cc3e06350f5aa2c0b9113a97f24d099e8c6d09df37bde37");
    assert_eq!(CANDIDATE,"osrasterinterface01@d9314e4d8d6812fa186f252c0279e688d87534f815feaf4d85e6ba00693b235c");
    assert_eq!(PARSER_ABORT_CANDIDATE,"parser-abort745-draft01@0cdfaa87f122bd8c38582b778b7f95bd5af1885ed3ae5fc13ae374151d84179f");
    validate_arm_candidate(MEMORY_RESERVE_CANDIDATE).unwrap();
    assert_eq!(GC_ENUMERATION_CANDIDATE,"gc-enumeration0cdf-draft01@238df6324a417e6950f72108a9de1287bb55ac231a6c6a2d236c1a668de4b0ad");
    for candidate in [DOCUMENT_JOIN_CANDIDATE,PARSER_ABORT_CANDIDATE,GC_ENUMERATION_CANDIDATE] {
        validate_arm_candidate(candidate).unwrap();
        for bad in [candidate.to_uppercase(),candidate.replace("draft01","draft02"),
                    format!("{}0",&candidate[..candidate.len()-1]),
                    candidate.split('@').next().unwrap().into(),format!("{candidate}@extra")] {
            assert!(validate_arm_candidate(&bad).is_err());
        }
        let inputs=|key:&str|match key {
            "ALUMINOS_DERP_ORIGIN"=>Some(xtask::desktop_media::ORIGIN.into()),
            "ALUMINOS_AUDIO_PLATFORM"=>Some(format!("/owned/normal.o@{}",xtask::desktop_media::AUDIO_SHA)),
            "ALUMINOS_ARM_BROWSER_CANDIDATE"=>Some(candidate.into()),
            "ALUMINOS_ARM_TRIAL_STORE"=>Some("/owned/store".into()),
            "ALUMINOS_SHELL_COMPILE_COMMANDS"=>Some("/owned/commands.json".into()),
            "ALUMINOS_SHELL_ASSETS"=>Some("/owned/assets".into()),_=>None,
        };
        Selection::from_lookup(inputs).unwrap();
        for store in [None,Some("relative".into())] {
            assert!(Selection::from_lookup(|key|if key=="ALUMINOS_ARM_TRIAL_STORE"{store.clone()}else{inputs(key)}).is_err());
        }
        assert!(Selection::from_lookup_for_arch(Arch::X86_64,|key|match key {
            "ALUMINOS_AUDIO_PLATFORM"=>Some(format!("/owned/x86.o@{}",xtask::desktop_media::X86_AUDIO_SHA)),
            "ALUMINOS_X86_BROWSER_CANDIDATE"=>Some(candidate.into()),_=>inputs(key),
        }).is_err());
    }
}

#[test]
fn reserve_commit_selection_is_exact_and_preserves_original_default() {
    use xtask::desktop_media::{CANDIDATE,RESERVE_COMMIT_CANDIDATE,validate_arm_candidate};
    assert_eq!(CANDIDATE,"osrasterinterface01@d9314e4d8d6812fa186f252c0279e688d87534f815feaf4d85e6ba00693b235c");
    validate_arm_candidate(CANDIDATE).unwrap();
    validate_arm_candidate(RESERVE_COMMIT_CANDIDATE).unwrap();
    for value in ["", "osreservecommit-perf01", "osreservecommit-perf01@a809", "presentationhandoff01@55c3eb4425b5b7a98f0ef921a54b381af95e6fe924480dbffdd8bab1346ea0e4", xtask::x86_candidate::CANDIDATE] {
        assert!(validate_arm_candidate(value).is_err());
    }
    assert!(validate_arm_candidate(&RESERVE_COMMIT_CANDIDATE.replace("a809","a808")).is_err());
    assert!(validate_arm_candidate(&RESERVE_COMMIT_CANDIDATE.to_uppercase()).is_err());
    let wrong_isa=xtask::desktop_media::Selection::from_lookup_for_arch(Arch::X86_64,|key|match key {
        "ALUMINOS_DERP_ORIGIN"=>Some(xtask::desktop_media::ORIGIN.into()),
        "ALUMINOS_AUDIO_PLATFORM"=>Some(format!("/owned/x86.o@{}",xtask::desktop_media::X86_AUDIO_SHA)),
        "ALUMINOS_X86_BROWSER_CANDIDATE"=>Some(RESERVE_COMMIT_CANDIDATE.into()),
        _=>None,
    }).unwrap_err();
    assert_eq!(wrong_isa,"desktop media requires an exact x86 desktop candidate");
}

#[test]
fn deadline_policy_preserves_explicit_controls_and_closed_admission() {
    use xtask::desktop_media::idle_policy_feature as select;
    assert_eq!(select(Arch::Aarch64,ImageCase::BrowserDesktopMedia,None,false).unwrap(),None);
    assert_eq!(select(Arch::Aarch64,ImageCase::BrowserDesktopMedia,Some("legacy"),false).unwrap(),None);
    assert!(select(Arch::Aarch64,ImageCase::BrowserDesktopMedia,Some("deadline"),false).is_err());
    for value in ["", "1", "Deadline", "deadline; true", "deadline\n"] {
        assert!(select(Arch::Aarch64,ImageCase::BrowserDesktopMedia,Some(value),false).is_err());
    }
    for case in [ImageCase::Browser,ImageCase::BrowserAudio,ImageCase::BrowserSpeedometerSmp] {
        assert!(select(Arch::Aarch64,case,Some("deadline"),false).is_err());
    }
    assert_eq!(select(Arch::Aarch64,ImageCase::BrowserGpu,Some("deadline"),true).unwrap(),Some("native-primary-idle"));
    assert!(select(Arch::X86_64,ImageCase::BrowserDesktopMedia,Some("deadline"),false).is_err());
    assert_eq!(select(Arch::Aarch64,ImageCase::PrimaryIdle,Some("legacy"),false).unwrap(),Some("test-primary-idle-probe-legacy"));
    assert_eq!(select(Arch::Aarch64,ImageCase::PrimaryIdle,Some("deadline"),false).unwrap(),None);
    assert!(ImageCase::PrimaryIdle.uses_display());
    assert!(!ImageCase::PrimaryIdle.is_browser());
    assert!(!ImageCase::PrimaryIdle.uses_network());
    assert!(!ImageCase::PrimaryIdle.is_smp());
}

#[test]
fn activity_policy_is_default_only_for_non_smp_arm_gpu() {
    use xtask::desktop_media::idle_policy_feature as select;
    for (case,latency) in [(ImageCase::BrowserGpu,true),(ImageCase::BrowserGpu,false)] {
        assert_eq!(select(Arch::Aarch64,case,Some("deadline-activity"),latency).unwrap(),Some("native-primary-idle-activity"));
        assert_eq!(select(Arch::Aarch64,case,None,latency).unwrap(),Some("native-primary-idle-activity"));
        assert_eq!(select(Arch::Aarch64,case,Some("deadline"),latency).unwrap(),Some("native-primary-idle"));
        assert!(select(Arch::X86_64,case,Some("deadline-activity"),latency).is_err());
    }
    for case in [ImageCase::BrowserDesktopMedia,ImageCase::PrimaryIdle,ImageCase::Browser,ImageCase::BrowserAudio,ImageCase::BrowserSpeedometerSmp] {
        assert!(select(Arch::Aarch64,case,Some("deadline-activity"),false).is_err());
    }
    for value in ["activity","Deadline-activity","deadline-activity\n","deadline-activity; true"] {
        assert!(select(Arch::Aarch64,ImageCase::BrowserDesktopMedia,Some(value),false).is_err());
    }
}

#[test]
fn desktop_media_audio_and_candidate_selection_never_cross_architectures() {
    use xtask::desktop_media::{self,Selection};
    let arm=format!("/target/arm.o@{}",desktop_media::AUDIO_SHA);
    let x86=format!("/target/x86.o@{}",desktop_media::X86_AUDIO_SHA);
    desktop_media::validate_audio_selection_for_arch(&arm,Arch::Aarch64).unwrap();
    desktop_media::validate_audio_selection_for_arch(&x86,Arch::X86_64).unwrap();
    assert!(desktop_media::validate_audio_selection_for_arch(&arm,Arch::X86_64).is_err());
    assert!(desktop_media::validate_audio_selection_for_arch(&x86,Arch::Aarch64).is_err());
    let unavailable=Selection::from_lookup_for_arch(Arch::X86_64,|key|match key {
        "ALUMINOS_AUDIO_PLATFORM"=>Some(x86.clone()),
        "ALUMINOS_DERP_ORIGIN"=>Some(desktop_media::ORIGIN.into()),
        "ALUMINOS_X86_BROWSER_CANDIDATE"=>Some("unreviewed@not-a-pin".into()),
        _=>None,
    }).unwrap_err();
    assert_eq!(unavailable,"desktop media requires an exact x86 desktop candidate");
    let inputs=|key:&str|match key {
        "ALUMINOS_AUDIO_PLATFORM"=>Some(x86.clone()),
        "ALUMINOS_DERP_ORIGIN"=>Some(desktop_media::ORIGIN.into()),
        "ALUMINOS_X86_BROWSER_CANDIDATE"=>Some(xtask::x86_candidate::CANDIDATE.into()),
        "ALUMINOS_X86_TRIAL_STORE"=>Some("/target/x86-store".into()),
        "ALUMINOS_SHELL_COMPILE_COMMANDS"=>Some("/target/x86-db/compile_commands.json".into()),
        "ALUMINOS_SHELL_ASSETS"=>Some("/target/assets".into()), _=>None,
    };
    Selection::from_lookup_for_arch(Arch::X86_64,inputs).unwrap();
    for key in ["ALUMINOS_X86_BROWSER_CANDIDATE","ALUMINOS_X86_TRIAL_STORE","ALUMINOS_AUDIO_PLATFORM"] {
        assert!(Selection::from_lookup_for_arch(Arch::X86_64,|name|if name==key{None}else{inputs(name)}).is_err());
    }
    assert!(Selection::from_lookup_for_arch(Arch::Aarch64,inputs).is_err());
}

#[test]
fn desktop_media_defaults_to_four_cpus_and_eight_gib() {
    let case=ImageCase::BrowserDesktopMedia;
    assert_eq!(case.id(),"browser-desktop-media");
    assert_eq!(case.feature(),Some("test-browser-desktop-media"));
    assert!(case.uses_browser_audio() && case.uses_gpu() && case.uses_network());
    assert!(case.is_smp() && case.is_smp_browser());
    assert!(!ImageCase::ALL.contains(&case));
    let args=xtask::qemu_args_for_case(Arch::Aarch64,Path::new("/target/desktop/fat"),Path::new("/code"),Path::new("/vars"),case);
    xtask::launch::validate_network_for_case(Arch::Aarch64,case,&args).unwrap();
    assert!(xtask::launch::validate_network_for_case(Arch::Aarch64,ImageCase::BrowserGpu,&args).is_err());
    for (key,value) in [("-m","2048M"),("-smp","1")] {
        let mut changed=args.clone();let at=changed.iter().position(|a|a==key).unwrap();changed[at+1]=value.into();
        assert!(xtask::launch::validate_network_for_case(Arch::Aarch64,case,&changed).is_err());
    }
    let contract=std::str::from_utf8(xtask::launch::network_contract_for_case(Arch::Aarch64,case)).unwrap();
    for field in ["memory=8192MiB","cpus=4","test-cpus=1","network-host-https-endpoint=10.0.2.2:18444","fixture-endpoint=10.0.2.2:18444","initial-url=https://aluminos.test/desktop","host-app-origin=http://127.0.0.1:31983"] {assert!(contract.lines().any(|line|line==field),"missing {field}");}
    assert_ne!(contract,std::str::from_utf8(xtask::launch::network_contract_for_case(Arch::Aarch64,ImageCase::BrowserAudio)).unwrap());
}

#[test]
fn desktop_media_rejects_unrelated_origins_and_diagnostic_audio_objects() {
    xtask::desktop_media::validate_origin("http://127.0.0.1:31983").unwrap();
    for origin in ["","http://127.0.0.1:31984","https://127.0.0.1:31983","http://localhost:31983","http://127.0.0.1:31983/desktop","http://user@127.0.0.1:31983"] {assert!(xtask::desktop_media::validate_origin(origin).is_err(),"accepted {origin}");}
    xtask::desktop_media::validate_audio_selection("/target/normal.o@a993ca7b844e132c599cdc2163f6aafda9ce74f2cd3998df1540aeaf06717113").unwrap();
    for audio in ["/target/controls.o@bf3f591474b2718bb3e042c7e043c357069729fadfe9b72b8417635707ea5090","normal.o@a993ca7b844e132c599cdc2163f6aafda9ce74f2cd3998df1540aeaf06717113",""] {assert!(xtask::desktop_media::validate_audio_selection(audio).is_err());}
}

#[test]
fn desktop_media_requires_explicit_inputs_and_refuses_hidden_overrides() {
    use std::collections::BTreeMap;
    let base:BTreeMap<&str,String>=[
        ("ALUMINOS_DERP_ORIGIN",xtask::desktop_media::ORIGIN),
        ("ALUMINOS_AUDIO_PLATFORM","/target/normal.o@a993ca7b844e132c599cdc2163f6aafda9ce74f2cd3998df1540aeaf06717113"),
        ("ALUMINOS_ARM_BROWSER_CANDIDATE",xtask::desktop_media::CANDIDATE),
        ("ALUMINOS_ARM_TRIAL_STORE","/target/store"),
        ("ALUMINOS_SHELL_COMPILE_COMMANDS","/target/cache/compile_commands.json"),
        ("ALUMINOS_SHELL_ASSETS","/target/shell/dist"),
    ].into_iter().map(|(k,v)|(k,v.into())).collect();
    xtask::desktop_media::Selection::from_lookup(|k|base.get(k).cloned()).unwrap();
    for missing in base.keys() {
        assert!(xtask::desktop_media::Selection::from_lookup(|k|if k==*missing{None}else{base.get(k).cloned()}).is_err());
    }
    for (key,value) in [("ALUMINOS_AUDIO_CONTROL_TEST","1"),("ALUMINOS_AUDIO_NEGATIVE","1"),("ALUMINOS_DERP_ROOT","1"),("ALUMINOS_AUDIO_BROWSER_MEMORY","2048"),("ALUMINOS_SHELL_ASSETS","relative/dist")] {
        assert!(xtask::desktop_media::Selection::from_lookup(|k|if k==key{Some(value.into())}else{base.get(k).cloned()}).is_err(),"accepted {key}");
    }
}

#[test]
#[ignore="explicit owned31983 backend transport probe; not native app acceptance"]
fn desktop_media_fixture_uses_private_endpoint_and_explicit_real_origin() {
    use std::{fs,process::Command,time::{SystemTime,UNIX_EPOCH}};
    let directory=Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().join("target/desktop-media-fixture-tests")
        .join(format!("{}-{}",std::process::id(),SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()));
    fs::create_dir_all(directory.parent().unwrap()).unwrap();
    xtask::network::prepare(&directory).unwrap();
    let _fixture=xtask::network::Fixture::start_desktop_media(&directory,xtask::desktop_media::ORIGIN).unwrap();
    let client=r#"
import http.client,socket,ssl,sys
from pathlib import Path
root=Path(sys.argv[1]);trust=ssl.create_default_context(cafile=str(root/'ca.pem'))
with socket.create_connection(('127.0.0.1',18444),timeout=3) as raw:
 with trust.wrap_socket(raw,server_hostname='aluminos.test') as tls:
  tls.sendall(b'GET /desktop HTTP/1.1\r\nHost: aluminos.test\r\nConnection: close\r\n\r\n')
  response=http.client.HTTPResponse(tls);response.begin();data=response.read()
  (root/'desktop-response.html').write_bytes(data)
  assert response.status==200 and b'<script' in data
"#;
    assert!(Command::new("python3").args(["-c",client]).arg(&directory).status().unwrap().success());
}

#[test]
fn idle_counters_are_default_disabled_and_only_explicit_arm_combined() {
    use xtask::desktop_media::idle_feature;
    assert_eq!(idle_feature(Arch::Aarch64,ImageCase::BrowserDesktopMedia,None).unwrap(),None);
    assert_eq!(idle_feature(Arch::Aarch64,ImageCase::BrowserDesktopMedia,Some("0")).unwrap(),None);
    assert_eq!(idle_feature(Arch::Aarch64,ImageCase::BrowserDesktopMedia,Some("1")).unwrap(),Some("test-browser-idle-counters"));
    for selector in ["", "true", "01", "2"] { assert!(idle_feature(Arch::Aarch64,ImageCase::BrowserDesktopMedia,Some(selector)).is_err()); }
    for case in [ImageCase::Browser,ImageCase::BrowserGpu,ImageCase::BrowserAudio] {assert!(idle_feature(Arch::Aarch64,case,Some("1")).is_err());}
    assert!(idle_feature(Arch::X86_64,ImageCase::BrowserDesktopMedia,Some("1")).is_err());
}

#[test]
fn idle_default_and_explicit_legacy_cover_every_image_case_and_isa() {
    use xtask::desktop_media::idle_policy_feature as select;
    use ImageCase::*;
    let cases=[Smp,SmpTopology,SmpRuntime,SmpDeadlines,SmpMemory,SmpScheduler,SmpPersonality,SmpHost,SmpForeign,
        SmpBrowserOwner,SmpHttpStress,SmpBrowserShared,Pass,DeliberateFail,ComponentFatal,Display,Gpu,Audio,Block,
        BlockReadOnly,BlockShortUsed,BlockBadId,BlockTimeout,BrowserAudio,BrowserVideo,BrowserDesktopMedia,Input,
        Threads,PrimaryIdle,Text,Network,Cxx,Browser,BrowserSmp,BrowserGoogle,BrowserGpu,BrowserGpuSmp,BrowserScanout,
        BrowserSpeedometer,BrowserGoogleSmp,BrowserGoogleSmpSingle,BrowserSpeedometerSmp,BrowserSpeedometerSmpSingle,
        MappingBenchmark,MemoryCompare,OwnerLedger];
    for arch in [Arch::Aarch64,Arch::X86_64] {
        for case in cases.into_iter().chain(ImageCase::ALL) {
            let expected=if arch==Arch::Aarch64 && case==BrowserGpu {Some("native-primary-idle-activity")}else{None};
            assert_eq!(select(arch,case,None,false).unwrap(),expected,"{arch:?} {case:?}");
            let legacy=if arch==Arch::Aarch64 && case==PrimaryIdle {Some("test-primary-idle-probe-legacy")}else{None};
            assert_eq!(select(arch,case,Some("legacy"),false).unwrap(),legacy,"{arch:?} {case:?}");
        }
    }
}

#[test]
fn idle_default_reaches_actual_kernel_feature_closure_without_changing_legacy() {
    use xtask::desktop_media::idle_policy_feature as select;
    let root=std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let output=root.join("target/idle-policy-metadata").join(format!("{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    std::fs::create_dir_all(&output).unwrap();
    for case in [ImageCase::BrowserGpu,ImageCase::BrowserDesktopMedia] {
        let mut default_features:Option<std::collections::BTreeSet<String>>=None;
        for (name,selection) in [("default",None),("legacy",Some("legacy"))] {
            let mut features=vec![format!("aluminos-kernel/{}",case.feature().unwrap())];
            if let Some(feature)=select(Arch::Aarch64,case,selection,false).unwrap() {features.push(format!("aluminos-kernel/{feature}"));}
            let args=["metadata","--offline","--format-version=1","--filter-platform=aarch64-unknown-none","--no-default-features","--features",&features.join(",")];
            let cargo=std::env::var_os("CARGO").unwrap_or_else(||"cargo".into());
            let result=std::process::Command::new(cargo).args(args).current_dir(root).output().unwrap();
            let stem=format!("{}-{name}",case.id());
            std::fs::write(output.join(format!("{stem}.json")),&result.stdout).unwrap();
            std::fs::write(output.join(format!("{stem}.stderr")),&result.stderr).unwrap();
            std::fs::write(output.join(format!("{stem}-args.json")),serde_json::to_vec(&args).unwrap()).unwrap();
            assert!(result.status.success(),"{}",String::from_utf8_lossy(&result.stderr));
            let graph:serde_json::Value=serde_json::from_slice(&result.stdout).unwrap();
            let kernel=graph["packages"].as_array().unwrap().iter().find(|p|p["name"]=="aluminos-kernel").unwrap();
            let node=graph["resolve"]["nodes"].as_array().unwrap().iter().find(|node|node["id"]==kernel["id"]).unwrap();
            let active=node["features"].as_array().unwrap();
            let feature_set:std::collections::BTreeSet<String>=active.iter().map(|v|v.as_str().unwrap().to_owned()).collect();
            if name=="default" {default_features=Some(feature_set);} else {
                let default=default_features.as_ref().unwrap();
                assert!(feature_set.difference(default).next().is_none());
                let expected:Vec<_>=if case==ImageCase::BrowserGpu {vec!["native-primary-idle","native-primary-idle-activity"]}else{vec![]};
                assert_eq!(default.difference(&feature_set).map(String::as_str).collect::<Vec<_>>(),expected);
            }
            for feature in ["native-primary-idle","native-primary-idle-activity"] {
                assert_eq!(active.iter().any(|f|f==feature),name=="default" && case==ImageCase::BrowserGpu,"{stem} {feature}");
            }
            assert!(!active.iter().any(|f|f=="test-primary-idle-probe"||f=="test-primary-idle-probe-legacy"));
            assert_eq!(active.iter().any(|f|f=="test-browser-smp"),case==ImageCase::BrowserDesktopMedia);
        }
    }
}
