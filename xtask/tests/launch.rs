use std::path::Path;
use xtask::{Arch, ImageCase};
#[test]
fn launch_contract_rejects_unreviewed_devices_and_translation() {
    for arch in [Arch::Aarch64, Arch::X86_64] {
        let args=xtask::qemu_args_for_case(arch,Path::new("/fat"),Path::new("/code"),Path::new("/vars"),ImageCase::Display);
        assert!(xtask::launch::validate_base(arch,&args).is_ok());
        for extra in [vec!["-device","vfio-pci,host=01:00.0"],vec!["-device","intel-iommu"],vec!["-object","memory-backend-file,id=m,mem-path=/dev/x"],vec!["-machine","virt,iommu=smmuv3"],vec!["-netdev","tap,id=n"],vec!["-device","virtio-net-pci,netdev=n"]] {
            let mut bad=args.clone(); bad.extend(extra.into_iter().map(str::to_owned));
            assert!(xtask::launch::validate_base(arch,&bad).is_err());
        }
        let mut bad=args.clone(); let i=bad.iter().position(|x|x=="-smp").unwrap(); bad[i+1]="2".into();
        assert!(xtask::launch::validate_base(arch,&bad).is_err());
    }
}

const NETWORK_DEVICE: &str = "virtio-net-pci,disable-legacy=on,disable-modern=off,netdev=net0,mac=52:54:00:12:34:56,romfile=";

fn network_args() -> Vec<String> {
    let args = xtask::qemu_args_for_case(
        Arch::X86_64, Path::new("/fat"), Path::new("/code"),
        Path::new("/vars"), ImageCase::Network,
    );

    args
}

#[test]
fn network_contract_accepts_exact_pair_without_weakening_v2() {
    let args = network_args();
    assert!(xtask::launch::validate_network(Arch::X86_64, &args).is_ok());
    assert!(xtask::launch::validate_base(Arch::X86_64, &args).is_err());
    let base = &args[..args.len() - 4];
    assert!(xtask::launch::validate_base(Arch::X86_64, base).is_err());
    assert!(xtask::launch::validate_network(Arch::X86_64, base).is_err());
    // Architecture rejection only: no ARM image, target build or VM.
    assert!(xtask::launch::validate_network(Arch::Aarch64, &args).is_err());
}

#[test]
fn network_contract_rejects_nic_property_changes() {
    for device in [
        NETWORK_DEVICE.trim_end_matches(",romfile="),
        "virtio-net-pci,netdev=net0,romfile=",
        "virtio-net-pci,disable-legacy=on,disable-modern=off,netdev=net0,mac=52:54:00:12:34:57,romfile=",
        "virtio-net-pci,disable-legacy=off,disable-modern=off,netdev=net0,mac=52:54:00:12:34:56,romfile=",
        "virtio-net-pci,disable-legacy=on,disable-modern=on,netdev=net0,mac=52:54:00:12:34:56,romfile=",
        "e1000,netdev=net0,romfile=",
    ].into_iter().map(str::to_owned).chain([
        format!("{NETWORK_DEVICE}efi-virtio.rom"),
        format!("{NETWORK_DEVICE},romfile="),
        format!("{NETWORK_DEVICE},romfile=evil.rom"),
        format!("{NETWORK_DEVICE},netdev=net0"),
        format!("{NETWORK_DEVICE},mac=52:54:00:12:34:56"),
        format!("{NETWORK_DEVICE},disable-legacy=on"),
        NETWORK_DEVICE.replace("netdev=net0", "netdev=net1"),
    ]) {
        let mut args = network_args();
        *args.last_mut().unwrap() = device.clone();
        assert!(xtask::launch::validate_network(Arch::X86_64, &args).is_err(), "{device}");
    }
}

