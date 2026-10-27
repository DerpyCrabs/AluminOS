//! Numeric mapping policy for the retained bootstrap, not reservation authority.
//! The caller classifies firmware RAM and retains the source map. No frames are
//! reclaimed. Backend geometry checks still follow before building any tables.
use crate::{
    Manifest, ManifestError, Mapping, MemoryKind, PAGE_SIZE, Permissions, PhysRange, VirtAddr,
    VirtRange,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RegionKind {
    Usable,
    Bootloader,
    Image,
    /// Validated ACPI backing RAM, including explicitly retained mapped-reserved RAM.
    Firmware,
    /// Authenticated mutable firmware backing (FACS), retained separately from
    /// immutable SDTs. The boot adapter supplies the ownership proof.
    FirmwareShared,
    /// Physical holes, device reservations, bad RAM and unused modules/framebuffer.
    /// These are omitted, never treated as generic RAM.
    Reserved,
}
#[derive(Clone, Copy, Debug)]
pub struct BootRegion {
    pub range: PhysRange,
    pub kind: RegionKind,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BootMapError {
    ImageLayout,
    Overlap,
    ImageCoverage,
    Address,
    Manifest(ManifestError),
}
impl From<ManifestError> for BootMapError {
    fn from(e: ManifestError) -> Self {
        Self::Manifest(e)
    }
}

/// Four nonempty contiguous physical sections: requests, text, rodata, data/BSS.
/// Numeric layout only; the trusted boot adapter validates linker symbol provenance.
pub struct ImageLayout {
    virtual_start: VirtAddr,
    sections: [PhysRange; 4],
}
impl ImageLayout {
    pub fn new(virtual_start: VirtAddr, sections: [PhysRange; 4]) -> Result<Self, BootMapError> {
        if virtual_start.get() % PAGE_SIZE != 0
            || sections.windows(2).any(|p| p[0].end() != p[1].start())
        {
            return Err(BootMapError::ImageLayout);
        }
        let length = sections[3].end().get() - sections[0].start().get();
        VirtRange::new(virtual_start, length).map_err(|_| BootMapError::Address)?;
        Ok(Self {
            virtual_start,
            sections,
        })
    }
}
fn image_permissions(index: usize) -> Permissions {
    match index {
        1 => Permissions::ReadExecute,
        2 => Permissions::ReadOnly,
        _ => Permissions::ReadWrite,
    }
}
fn insert<const N: usize>(
    manifest: &mut Manifest<N>,
    physical: PhysRange,
    virtual_start: VirtAddr,
    permissions: Permissions,
) -> Result<(), BootMapError> {
    let virtual_range =
        VirtRange::new(virtual_start, physical.end().get() - physical.start().get())
            .map_err(|_| BootMapError::Address)?;
    manifest.insert(Mapping::new(
        virtual_range,
        physical,
        permissions,
        MemoryKind::Normal,
    )?)?;
    Ok(())
}

/// Map exactly classified RAM intervals and the primary image. Split image HHDM
/// aliases at section boundaries, keeping text and rodata read-only and NX.
/// Input order is irrelevant; overlaps (including equal duplicates) are rejected.
/// All failures discard the numeric manifest. No memory or tables are touched.
pub fn boot_manifest<const N: usize>(
    regions: &[BootRegion],
    image: &ImageLayout,
    hhdm_offset: u64,
) -> Result<Manifest<N>, BootMapError> {
    if hhdm_offset % PAGE_SIZE != 0 {
        return Err(BootMapError::Address);
    }
    for (i, r) in regions.iter().enumerate() {
        if regions[..i]
            .iter()
            .any(|prior| prior.range.overlaps(r.range))
        {
            return Err(BootMapError::Overlap);
        }
    }
    // Exact coverage, not just a sum over overlapping or partially rounded entries.
    for section in image.sections {
        let mut covered = 0;
        for r in regions {
            if !r.range.overlaps(section) {
                continue;
            }
            if !matches!(
                r.kind,
                RegionKind::Usable | RegionKind::Bootloader | RegionKind::Image
            ) {
                return Err(BootMapError::ImageCoverage);
            }
            let start = r.range.start().get().max(section.start().get());
            let end = r.range.end().get().min(section.end().get());
            covered += end - start;
        }
        if covered != section.end().get() - section.start().get() {
            return Err(BootMapError::ImageCoverage);
        }
    }
    let mut result = Manifest::new();
    for (index, section) in image.sections.iter().copied().enumerate() {
        let offset = section.start().get() - image.sections[0].start().get();
        insert(
            &mut result,
            section,
            image
                .virtual_start
                .checked_add(offset)
                .ok_or(BootMapError::Address)?,
            image_permissions(index),
        )?;
    }
    for region in regions {
        if region.kind == RegionKind::Reserved {
            continue;
        }
        let mut start = region.range.start().get();
        let limit = region.range.end().get();
        while start < limit {
            let mut end = limit;
            let mut permissions = if region.kind == RegionKind::Firmware {
                Permissions::ReadOnly
            } else {
                Permissions::ReadWrite
            };
            for (index, section) in image.sections.iter().enumerate() {
                if section.start().get() > start {
                    end = end.min(section.start().get());
                }
                if section.contains(crate::PhysAddr::new(start)) {
                    end = end.min(section.end().get());
                    permissions = if image_permissions(index).writable() {
                        Permissions::ReadWrite
                    } else {
                        Permissions::ReadOnly
                    };
                }
            }
            let physical = PhysRange::new(crate::PhysAddr::new(start), end - start)
                .map_err(|_| BootMapError::Address)?;
            let virtual_start = VirtAddr::new(
                start
                    .checked_add(hhdm_offset)
                    .ok_or(BootMapError::Address)?,
            );
            insert(&mut result, physical, virtual_start, permissions)?;
            start = end;
        }
    }
    Ok(result)
}
