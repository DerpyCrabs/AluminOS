//! Pure Linux x86_64 SysV ABI initial stack and auxiliary vector (auxv) builder.

use alloc::vec::Vec;

pub const AT_NULL: u64 = 0;
pub const AT_PHDR: u64 = 3;
pub const AT_PHENT: u64 = 4;
pub const AT_PHNUM: u64 = 5;
pub const AT_PAGESZ: u64 = 6;
pub const AT_BASE: u64 = 7;
pub const AT_FLAGS: u64 = 8;
pub const AT_ENTRY: u64 = 9;
pub const AT_UID: u64 = 11;
pub const AT_EUID: u64 = 12;
pub const AT_GID: u64 = 13;
pub const AT_EGID: u64 = 14;
pub const AT_PLATFORM: u64 = 15;
pub const AT_HWCAP: u64 = 16;
pub const AT_CLKTCK: u64 = 17;
pub const AT_SECURE: u64 = 23;
pub const AT_RANDOM: u64 = 25;
pub const AT_HWCAP2: u64 = 26;
pub const AT_EXECFN: u64 = 31;
pub const AT_SYSINFO_EHDR: u64 = 33;
pub const VDSO: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/vdso.so"));
const _: () = assert!(VDSO.len() <= 4096);

#[derive(Clone, Debug)]
pub struct InitialStackSpec<'a> {
    pub stack_top: u64,
    pub argv: &'a [&'a str],
    pub envp: &'a [&'a str],
    pub execfn: &'a str,
    pub phdr: u64,
    pub phent: u64,
    pub phnum: u64,
    pub entry: u64,
    pub interp_base: u64,
    pub random_bytes: [u8; 16],
    pub hwcap: u64,
    pub vdso: u64,
}

#[derive(Clone, Debug)]
pub struct BuiltStack {
    /// Initial `RSP` value (16-byte aligned as required at `_start`).
    pub initial_sp: u64,
    /// Exact bytes to copy at `[initial_sp .. initial_sp + bytes.len()]`.
    pub bytes: Vec<u8>,
}

/// Build the Linux x86_64 initial process stack image below `spec.stack_top`.
/// Layout from low address (`initial_sp`) to high address (`stack_top`):
/// - `argc` (u64)
/// - `argv[0..argc]`, `0`
/// - `envp[0..envc]`, `0`
/// - `auxv` `(key, val)` pairs terminated by `(AT_NULL, 0)`
/// - padding
/// - 16 random bytes (`AT_RANDOM`), `"x86_64\0"` (`AT_PLATFORM`), `execfn\0`, env strings, argv strings.
pub fn build_initial_stack(spec: &InitialStackSpec<'_>) -> Option<BuiltStack> {
    let mut stack = crate::levm_ffi::stack(spec)?;
    // Grow the table downward so pointers into the string area stay valid.
    let start = (3 + spec.argv.len() + spec.envp.len()) * 8;
    stack.initial_sp = stack.initial_sp.checked_sub(16)?;
    stack.bytes.splice(start..start, AT_SYSINFO_EHDR.to_le_bytes().into_iter()
        .chain(spec.vdso.to_le_bytes()));
    Some(stack)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stack_alignment_and_layout() {
        let spec = InitialStackSpec {
            stack_top: 0x0000_0400_1000_0000,
            argv: &["/native/linux/bin/rg", "-c", "foo"],
            envp: &["PATH=/native/linux/bin", "TERM=xterm-256color"],
            execfn: "/native/linux/bin/rg",
            phdr: 0x0000_0400_0100_0040,
            phent: 56,
            phnum: 12,
            entry: 0x0000_0400_0100_5000,
            interp_base: 0x0000_0400_0200_0000,
            random_bytes: [0x11; 16],
            hwcap: 0x178bfbff,
            vdso: 0x4000,
        };
        let built = build_initial_stack(&spec).expect("built");
        assert_eq!(built.initial_sp % 16, 0);
        let read_u64 = |idx: usize| {
            let off = idx * 8;
            u64::from_le_bytes(built.bytes[off..off + 8].try_into().unwrap())
        };
        assert_eq!(read_u64(0), 3); // argc
        let argv0_va = read_u64(1);
        let argv0_off = (argv0_va - built.initial_sp) as usize;
        assert_eq!(
            &built.bytes[argv0_off..argv0_off + 20],
            b"/native/linux/bin/rg"
        );
        assert_eq!(built.bytes[argv0_off + 20], 0);
        assert_eq!(read_u64(4), 0); // argv NULL
        assert_eq!(read_u64(7), 0); // envp NULL
        assert_eq!(read_u64(10), AT_PHDR);
        assert_eq!(read_u64(11), spec.phdr);
        let random = (read_u64(41) - built.initial_sp) as usize;
        assert_eq!(read_u64(40), AT_RANDOM);
        assert_eq!(&built.bytes[random..random + 16], &spec.random_bytes);
        assert_eq!(read_u64(8), AT_SYSINFO_EHDR);
        assert_eq!(read_u64(9), spec.vdso);
        assert_eq!(read_u64(44), AT_NULL);
        assert!(build_initial_stack(&InitialStackSpec { stack_top: 64, ..spec }).is_none());
    }
}
