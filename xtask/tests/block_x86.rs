use std::path::Path;
use xtask::Arch;

#[test]
fn x86_handoff_authenticates_its_own_firmware_source() {
    let real = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let shadow = real.join(format!(
        "target/x86-block-source-test/{}",
        std::process::id()
    ));
    for name in [
        "toolchains/firmware/evidence/binding-source/OvmfPkg/VirtioBlkDxe/VirtioBlk.c",
        "toolchains/firmware/arm/qemu-evidence/source/hw/block/virtio-blk.c",
    ] {
        let target = shadow.join(name);
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::fs::copy(real.join(name), target).unwrap();
    }
    xtask::block::authenticate_sources_for_arch(&shadow, Arch::X86_64).unwrap();
    // An ARM excerpt must not stand in for missing x86 firmware provenance.
    assert!(xtask::block::authenticate_sources_for_arch(&shadow, Arch::Aarch64).is_err());
    let path =
        shadow.join("toolchains/firmware/evidence/binding-source/OvmfPkg/VirtioBlkDxe/VirtioBlk.c");
    std::fs::write(&path, b"changed firmware reset").unwrap();
    assert!(xtask::block::authenticate_sources_for_arch(&shadow, Arch::X86_64).is_err());
}
