use std::path::Path;
use xtask::{Arch,ImageCase};

#[test]
fn current_manifest_replaces_archive_candidates_without_weakening_audio_pins() {
    use xtask::desktop_media::{self,Selection};
    for arch in [Arch::Aarch64,Arch::X86_64] {
        let audio=match arch {Arch::Aarch64=>desktop_media::AUDIO_SHA,Arch::X86_64=>desktop_media::X86_AUDIO_SHA};
        let inputs=|key:&str|match key {
            "ALUMINOS_CURRENT_ENGINE"=>Some(format!("/owned/manifest.json@{}","a".repeat(64))),
            "ALUMINOS_AUDIO_PLATFORM"=>Some(format!("/owned/audio.o@{audio}")),
            "ALUMINOS_DERP_ORIGIN"=>Some(desktop_media::ORIGIN.into()),
            "ALUMINOS_SHELL_COMPILE_COMMANDS"=>Some("/owned/commands.json".into()),
            "ALUMINOS_SHELL_ASSETS"=>Some("/owned/assets".into()),_=>None,
        };
        Selection::from_lookup_for_arch(arch,inputs).unwrap();
        for value in [None,Some("relative.json@aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"),Some("/owned/manifest.json"),Some("/owned/manifest.json@bad"),Some("/owned/manifest.json@zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz")] {
            assert!(Selection::from_lookup_for_arch(arch,|key|if key=="ALUMINOS_CURRENT_ENGINE"{value.map(str::to_owned)}else{inputs(key)}).is_err());
        }
        for key in ["ALUMINOS_ARM_BROWSER_CANDIDATE","ALUMINOS_X86_BROWSER_CANDIDATE","ALUMINOS_ARM_TRIAL_STORE","ALUMINOS_X86_TRIAL_STORE"] {
            assert!(Selection::from_lookup_for_arch(arch,|name|if name==key{Some("retired".into())}else{inputs(name)}).is_err());
        }
        let other=if arch==Arch::X86_64 {desktop_media::AUDIO_SHA}else{desktop_media::X86_AUDIO_SHA};
        assert!(Selection::from_lookup_for_arch(arch,|key|if key=="ALUMINOS_AUDIO_PLATFORM"{Some(format!("/owned/audio.o@{other}"))}else{inputs(key)}).is_err());
    }
}

#[test]
fn desktop_media_defaults_to_four_cpus_and_eight_gib() {
    let case=ImageCase::BrowserDesktopMedia;
    assert_eq!(case.id(),"browser-desktop-media");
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
    for field in ["memory=8192MiB","cpus=4","network-host-https-endpoint=10.0.2.2:18444","fixture-endpoint=10.0.2.2:18444","initial-url=https://aluminos.test/desktop","host-app-origin=http://127.0.0.1:31983"] {assert!(contract.lines().any(|line|line==field),"missing {field}");}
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
        ("ALUMINOS_CURRENT_ENGINE","/target/manifest.json@aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"),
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
fn kernel_exposes_no_application_or_diagnostic_build_variants() {
    let output = std::process::Command::new(env!("CARGO"))
        .args(["metadata", "--locked", "--offline", "--no-deps", "--format-version=1"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let graph: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let kernel = graph["packages"].as_array().unwrap().iter()
        .find(|package| package["name"] == "aluminos-kernel").unwrap();
    assert!(kernel["features"].as_object().unwrap().is_empty(), "{}", kernel["features"]);
}
