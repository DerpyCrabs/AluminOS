//! Pure ELF64 parser and virtual-memory load planner (ET_EXEC and ET_DYN).

use crate::levm_ffi;
use alloc::{string::String, vec::Vec};

pub const ELF_MAGIC: [u8; 4] = *b"\x7fELF";
pub const ELFCLASS64: u8 = 2;
pub const ELFDATA2LSB: u8 = 1;
pub const EV_CURRENT: u8 = 1;

pub const ET_EXEC: u16 = 2;
pub const ET_DYN: u16 = 3;
pub const EM_X86_64: u16 = 62;
pub const EM_AARCH64: u16 = 183;

pub const PT_NULL: u32 = 0;
pub const PT_LOAD: u32 = 1;
pub const PT_DYNAMIC: u32 = 2;
pub const PT_INTERP: u32 = 3;
pub const PT_NOTE: u32 = 4;
pub const PT_PHDR: u32 = 6;
pub const PT_TLS: u32 = 7;
pub const PT_GNU_EH_FRAME: u32 = 0x6474_e550;
pub const PT_GNU_STACK: u32 = 0x6474_e551;
pub const PT_GNU_RELRO: u32 = 0x6474_e552;

pub const PF_X: u32 = 1;
pub const PF_W: u32 = 2;
pub const PF_R: u32 = 4;

