use std::path::Path;
use xtask::{Arch,ImageCase,boot_disk::replace_boot_devices};
#[test]
fn one_gpt_device_replaces_both_old_storage_inputs(){
    for (arch,case) in [(Arch::X86_64,ImageCase::Ext4Namespace),(Arch::Aarch64,ImageCase::Ext4Namespace),(Arch::X86_64,ImageCase::ProfileExt4),(Arch::X86_64,ImageCase::CxxExt4),(Arch::X86_64,ImageCase::GitExt4),(Arch::X86_64,ImageCase::BrowserExt4)]{
        let fat=Path::new("/run/fat");let volume=Path::new("/run/block-test.raw");let disk=Path::new("/run/boot-disk.raw");
        let args=xtask::qemu_args_for_case(arch,fat,Path::new("/code.fd"),Path::new("/vars.fd"),case);
        let output=replace_boot_devices(arch,fat,volume,disk,&args).unwrap();
        assert!(!output.iter().any(|s|s.contains("fat:ro:")||s.contains("drive=esp")||s.contains("block-test.raw")));
        assert_eq!(output.iter().filter(|s|s.contains("file=/run/boot-disk.raw")).count(),1);
        assert!(output.contains(&xtask::block::DEVICE.into()));
        assert!(output.windows(2).any(|p|p==["-smp","4"]));
        let mut duplicate=args.clone();duplicate.extend(["-drive".into(),xtask::block::drive(volume,false)]);
        assert!(replace_boot_devices(arch,fat,volume,disk,&duplicate).is_err());
        assert!(replace_boot_devices(arch,fat,volume,Path::new("/run/a,b"),&args).is_err());
    }
}
