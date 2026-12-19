use std::path::Path;
use xtask::{launch::system_contract, Arch};

#[test]
fn both_boards_include_the_desktop_and_persistent_storage() {
    for (arch, board, version) in [
        (Arch::X86_64, "qemu-q35", 3),
        (Arch::Aarch64, "qemu-virt-8.2", 6),
    ] {
        let contract = std::str::from_utf8(system_contract(arch)).unwrap();
        assert_eq!(
            contract.lines().next().unwrap(),
            format!("AluminOS trusted launch v{version}")
        );
        assert!(contract
            .lines()
            .any(|line| line == format!("board={board}")));
        for field in [
            "cpus=4",
            "memory=8192MiB",
            "block-mode=read-write",
            "block-handoff=virtio-pci-cfg-ebs-reset-v1",
            "network-netdev=user,id=net0",
            "gpu-handoff=virtio-pci-cfg-ebs-reset-v1",
            "input-handoff=virtio-pci-cfg-idle-v1",
        ] {
            assert!(
                contract.lines().any(|line| line == field),
                "{arch:?}: {field}"
            );
        }
    }
}

#[test]
fn removed_option_is_unknown_before_any_runner_access() {
    for action in ["build", "run", "host-test", "arch-check"] {
        let selector = if matches!(action, "build" | "run") {
            ["--machine", "mind"]
        } else {
            ["--target", "x86_64"]
        };
        let result = std::process::Command::new(env!("CARGO_BIN_EXE_xtask"))
            .arg(action)
            .args(selector)
            .args(["--case", "browser"])
            .output()
            .unwrap();
        assert!(!result.status.success());
        assert_eq!(
            String::from_utf8(result.stderr).unwrap().trim(),
            "xtask: unknown argument --case"
        );
    }
}

#[test]
fn qemu_spawn_rejects_single_cpu_before_starting_a_process() {
    use std::{io::ErrorKind, process::Command, time::Duration};
    for args in [
        vec!["-smp", "1"],
        vec!["-smp", "0"],
        vec!["-smp", "4", "-smp", "1"],
        vec![],
    ] {
        let mut command = Command::new("/missing/qemu-system-x86_64");
        command.args(args);
        match xtask::run_bounded(&mut command, Duration::from_secs(1)) {
            Err(error) => assert_eq!(error.kind(), ErrorKind::InvalidInput),
            Ok(_) => panic!("unqualified QEMU launched"),
        }
        match xtask::qmp::run_qmp(
            &mut command,
            Duration::from_secs(1),
            Path::new("/missing/qmp.log"),
        ) {
            Err(error) => assert_eq!(error.kind(), ErrorKind::InvalidInput),
            Ok(_) => panic!("unqualified QMP launch"),
        }
    }
    assert!(xtask::require_smp_launch(&["-smp".into(), "4".into()]).is_ok());
}
