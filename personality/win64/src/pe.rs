use crate::derpl_ffi::pe_loader::{
    self as ffi, WpeExport, WpeInventory, WpeRange, WpeThunk, WpeTls, safe,
};
use alloc::{string::String, sync::Arc, vec::Vec};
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

pub(crate) fn check(status: u32) -> R<()> {
    Err(match status {
        0 => return Ok(()),
        1 => PeError::Bounds,
        3 => PeError::Unsupported,
        4 => PeError::Unresolved,
        5 => PeError::Allocation,
        _ => PeError::Invalid,
    })
}

fn buffer<T: Default + Clone>(len: usize) -> R<Vec<T>> {
    let mut values = Vec::new();
    values
        .try_reserve_exact(len)
        .map_err(|_| PeError::Allocation)?;
    values.resize(len, T::default());
    Ok(values)
}

fn name(b: &[u8], at: usize) -> R<&str> {
    core::ffi::CStr::from_bytes_until_nul(b.get(at..).ok_or(PeError::Bounds)?)
        .map_err(|_| PeError::Bounds)?
        .to_str()
        .map_err(|_| PeError::Invalid)
}

impl From<DataDirectory> for WpeRange {
    fn from(dir: DataDirectory) -> Self {
        Self {
            at: dir.rva as usize,
            size: dir.size as usize,
        }
    }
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
        let mut end = 0;
        check(ffi::wpe_range_end(self.into(), &mut end))?;
        Ok(self.rva as usize..end)
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SectionAccess {
    ReadOnly,
    ReadWrite,
    ReadExecute,
    ReadWriteExecute,
}
#[derive(Debug, Clone)]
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
        match ffi::wpe_access(self.characteristics) {
            1 => SectionAccess::ReadWrite,
            2 => SectionAccess::ReadExecute,
            3 => SectionAccess::ReadWriteExecute,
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
    names: Vec<usize>,
}

impl ExportDirectory {
    fn indexed(mut self) -> Self {
        self.names = (0..self.entries.len()).filter(|&i| self.entries[i].name.is_some()).collect();
        self.names.sort_unstable_by_key(|&i| (&self.entries[i].name, i));
        self
    }

    pub fn find_by_name(&self, name: &str) -> Option<&ExportTarget> {
        let i = self.names.partition_point(|&i| self.entries[i].name.as_deref() < Some(name));
        let e = &self.entries[*self.names.get(i)?];
        (e.name.as_deref() == Some(name)).then_some(&e.target)
    }

    pub fn find_by_ordinal(&self, ordinal: u16) -> Option<&ExportTarget> {
        let i = self.entries.partition_point(|e| e.ordinal < ordinal);
        self.entries.get(i).filter(|e| e.ordinal == ordinal).map(|e| &e.target)
    }
}

#[derive(Debug)]
pub struct PeImage<'a> {
    pub bytes: &'a [u8],
    metadata: Arc<PeMetadata>,
}

#[derive(Debug, Clone)]
pub struct PeMetadata {
    pub exports: Option<Arc<ExportDirectory>>,
    pub is_dll: bool,
    pub imports_dlls: Vec<String>,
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
impl core::ops::Deref for PeImage<'_> {
    type Target = PeMetadata;
    fn deref(&self) -> &PeMetadata { &self.metadata }
}
impl core::ops::DerefMut for PeImage<'_> {
    fn deref_mut(&mut self) -> &mut PeMetadata { Arc::make_mut(&mut self.metadata) }
}

/// The backing bytes and validated directory are always retained together.
pub struct ParsedPe {
    bytes: Arc<Vec<u8>>,
    metadata: Arc<PeMetadata>,
}
impl ParsedPe {
    pub fn parse(bytes: Arc<Vec<u8>>) -> R<Self> {
        let metadata = PeImage::parse(&bytes)?.metadata;
        Ok(Self { bytes, metadata })
    }
    pub fn image(&self) -> PeImage<'_> {
        PeImage { bytes: &self.bytes, metadata: self.metadata.clone() }
    }
    pub fn image_for<'a>(&self, bytes: &'a Arc<Vec<u8>>) -> Option<PeImage<'a>> {
        (Arc::ptr_eq(&self.bytes, bytes) || self.bytes == *bytes)
            .then(|| PeImage { bytes, metadata: self.metadata.clone() })
    }
}

