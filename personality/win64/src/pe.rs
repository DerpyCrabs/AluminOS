use alloc::{string::String, vec::Vec};
use core::ops::Range;
#[derive(Debug, PartialEq, Eq)]
pub enum PeError {
    Bounds,
    Invalid,
    Unsupported,
    Unresolved,
    Allocation,
}
pub(crate) type R<T> = Result<T, PeError>;
pub(crate) fn slice(b: &[u8], p: usize, n: usize) -> R<&[u8]> {
    b.get(p..p.checked_add(n).ok_or(PeError::Bounds)?)
        .ok_or(PeError::Bounds)
}
pub(crate) fn word(b: &[u8], p: usize) -> R<u16> {
    Ok(u16::from_le_bytes(slice(b, p, 2)?.try_into().unwrap()))
}
pub(crate) fn long(b: &[u8], p: usize) -> R<u32> {
    Ok(u32::from_le_bytes(slice(b, p, 4)?.try_into().unwrap()))
}
fn quad(b: &[u8], p: usize) -> R<u64> {
    Ok(u64::from_le_bytes(slice(b, p, 8)?.try_into().unwrap()))
}
fn name(b: &[u8], p: usize) -> R<&str> {
    let s = b.get(p..).ok_or(PeError::Bounds)?;
    core::str::from_utf8(&s[..s.iter().position(|v| *v == 0).ok_or(PeError::Bounds)?])
        .map_err(|_| PeError::Invalid)
}
pub const IMAGE_FILE_MACHINE_AMD64: u16 = 0x8664;
pub const IMAGE_NT_OPTIONAL_HDR64_MAGIC: u16 = 0x20b;
#[derive(Default, Debug, Clone, Copy)]
pub struct DataDirectory {
    pub rva: u32,
    pub size: u32,
}
impl DataDirectory {
    pub fn range(self) -> R<Range<usize>> {
        Ok(self.rva as usize..self.rva.checked_add(self.size).ok_or(PeError::Bounds)? as usize)
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SectionAccess {
    ReadOnly,
    ReadWrite,
    ReadExecute,
    ReadWriteExecute,
}
#[derive(Debug)]
pub struct PeSection {
    pub name: [u8; 8],
    pub virtual_address: u32,
    pub virtual_size: u32,
    pub raw_offset: u32,
    pub raw_size: u32,
    pub characteristics: u32,
}
impl PeSection {
    pub fn access(&self) -> SectionAccess {
        match self.characteristics & 0xa0000000 {
            0x80000000 => SectionAccess::ReadWrite,
            0x20000000 => SectionAccess::ReadExecute,
            0xa0000000 => SectionAccess::ReadWriteExecute,
            _ => SectionAccess::ReadOnly,
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExportTarget {
    Rva(u32),
    Forwarder(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportEntry {
    pub ordinal: u16,
    pub name: Option<String>,
    pub target: ExportTarget,
}

#[derive(Debug, Clone, Default)]
pub struct ExportDirectory {
    pub dll_name: String,
    pub ordinal_base: u32,
    pub entries: Vec<ExportEntry>,
}

impl ExportDirectory {
    pub fn find_by_name(&self, name: &str) -> Option<&ExportTarget> {
        self.entries
            .iter()
            .find(|e| e.name.as_deref() == Some(name))
            .map(|e| &e.target)
    }
    pub fn find_by_ordinal(&self, ordinal: u16) -> Option<&ExportTarget> {
        self.entries
            .iter()
            .find(|e| e.ordinal == ordinal)
            .map(|e| &e.target)
    }
}
#[derive(Debug)]
pub struct PeImage<'a> {
    pub exports: Option<ExportDirectory>,
    pub is_dll: bool,
    pub imports_dlls: Vec<String>,
    pub bytes: &'a [u8],
    pub image_base: u64,
    pub size_of_image: u32,
    pub size_of_headers: u32,
    pub entry_rva: u32,
    pub section_alignment: u32,
    pub size_of_stack_reserve: u64,
    pub size_of_stack_commit: u64,
    pub size_of_heap_reserve: u64,
    pub subsystem: u16,
    pub file_characteristics: u16,
    pub dll_characteristics: u16,
    pub directories: [DataDirectory; 16],
    pub sections: Vec<PeSection>,
}
impl<'a> PeImage<'a> {
    pub fn parse(bytes: &'a [u8]) -> R<Self> {
        if slice(bytes, 0, 2)? != b"MZ" {
            return Err(PeError::Invalid);
        }
        let p = long(bytes, 60)? as usize;
        if p < 64
            || slice(bytes, p, 4)? != b"PE\0\0"
            || word(bytes, p + 4)? != IMAGE_FILE_MACHINE_AMD64
        {
            return Err(PeError::Invalid);
        }
        let count = word(bytes, p + 6)? as usize;
        let length = word(bytes, p + 20)? as usize;
        let o = slice(bytes, p + 24, length)?;
        if word(o, 0)? != IMAGE_NT_OPTIONAL_HDR64_MAGIC {
            return Err(PeError::Unsupported);
        }
        let size_of_image = long(o, 56)?;
        let size_of_headers = long(o, 60)?;
        let entry_rva = long(o, 16)?;
        let section_alignment = long(o, 32)?;
        let table = p + 24 + length;
        if count == 0
            || size_of_headers > size_of_image
            || size_of_headers as usize > bytes.len()
            || table + count * 40 > size_of_headers as usize
            || entry_rva >= size_of_image
            || !section_alignment.is_power_of_two()
        {
            return Err(PeError::Invalid);
        }
        let mut directories = [DataDirectory::default(); 16];
        let dirs = slice(
            o,
            112,
            (long(o, 108)? as usize)
                .checked_mul(8)
                .ok_or(PeError::Bounds)?,
        )?;
        for (i, (dst, d)) in directories.iter_mut().zip(dirs.chunks_exact(8)).enumerate() {
            *dst = DataDirectory {
                rva: long(d, 0)?,
                size: long(d, 4)?,
            };
            if dst.size != 0
                && (dst.rva == 0
                    || dst.range()?.end
                        > if i == 4 {
                            bytes.len()
                        } else {
                            size_of_image as usize
                        })
            {
                return Err(PeError::Bounds);
            }
        }
        let mut sections = Vec::new();
        for s in slice(bytes, table, count * 40)?.chunks_exact(40) {
            let section = PeSection {
                name: s[..8].try_into().unwrap(),
                virtual_size: long(s, 8)?,
                virtual_address: long(s, 12)?,
                raw_size: long(s, 16)?,
                raw_offset: long(s, 20)?,
                characteristics: long(s, 36)?,
            };
            if section.raw_size > 0 {
                slice(
                    bytes,
                    section.raw_offset as usize,
                    section.raw_size as usize,
                )?;
            }
            let span = section.virtual_size.max(section.raw_size);
            if section
                .virtual_address
                .checked_add(span)
                .ok_or(PeError::Bounds)?
                > size_of_image
                || (span > 0 && section.virtual_address < size_of_headers)
            {
                return Err(PeError::Bounds);
            }
            sections.push(section)
        }
        let mut pe = Self {
            exports: None,
            imports_dlls: Vec::new(),
            is_dll: word(bytes, p + 22)? & 0x2000 != 0,
            bytes,
            image_base: quad(o, 24)?,
            size_of_image,
            size_of_headers,
            entry_rva,
            section_alignment,
            size_of_stack_reserve: quad(o, 72)?,
            size_of_stack_commit: quad(o, 80)?,
            size_of_heap_reserve: quad(o, 88)?,
            subsystem: word(o, 68)?,
            file_characteristics: word(bytes, p + 22)?,
            dll_characteristics: word(o, 70)?,
            sections,
            directories,
        };
        pe.exports = pe.parse_exports()?;
        pe.imports_dlls = pe.dependencies()?;
        Ok(pe)
    }

    pub fn imported_dll_names(&self) -> Vec<String> {
        self.imports_dlls.clone()
    }

    /// Inspect the file without allocating SizeOfImage or running any initializer.
    pub fn file_imports(&self, delayed: bool) -> R<Vec<ImportDescriptor<'a>>> {
        let dir = self.directories[if delayed { 13 } else { 1 }];
        if dir.size == 0 { return Ok(Vec::new()); }
        let table = slice(self.raw(dir.rva)?, 0, dir.size as usize)?;
        decode_imports(table, delayed, |rva| self.raw(rva))
    }

    /// Size the TLS block before reserving a worker's address space. The
    /// loaded directory is checked again after relocation.
    pub fn tls_storage(&self) -> R<usize> {
        let dir = self.directories[9];
        if dir.size == 0 { return Ok(0); }
        if dir.size < 40 { return Err(PeError::Invalid); }
        let bytes = self.raw(dir.rva)?;
        let size = quad(bytes, 8)?.checked_sub(quad(bytes, 0)?).ok_or(PeError::Invalid)?;
        if size > u64::from(self.size_of_image) { return Err(PeError::Bounds); }
        (size as usize).checked_add(long(bytes, 32)? as usize).ok_or(PeError::Bounds)
    }

    // Translate an RVA to the remaining file-backed bytes of its section.
    fn raw(&self, rva: u32) -> R<&'a [u8]> {
        if rva < self.size_of_headers {
            return Ok(&self.bytes[rva as usize..self.size_of_headers as usize]);
        }
        for s in &self.sections {
            if let Some(offset) = rva
                .checked_sub(s.virtual_address)
                .filter(|v| *v < s.raw_size)
            {
                return slice(
                    self.bytes,
                    s.raw_offset as usize + offset as usize,
                    (s.raw_size - offset) as usize,
                );
            }
        }
        Err(PeError::Bounds)
    }

    /// Find a numeric resource in a file image without mapping its sections.
    /// The three directory levels are type, name, and language.
    pub fn resource(&self, kind: u16, name: u16) -> Option<&'a [u8]> {
        let dir = self.directories[2];
        let b = self.raw(dir.rva).ok()?.get(..dir.size as usize)?;
        let mut at = 0;
        for key in [Some(kind), Some(name), None] {
            let named = word(b, at+12).ok()? as usize;
            let ids = word(b, at+14).ok()? as usize;
            let first = at+16+named*8;
            let entries = b.get(first..first+ids*8)?;
            let entry = entries.chunks_exact(8).find(|e| key.is_none_or(|id| {
                e[..4] == u32::from(id).to_le_bytes()
            }))?;
            let next = long(entry,4).ok()?;
            if (next >> 31 != 0) != key.is_some() { return None; }
            at = (next & 0x7fff_ffff) as usize;
        }
        let size = long(b,at+4).ok()? as usize;
        self.raw(long(b,at).ok()?).ok()?.get(..size)
    }

    fn dependencies(&self) -> R<Vec<String>> {
        let dir = self.directories[1];
        let mut names = Vec::<String>::new();
        if dir.size == 0 {
            return Ok(names);
        }
        for descriptor in slice(self.raw(dir.rva)?, 0, dir.size as usize)?.chunks_exact(20) {
            if descriptor.iter().all(|v| *v == 0) {
                return Ok(names);
            }
            let dll = name(self.raw(long(descriptor, 12)?)?, 0)?;
            if !names.iter().any(|n| n.eq_ignore_ascii_case(dll)) {
                names.push(dll.into());
            }
        }
        Err(PeError::Invalid)
    }

    fn parse_exports(&self) -> R<Option<ExportDirectory>> {
        let dir = self.directories[0];
        if dir.size == 0 {
            return Ok(None);
        }
        if dir.size < 40 {
            return Err(PeError::Invalid);
        }
        let d = self.raw(dir.rva)?;
        let dll_rva = long(d, 12)?;
        let dll_name = if dll_rva == 0 {
            String::new()
        } else {
            name(self.raw(dll_rva)?, 0)?.into()
        };
        let ordinal_base = long(d, 16)?;
        let count = long(d, 20)? as usize;
        let named = long(d, 24)? as usize;
        let functions = slice(self.raw(long(d, 28)?)?, 0, count * 4)?;
        let names = slice(self.raw(long(d, 32)?)?, 0, named * 4)?;
        let ordinals = slice(self.raw(long(d, 36)?)?, 0, named * 2)?;
        let range = dir.range()?;
        let mut aliases = Vec::new();
        for i in 0..named {
            let index = word(ordinals, i * 2)? as usize;
            if index >= count {
                return Err(PeError::Invalid);
            }
            aliases.push((index, name(self.raw(long(names, i * 4)?)?, 0)?));
        }
        aliases.sort_unstable_by_key(|a| a.0);
        let mut aliases = aliases.into_iter().peekable();
        let mut entries = Vec::new();
        for i in 0..count {
            let rva = long(functions, i * 4)?;
            if rva == 0 {
                if aliases.peek().is_some_and(|a| a.0 == i) {
                    return Err(PeError::Invalid);
                }
                continue;
            }
            if rva >= self.size_of_image {
                return Err(PeError::Bounds);
            }
            let ordinal = ordinal_base
                .checked_add(i as u32)
                .and_then(|v| u16::try_from(v).ok())
                .ok_or(PeError::Bounds)?;
            let target = if range.contains(&(rva as usize)) {
                let raw = self.raw(rva)?;
                ExportTarget::Forwarder(
                    name(&raw[..raw.len().min(range.end - rva as usize)], 0)?.into(),
                )
            } else {
                ExportTarget::Rva(rva)
            };
            if aliases.peek().is_some_and(|a| a.0 == i) {
                while let Some((_, alias)) = aliases.next_if(|a| a.0 == i) {
                    entries.push(ExportEntry {
                        ordinal,
                        name: Some(alias.into()),
                        target: target.clone(),
                    });
                }
            } else {
                entries.push(ExportEntry {
                    ordinal,
                    name: None,
                    target,
                });
            }
        }
        Ok(Some(ExportDirectory {
            dll_name,
            ordinal_base,
            entries,
        }))
    }
}
pub fn apply_relocations(image: &mut [u8], dir: DataDirectory, delta: i64) -> R<usize> {
    let dir_range = dir.range()?;
    // Pass 1: validate every block and target bounds with zero heap allocation
    // before mutating `image`.
    let mut count = 0usize;
    let mut cursor = dir_range.clone();
    while !cursor.is_empty() {
        let rest = image.get(cursor.clone()).ok_or(PeError::Bounds)?;
        let page = long(rest, 0)?;
        let len = long(rest, 4)? as usize;
        if len < 8 || len % 2 != 0 || len > rest.len() {
            return Err(PeError::Invalid);
        }
        for e in slice(rest, 8, len - 8)?.chunks_exact(2) {
            let v = word(e, 0)?;
            let kind = v >> 12;
            if kind == 0 {
                continue;
            }
            let at = page.checked_add((v & 4095) as u32).ok_or(PeError::Bounds)? as usize;
            let width = match kind {
                3 => 4,
                10 => 8,
                _ => return Err(PeError::Unsupported),
            };
            slice(image, at, width)?;
            if at < dir_range.end && at + width > dir_range.start {
                return Err(PeError::Invalid);
            }
            count += 1;
        }
        cursor.start += len;
    }
    // Pass 2: apply validated relocations in place.
    let mut cursor = dir_range;
    while !cursor.is_empty() {
        let page = long(image, cursor.start)?;
        let len = long(image, cursor.start + 4)? as usize;
        let entries_start = cursor.start + 8;
        let entries_end = cursor.start + len;
        let mut off = entries_start;
        while off + 2 <= entries_end {
            let v = word(image, off)?;
            off += 2;
            let kind = v >> 12;
            if kind == 0 {
                continue;
            }
            let at = (page + (v & 4095) as u32) as usize;
            if kind == 3 {
                let val = long(image, at)?.wrapping_add(delta as u32);
                image[at..at + 4].copy_from_slice(&val.to_le_bytes());
            } else {
                let val = quad(image, at)?.wrapping_add_signed(delta);
                image[at..at + 8].copy_from_slice(&val.to_le_bytes());
            }
        }
        cursor.start += len;
    }
    Ok(count)
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportSymbol<'a> {
    Name(&'a str),
    Ordinal(u16),
}
#[derive(Debug)]
pub struct ImportDescriptor<'a> {
    pub dll: &'a str,
    pub original_first_thunk: u32,
    pub first_thunk: u32,
    pub symbols: Vec<ImportSymbol<'a>>,
}
pub fn imports(image: &[u8], dir: DataDirectory) -> R<Vec<ImportDescriptor<'_>>> {
    if dir.size == 0 { return Ok(Vec::new()); }
    let descriptors = decode_imports(image.get(dir.range()?).ok_or(PeError::Bounds)?, false, |rva| {
        image.get(rva as usize..).ok_or(PeError::Bounds)
    })?;
    for d in &descriptors {
        slice(image, d.first_thunk as usize, (d.symbols.len() + 1) * 8)?;
    }
    Ok(descriptors)
}

fn decode_imports<'a>(
    table: &'a [u8],
    delayed: bool,
    at: impl Fn(u32) -> R<&'a [u8]>,
) -> R<Vec<ImportDescriptor<'a>>> {
    let mut result = Vec::new();
    for d in table.chunks_exact(if delayed { 32 } else { 20 }) {
        if d.iter().all(|v| *v == 0) { return Ok(result); }
        let (name_rva, original_first_thunk, first_thunk) = if delayed {
            // ImgDelayDescr with dlattrRva. A legacy VA descriptor cannot
            // represent a general PE32+ image and must not be read as RVAs.
            if long(d, 0)? != 1 { return Err(PeError::Unsupported); }
            (long(d, 4)?, long(d, 16)?, long(d, 12)?)
        } else {
            (long(d, 12)?, long(d, 0)?, long(d, 16)?)
        };
        if first_thunk == 0 || name_rva == 0 || (delayed && original_first_thunk == 0) {
            return Err(PeError::Invalid);
        }
        let lookup = at(if original_first_thunk == 0 { first_thunk } else { original_first_thunk })?;
        let mut symbols = Vec::new();
        loop {
            let v = quad(lookup, symbols.len() * 8)?;
            if v == 0 { break; }
            symbols.push(if v >> 63 != 0 {
                ImportSymbol::Ordinal(v as u16)
            } else {
                let rva = u32::try_from(v).map_err(|_| PeError::Invalid)?;
                ImportSymbol::Name(name(at(rva)?, 2)?)
            });
        }
        // A file's writable IAT can be zero-fill. The actual loader must
        // additionally check the mapped destination including the terminator.
        result.push(ImportDescriptor {
            dll: name(at(name_rva)?, 0)?,
            original_first_thunk,
            first_thunk,
            symbols,
        });
    }
    Err(PeError::Invalid)
}
pub fn resolve_iat(
    image: &mut [u8],
    dir: DataDirectory,
    resolve: &mut dyn FnMut(&str, ImportSymbol<'_>) -> Option<u64>,
) -> R<usize> {
    let mut writes = Vec::new();
    for d in imports(image, dir)? {
        for (i, s) in d.symbols.into_iter().enumerate() {
            writes.push((
                d.first_thunk as usize + i * 8,
                resolve(d.dll, s).ok_or(PeError::Unresolved)?,
            ))
        }
    }
    for &(at, v) in &writes {
        image[at..at + 8].copy_from_slice(&v.to_le_bytes())
    }
    Ok(writes.len())
}
pub fn find_export(image: &[u8], dir: DataDirectory, symbol: ImportSymbol<'_>) -> R<Option<u32>> {
    if dir.size == 0 {
        return Ok(None);
    }
    let d = image.get(dir.range()?).ok_or(PeError::Bounds)?;
    let count = long(d, 20)?;
    let index = match symbol {
        ImportSymbol::Ordinal(n) => (n as u32).checked_sub(long(d, 16)?),
        ImportSymbol::Name(s) => {
            let mut found = None;
            for i in 0..long(d, 24)? as usize {
                if name(image, long(image, long(d, 32)? as usize + 4 * i)? as usize)? == s {
                    found = Some(word(image, long(d, 36)? as usize + 2 * i)? as u32);
                    break;
                }
            }
            found
        }
    };
    let Some(i) = index.filter(|i| *i < count) else {
        return Ok(None);
    };
    let v = long(image, long(d, 28)? as usize + 4 * i as usize)?;
    if v as usize >= image.len() {
        return Err(PeError::Bounds);
    }
    Ok((v != 0).then_some(v))
}
#[derive(Debug)]
pub struct TlsDirectory {
    pub raw_data: Range<usize>,
    pub address_of_index: u64,
    pub callback_vas: Vec<u64>,
    pub size_of_zero_fill: u32,
}
impl TlsDirectory {
    pub fn parse(image: &[u8], dir: DataDirectory, loaded_base: u64) -> R<Self> {
        let d = image.get(dir.range()?).ok_or(PeError::Bounds)?;
        slice(d, 0, 40)?;
        let offset = |va: u64| {
            usize::try_from(va.checked_sub(loaded_base).ok_or(PeError::Bounds)?)
                .map_err(|_| PeError::Bounds)
        };
        let raw_data = match (quad(d, 0)?, quad(d, 8)?) {
            (0, 0) => 0..0,
            (a, b) => offset(a)?..offset(b)?,
        };
        image.get(raw_data.clone()).ok_or(PeError::Bounds)?;
        let address_of_index = quad(d, 16)?;
        slice(image, offset(address_of_index)?, 4)?;
        let mut callback_vas = Vec::new();
        let va = quad(d, 24)?;
        if va != 0 {
            let mut at = offset(va)?;
            loop {
                let v = quad(image, at)?;
                if v == 0 {
                    break;
                }
                callback_vas.push(v);
                at += 8
            }
        }
        Ok(Self {
            raw_data,
            address_of_index,
            callback_vas,
            size_of_zero_fill: long(d, 32)?,
        })
    }
}
