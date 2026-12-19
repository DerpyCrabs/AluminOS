//! Boot modules for the system image assembled on each runner.
use crate::Arch;

pub const X86_ROM_SNAPSHOT: &str = include_str!("../../toolchains/qemu/slirp/rom-snapshot.py");

pub fn system_contract(arch: Arch) -> &'static [u8] {
    match arch {
        Arch::Aarch64 => include_bytes!("../../board/qemu-virt/system-launch-contract.txt"),
        Arch::X86_64 => include_bytes!("../../board/qemu-q35/system-launch-contract.txt"),
    }
}
