use std::path::Path;
use xtask::{Arch, ImageCase};
#[test]
fn current_native_web_runtime_has_an_explicit_memory_budget() {
    let p = Path::new("/owned");
    let args = xtask::qemu_args_for_case(Arch::X86_64, p, p, p, ImageCase::Cxx);
    xtask::launch::validate_network_for_case(Arch::X86_64, ImageCase::Cxx, &args).unwrap();
    let memory = args.iter().position(|v| v == "-m").unwrap();
    assert_eq!(args[memory + 1], "1024M");
    let contract = std::str::from_utf8(xtask::launch::network_contract_for_case(Arch::X86_64, ImageCase::Cxx)).unwrap();
    assert!(contract.lines().any(|line| line == "memory=1024MiB"));
    for value in ["512M", "2048M"] {
        let mut changed = args.clone();
        changed[memory + 1] = value.into();
        assert!(xtask::launch::validate_network_for_case(Arch::X86_64, ImageCase::Cxx, &changed).is_err());
    }
    assert!(xtask::launch::validate_network_for_case(Arch::X86_64, ImageCase::Browser, &args).is_err());
}
#[test]
fn automated_boot_requires_zero_firmware_wait() {
    let path = Path::new("/owned");
    for arch in [Arch::Aarch64, Arch::X86_64] {
        let args = xtask::qemu_args(arch, path, path, path);
        xtask::launch::validate_base(arch, &args).unwrap();
        let index = args.iter().position(|v| v == "-boot").unwrap();
        for value in ["menu=off", "menu=on", "menu=on,splash-time=5000"] {
            let mut changed = args.clone();
            changed[index + 1] = value.into();
            assert!(xtask::launch::validate_base(arch, &changed).is_err());
        }
        let mut missing = args.clone();
        missing.drain(index..index + 2);
        assert!(xtask::launch::validate_base(arch, &missing).is_err());
        let mut duplicate = args;
        duplicate.extend(["-boot".into(), "menu=on,splash-time=0".into()]);
        assert!(xtask::launch::validate_base(arch, &duplicate).is_err());
    }
}
#[test]
fn x86_browser_gpu_has_explicit_large_q35_profile() {
    let p=Path::new("/owned");let case=ImageCase::BrowserGpu;
    let args=xtask::qemu_args_for_case(Arch::X86_64,p,p,p,case);
    let i=args.iter().position(|v|v=="-m").unwrap();assert_eq!(args[i+1],"8192M");
    xtask::launch::validate_network_for_case(Arch::X86_64,case,&args).unwrap();
    let contract=std::str::from_utf8(xtask::launch::network_contract_for_case(Arch::X86_64,case)).unwrap();
    for field in ["board=qemu-q35-8.2","memory=8192MiB","cpus=4","gpu-handoff=virtio-pci-cfg-ebs-reset-v1"] {
        assert!(contract.lines().any(|line|line==field));
    }
    for (key,value) in [("-m","512M"),("-m","2048M"),("-smp","1"),("-accel","kvm")] {
        let mut bad=args.clone();let i=bad.iter().position(|v|v==key).unwrap();bad[i+1]=value.into();
        assert!(xtask::launch::validate_network_for_case(Arch::X86_64,case,&bad).is_err());
    }
    assert!(xtask::launch::validate_network_for_case(Arch::X86_64,ImageCase::Browser,&args).is_err());
    assert!(xtask::launch::validate_network_for_case(Arch::Aarch64,case,&args).is_err());
}
#[test]
fn x86_audio_profiles_keep_sound_memory_and_architecture_closed() {
    let p=Path::new("/own/fat");
    for case in [ImageCase::Audio,ImageCase::BrowserAudio] {
        let args=xtask::qemu_args_for_case(Arch::X86_64,p,p,p,case);
        if case==ImageCase::Audio {xtask::launch::validate_base_for_case(Arch::X86_64,case,&args).unwrap();}
        else {xtask::launch::validate_network_for_case(Arch::X86_64,case,&args).unwrap();}
        let contract=if case==ImageCase::Audio {xtask::launch::contract_for_case(Arch::X86_64,case)}
            else {xtask::launch::network_contract_for_case(Arch::X86_64,case)};
        let contract=std::str::from_utf8(contract).unwrap();
        assert!(contract.contains("board=qemu-q35-8.2\n"));
        assert!(contract.contains("sound-queues=never-initialized-before-kernel\n"));
        assert!(!contract.contains("aavmf"));
        let mut bad=args.clone();bad.extend(["-device".into(),"intel-hda".into()]);
        assert!(xtask::launch::validate_base_for_case(Arch::X86_64,case,&bad).is_err());
        assert!(xtask::launch::validate_network_for_case(Arch::X86_64,case,&bad).is_err());
    }
}
#[test]
fn x86_video_and_combined_hardware_do_not_borrow_arm_contracts() {
    let p=Path::new("/own/fat");
    for (case,endpoint) in [(ImageCase::BrowserVideo,"18443"),(ImageCase::BrowserDesktopMedia,"18444")] {
        let args=xtask::qemu_args_for_case(Arch::X86_64,p,p,p,case);
        xtask::launch::validate_network_for_case(Arch::X86_64,case,&args).unwrap();
        let contract=std::str::from_utf8(xtask::launch::network_contract_for_case(Arch::X86_64,case)).unwrap();
        for field in ["board=qemu-q35-8.2","memory=8192MiB","sound-queues=never-initialized-before-kernel"] {
            assert!(contract.lines().any(|line|line==field));
        }
        assert!(contract.lines().any(|line|line==format!("fixture-endpoint=10.0.2.2:{endpoint}")));
        assert_ne!(contract.as_bytes(),xtask::launch::network_contract_for_case(Arch::Aarch64,case));
        let cpus="4";
        assert!(contract.lines().any(|line|line==format!("cpus={cpus}")));
        for (key,value) in [("-m","2048M"),("-smp",if cpus=="4" {"1"} else {"4"})] {
            let mut bad=args.clone();let i=bad.iter().position(|v|v==key).unwrap();bad[i+1]=value.into();
            assert!(xtask::launch::validate_network_for_case(Arch::X86_64,case,&bad).is_err());
        }
    }
}
#[test]
fn arm_idle_handoff_binds_its_own_firmware_and_closed_boot_chain() {
    let contract = std::str::from_utf8(xtask::launch::contract(Arch::Aarch64)).unwrap();
    assert!(contract.starts_with("AluminOS trusted launch v2\n"));
    for clause in ["input-handoff=virtio-pci-cfg-idle-v1",
        "virtio-input-queues=never-initialized-before-kernel",
        "firmware-runtime-input-reconfiguration=absent",
        "qemu-rom-search-path=private-pinned-ramfb-first",
        "boot-media=generated-closed-read-only-fat",
        "boot-vars=fresh-pinned-template", "boot-intervention=forbidden"] {
        assert!(contract.lines().any(|line| line == clause), "{clause}");
    }
    for (field, pin_key) in [("aavmf-code-sha256=", "AAVMF_CODE.no-net.fd="),
        ("aavmf-pristine-vars-sha256=", "AAVMF_VARS.no-net.fd="),
        ("limine-efi-sha256=", "BOOTAA64.EFI="),
        ("qemu-sha256=", "qemu_arm_binary="),
        ("ramfb-legacy-rom-sha256=", "qemu_arm_ramfb_rom=")] {
        let expected = include_str!("../dependencies.txt").lines()
            .find_map(|line| line.strip_prefix(pin_key)).unwrap();
        assert_eq!(contract.lines().find_map(|line| line.strip_prefix(field)), Some(expected));
    }
    // Input authorization must not silently grant the separate network proof.
    assert!(!contract.contains("network-handoff="));
}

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
fn arm_network_requires_native_kvm_cpu_and_closed_modern_nic() {
    let args = xtask::qemu_args_for_case(Arch::Aarch64, Path::new("/fat"),
        Path::new("/code"), Path::new("/vars"), ImageCase::Network);
    assert!(xtask::launch::validate_network(Arch::Aarch64, &args).is_ok());
    assert!(xtask::launch::validate_base(Arch::Aarch64, &args).is_err());
    for (key, value) in [("-cpu", "max"), ("-accel", "tcg"), ("-netdev", "tap,id=net0")] {
        let mut bad = args.clone();
        let i = bad.iter().position(|a| a == key).unwrap(); bad[i+1] = value.into();
        assert!(xtask::launch::validate_network(Arch::Aarch64, &bad).is_err());
    }
    for nic in [NETWORK_DEVICE.trim_end_matches(",romfile=").to_owned(),
        format!("{NETWORK_DEVICE}efi-virtio.rom"), format!("{NETWORK_DEVICE},romfile=")] {
        let mut bad = args.clone(); *bad.last_mut().unwrap() = nic;
        assert!(xtask::launch::validate_network(Arch::Aarch64, &bad).is_err());
    }
    let contract = std::str::from_utf8(xtask::launch::network_contract_for(Arch::Aarch64)).unwrap();
    assert!(contract.starts_with("AluminOS trusted launch v3\n"));
    for clause in ["network-handoff=virtio-pci-cfg-idle-v1",
        "virtio-network-queues=never-initialized-before-kernel",
        "entropy=kvm-smccc-trng-host-crypto-no-seed-or-replay",
        "network-option-rom=explicitly-empty"] {
        assert!(contract.lines().any(|line| line == clause));
    }
    let pin = include_str!("../dependencies.txt").lines()
        .find_map(|line| line.strip_prefix("qemu_arm_network_binary=")).unwrap();
    assert_eq!(contract.lines().find_map(|line| line.strip_prefix("qemu-sha256=")), Some(pin));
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

#[test]
fn google_arm_has_separate_eight_gib_launch_without_weakening_existing_profiles() {
    let args = xtask::qemu_args_for_case(Arch::Aarch64, Path::new("/fat"),
        Path::new("/code"), Path::new("/vars"), ImageCase::BrowserGoogle);
    let memory = args.iter().position(|a| a == "-m").unwrap();
    assert_eq!(args[memory + 1], "8192M");
    assert!(xtask::launch::validate_network_for_case(Arch::Aarch64, ImageCase::BrowserGoogle, &args).is_ok());
    assert!(xtask::launch::validate_network(Arch::Aarch64, &args).is_err());
    assert!(xtask::launch::validate_base(Arch::Aarch64, &args).is_err());
    for case in [ImageCase::Network, ImageCase::Browser] {
        assert!(xtask::launch::validate_network_for_case(Arch::Aarch64, case, &args).is_err());
    }
    for changed in ["512M", "1024M", "8G", "8192M,slots=2"] {
        let mut bad=args.clone(); bad[memory+1]=changed.into();
        assert!(xtask::launch::validate_network_for_case(Arch::Aarch64, ImageCase::BrowserGoogle, &bad).is_err());
    }
    let nic = args.iter().position(|a| a == NETWORK_DEVICE).unwrap();
    for changed in [NETWORK_DEVICE.trim_end_matches(",romfile=").to_owned(),
        format!("{NETWORK_DEVICE}efi-virtio.rom"), format!("{NETWORK_DEVICE},romfile=")] {
        let mut bad=args.clone(); bad[nic]=changed;
        assert!(xtask::launch::validate_network_for_case(Arch::Aarch64, ImageCase::BrowserGoogle, &bad).is_err());
    }
    for arch in [Arch::Aarch64, Arch::X86_64] {
        for case in [ImageCase::Network, ImageCase::Browser, ImageCase::Display] {
            let normal=xtask::qemu_args_for_case(arch,Path::new("/fat"),Path::new("/code"),Path::new("/vars"),case);
            let index=normal.iter().position(|a|a=="-m").unwrap();assert_eq!(normal[index+1],"512M");
            if case.uses_network() {
                assert!(xtask::launch::validate_network_for_case(arch,case,&normal).is_ok());
                let mut oversized=normal;oversized[index+1]="1024M".into();
                assert!(xtask::launch::validate_network(arch,&oversized).is_err());
                assert!(xtask::launch::validate_network_for_case(arch,case,&oversized).is_err());
            } else {
                let mut oversized=normal;oversized[index+1]="1024M".into();
                assert!(xtask::launch::validate_base(arch,&oversized).is_err());
            }
        }
    }
    let x86=xtask::qemu_args_for_case(Arch::X86_64,Path::new("/fat"),Path::new("/code"),Path::new("/vars"),ImageCase::BrowserGoogle);
    assert!(xtask::launch::validate_network_for_case(Arch::X86_64,ImageCase::BrowserGoogle,&x86).is_ok());
    let index=x86.iter().position(|a|a=="-m").unwrap();assert_eq!(x86[index+1],"8192M");
    assert_eq!(xtask::launch::network_contract_for_case(Arch::X86_64,ImageCase::BrowserGoogle),include_bytes!("../../board/qemu-q35/google-launch-contract.txt"));
    for changed in ["512M","1024M","8G","8192M,slots=2"] {
        let mut bad=x86.clone();bad[index+1]=changed.into();
        assert!(xtask::launch::validate_network_for_case(Arch::X86_64,ImageCase::BrowserGoogle,&bad).is_err());
    }
    assert!(xtask::launch::validate_network_for_case(Arch::X86_64,ImageCase::Browser,&x86).is_err());
}

#[test]
fn google_v5_changes_only_version_and_memory_of_arm_network_contract() {
    let old=xtask::launch::network_contract_for(Arch::Aarch64);
    let google=xtask::launch::network_contract_for_case(Arch::Aarch64,ImageCase::BrowserGoogle);
    let expected=std::str::from_utf8(old).unwrap()
        .replacen("AluminOS trusted launch v3\n","AluminOS trusted launch v5\n",1)
        .replacen("memory=512MiB\n","memory=8192MiB\n",1);
    assert_eq!(google,expected.as_bytes());assert_ne!(old,google);
    for arch in [Arch::Aarch64,Arch::X86_64] {
        for case in [ImageCase::Network,ImageCase::Browser] {
            assert_eq!(xtask::launch::network_contract_for_case(arch,case),xtask::launch::network_contract_for(arch));
        }
    }
}

#[test]
fn smp_launch_is_explicit_arm_only_and_does_not_relax_old_contracts() {
    let path = Path::new("/fixture");
    let args = xtask::qemu_args_for_case(Arch::Aarch64,path,path,path,ImageCase::Smp);
    let memory = xtask::qemu_args_for_case(Arch::Aarch64,path,path,path,ImageCase::SmpMemory);
    assert_eq!(args,memory);
    let scheduler = xtask::qemu_args_for_case(Arch::Aarch64,path,path,path,ImageCase::SmpScheduler);
    assert_eq!(args,scheduler);
    let personality = xtask::qemu_args_for_case(Arch::Aarch64,path,path,path,ImageCase::SmpPersonality);
    assert_eq!(args,personality);
    let host = xtask::qemu_args_for_case(Arch::Aarch64,path,path,path,ImageCase::SmpHost);
    assert_eq!(args,host);
    assert!(xtask::launch::validate_base_for_case(Arch::Aarch64,ImageCase::SmpHost,&host).is_ok());
    assert!(xtask::launch::validate_base_for_case(Arch::Aarch64,ImageCase::SmpPersonality,&personality).is_ok());
    assert!(xtask::launch::validate_base_for_case(Arch::Aarch64,ImageCase::SmpScheduler,&scheduler).is_ok());
    assert!(xtask::launch::validate_base_for_case(Arch::Aarch64,ImageCase::SmpMemory,&memory).is_ok());
    assert!(xtask::launch::validate_base_for_case(Arch::Aarch64,ImageCase::Smp,&args).is_ok());
    assert!(xtask::launch::validate_base(Arch::Aarch64,&args).is_ok());
    assert!(xtask::launch::validate_base_for_case(Arch::Aarch64,ImageCase::Pass,&args).is_ok());
    assert!(xtask::launch::validate_base_for_case(Arch::X86_64,ImageCase::Smp,&args).is_err());
    let index=args.iter().position(|a|a=="-smp").unwrap()+1;
    for count in ["0","1","2","8","4,cores=2,threads=2"] {
        let mut bad=args.clone();bad[index]=count.into();
        assert!(xtask::launch::validate_base_for_case(Arch::Aarch64,ImageCase::Smp,&bad).is_err());
    }
    let mut bad=args.clone();bad.extend(["-smp".into(),"4".into()]);
    assert!(xtask::launch::validate_base_for_case(Arch::Aarch64,ImageCase::Smp,&bad).is_err());
    let original=std::str::from_utf8(xtask::launch::contract(Arch::Aarch64)).unwrap();
    let smp=std::str::from_utf8(xtask::launch::contract_for_case(Arch::Aarch64,ImageCase::Smp)).unwrap();
    assert_eq!(original.replace("cpus=4\n","cpus=4\n"),smp);
}

#[test]
fn foreign_smp_network_profile_has_explicit_memory_contract() {
    let p=Path::new("/fixture");
    for case in [ImageCase::SmpForeign,ImageCase::SmpHttpStress,ImageCase::SmpBrowserOwner,ImageCase::BrowserGoogleSmp,ImageCase::BrowserSpeedometerSmp] {
    let args=xtask::qemu_args_for_case(Arch::Aarch64,p,p,p,case);
    assert!(case.is_smp() && case.is_browser() && case.is_smp_browser());
    assert_ne!(case.is_runtime_benchmark(),case.is_diagnostic_browser());
    assert!(!ImageCase::ALL.contains(&case));
    assert!(xtask::launch::validate_network_for_case(Arch::Aarch64,case,&args).is_ok());
    for old in [ImageCase::Network] {
        assert!(xtask::launch::validate_network_for_case(Arch::Aarch64,old,&args).is_err());
    }
    let contract=xtask::launch::network_contract_for_case(Arch::Aarch64,case);
    let old=std::str::from_utf8(xtask::launch::network_contract_for_case(Arch::Aarch64,ImageCase::BrowserGoogle)).unwrap();
    assert_eq!(contract,old.replace("launch v5\n","launch v6\n").replace("cpus=4\n","cpus=4\n").as_bytes());
    for (option,bad) in [("-smp","1"),("-smp","8"),("-m","512M")] {
        let mut rejected=args.clone();let index=rejected.iter().position(|a|a==option).unwrap()+1;rejected[index]=bad.into();
        assert!(xtask::launch::validate_network_for_case(Arch::Aarch64,case,&rejected).is_err());
    }
    assert!(xtask::launch::validate_network_for_case(Arch::X86_64,case,&args).is_err());
    }
}

#[test]
fn x86_smp_is_closed_four_cpu_round_robin_tcg() {
    let path=Path::new("/owned");
    let args=xtask::qemu_args_for_case(Arch::X86_64,path,path,path,ImageCase::Smp);
    assert!(xtask::launch::validate_base_for_case(Arch::X86_64,ImageCase::Smp,&args).is_ok());
    assert!(xtask::launch::validate_base(Arch::X86_64,&args).is_err());
    for (option,value)in [("-smp","1"),("-smp","2"),("-smp","8"),("-accel","tcg"),("-accel","tcg,thread=multi"),("-cpu","host")] {
        let mut bad=args.clone();let i=bad.iter().position(|arg|arg==option).unwrap();bad[i+1]=value.into();
        assert!(xtask::launch::validate_base_for_case(Arch::X86_64,ImageCase::Smp,&bad).is_err());
    }
    for (option,value)in [("-smp","4"),("-accel","tcg,thread=single")] {
        let mut bad=args.clone();bad.extend([option.into(),value.into()]);
        assert!(xtask::launch::validate_base_for_case(Arch::X86_64,ImageCase::Smp,&bad).is_err());
    }
    for case in [ImageCase::SmpMemory,ImageCase::SmpScheduler,ImageCase::SmpRuntime] {
        let selected=xtask::qemu_args_for_case(Arch::X86_64,path,path,path,case);
        assert!(xtask::launch::validate_base_for_case(Arch::X86_64,case,&selected).is_ok());
        assert_eq!(xtask::launch::contract_for_case(Arch::X86_64,case),xtask::launch::contract_for_case(Arch::X86_64,ImageCase::Smp));
    }
    let contract=std::str::from_utf8(xtask::launch::contract_for_case(Arch::X86_64,ImageCase::Smp)).unwrap();
    assert!(contract.contains("cpus=4\naccel=tcg,thread=single\n"));
    let original=std::str::from_utf8(xtask::launch::contract(Arch::X86_64)).unwrap();
    assert!(original.contains("cpus=4\n"));
}

#[test]
fn preserved_x86_smp_browser_pins_four_cpu_network_closure() {
    let path=Path::new("/owned");
    let case=ImageCase::BrowserSmp;
    let args=xtask::qemu_args_for_case(Arch::X86_64,path,path,path,case);
    assert!(case.is_smp_browser()&&case.is_preserved_browser());
    assert_eq!(case.feature(),Some("test-browser-smp-probe"));
    assert!(!ImageCase::ALL.contains(&case));
    assert!(xtask::launch::validate_network_for_case(Arch::X86_64,case,&args).is_ok());
    assert!(xtask::launch::validate_network_for_case(Arch::X86_64,ImageCase::Browser,&args).is_err());
    let contract=std::str::from_utf8(xtask::launch::network_contract_for_case(Arch::X86_64,case)).unwrap();
    for clause in ["memory=8192MiB","cpus=4","accel=tcg,thread=single",
        "qemu-sha256=588251a9f278946869b9f74f7a65854c377f86021cf244fb9a389ed657ecb37c",
        "smp-admission=limine-mp-madt-exact-set"] {
        assert!(contract.lines().any(|line|line==clause));
    }
    for (option,value) in [("-smp","1"),("-smp","8"),("-accel","tcg,thread=multi"),
        ("-accel","tcg"),("-cpu",xtask::network::CPU),("-m","512M")] {
        let mut bad=args.clone();let i=bad.iter().position(|arg|arg==option).unwrap();bad[i+1]=value.into();
        assert!(xtask::launch::validate_network_for_case(Arch::X86_64,case,&bad).is_err(),"{option} {value}");
    }
    for (option,value) in [("-smp","4"),("-cpu",xtask::network::SMP_CPU),("-icount","auto")] {
        let mut bad=args.clone();bad.extend([option.into(),value.into()]);
        assert!(xtask::launch::validate_network_for_case(Arch::X86_64,case,&bad).is_err());
    }
}

#[test]
fn audio_launch_preserves_arm_contract_and_rejects_extra_backends_and_devices() {
    let args=xtask::qemu_args_for_case(Arch::Aarch64,Path::new("/target/audio/fat"),Path::new("/code"),Path::new("/vars"),ImageCase::Audio);
    assert!(xtask::launch::validate_base_for_case(Arch::Aarch64,ImageCase::Audio,&args).is_ok());
    assert!(xtask::launch::validate_base_for_case(Arch::X86_64,ImageCase::Audio,&args).is_err());
    for extra in [vec!["-audiodev","pa,id=evil"],vec!["-device","intel-hda"],vec!["-device","virtio-sound-pci,streams=1,audiodev=audio0,disable-legacy=on,disable-modern=off"]] {
        let mut bad=args.clone();bad.extend(extra.into_iter().map(str::to_owned));
        assert!(xtask::launch::validate_base_for_case(Arch::Aarch64,ImageCase::Audio,&bad).is_err());
    }
    let mut bad=args.clone();let at=bad.iter().position(|v|v=="-audiodev").unwrap();
    bad[at+1]="wav,id=audio0,path=/target/audio/audio.wav,out.frequency=8000".into();
    assert!(xtask::launch::validate_base_for_case(Arch::Aarch64,ImageCase::Audio,&bad).is_err());
}

#[test]
fn browser_audio_memory_is_explicit_and_profile_stays_closed() {
    for contract in [include_str!("../../board/qemu-virt/browser-audio-launch-contract.txt"),include_str!("../../board/qemu-virt/browser-audio-large-launch-contract.txt")] {
        let fields:std::collections::BTreeMap<_,_>=contract.lines().filter_map(|line|line.split_once('=')).collect();
        assert_eq!(fields["network-host-https-endpoint"],fields["fixture-endpoint"],"the frozen contract must declare the actual audio fixture endpoint consistently");
    }
    assert_eq!(xtask::launch::audio_memory_value("2048"),Ok("2048M"));
    assert_eq!(xtask::launch::audio_memory_value("8192"),Ok("8192M"));
    for value in ["0","512","4096","all","8192M",""] {assert!(xtask::launch::audio_memory_value(value).is_err());}
    let case=ImageCase::BrowserAudio;
    let args=xtask::qemu_args_for_case(Arch::Aarch64,Path::new("/target/audio/fat"),Path::new("/code"),Path::new("/vars"),case);
    assert!(xtask::launch::validate_network_for_case(Arch::Aarch64,case,&args).is_ok());
    for extra in [vec!["-device","intel-hda"],vec!["-audiodev","pa,id=other"],vec!["-netdev","tap,id=other"]] {
        let mut bad=args.clone();bad.extend(extra.into_iter().map(str::to_owned));
        assert!(xtask::launch::validate_network_for_case(Arch::Aarch64,case,&bad).is_err());
    }
    assert!(xtask::launch::validate_network_for_case(Arch::X86_64,case,&args).is_err());
}

#[test]
fn qemu_spawn_rejects_single_cpu_before_starting_a_process() {
    use std::{process::Command,time::Duration,io::ErrorKind};
    for args in [vec!["-smp","1"],vec!["-smp","0"],vec!["-smp","4","-smp","1"],vec![]] {
        let mut command=Command::new("/missing/qemu-system-x86_64");command.args(args);
        match xtask::run_bounded(&mut command,Duration::from_secs(1)) {
            Err(error)=>assert_eq!(error.kind(),ErrorKind::InvalidInput),
            Ok(_)=>panic!("unqualified QEMU launched"),
        }
        match xtask::qmp::run_qmp(&mut command,Duration::from_secs(1),Path::new("/missing/qmp.log")) {
            Err(error)=>assert_eq!(error.kind(),ErrorKind::InvalidInput),
            Ok(_)=>panic!("unqualified QMP launch"),
        }
    }
    assert!(xtask::require_smp_launch(&["-smp".into(),"4".into()]).is_ok());
}

#[test]
fn every_default_launch_exposes_multiple_cpus() {
    let path = Path::new("/owned/fat");
    for arch in [Arch::Aarch64, Arch::X86_64] {
        for case in ImageCase::ALL {
            let args = xtask::qemu_args_for_case(arch, path, path, path, case);
            assert!(xtask::require_smp_launch(&args).is_ok(), "{arch:?} {case:?}");
        }
    }
}
