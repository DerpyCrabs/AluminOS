#![allow(unsafe_code)]

use crate::abi::ERANGE;
use crate::auxv::{BuiltStack, InitialStackSpec};
use crate::elf::{ElfImage, ElfSectionTableInfo};
use alloc::{string::String, vec, vec::Vec};

mod ffi {
    include!(concat!(env!("OUT_DIR"), "/linux_elf_vm_ffi.rs"));
}

macro_rules! call {
    ($function:ident($($arg:expr),* $(,)?)) => {{
        // SAFETY: Each call borrows live inputs and distinct writable outputs
        // with lengths from their slices. No pointer is retained on return.
        unsafe { ffi::$function($($arg),*) }
    }};
}

fn bytes(data: &[u8]) -> ffi::LevmBytes {
    ffi::LevmBytes {
        data: data.as_ptr(),
        len: data.len(),
    }
}

fn buffer(dst: &mut [u8]) -> ffi::LevmBuffer {
    ffi::LevmBuffer {
        data: dst.as_mut_ptr(),
        capacity: dst.len(),
        len: 0,
    }
}

// ERANGE returns the exact size without writing a partial result.
fn output(capacity: usize, mut write: impl FnMut(&mut ffi::LevmBuffer) -> i64) -> Option<Vec<u8>> {
    let mut dst = vec![0; capacity];
    let mut out = buffer(&mut dst);
    let mut status = write(&mut out);
    if status == ERANGE {
        dst.resize(out.len, 0);
        out = buffer(&mut dst);
        status = write(&mut out);
    }
    if status != 0 || out.len > dst.len() {
        return None;
    }
    dst.truncate(out.len);
    Some(dst)
}

pub(crate) fn elf(
    prefix: &[u8],
    file_len: u64,
) -> Result<(ffi::LevmImage, Vec<ffi::LevmSegment>), i64> {
    let mut image = ffi::LevmImage::default();
    let mut segments = vec![ffi::LevmSegment::default(); 4];
    // Header inspection leaves TLS validation to the template consumer.
    let parse = |image: &mut ffi::LevmImage, dst: &mut [ffi::LevmSegment]| {
        call!(levm_elf(
            bytes(prefix),
            file_len,
            false,
            image,
            dst.as_mut_ptr(),
            dst.len()
        ))
    };
    let mut status = parse(&mut image, &mut segments);
    if status == ERANGE {
        segments.resize(image.count, ffi::LevmSegment::default());
        status = parse(&mut image, &mut segments);
    }
    if status != 0 {
        return Err(status);
    }
    segments.truncate(image.count);
    Ok((image, segments))
}

pub(crate) fn relocate(img: &ElfImage, base: u64) -> ffi::LevmRuntime {
    let summary = ffi::LevmImage {
        e_type: img.header.e_type,
        entry: img.header.e_entry,
        min_vaddr: img.min_vaddr,
        phdr: img.phdr_vaddr.unwrap_or_default(),
        has_phdr: img.phdr_vaddr.is_some(),
        ..Default::default()
    };
    ffi::levm_relocate(summary, base)
}

pub(crate) fn sections(prefix: &[u8]) -> Option<ffi::LevmSections> {
    let mut out = ffi::LevmSections::default();
    call!(levm_sections(bytes(prefix), &mut out)).then_some(out)
}

pub(crate) fn symbols(table: &[u8], info: ElfSectionTableInfo) -> Option<ffi::LevmSymbols> {
    let header = ffi::LevmSections {
        offset: info.e_shoff,
        stride: info.e_shentsize,
        count: info.e_shnum,
    };
    let mut out = ffi::LevmSymbols::default();
    call!(levm_symbols(bytes(table), header, &mut out)).then_some(out)
}

pub(crate) fn lookup(sym: &[u8], names: &[u8], stride: usize, key: &[u8]) -> Option<u64> {
    let addr = call!(levm_lookup(bytes(sym), bytes(names), stride, bytes(key)));
    (addr != 0).then_some(addr)
}

pub(crate) fn stack(spec: &InitialStackSpec<'_>) -> Option<BuiltStack> {
    let strings = |items: &[&str]| {
        items
            .iter()
            .map(|s| bytes(s.as_bytes()))
            .collect::<Vec<_>>()
    };
    let argv = strings(spec.argv);
    let envp = strings(spec.envp);
    let input = ffi::LevmStack {
        top: spec.stack_top,
        argv: argv.as_ptr(),
        argc: argv.len(),
        envp: envp.as_ptr(),
        envc: envp.len(),
        execfn: bytes(spec.execfn.as_bytes()),
        phdr: spec.phdr,
        phent: spec.phent,
        phnum: spec.phnum,
        entry: spec.entry,
        interp_base: spec.interp_base,
        random: spec.random_bytes,
        hwcap: spec.hwcap,
    };
    let mut initial_sp = 0;
    let bytes = output(0, |out| call!(levm_stack(input, out, &mut initial_sp)))?;
    Some(BuiltStack { initial_sp, bytes })
}

pub(crate) fn resolve(base: &str, raw: &str) -> String {
    let path = output(base.len() + raw.len() + 2, |out| {
        call!(levm_resolve(
            bytes(base.as_bytes()),
            bytes(raw.as_bytes()),
            core::ptr::null(),
            0,
            true,
            out
        ))
    })
    .expect("Linux path normalization failed");
    String::from_utf8(path).expect("invalid normalized path")
}

pub(crate) fn rewrite(path: &str, overlay: bool) -> Option<String> {
    let dst = output(0, |out| {
        call!(levm_rewrite(bytes(path.as_bytes()), overlay, out))
    })?;
    String::from_utf8(dst).ok()
}

pub(crate) fn classify(path: &str) -> ffi::LevmVirtual {
    call!(levm_classify(bytes(path.as_bytes())))
}

pub(crate) fn uname() -> ffi::LinuxUtsname {
    let mut out = ffi::LinuxUtsname {
        sysname: [0; 65],
        nodename: [0; 65],
        release: [0; 65],
        version: [0; 65],
        machine: [0; 65],
        domainname: [0; 65],
    };
    ffi::levm_uname(&mut out);
    out
}

pub(crate) fn dirent(dst: &mut [u8], ino: u64, off: i64, ty: u8, name: &[u8]) -> Option<usize> {
    let mut out = buffer(dst);
    let status = call!(levm_dirent(ino, off, ty, bytes(name), &mut out));
    (status == 0).then_some(out.len)
}

pub(crate) fn dns_query(packet: &[u8]) -> Option<(ffi::LevmQuestion, String)> {
    let mut q = ffi::LevmQuestion::default();
    let name = output(0, |out| call!(levm_dns_query(bytes(packet), &mut q, out)))?;
    Some((q, String::from_utf8(name).ok()?))
}

pub(crate) fn dns_response(
    query: &[u8],
    end: usize,
    ty: u16,
    ips: &[[u8; 4]],
    nx: bool,
) -> Vec<u8> {
    output(0, |out| {
        call!(levm_dns_response(
            bytes(query),
            end,
            ty,
            bytes(ips.as_flattened()),
            nx,
            out
        ))
    })
    .expect("Linux DNS response encoding failed")
}
