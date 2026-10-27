//! Validated numeric boot inputs; physical ownership is acquired by the store.
use aluminos_memory::{Manifest, PhysAddr, PhysRange};
// The explicit Google diagnostic retains more live owned-view intentions.
// Other images keep the established bound; this changes no alias policy.
pub const MAP_CAPACITY: usize = if cfg!(all(feature="test-browser-google",not(feature="test-browser-speedometer"))) {
    8192
} else if cfg!(feature="test-browser-google") { 4096 } else { 512 };
pub type BootManifest = Manifest<MAP_CAPACITY>;

/// Split authenticated shared firmware pages out of an otherwise immutable
/// firmware interval. This is numeric policy, not permission to acquire RAM:
/// the caller must retain the FACS owner and prove no immutable table overlaps.
pub fn prepare_with_shared_firmware(
    image: Image,
    sections: [u64; 5],
    hhdm: u64,
    inputs: impl IntoIterator<Item = (u64, u64, aluminos_memory::boot::RegionKind)>,
    shared: Option<PhysRange>,
) -> Result<BootManifest, &'static str> {
    use aluminos_memory::boot::RegionKind;
    let mut matched = 0;
    let mut invalid = false;
    let split = inputs
        .into_iter()
        .flat_map(|(start, length, kind)| {
            let original = Some((start, length, kind));
            let Some(shared) = shared else {
                return [original, None, None];
            };
            let Some(end) = start.checked_add(length) else {
                invalid = true;
                return [original, None, None];
            };
            let lo = shared.start().get();
            let hi = shared.end().get();
            if start >= hi || lo >= end {
                return [original, None, None];
            }
            if kind != RegionKind::Firmware || start > lo || end < hi {
                invalid = true;
                return [original, None, None];
            }
            matched += 1;
            [
                (start < lo).then_some((start, lo - start, kind)),
                Some((lo, hi - lo, RegionKind::FirmwareShared)),
                (hi < end).then_some((hi, end - hi, kind)),
            ]
        })
        .flatten();
    let manifest = prepare(image, sections, hhdm, split)?;
    if invalid || (shared.is_some() && matched != 1) {
        return Err("shared firmware lacks exclusive complete backing");
    }
    Ok(manifest)
}

/// Numeric HHDM coverage request. Only an active architecture owner can attest
/// that these intentions are its still-retained hardware mappings.
pub fn hhdm_ram_mapping(range: PhysRange, hhdm: u64) -> Option<aluminos_memory::Mapping> {
    use aluminos_memory::{Mapping, MemoryKind, Permissions, VirtAddr, VirtRange};
    let start = range.start().get().checked_add(hhdm)?;
    let length = range.end().get() - range.start().get();
    Mapping::new(
        VirtRange::new(VirtAddr::new(start), length).ok()?,
        range,
        Permissions::ReadWrite,
        MemoryKind::Normal,
    )
    .ok()
}
#[derive(Clone, Copy, Debug)]
pub struct Image {
    pub physical: u64,
    pub virtual_start: u64,
    pub virtual_end: u64,
}
impl Image {
    /// Checked translation restricted to this retained image, never arbitrary VA.
    pub fn physical_range(self, start: u64, end: u64) -> Option<PhysRange> {
        if start < self.virtual_start || end > self.virtual_end || end <= start {
            return None;
        }
        let physical = self
            .physical
            .checked_add(start.checked_sub(self.virtual_start)?)?;
        PhysRange::new(PhysAddr::new(physical), end - start).ok()
    }
}

/// Normalize classified Limine inputs without rounding into holes. Image-class
/// bytes outside the linked image are unused modules/padding and remain omitted.
/// Firmware classification must come from the same retained allowlist as uACPI.
pub fn prepare(
    image: Image,
    sections: [u64; 5],
    hhdm: u64,
    inputs: impl IntoIterator<Item = (u64, u64, aluminos_memory::boot::RegionKind)>,
) -> Result<BootManifest, &'static str> {
    use aluminos_memory::{
        VirtAddr,
        boot::{BootRegion, ImageLayout, RegionKind, boot_manifest},
    };
    if sections[0] != image.virtual_start || sections[4] != image.virtual_end {
        return Err("image symbols disagree with Limine");
    }
    let physical_image = image
        .physical_range(image.virtual_start, image.virtual_end)
        .ok_or("invalid image extent")?;
    let image_sections =
        [0, 1, 2, 3].map(|index| image.physical_range(sections[index], sections[index + 1]));
    let layout = ImageLayout::new(
        VirtAddr::new(image.virtual_start),
        [
            image_sections[0].ok_or("invalid requests extent")?,
            image_sections[1].ok_or("invalid text extent")?,
            image_sections[2].ok_or("invalid rodata extent")?,
            image_sections[3].ok_or("invalid data extent")?,
        ],
    )
    .map_err(|_| "invalid image layout")?;
    let mut regions = [BootRegion {
        range: PhysRange::new(PhysAddr::new(0), 4096).unwrap(),
        kind: RegionKind::Reserved,
    }; 256];
    let mut count = 0;
    let mut append = |range: PhysRange, kind: RegionKind| -> Result<(), &'static str> {
        let slot = regions
            .get_mut(count)
            .ok_or("boot region capacity exceeded")?;
        *slot = BootRegion { range, kind };
        count += 1;
        Ok(())
    };
    for (start, length, kind) in inputs {
        let range = PhysRange::new(PhysAddr::new(start), length)
            .map_err(|_| "unaligned, empty or wrapping boot region")?;
        if kind != RegionKind::Image {
            if range.overlaps(physical_image) {
                return Err("image is not classified as executable RAM");
            }
            append(range, kind)?;
        } else if !range.overlaps(physical_image) {
            append(range, RegionKind::Reserved)?;
        } else {
            let inside_start = start.max(physical_image.start().get());
            let inside_end = range.end().get().min(physical_image.end().get());
            if start < inside_start {
                append(
                    PhysRange::new(PhysAddr::new(start), inside_start - start)
                        .map_err(|_| "invalid image prefix")?,
                    RegionKind::Reserved,
                )?;
            }
            append(
                PhysRange::new(PhysAddr::new(inside_start), inside_end - inside_start)
                    .map_err(|_| "invalid image intersection")?,
                RegionKind::Image,
            )?;
            if inside_end < range.end().get() {
                append(
                    PhysRange::new(PhysAddr::new(inside_end), range.end().get() - inside_end)
                        .map_err(|_| "invalid image suffix")?,
                    RegionKind::Reserved,
                )?;
            }
        }
    }
    boot_manifest(&regions[..count], &layout, hhdm).map_err(|_| "invalid retained mapping manifest")
}
