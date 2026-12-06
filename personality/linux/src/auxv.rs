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
    let top = spec.stack_top & !15;
    let mut cursor = top;
    let mut tail_chunks: Vec<(u64, Vec<u8>)> = Vec::new();

    let push_bytes = |cursor: &mut u64, chunks: &mut Vec<(u64, Vec<u8>)>, data: &[u8]| -> Option<u64> {
        let next = cursor.checked_sub(data.len() as u64)?;
        *cursor = next;
        chunks.push((next, data.to_vec()));
        Some(next)
    };
    let push_cstr = |cursor: &mut u64, chunks: &mut Vec<(u64, Vec<u8>)>, s: &str| -> Option<u64> {
        let mut v = Vec::with_capacity(s.len() + 1);
        v.extend_from_slice(s.as_bytes());
        v.push(0);
        push_bytes(cursor, chunks, &v)
    };

    let platform_va = push_cstr(&mut cursor, &mut tail_chunks, "x86_64")?;
    let execfn_va = push_cstr(&mut cursor, &mut tail_chunks, spec.execfn)?;

    let mut env_vas = Vec::with_capacity(spec.envp.len());
    for &e in spec.envp.iter().rev() {
        env_vas.push(push_cstr(&mut cursor, &mut tail_chunks, e)?);
    }
    env_vas.reverse();

    let mut arg_vas = Vec::with_capacity(spec.argv.len());
    for &a in spec.argv.iter().rev() {
        arg_vas.push(push_cstr(&mut cursor, &mut tail_chunks, a)?);
    }
    arg_vas.reverse();

    cursor &= !15;
    let random_va = push_bytes(&mut cursor, &mut tail_chunks, &spec.random_bytes)?;

    let auxv: [(u64, u64); 17] = [
        (AT_PHDR, spec.phdr),
        (AT_PHENT, spec.phent),
        (AT_PHNUM, spec.phnum),
        (AT_PAGESZ, 4096),
        (AT_BASE, spec.interp_base),
        (AT_FLAGS, 0),
        (AT_ENTRY, spec.entry),
        (AT_UID, 1000),
        (AT_EUID, 1000),
        (AT_GID, 1000),
        (AT_EGID, 1000),
        (AT_PLATFORM, platform_va),
        (AT_HWCAP, spec.hwcap),
        (AT_CLKTCK, 100),
        (AT_SECURE, 0),
        (AT_RANDOM, random_va),
        (AT_EXECFN, execfn_va),
    ];

    // Count total u64 words in the lower table:
    // 1 (argc) + argv + 1 (NULL) + envp + 1 (NULL) + auxv.len()*2 + 2 (AT_NULL, 0)
    let word_count = 1 + arg_vas.len() + 1 + env_vas.len() + 1 + auxv.len() * 2 + 2;
    let table_bytes = (word_count as u64).checked_mul(8)?;
    let mut initial_sp = cursor.checked_sub(table_bytes)?;
    initial_sp &= !15;

    let total_len = usize::try_from(top.checked_sub(initial_sp)?).ok()?;
    let mut bytes = alloc::vec![0u8; total_len];

    let mut pos = 0usize;
    let mut write_u64 = |val: u64| {
        bytes[pos..pos + 8].copy_from_slice(&val.to_le_bytes());
        pos += 8;
    };

    write_u64(arg_vas.len() as u64);
    for va in arg_vas {
        write_u64(va);
    }
    write_u64(0);
    for va in env_vas {
        write_u64(va);
    }
    write_u64(0);
    for (k, v) in auxv {
        write_u64(k);
        write_u64(v);
    }
    write_u64(AT_NULL);
    write_u64(0);

    for (va, chunk) in tail_chunks {
        let off = usize::try_from(va.checked_sub(initial_sp)?).ok()?;
        bytes[off..off + chunk.len()].copy_from_slice(&chunk);
    }

    Some(BuiltStack { initial_sp, bytes })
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
        assert_eq!(read_u64(8), AT_PHDR);
        assert_eq!(read_u64(9), spec.phdr);
    }
}
