use std::path::Path;
use xtask::{Arch, ImageCase, launch, qemu_args_for_case};

#[test]
fn x86_block_uses_q35_contract_and_keeps_boot_disk_unclaimed() {
    for (case, mode) in [
        (ImageCase::Block, "block-mode=read-write"),
        (ImageCase::BlockReadOnly, "block-mode=read-only"),
        (ImageCase::BlockShortUsed, "block-fault=injected-observed-short-used"),
        (ImageCase::BlockBadId, "block-fault=injected-observed-bad-used-id"),
        (ImageCase::BlockTimeout, "block-fault=injected-observed-timeout"),
    ] {
        let args = qemu_args_for_case(Arch::X86_64, Path::new("/own/fat"),
            Path::new("/own/code"), Path::new("/own/vars"), case);
        launch::validate_base_for_case(Arch::X86_64, case, &args).unwrap();
        let contract = std::str::from_utf8(launch::contract_for_case(Arch::X86_64, case)).unwrap();
        for field in ["board=qemu-q35-8.2", "block-boot1001=read-only-unclaimed",
            "block-handoff=virtio-pci-cfg-ebs-reset-v1", mode] {
            assert!(contract.lines().any(|line| line == field), "missing {field}");
        }
        assert!(!contract.contains("aavmf") && !contract.contains("qemu-virt-"));
        assert_ne!(launch::contract_for_case(Arch::Aarch64, case), contract.as_bytes());
        assert!(!ImageCase::ALL.contains(&case));
        for (before, after) in [("512M", "8192M"), ("4", "1"),
            (xtask::block::DEVICE, "virtio-blk-pci,drive=native_block")] {
            let mut bad = args.clone();
            let i = bad.iter().position(|v| v == before).unwrap(); bad[i] = after.into();
            assert!(launch::validate_base_for_case(Arch::X86_64, case, &bad).is_err());
        }
        let mut bad = args.clone();
        let i = bad.iter().position(|v| v.contains("file=fat:ro:")).unwrap();
        bad[i] = bad[i].replace("readonly=on", "readonly=off");
        assert!(launch::validate_base_for_case(Arch::X86_64, case, &bad).is_err());
        assert!(launch::validate_base_for_case(Arch::Aarch64, case, &args).is_err());
    }
}

#[test]
fn x86_handoff_authenticates_its_own_firmware_source() {
    let real=Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let shadow=real.join(format!("target/x86-block-source-test/{}",std::process::id()));
    for name in [
        "toolchains/firmware/evidence/binding-source/OvmfPkg/VirtioBlkDxe/VirtioBlk.c",
        "toolchains/firmware/arm/qemu-evidence/source/hw/block/virtio-blk.c",
    ] {
        let target=shadow.join(name);std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::fs::copy(real.join(name),target).unwrap();
    }
    xtask::block::authenticate_sources_for_arch(&shadow,Arch::X86_64).unwrap();
    // An ARM excerpt must not stand in for missing x86 firmware provenance.
    assert!(xtask::block::authenticate_sources_for_arch(&shadow,Arch::Aarch64).is_err());
    let path=shadow.join("toolchains/firmware/evidence/binding-source/OvmfPkg/VirtioBlkDxe/VirtioBlk.c");
    std::fs::write(&path,b"changed firmware reset").unwrap();
    assert!(xtask::block::authenticate_sources_for_arch(&shadow,Arch::X86_64).is_err());
}

#[test]
fn x86_block_c_program_requires_both_launch_contracts() {
    for case in [ImageCase::BrowserExt4,ImageCase::ProfileExt4,ImageCase::CxxExt4,ImageCase::GitExt4]{
    let args=qemu_args_for_case(Arch::X86_64,Path::new("/own/fat"),Path::new("/own/code"),Path::new("/own/vars"),case);
    launch::validate_network_for_case(Arch::X86_64,case,&args).unwrap();
    let contract=std::str::from_utf8(launch::network_contract_for_case(Arch::X86_64,case)).unwrap();
    assert!(contract.contains("block-handoff=virtio-pci-cfg-ebs-reset-v1"));
    assert!(contract.contains("block-mode=read-write"));
    assert!(args.windows(2).any(|pair|pair==["-cpu",xtask::network::SMP_CPU]));
    assert!(contract.contains("tcg-tsc-deadline-smp=on"));
    assert!(case.uses_smp_qemu());
    assert!(!case.block_read_only());
    assert!(case.is_block()&&case.uses_network()&&case.uses_display());
    assert!(contract.contains(if case==ImageCase::BrowserExt4{"memory=8192MiB"}else{"memory=1024MiB"}));
    for changed in ["readonly=on", "cache=unsafe", "file=/other.raw"] {
        let mut bad=args.clone();
        let i=bad.iter().position(|v|v.starts_with("if=none,id=native_block,")).unwrap();
        bad[i]=match changed {
            "readonly=on"=>bad[i].replace("readonly=off",changed),
            "cache=unsafe"=>bad[i].replace("cache=directsync",changed),
            _=>bad[i].replace("file=/own/block-test.raw",changed),
        };
        assert!(launch::validate_network_for_case(Arch::X86_64,case,&bad).is_err());
    }
    let mut missing=args.clone();let i=missing.iter().position(|v|v==xtask::block::DEVICE).unwrap();missing.drain(i-1..=i);
    assert!(launch::validate_network_for_case(Arch::X86_64,case,&missing).is_err());
    let mut doubled=args.clone();doubled.extend(["-device".into(),xtask::block::DEVICE.into()]);
    assert!(launch::validate_network_for_case(Arch::X86_64,case,&doubled).is_err());
    assert!(launch::validate_network_for_case(Arch::Aarch64,case,&args).is_err());
    }
}