impl<'a> PeImage<'a> {
    pub fn parse(bytes: &'a [u8]) -> R<Self> {
        let mut info = WpeInventory::default();
        check(ffi::wpe_inventory(
            bytes,
            &mut info,
            &mut [],
            &mut [],
            &mut [],
            &mut [],
        ))?;
        let mut sections = buffer(info.header.sections)?;
        let mut directories = [WpeRange::default(); 16];
        let mut names = buffer(info.names)?;
        let mut entries = buffer(info.entries)?;
        check(ffi::wpe_inventory(
            bytes,
            &mut info,
            &mut sections,
            &mut directories,
            &mut names,
            &mut entries,
        ))?;

        let h = info.header;
        let exports = if directories[0].size == 0 {
            None
        } else {
            let string = |at| name(bytes, at).map(String::from);
            Some(Arc::new(ExportDirectory {
                names: Vec::new(),
                dll_name: if info.dll == usize::MAX {
                    String::new()
                } else {
                    string(info.dll)?
                },
                ordinal_base: info.first as u32,
                entries: entries
                    .into_iter()
                    .map(|e: WpeExport| {
                        Ok(ExportEntry {
                            ordinal: e.ordinal as u16,
                            name: (e.name != usize::MAX).then(|| string(e.name)).transpose()?,
                            target: if e.target == usize::MAX {
                                ExportTarget::Rva(e.rva as u32)
                            } else {
                                ExportTarget::Forwarder(string(e.target)?)
                            },
                        })
                    })
                    .collect::<R<_>>()?,
            }.indexed()))
        };
        let metadata = PeMetadata {
            exports,
            is_dll: info.is_dll,
            imports_dlls: names
                .into_iter()
                .map(|at| name(bytes, at).map(String::from))
                .collect::<R<_>>()?,
            image_base: h.base,
            size_of_image: h.size as u32,
            size_of_headers: h.headers as u32,
            entry_rva: h.entry as u32,
            section_alignment: h.alignment as u32,
            size_of_stack_reserve: h.stack,
            size_of_stack_commit: h.commit,
            size_of_heap_reserve: h.heap,
            subsystem: h.subsystem as u16,
            file_characteristics: h.flags as u16,
            dll_characteristics: h.dll_flags as u16,
            directories: directories.map(|d| DataDirectory {
                rva: d.at as u32,
                size: d.size as u32,
            }),
            sections: sections
                .into_iter()
                .map(|s| PeSection {
                    name: s.name.to_le_bytes(),
                    virtual_address: s.rva as u32,
                    virtual_size: s.size as u32,
                    raw_offset: s.offset as u32,
                    raw_size: s.raw as u32,
                    characteristics: s.flags as u32,
                })
                .collect(),
        };
        Ok(Self { bytes, metadata: Arc::new(metadata) })
    }

    pub fn imported_dll_names(&self) -> Vec<String> {
        self.imports_dlls.clone()
    }

    pub fn file_imports(&self, delayed: bool) -> R<Vec<ImportDescriptor<'a>>> {
        descriptors(
            self.bytes,
            self.directories[if delayed { 13 } else { 1 }],
            false,
            delayed,
        )
    }

    pub fn tls_storage(&self) -> R<usize> {
        let mut size = 0;
        check(safe::wpe_tls_size(self.bytes, &mut size))?;
        Ok(size)
    }

    pub fn resource(&self, kind: u16, name: u16) -> Option<&'a [u8]> {
        let mut r = WpeRange::default();
        check(safe::wpe_resource(self.bytes, kind, name, &mut r)).ok()?;
        self.bytes.get(r.at..r.at.checked_add(r.size)?)
    }
}

pub fn apply_relocations(image: &mut [u8], dir: DataDirectory, delta: i64) -> R<usize> {
    let mut count = 0;
    check(safe::wpe_relocate(
        image,
        dir.into(),
        delta as u64,
        &mut count,
    ))?;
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
    descriptors(image, dir, true, false)
}

