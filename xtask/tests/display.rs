use std::{fs, path::Path, process::Command, time::Duration};
use xtask::{
    display::{classify_display, ready, DisplayEvidence},
    qmp::run_display_qmp,
    Arch, ImageCase, Lifecycle, Verdict,
};
const SERIAL: &str = "AluminOS: DISPLAY ready width=1024 height=768\nAluminOS: TEST PASS\n";
#[test]
fn display_identity_and_device() {
    assert_eq!(ImageCase::ALL.len(), 15);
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
