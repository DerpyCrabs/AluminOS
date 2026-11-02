use std::{fs, path::Path, process::Command, time::Duration};
use xtask::{
    display::{classify_display, ready, DisplayEvidence},
    qmp::run_display_qmp,
    Arch, ImageCase, Lifecycle, Verdict,
};
const SERIAL: &str = "AluminOS: DISPLAY ready width=1024 height=768\nAluminOS: TEST PASS\n";
#[test]
fn display_identity_and_device() {
    assert_eq!(ImageCase::ALL.len(), 16);
    assert_eq!(ImageCase::Display.feature(), Some("test-display"));
    assert_eq!(ImageCase::Display.id(), "display");
    for arch in [Arch::Aarch64, Arch::X86_64] {
        let args = xtask::qemu_args_for_case(
            arch,
            Path::new("/fat"),
            Path::new("/code"),
            Path::new("/vars"),
            ImageCase::Display,
        );
        let pair = |a: &str, b: &str| args.windows(2).any(|p| p == [a, b]);
        assert!(pair("-display", "none"));
        assert!(pair("-device", "virtio-keyboard-pci,disable-legacy=on,disable-modern=off"));
        assert!(pair("-device", "virtio-tablet-pci,disable-legacy=on,disable-modern=off"));
        assert!(pair(
            if arch == Arch::Aarch64 {
                "-device"
            } else {
                "-vga"
            },
            if arch == Arch::Aarch64 {
                "ramfb"
            } else {
                "std"
            }
        ));
    }
}
#[test]
fn display_rejects_ambiguous_markers_and_non_display_cleanup() {
    let evidence = DisplayEvidence {
        screenshot_checked: true,
        quit_requested: true,
        quit_acknowledged: true,
    };
    let lifecycle = Lifecycle {
        shutdowns: vec!["host-qmp-quit".into()],
        rejected_event: false,
    };
    assert!(ready(SERIAL));
    assert_eq!(
        classify_display(Some(0), SERIAL, false, &lifecycle, &evidence),
        Ok(Verdict::Pass)
    );
    for bad in [
        SERIAL.replace("1024", "800"),
        format!("{SERIAL}{SERIAL}"),
        format!("{SERIAL}FAIL\n"),
        SERIAL.trim_end().into(),
        SERIAL.replace("AluminOS: DISPLAY", "prefix AluminOS: DISPLAY"),
        SERIAL.lines().rev().collect::<Vec<_>>().join("\n") + "\n",
    ] {
        assert!(!ready(&bad));
        assert!(classify_display(Some(0), &bad, false, &lifecycle, &evidence).is_err());
    }
    for evidence in [
        DisplayEvidence::default(),
        DisplayEvidence {
            screenshot_checked: false,
            ..evidence
        },
        DisplayEvidence {
            quit_acknowledged: false,
            ..evidence
        },
        DisplayEvidence {
            quit_requested: false,
            ..evidence
        },
    ] {
        assert!(classify_display(Some(0), SERIAL, false, &lifecycle, &evidence).is_err());
    }
    assert!(classify_display(Some(0), SERIAL, true, &lifecycle, &evidence).is_err());
    assert!(classify_display(Some(33), SERIAL, false, &lifecycle, &evidence).is_err());
    assert!(classify_display(Some(0), SERIAL, false, &Lifecycle::default(), &evidence).is_err());
    assert!(xtask::classify(Arch::Aarch64, Some(0), SERIAL, false, &lifecycle).is_err());
}
#[test]
fn display_qmp_retries_scanout_then_quits_and_reaps() {
    let dir = std::env::temp_dir().join(format!("display-qmp-fixture-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    for mode in [
        "good",
        "bad-pixels",
        "no-ready",
        "guest-shutdown",
        "bad-id",
        "quit-no-ack",
        "reset",
    ] {
        let serial = dir.join("serial.log");
        fs::write(&serial, "").unwrap();
        let outcome = run_display_qmp(
            Command::new("python3")
                .args(["-c", include_str!("../display_qmp_fixture.py"), mode])
                .arg(&serial),
            Duration::from_millis(1500),
            &dir.join("qmp.jsonl"),
            &serial,
            &dir.join("display.ppm"),
        );
        if mode == "bad-id" {
            assert!(outcome.is_err());
            continue;
        }
        if mode == "guest-shutdown" {
            if let Err(error) = &outcome {
                // The negative peer exits without consuming an in-flight
                // screendump. Unix sockets may reset instead of reaching EOF.
                assert_eq!(error.kind(), std::io::ErrorKind::ConnectionReset);
                let log = fs::read_to_string(dir.join("qmp.jsonl")).unwrap();
                assert!(log.contains("guest-shutdown"));
                continue;
            }
        }
        let (completion, lifecycle, evidence) = outcome.unwrap();
        let verdict = classify_display(
            completion.status.code(),
            &fs::read_to_string(&serial).unwrap(),
            completion.timed_out,
            &lifecycle,
            &evidence,
        );
        assert_eq!(verdict.is_ok(), mode == "good", "{mode}: {verdict:?}");
        if mode == "good" {
            let log = fs::read_to_string(dir.join("qmp.jsonl")).unwrap();
            assert!(
                log.contains("display-shot-2"),
                "must retry initially stale scanout"
            );
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn gpu_launch_is_explicit_and_rejected_by_ramfb_contract() {
    assert_eq!(ImageCase::Gpu.feature(), Some("test-gpu"));
    for arch in [Arch::Aarch64, Arch::X86_64] {
        let args = xtask::qemu_args_for_case(arch, Path::new("/fat"), Path::new("/code"), Path::new("/vars"), ImageCase::Gpu);
        assert!(args.iter().any(|a| a == "virtio-gpu-pci,id=gpu,disable-legacy=on,disable-modern=off,xres=1024,yres=768"));
        assert!(!args.iter().any(|a| a == "ramfb"));
        assert!(xtask::launch::validate_base_for_case(arch, ImageCase::Gpu, &args).is_ok());
        assert!(xtask::launch::validate_base_for_case(arch, ImageCase::Display, &args).is_err());
        assert!(std::str::from_utf8(xtask::launch::contract_for_case(arch, ImageCase::Gpu)).unwrap()
            .contains("gpu-handoff=virtio-pci-cfg-ebs-reset-v1"));
    }
}

#[test]
fn gpu_diagnostics_pin_initial_geometry_instead_of_qemu_defaults() {
    for arch in [Arch::Aarch64, Arch::X86_64] {
        for case in [ImageCase::Gpu, ImageCase::BrowserGpu] {
            let args=xtask::qemu_args_for_case(arch,Path::new("/fat"),Path::new("/code"),Path::new("/vars"),case);
            let expected="virtio-gpu-pci,id=gpu,disable-legacy=on,disable-modern=off,xres=1024,yres=768";
            assert!(args.iter().any(|arg|arg==expected),"explicit stable diagnostic geometry");
            for bad in [expected.replace(",xres=1024,yres=768",""),expected.replace("xres=1024","xres=1280"),expected.replace("yres=768","yres=800")] {
                let mut changed=args.clone();
                *changed.iter_mut().find(|arg|arg.starts_with("virtio-gpu-pci,")).unwrap()=bad;
                let checked=if case==ImageCase::Gpu {xtask::launch::validate_base_for_case(arch,case,&changed)} else {xtask::launch::validate_network_for_case(arch,case,&changed)};
                assert!(checked.is_err());
            }
        }
    }
}

#[test]
fn browser_gpu_requires_its_exact_network_and_display_contract() {
    let arch = Arch::Aarch64;
    let case = ImageCase::BrowserGpu;
    assert_eq!(case.feature(), Some("test-browser-gpu"));
    assert!(case.is_browser() && case.is_diagnostic_browser() && case.uses_network());
    let args = xtask::qemu_args_for_case(arch, Path::new("/fat"), Path::new("/code"), Path::new("/vars"), case);
    assert!(xtask::launch::validate_network_for_case(arch, case, &args).is_ok());
    assert!(xtask::launch::validate_network_for_case(arch, ImageCase::BrowserGoogle, &args).is_err());
    let contract = std::str::from_utf8(xtask::launch::network_contract_for_case(arch, case)).unwrap();
    assert!(contract.contains("memory=8192MiB\n") && contract.contains("gpu-handoff=virtio-pci-cfg-ebs-reset-v1\n"));
    let mut duplicate = args.clone();
    duplicate.extend(["-device".into(), "virtio-gpu-pci,id=gpu,disable-legacy=on,disable-modern=off".into()]);
    assert!(xtask::launch::validate_network_for_case(arch, case, &duplicate).is_err());
    let mut extra = args.clone();
    extra.extend(["-device".into(), "ramfb".into()]);
    assert!(xtask::launch::validate_network_for_case(arch, case, &extra).is_err());
    let mut changed = args;
    let gpu = changed.iter_mut().find(|a| a.starts_with("virtio-gpu-pci,")).unwrap();
    *gpu = "virtio-gpu-pci,id=gpu,disable-legacy=off,disable-modern=off".into();
    assert!(xtask::launch::validate_network_for_case(arch, case, &changed).is_err());
}

#[test]
fn gpu_smp_browser_has_four_cpu_contract_and_rejects_single_cpu_launch() {
    let arch=Arch::Aarch64;
    let case=ImageCase::BrowserGpuSmp;
    assert!(case.uses_gpu() && case.is_smp_browser() && case.is_smp() && case.is_browser());
    let mut args=xtask::qemu_args_for_case(arch,Path::new("/fat"),Path::new("/code"),Path::new("/vars"),case);
    assert!(xtask::launch::validate_network_for_case(arch,case,&args).is_ok());
    let contract=std::str::from_utf8(xtask::launch::network_contract_for_case(arch,case)).unwrap();
    assert!(contract.starts_with("AluminOS trusted launch v6\n") && contract.contains("cpus=4\n") && contract.contains("gpu-handoff=virtio-pci-cfg-ebs-reset-v1\n"));
    assert!(xtask::launch::validate_network_for_case(arch,ImageCase::BrowserGpu,&args).is_err());
    let index=args.iter().position(|a|a=="-smp").unwrap();args[index+1]="1".into();
    assert!(xtask::launch::validate_network_for_case(arch,case,&args).is_err());
}