#[test]
fn network_contract_rejects_other_backends_and_extra_options() {
    for backend in ["user", "user,id=net1", "user,id=net0,id=net0",
        "user,id=net0,restrict=on", "user,id=net0,restrict=off",
        "user,id=net0,hostfwd=tcp::8443-:443", "user,id=net0,guestfwd=tcp:10.0.2.2:443-cmd:cat",
        "tap,id=net0", "socket,id=net0,listen=:1234", "vhost-user,id=net0,chardev=vhost",
    ] {
        let mut args = network_args();
        let i = args.iter().position(|a| a == "-netdev").unwrap();
        args[i + 1] = backend.into();
        assert!(xtask::launch::validate_network(Arch::X86_64, &args).is_err(), "{backend}");
    }
    for extra in [
        vec!["-netdev", "user,id=net0"], vec!["-device", NETWORK_DEVICE],
        vec!["-nic", "user"], vec!["-net", "user"], vec!["-netdev"], vec!["-device"],
        vec!["-device", "vfio-pci,host=01:00.0"], vec!["-device", "intel-iommu"],
        vec!["-object", "memory-backend-file,id=m,mem-path=/dev/x"],
        vec!["-global", "virtio-net-pci.romfile=evil.rom"], vec!["-option-rom", "evil.rom"],
        vec!["-readconfig", "/evil"], vec!["-qmp", "stdio"],
    ] {
        let mut args = network_args();
        args.extend(extra.iter().map(|s| (*s).to_owned()));
        assert!(xtask::launch::validate_network(Arch::X86_64, &args).is_err(), "{extra:?}");
    }
}

#[test]
fn network_contract_keeps_base_requirements() {
    for key in ["-netdev", "-nic", "-machine", "-accel", "-cpu", "-m", "-smp", "-vga"] {
        let mut args = network_args();
        let i = args.iter().position(|a| a == key).unwrap();
        args.drain(i..i + 2);
        assert!(xtask::launch::validate_network(Arch::X86_64, &args).is_err(), "missing {key}");
    }
    for (key, value) in [("-smp", "2"), ("-nic", "user"), ("-vga", "virtio"),
        ("-drive", "if=pflash,format=raw,readonly=on,file=/code,extra=on")] {
        let mut args = network_args();
        let i = args.iter().position(|a| a == key).unwrap();
        args[i + 1] = value.into();
        assert!(xtask::launch::validate_network(Arch::X86_64, &args).is_err());
    }
    let mut args = network_args();
    args.truncate(args.len() - 2); // Backend present, NIC absent.
    assert!(xtask::launch::validate_network(Arch::X86_64, &args).is_err());
}

#[test]
fn network_contract_binds_distinct_history_and_artifact() {
    let contract = std::str::from_utf8(xtask::launch::network_contract()).unwrap();
    assert_eq!(contract, include_str!("../../board/qemu-q35/network-launch-contract.txt"));
    for clause in [
        "AluminOS trusted launch v3",
        "ovmf-code-sha256=6e527194bc808337734b2a9aaf2664e509f0668d0a6c29790857a8c0cefc4cb4",
        "virtio-input-queues=never-initialized-before-kernel",
        "virtio-network-queues=never-initialized-before-kernel",
        "firmware-runtime-input-reconfiguration=absent",
        "firmware-runtime-network-reconfiguration=absent",
        "network-netdev=user,id=net0",
    ] { assert!(contract.lines().any(|line| line == clause), "{clause}"); }
    let old = std::str::from_utf8(xtask::launch::contract(Arch::X86_64)).unwrap();
    assert!(old.starts_with("AluminOS trusted launch v2\n"));
    assert!(!old.contains("virtio-network-queues="));
    for (text, key) in [(contract, "qemu_network_binary="), (old, "qemu_deadline_binary=")] {
        let pin = include_str!("../dependencies.txt").lines().find_map(|line| line.strip_prefix(key)).unwrap();
        assert_eq!(text.lines().find_map(|line| line.strip_prefix("qemu-sha256=")), Some(pin));
    }
    for prefix in ["ovmf-pristine-vars-sha256=", "limine-efi-sha256=", "qemu-rom-manifest-sha256="] {
        assert_eq!(contract.lines().find(|l| l.starts_with(prefix)), old.lines().find(|l| l.starts_with(prefix)));
    }
}

#[test]
fn network_cpu_forbids_deterministic_entropy_and_unreviewed_features() {
    for cpu in [xtask::network::CPU.replace(",rdrand=on", ""),
        xtask::network::CPU.replace("rdrand=on", "rdrand=off"),
        format!("{},rdrand=on", xtask::network::CPU),
        format!("{},rdseed=on", xtask::network::CPU)] {
        let mut args = network_args();
        let i = args.iter().position(|a| a == "-cpu").unwrap();
        args[i + 1] = cpu;
        assert!(xtask::launch::validate_network(Arch::X86_64, &args).is_err());
    }
    for extra in [["-seed", "1"], ["-icount", "shift=auto,rr=record,rrfile=/tmp/replay"]] {
        let mut args = network_args();
        args.extend(extra.map(str::to_owned));
        assert!(xtask::launch::validate_network(Arch::X86_64, &args).is_err());
    }
}
