//! Pure ELF64 parser and virtual-memory load planner (ET_EXEC and ET_DYN).

use alloc::{string::String, vec::Vec};

pub const ELF_MAGIC: [u8; 4] = *b"\x7fELF";
pub const ELFCLASS64: u8 = 2;
pub const ELFDATA2LSB: u8 = 1;
pub const EV_CURRENT: u8 = 1;

pub const ET_EXEC: u16 = 2;
pub const ET_DYN: u16 = 3;
pub const EM_X86_64: u16 = 62;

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

fn read_u16(bytes: &[u8], off: usize) -> Result<u16, ElfError> {
    let slice = bytes.get(off..off + 2).ok_or(ElfError::Truncated)?;
    Ok(u16::from_le_bytes([slice[0], slice[1]]))
}

fn read_u32(bytes: &[u8], off: usize) -> Result<u32, ElfError> {
    let slice = bytes.get(off..off + 4).ok_or(ElfError::Truncated)?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_u64(bytes: &[u8], off: usize) -> Result<u64, ElfError> {
    let slice = bytes.get(off..off + 8).ok_or(ElfError::Truncated)?;
    Ok(u64::from_le_bytes([
        slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
    ]))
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
        if bytes.len() < 64 || full_file_len < bytes.len() as u64 {
            return Err(ElfError::Truncated);
        }
        if bytes[0..4] != ELF_MAGIC {
            return Err(ElfError::BadMagic);
        }
        if bytes[4] != ELFCLASS64 {
            return Err(ElfError::UnsupportedClass);
        }
        if bytes[5] != ELFDATA2LSB {
            return Err(ElfError::UnsupportedEndian);
        }
        if bytes[6] != EV_CURRENT {
            return Err(ElfError::UnsupportedClass);
        }

        let e_type = read_u16(bytes, 16)?;
        if e_type != ET_EXEC && e_type != ET_DYN {
            return Err(ElfError::UnsupportedType);
        }
        let e_machine = read_u16(bytes, 18)?;
        if e_machine != EM_X86_64 {
            return Err(ElfError::UnsupportedMachine);
        }
        let e_entry = read_u64(bytes, 24)?;
        let e_phoff = read_u64(bytes, 32)?;
        let e_phentsize = read_u16(bytes, 54)?;
        let e_phnum = read_u16(bytes, 56)?;

        if e_phnum == 0 || e_phentsize < 56 {
            return Err(ElfError::InvalidProgramHeaders);
        }
        let phtab_size = u64::from(e_phentsize)
            .checked_mul(u64::from(e_phnum))
            .ok_or(ElfError::Overflow)?;
        let phtab_end = e_phoff.checked_add(phtab_size).ok_or(ElfError::Overflow)?;
        if phtab_end > bytes.len() as u64 {
            return Err(ElfError::InvalidProgramHeaders);
        }

        let mut segments = Vec::new();
        let mut interp: Option<String> = None;
        let mut explicit_phdr: Option<u64> = None;
        let mut inferred_phdr: Option<u64> = None;
        let mut dynamic_vaddr: Option<u64> = None;
        let mut stack_executable = false;
        let mut min_vaddr = u64::MAX;
        let mut max_vaddr = 0u64;

        for i in 0..usize::from(e_phnum) {
            let base = (e_phoff as usize)
                .checked_add(i * usize::from(e_phentsize))
                .ok_or(ElfError::Overflow)?;
            let ph = Elf64Phdr {
                p_type: read_u32(bytes, base)?,
                p_flags: read_u32(bytes, base + 4)?,
                p_offset: read_u64(bytes, base + 8)?,
                p_vaddr: read_u64(bytes, base + 16)?,
                p_paddr: read_u64(bytes, base + 24)?,
                p_filesz: read_u64(bytes, base + 32)?,
                p_memsz: read_u64(bytes, base + 40)?,
                p_align: read_u64(bytes, base + 48)?,
            };

            match ph.p_type {
                PT_LOAD => {
                    if ph.p_memsz == 0 {
                        continue;
                    }
                    if ph.p_filesz > ph.p_memsz {
                        return Err(ElfError::SegmentOutOfBounds);
                    }
                    let file_end = ph
                        .p_offset
                        .checked_add(ph.p_filesz)
                        .ok_or(ElfError::Overflow)?;
                    if file_end > full_file_len {
                        return Err(ElfError::SegmentOutOfBounds);
                    }
                    let mem_end = ph
                        .p_vaddr
                        .checked_add(ph.p_memsz)
                        .ok_or(ElfError::Overflow)?;
                    let map_start = align_down(ph.p_vaddr, PAGE_SIZE);
                    let map_end = align_up(mem_end, PAGE_SIZE).ok_or(ElfError::Overflow)?;
                    if map_start < min_vaddr {
                        min_vaddr = map_start;
                    }
                    if map_end > max_vaddr {
                        max_vaddr = map_end;
                    }
                    if inferred_phdr.is_none()
                        && e_phoff >= ph.p_offset
                        && phtab_end <= file_end
                    {
                        inferred_phdr = Some(ph.p_vaddr + (e_phoff - ph.p_offset));
                    }
                    segments.push(LoadSegment {
                        vaddr: ph.p_vaddr,
                        map_start,
                        map_end,
                        file_offset: ph.p_offset,
                        file_size: ph.p_filesz,
                        mem_size: ph.p_memsz,
                        flags: ph.p_flags,
                        align: ph.p_align,
                    });
                }
                PT_INTERP => {
                    let start = usize::try_from(ph.p_offset).map_err(|_| ElfError::InvalidInterp)?;
                    let size = usize::try_from(ph.p_filesz).map_err(|_| ElfError::InvalidInterp)?;
                    let raw = bytes
                        .get(start..start.checked_add(size).ok_or(ElfError::InvalidInterp)?)
                        .ok_or(ElfError::InvalidInterp)?;
                    let trimmed = match raw.iter().position(|&b| b == 0) {
                        Some(pos) => &raw[..pos],
                        None => raw,
                    };
                    let s = core::str::from_utf8(trimmed).map_err(|_| ElfError::InvalidInterp)?;
                    if s.is_empty() {
                        return Err(ElfError::InvalidInterp);
                    }
                    interp = Some(String::from(s));
                }
                PT_PHDR => {
                    explicit_phdr = Some(ph.p_vaddr);
                }
                PT_DYNAMIC => {
                    dynamic_vaddr = Some(ph.p_vaddr);
                }
                PT_GNU_STACK => {
                    stack_executable = (ph.p_flags & PF_X) != 0;
                }
                _ => {}
            }
        }

        if segments.is_empty() || min_vaddr >= max_vaddr {
            return Err(ElfError::NoLoadSegments);
        }

        Ok(Self {
            header: Elf64Header {
                e_type,
                e_machine,
                e_entry,
                e_phoff,
                e_phentsize,
                e_phnum,
            },
            segments,
            interp,
            min_vaddr,
            max_vaddr,
            total_span: max_vaddr - min_vaddr,
            phdr_vaddr: explicit_phdr.or(inferred_phdr),
            stack_executable,
            dynamic_vaddr,
        })
    }

    /// True if the image is a PIE / shared object (`ET_DYN`) that can be relocated
    /// to any page-aligned base address (`load_bias = mapped_base - min_vaddr`).
    pub fn is_pie(&self) -> bool {
        self.header.e_type == ET_DYN
    }

    /// Given the actual mapped base address for `min_vaddr`, compute the `load_bias`
    /// added to every ELF virtual address (`vaddr + load_bias`).
    pub fn load_bias(&self, mapped_base: u64) -> Option<u64> {
        mapped_base.checked_sub(self.min_vaddr)
    }

    pub fn runtime_entry(&self, mapped_base: u64) -> Option<u64> {
        let bias = self.load_bias(mapped_base)?;
        self.header.e_entry.checked_add(bias)
    }

    pub fn runtime_phdr(&self, mapped_base: u64) -> Option<u64> {
        let bias = self.load_bias(mapped_base)?;
        self.phdr_vaddr?.checked_add(bias)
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
    if ehdr.len() < 64 || ehdr[0..4] != ELF_MAGIC || ehdr[4] != ELFCLASS64 || ehdr[5] != ELFDATA2LSB {
        return None;
    }
    let e_shoff = u64::from_le_bytes(ehdr[40..48].try_into().ok()?);
    let e_shentsize = u16::from_le_bytes(ehdr[58..60].try_into().ok()?);
    let e_shnum = u16::from_le_bytes(ehdr[60..62].try_into().ok()?);
    if e_shoff == 0 || e_shentsize < 64 || e_shnum == 0 || e_shnum > 2048 {
        return None;
    }
    Some(ElfSectionTableInfo {
        e_shoff,
        e_shentsize,
        e_shnum,
    })
}

/// Locate `.dynsym` (`SHT_DYNSYM`) and its linked `.dynstr` section from raw section header bytes.
pub fn find_dynsym_sections(shdrs: &[u8], info: ElfSectionTableInfo) -> Option<ElfDynsymLocations> {
    let ent = usize::from(info.e_shentsize);
    let count = usize::from(info.e_shnum);
    if shdrs.len() < ent.checked_mul(count)? {
        return None;
    }
    for idx in 0..count {
        let base = idx * ent;
        let sh_type = u32::from_le_bytes(shdrs[base + 4..base + 8].try_into().ok()?);
        if sh_type != SHT_DYNSYM {
            continue;
        }
        let sym_off = u64::from_le_bytes(shdrs[base + 24..base + 32].try_into().ok()?);
        let sym_size = u64::from_le_bytes(shdrs[base + 32..base + 40].try_into().ok()?);
        let sh_link = u32::from_le_bytes(shdrs[base + 40..base + 44].try_into().ok()?) as usize;
        let sym_entsize = u64::from_le_bytes(shdrs[base + 56..base + 64].try_into().ok()?);
        if sh_link >= count || sym_entsize < 24 || sym_size == 0 {
            return None;
        }
        let str_base = sh_link * ent;
        let str_off = u64::from_le_bytes(shdrs[str_base + 24..str_base + 32].try_into().ok()?);
        let str_size = u64::from_le_bytes(shdrs[str_base + 32..str_base + 40].try_into().ok()?);
        if str_size == 0 {
            return None;
        }
        return Some(ElfDynsymLocations {
            sym_off,
            sym_size,
            sym_entsize,
            str_off,
            str_size,
        });
    }
    None
}

/// Find the virtual address (`st_value`) of a defined (`st_shndx != 0`) symbol in `.dynsym`.
pub fn find_defined_dynsym_vaddr(
    dynsym: &[u8],
    dynstr: &[u8],
    entsize: usize,
    target_name: &[u8],
) -> Option<u64> {
    if entsize < 24 || target_name.is_empty() {
        return None;
    }
    let mut off = 0usize;
    while off.checked_add(entsize)? <= dynsym.len() {
        let st_name = u32::from_le_bytes(dynsym[off..off + 4].try_into().ok()?) as usize;
        let st_shndx = u16::from_le_bytes(dynsym[off + 6..off + 8].try_into().ok()?);
        let st_value = u64::from_le_bytes(dynsym[off + 8..off + 16].try_into().ok()?);
        if st_shndx != 0 && st_value != 0 && st_name < dynstr.len() {
            let tail = &dynstr[st_name..];
            let nul = tail.iter().position(|&b| b == 0).unwrap_or(tail.len());
            if &tail[..nul] == target_name {
                return Some(st_value);
            }
        }
        off += entsize;
    }
    None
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
