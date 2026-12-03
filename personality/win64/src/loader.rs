use crate::pe::*;
use alloc::vec::Vec;
use core::ops::Range;
#[derive(Debug)]
pub struct LoadedImagePlan {
    pub exports: Option<ExportDirectory>,
    pub is_dll: bool,
    pub imports_dlls: Vec<alloc::string::String>,
    pub image: Vec<u8>,
    pub load_base: u64,
    pub entry_va: u64,
    pub tls: Option<TlsDirectory>,
    pub tls_template: Vec<u8>,
    pub pdata: Range<usize>,
    pub protections: Vec<(Range<usize>, SectionAccess)>,
}
impl LoadedImagePlan {
    pub fn prepare(
        pe: &PeImage<'_>,
        load_base: u64,
        resolve: &mut dyn FnMut(&str, ImportSymbol<'_>) -> Option<u64>,
    ) -> Result<Self, PeError> {
        let len = pe.size_of_image as usize;
        load_base.checked_add(len as u64).ok_or(PeError::Bounds)?;
        let mut image = Vec::new();
        image
            .try_reserve_exact(len)
            .map_err(|_| PeError::Allocation)?;
        image.resize(len, 0);
        let mut plan = Self::prepare_into(pe, load_base, &mut image, resolve)?;
        plan.image = image;
        Ok(plan)
    }

    /// Populate sections, relocations, and IAT directly into caller-owned `dest`
    /// (length `>= pe.size_of_image`), returning a plan with an empty `image` Vec.
    pub fn prepare_into(
        pe: &PeImage<'_>,
        load_base: u64,
        dest: &mut [u8],
        resolve: &mut dyn FnMut(&str, ImportSymbol<'_>) -> Option<u64>,
    ) -> Result<Self, PeError> {
        let len = pe.size_of_image as usize;
        load_base.checked_add(len as u64).ok_or(PeError::Bounds)?;
        let image = dest.get_mut(..len).ok_or(PeError::Bounds)?;
        image.fill(0);
        let headers = pe.size_of_headers as usize;
        image
            .get_mut(..headers)
            .ok_or(PeError::Bounds)?
            .copy_from_slice(slice(pe.bytes, 0, headers)?);
        let mut protections = Vec::new();
        for s in &pe.sections {
            let at = s.virtual_address as usize;
            let size = s.raw_size as usize;
            let span = at..at + s.virtual_size.max(s.raw_size) as usize;
            if span.end > len
                || span.start < headers
                || protections
                    .iter()
                    .any(|(r, _): &(Range<usize>, SectionAccess)| {
                        r.start < span.end && span.start < r.end
                    })
            {
                return Err(PeError::Invalid);
            }
            if size > 0 {
                image[at..at + size].copy_from_slice(slice(pe.bytes, s.raw_offset as usize, size)?)
            }
            protections.push((span, s.access()))
        }
        if load_base != pe.image_base {
            if pe.directories[5].size != 0 {
                apply_relocations(
                    image,
                    pe.directories[5],
                    load_base.wrapping_sub(pe.image_base) as i64,
                )?;
            } else if (pe.file_characteristics & 0x0001) != 0
                || (pe.dll_characteristics & 0x0040) == 0
            {
                return Err(PeError::Unsupported);
            }
        }
        resolve_iat(image, pe.directories[1], resolve)?;
        let tls = if pe.directories[9].size == 0 {
            None
        } else {
            Some(TlsDirectory::parse(image, pe.directories[9], load_base)?)
        };
        let tls_template = tls
            .as_ref()
            .map(|t| image[t.raw_data.clone()].to_vec())
            .unwrap_or_default();
        Ok(Self {
            image: Vec::new(),
            load_base,
            exports: pe.exports.clone(),
            is_dll: pe.is_dll,
            imports_dlls: pe.imported_dll_names(),
            entry_va: if pe.is_dll && pe.entry_rva == 0 {
                0
            } else {
                load_base + pe.entry_rva as u64
            },
            tls,
            tls_template,
            pdata: pe.directories[3].range()?,
            protections,
        })
    }
}