pub const PAGE_SIZE: u64 = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ElfError {
    Truncated,
    BadMagic,
    UnsupportedClass,
    UnsupportedEndian,
    UnsupportedMachine,
    UnsupportedType,
    InvalidProgramHeaders,
    NoLoadSegments,
    SegmentOutOfBounds,
    InvalidInterp,
    Overflow,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Elf64Header {
    pub e_type: u16,
    pub e_machine: u16,
    pub e_entry: u64,
    pub e_phoff: u64,
    pub e_phentsize: u16,
    pub e_phnum: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Elf64Phdr {
    pub p_type: u32,
    pub p_flags: u32,
    pub p_offset: u64,
    pub p_vaddr: u64,
    pub p_paddr: u64,
    pub p_filesz: u64,
    pub p_memsz: u64,
    pub p_align: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LoadSegment {
    /// Original PT_LOAD vaddr (relative to 0 for ET_DYN, absolute for ET_EXEC).
    pub vaddr: u64,
    /// Page-aligned virtual start (`vaddr & !0xfff`).
    pub map_start: u64,
    /// Page-aligned virtual end (`align_up(vaddr + memsz, 4096)`).
    pub map_end: u64,
    /// Byte offset inside the ELF file where `p_filesz` bytes begin.
    pub file_offset: u64,
    pub file_size: u64,
    pub mem_size: u64,
    pub flags: u32,
    pub align: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ElfImage {
    pub header: Elf64Header,
    pub segments: Vec<LoadSegment>,
    pub interp: Option<String>,
    /// Minimum page-aligned vaddr across all PT_LOAD segments.
    pub min_vaddr: u64,
    /// Maximum page-aligned vaddr end across all PT_LOAD segments.
    pub max_vaddr: u64,
    /// Total virtual span (`max_vaddr - min_vaddr`), page-aligned.
    pub total_span: u64,
    /// Virtual address of the program header table (relative to load_bias), if mapped.
    pub phdr_vaddr: Option<u64>,
    pub stack_executable: bool,
    pub dynamic_vaddr: Option<u64>,
}

pub const fn align_down(val: u64, align: u64) -> u64 {
    val & !(align - 1)
}

pub const fn align_up(val: u64, align: u64) -> Option<u64> {
    match val.checked_add(align - 1) {
        Some(v) => Some(v & !(align - 1)),
        None => None,
    }
}

impl ElfImage {
    pub fn parse(bytes: &[u8]) -> Result<Self, ElfError> {
        Self::parse_streaming(bytes, bytes.len() as u64)
    }

    /// Parse ELF64 headers and program headers from an initial header prefix
    /// (`hdr_bytes`, e.g. the first 64 KiB of the file), validating `PT_LOAD`
    /// segment bounds against `full_file_len` so large binaries (100+ MiB) can
    /// be streamed directly into virtual memory without buffering the entire
    /// file in the kernel heap.
    pub fn parse_streaming(bytes: &[u8], full_file_len: u64) -> Result<Self, ElfError> {
        let (img, loads) = levm_ffi::elf(bytes, full_file_len).map_err(|status| match status {
            1 => ElfError::Truncated,
            2 => ElfError::BadMagic,
            3 => ElfError::UnsupportedClass,
            4 => ElfError::UnsupportedEndian,
            5 => ElfError::UnsupportedMachine,
            6 => ElfError::UnsupportedType,
            7 => ElfError::InvalidProgramHeaders,
            8 => ElfError::NoLoadSegments,
            9 => ElfError::SegmentOutOfBounds,
            10 => ElfError::InvalidInterp,
            // The public error set also uses Overflow for exhausted capacity.
            _ => ElfError::Overflow,
        })?;
        let interp = if img.interp_len == 0 {
            None
        } else {
            let name = bytes
                .get(img.interp_offset..)
                .and_then(|tail| tail.get(..img.interp_len))
                .ok_or(ElfError::InvalidInterp)?;
            let name = core::str::from_utf8(name).map_err(|_| ElfError::InvalidInterp)?;
            Some(String::from(name))
        };
        let segments = loads
            .into_iter()
            .map(|load| LoadSegment {
                vaddr: load.vaddr,
                map_start: load.map_start,
                map_end: load.map_end,
                file_offset: load.file_offset,
                file_size: load.file_size,
                mem_size: load.mem_size,
                flags: load.flags,
                align: load.align,
            })
            .collect();
        Ok(Self {
            header: Elf64Header {
                e_type: img.e_type,
                e_machine: img.machine,
                e_entry: img.entry,
                e_phoff: img.phoff,
                e_phentsize: img.phentsize,
                e_phnum: img.phnum,
            },
            segments,
            interp,
            min_vaddr: img.min_vaddr,
            max_vaddr: img.max_vaddr,
            total_span: img.span,
            phdr_vaddr: img.has_phdr.then_some(img.phdr),
            stack_executable: img.stack_exec,
            dynamic_vaddr: img.has_dynamic.then_some(img.dynamic),
        })
    }

    /// True if the image is a PIE / shared object (`ET_DYN`) that can be relocated
    /// to any page-aligned base address (`load_bias = mapped_base - min_vaddr`).
    pub fn is_pie(&self) -> bool {
        levm_ffi::relocate(self, self.min_vaddr).pie
    }

    /// Given the actual mapped base address for `min_vaddr`, compute the `load_bias`
    /// added to every ELF virtual address (`vaddr + load_bias`).
    pub fn load_bias(&self, mapped_base: u64) -> Option<u64> {
        let runtime = levm_ffi::relocate(self, mapped_base);
        runtime.has_bias.then_some(runtime.bias)
    }

    pub fn runtime_entry(&self, mapped_base: u64) -> Option<u64> {
        let runtime = levm_ffi::relocate(self, mapped_base);
        runtime.has_entry.then_some(runtime.entry)
    }

    pub fn runtime_phdr(&self, mapped_base: u64) -> Option<u64> {
        let runtime = levm_ffi::relocate(self, mapped_base);
        runtime.has_phdr.then_some(runtime.phdr)
    }
}

pub const SHT_DYNSYM: u32 = 11;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ElfSectionTableInfo {
    pub e_shoff: u64,
    pub e_shentsize: u16,
    pub e_shnum: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ElfDynsymLocations {
    pub sym_off: u64,
    pub sym_size: u64,
    pub sym_entsize: u64,
    pub str_off: u64,
    pub str_size: u64,
}

/// Extract section header table location from the first 64 bytes of an ELF64 image.
pub fn parse_section_table_info(ehdr: &[u8]) -> Option<ElfSectionTableInfo> {
    let table = levm_ffi::sections(ehdr)?;
    Some(ElfSectionTableInfo {
        e_shoff: table.offset,
        e_shentsize: table.stride,
        e_shnum: table.count,
    })
}

/// Locate `.dynsym` (`SHT_DYNSYM`) and its linked `.dynstr` section from raw section header bytes.
pub fn find_dynsym_sections(shdrs: &[u8], info: ElfSectionTableInfo) -> Option<ElfDynsymLocations> {
    let symbols = levm_ffi::symbols(shdrs, info)?;
    Some(ElfDynsymLocations {
        sym_off: symbols.sym_off,
        sym_size: symbols.sym_size,
        sym_entsize: symbols.stride,
        str_off: symbols.str_off,
        str_size: symbols.str_size,
    })
}

/// Find the virtual address (`st_value`) of a defined (`st_shndx != 0`) symbol in `.dynsym`.
pub fn find_defined_dynsym_vaddr(
    dynsym: &[u8],
    dynstr: &[u8],
    entsize: usize,
    target_name: &[u8],
) -> Option<u64> {
    levm_ffi::lookup(dynsym, dynstr, entsize, target_name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    fn make_minimal_elf(e_type: u16, base_va: u64, with_interp: bool) -> Vec<u8> {
        let phnum: u16 = if with_interp { 3 } else { 2 };
        let phoff: u64 = 64;
        let phentsize: u16 = 56;
        let interp_bytes = b"/lib64/ld-linux-x86-64.so.2\0";
        let interp_off = phoff + u64::from(phnum) * u64::from(phentsize);
        let mut buf = vec![0u8; 0x3000];
        buf[0..4].copy_from_slice(&ELF_MAGIC);
        buf[4] = ELFCLASS64;
        buf[5] = ELFDATA2LSB;
        buf[6] = EV_CURRENT;
        buf[16..18].copy_from_slice(&e_type.to_le_bytes());
        buf[18..20].copy_from_slice(&EM_X86_64.to_le_bytes());
        buf[20..24].copy_from_slice(&1u32.to_le_bytes());
        buf[24..32].copy_from_slice(&(base_va + 0x1000).to_le_bytes()); // e_entry
        buf[32..40].copy_from_slice(&phoff.to_le_bytes());
        buf[52..54].copy_from_slice(&64u16.to_le_bytes());
        buf[54..56].copy_from_slice(&phentsize.to_le_bytes());
        buf[56..58].copy_from_slice(&phnum.to_le_bytes());

        let write_phdr = |buf: &mut [u8], idx: usize, p_type: u32, flags: u32, off: u64, va: u64, filesz: u64, memsz: u64| {
            let p = 64 + idx * 56;
            buf[p..p + 4].copy_from_slice(&p_type.to_le_bytes());
            buf[p + 4..p + 8].copy_from_slice(&flags.to_le_bytes());
            buf[p + 8..p + 16].copy_from_slice(&off.to_le_bytes());
            buf[p + 16..p + 24].copy_from_slice(&va.to_le_bytes());
            buf[p + 24..p + 32].copy_from_slice(&va.to_le_bytes());
            buf[p + 32..p + 40].copy_from_slice(&filesz.to_le_bytes());
            buf[p + 40..p + 48].copy_from_slice(&memsz.to_le_bytes());
            buf[p + 48..p + 56].copy_from_slice(&0x1000u64.to_le_bytes());
        };

        // PT_LOAD 0: RX headers + code
        write_phdr(&mut buf, 0, PT_LOAD, PF_R | PF_X, 0, base_va, 0x1800, 0x1800);
        // PT_LOAD 1: RW data + bss
        write_phdr(&mut buf, 1, PT_LOAD, PF_R | PF_W, 0x2000, base_va + 0x2000, 0x400, 0x1800);
        if with_interp {
            buf[interp_off as usize..interp_off as usize + interp_bytes.len()]
                .copy_from_slice(interp_bytes);
            write_phdr(
                &mut buf,
                2,
                PT_INTERP,
                PF_R,
                interp_off,
                base_va + interp_off,
                interp_bytes.len() as u64,
                interp_bytes.len() as u64,
            );
        }
        buf
    }

    #[test]
    fn exec_and_dyn_preserve_machine_in_full_and_streaming_parses() {
        for machine in [EM_AARCH64, EM_X86_64] {
            for (kind, base) in [(ET_EXEC, 0x400000), (ET_DYN, 0)] {
                let mut bytes = make_minimal_elf(kind, base, false);
                bytes[18..20].copy_from_slice(&machine.to_le_bytes());
                let image = ElfImage::parse(&bytes).unwrap();
                let prefix = ElfImage::parse_streaming(&bytes[..176], bytes.len() as u64).unwrap();
                assert_eq!(image, prefix);
                assert_eq!(image.header.e_machine, machine);
                assert_eq!(image.header.e_type, kind);
                assert_eq!(image.is_pie(), kind == ET_DYN);
                assert_eq!(image.runtime_entry(0x400000), Some(0x401000));
            }
        }
    }

    #[test]
    fn parse_pie_with_interp() {
        let bytes = make_minimal_elf(ET_DYN, 0, true);
        let img = ElfImage::parse(&bytes).expect("valid PIE");
        assert!(img.is_pie());
        assert_eq!(img.min_vaddr, 0);
        assert_eq!(img.max_vaddr, 0x4000);
        assert_eq!(img.total_span, 0x4000);
        assert_eq!(img.interp.as_deref(), Some("/lib64/ld-linux-x86-64.so.2"));
        assert_eq!(img.phdr_vaddr, Some(64));
        assert_eq!(img.runtime_entry(0x400_0000_0000), Some(0x400_0000_1000));
        assert_eq!(img.runtime_phdr(0x400_0000_0000), Some(0x400_0000_0040));
    }

    #[test]
    fn large_load_plan_keeps_order_and_optional_addresses() {
        let mut bytes = make_minimal_elf(ET_DYN, 0, false);
        bytes[56..58].copy_from_slice(&7u16.to_le_bytes());
        for i in 2..7 {
            let start = 64 + i * 56;
            bytes.copy_within(120..176, start);
            let va = (i as u64) * 0x2000;
            bytes[start + 16..start + 24].copy_from_slice(&va.to_le_bytes());
        }
        let img = ElfImage::parse(&bytes).unwrap();
        assert_eq!(img.segments.len(), 7);
        for (i, segment) in img.segments.iter().enumerate() {
            assert_eq!(segment.vaddr, i as u64 * 0x2000);
        }
        assert_eq!(img.interp, None);
        assert_eq!(img.dynamic_vaddr, None);
        assert_eq!(img.runtime_entry(u64::MAX), None);
        assert_eq!(img.runtime_phdr(u64::MAX), None);
    }

    #[test]
    fn malformed_headers_keep_distinct_errors() {
        let mut bytes = make_minimal_elf(ET_DYN, 0, true);
        assert_eq!(ElfImage::parse(&bytes[..63]), Err(ElfError::Truncated));
        assert_eq!(ElfImage::parse(&bytes[..64]), Err(ElfError::InvalidProgramHeaders));
        bytes[64 + 3 * 56] = 0xff;
        assert_eq!(ElfImage::parse(&bytes), Err(ElfError::InvalidInterp));
        bytes[32..40].copy_from_slice(&u64::MAX.to_le_bytes());
        assert_eq!(ElfImage::parse(&bytes), Err(ElfError::Overflow));
    }

    #[test]
    fn parse_exec_fixed_va() {
        let bytes = make_minimal_elf(ET_EXEC, 0x200000, false);
        let img = ElfImage::parse(&bytes).expect("valid ET_EXEC");
        assert!(!img.is_pie());
        assert_eq!(img.min_vaddr, 0x200000);
        assert_eq!(img.max_vaddr, 0x204000);
        assert_eq!(img.total_span, 0x4000);
        assert_eq!(img.load_bias(0x200000), Some(0));
        assert_eq!(img.runtime_entry(0x200000), Some(0x201000));
    }

    #[test]
    fn parse_streaming_header_only() {
        let mut bytes = make_minimal_elf(ET_DYN, 0, true);
        // Extend PT_LOAD 1 p_filesz/p_memsz to simulate a 128 MiB binary while only passing 4 KiB header.
        let p = 64 + 56;
        let big: u64 = 128 * 1024 * 1024;
        bytes[p + 32..p + 40].copy_from_slice(&big.to_le_bytes());
        bytes[p + 40..p + 48].copy_from_slice(&big.to_le_bytes());
        let hdr = &bytes[..0x1000];
        let full_len = 0x2000 + big;
        assert_eq!(ElfImage::parse(hdr), Err(ElfError::SegmentOutOfBounds));
        let img = ElfImage::parse_streaming(hdr, full_len).expect("streaming parse");
        assert_eq!(img.segments[1].file_size, big);
        assert_eq!(img.interp.as_deref(), Some("/lib64/ld-linux-x86-64.so.2"));
        assert_eq!(
            ElfImage::parse_streaming(hdr, full_len - 1),
            Err(ElfError::SegmentOutOfBounds)
        );
    }

    #[test]
    fn find_defined_dynsym_vaddr_finds_environ() {
        let mut ehdr = [0u8; 64];
        ehdr[0..4].copy_from_slice(&ELF_MAGIC);
        ehdr[4] = ELFCLASS64;
        ehdr[5] = ELFDATA2LSB;
        ehdr[40..48].copy_from_slice(&0x1000u64.to_le_bytes()); // e_shoff
        ehdr[58..60].copy_from_slice(&64u16.to_le_bytes()); // e_shentsize
        ehdr[60..62].copy_from_slice(&3u16.to_le_bytes()); // e_shnum
        let info = parse_section_table_info(&ehdr).expect("section info");
        assert_eq!(info.e_shoff, 0x1000);

        let mut shdrs = vec![0u8; 3 * 64];
        // Section 1: SHT_DYNSYM linked to section 2
        let s1 = 64;
        shdrs[s1 + 4..s1 + 8].copy_from_slice(&SHT_DYNSYM.to_le_bytes());
        shdrs[s1 + 24..s1 + 32].copy_from_slice(&0x200u64.to_le_bytes()); // sym_off
        shdrs[s1 + 32..s1 + 40].copy_from_slice(&72u64.to_le_bytes()); // 3 * 24 bytes
        shdrs[s1 + 40..s1 + 44].copy_from_slice(&2u32.to_le_bytes()); // sh_link = 2
        shdrs[s1 + 56..s1 + 64].copy_from_slice(&24u64.to_le_bytes()); // entsize
        // Section 2: .dynstr
        let s2 = 128;
        shdrs[s2 + 24..s2 + 32].copy_from_slice(&0x300u64.to_le_bytes());
        shdrs[s2 + 32..s2 + 40].copy_from_slice(&32u64.to_le_bytes());

        let locs = find_dynsym_sections(&shdrs, info).expect("dynsym");
        assert_eq!(locs.sym_off, 0x200);
        assert_eq!(locs.str_off, 0x300);

        let dynstr = b"\0undefined_sym\0__environ\0";
        let mut dynsym = vec![0u8; 72];
        // Sym 1: undefined __environ (st_shndx = 0) -> must be skipped
        dynsym[24..28].copy_from_slice(&15u32.to_le_bytes());
        dynsym[32..40].copy_from_slice(&0x9999u64.to_le_bytes());
        // Sym 2: defined __environ (st_shndx = 22, st_value = 0x257de8)
        dynsym[48..52].copy_from_slice(&15u32.to_le_bytes());
        dynsym[54..56].copy_from_slice(&22u16.to_le_bytes());
        dynsym[56..64].copy_from_slice(&0x257de8u64.to_le_bytes());

        assert_eq!(
            find_defined_dynsym_vaddr(&dynsym, dynstr, 24, b"__environ"),
            Some(0x257de8)
        );
        assert_eq!(
            find_defined_dynsym_vaddr(&dynsym, dynstr, 24, b"missing"),
            None
        );
    }
}