fn descriptors(
    bytes: &[u8],
    dir: DataDirectory,
    mapped: bool,
    delay: bool,
) -> R<Vec<ImportDescriptor<'_>>> {
    let (mut count, mut total) = (0, 0);
    check(ffi::wpe_imports(
        bytes,
        dir.into(),
        mapped,
        delay,
        &mut [],
        &mut [],
        &mut count,
        &mut total,
    ))?;
    if count == 0 {
        return Ok(Vec::new());
    }
    let mut desc = buffer(count)?;
    let mut rows = buffer(total)?;
    check(ffi::wpe_imports(
        bytes,
        dir.into(),
        mapped,
        delay,
        &mut desc,
        &mut rows,
        &mut count,
        &mut total,
    ))?;
    let mut rows = rows.into_iter();
    desc.into_iter()
        .map(|d| {
            Ok(ImportDescriptor {
                dll: name(bytes, d.dll)?,
                original_first_thunk: d.lookup as u32,
                first_thunk: d.iat as u32,
                symbols: rows
                    .by_ref()
                    .take(d.index)
                    .map(|t: WpeThunk| {
                        if t.ordinal == usize::MAX {
                            Ok(ImportSymbol::Name(name(bytes, t.name)?))
                        } else {
                            Ok(ImportSymbol::Ordinal(t.ordinal as u16))
                        }
                    })
                    .collect::<R<_>>()?,
            })
        })
        .collect()
}

pub fn resolve_iat(
    image: &mut [u8],
    dir: DataDirectory,
    resolve: &mut dyn FnMut(&str, ImportSymbol<'_>) -> Option<u64>,
) -> R<usize> {
    let mut values = Vec::new();
    for d in imports(image, dir)? {
        for symbol in d.symbols {
            let address = resolve(d.dll, symbol).ok_or(PeError::Unresolved)?;
            values.extend_from_slice(&address.to_le_bytes());
        }
    }
    let mut count = 0;
    check(ffi::wpe_patch_mapped(
        image,
        dir.into(),
        &values,
        &mut count,
    ))?;
    Ok(count)
}

pub fn find_export(image: &[u8], dir: DataDirectory, symbol: ImportSymbol<'_>) -> R<Option<u32>> {
    let (name, ordinal) = match symbol {
        ImportSymbol::Name(s) => (s.as_bytes(), usize::MAX),
        ImportSymbol::Ordinal(n) => (&[][..], usize::from(n)),
    };
    let mut rva = 0;
    check(safe::wpe_find(image, dir.into(), name, ordinal, &mut rva))?;
    Ok((rva != 0).then_some(rva as u32))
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
        let mut tls = WpeTls::default();
        check(safe::wpe_tls(image, dir.into(), loaded_base, &mut tls))?;
        let callbacks = &image[tls.callbacks..tls.callbacks + tls.count * 8];
        Ok(Self {
            raw_data: tls.raw..tls.raw + tls.size,
            address_of_index: tls.index,
            callback_vas: callbacks
                .as_chunks::<8>()
                .0
                .iter()
                .copied()
                .map(u64::from_le_bytes)
                .collect(),
            size_of_zero_fill: tls.fill as u32,
        })
    }
}

#[test]
fn mapped_iat_is_transactional_without_file_headers() {
    let dir = DataDirectory { rva: 0, size: 40 };
    let mut image = [0; 104];
    image[..4].copy_from_slice(&40u32.to_le_bytes());
    image[12..16].copy_from_slice(&64u32.to_le_bytes());
    image[16..20].copy_from_slice(&80u32.to_le_bytes());
    image[40..48].copy_from_slice(&0x8000000000000001u64.to_le_bytes());
    image[48..56].copy_from_slice(&0x8000000000000002u64.to_le_bytes());
    image[64..69].copy_from_slice(b"a.dll");
    let before = image;
    assert_eq!(
        resolve_iat(&mut image, dir, &mut |_, s| (s == ImportSymbol::Ordinal(1))
            .then_some(99)),
        Err(PeError::Unresolved)
    );
    assert_eq!(image, before);
    assert_eq!(
        resolve_iat(&mut image, dir, &mut |dll, _| (dll == "a.dll")
            .then_some(99)),
        Ok(2)
    );
    assert_eq!(image[88..96], 99u64.to_le_bytes());
    assert_eq!(
        DataDirectory {
            rva: u32::MAX,
            size: 1
        }
        .range(),
        Err(PeError::Bounds)
    );
}
