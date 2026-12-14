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

/// Process-local DLL lookup inside the shared virtual address space. A failed
/// lookup or a recursive import in one loader must not poison another process.
#[derive(Default)]
pub struct ModuleIndex {
    executables: alloc::collections::BTreeMap<u64, u64>,
    names: alloc::collections::BTreeMap<u64, alloc::collections::BTreeMap<alloc::string::String, ModuleState>>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ModuleState {
    Loading,
    Attaching { base: u64, teb: u64 },
    Loaded(u64),
    Missing,
}

impl ModuleIndex {
    pub fn publish_executable(&mut self, pid: u64, name: &str, base: u64) {
        self.executables.insert(pid, base);
        self.publish(pid, name, Some(base));
    }

    pub fn executable(&self, pid: u64) -> Option<u64> {
        self.executables.get(&pid).copied()
    }

    pub fn begin(&mut self, pid: u64, name: &str) -> Option<ModuleState> {
        let names = self.names.entry(pid).or_default();
        if let Some(state) = names.get(name) {
            return Some(*state);
        }
        names.insert(name.into(), ModuleState::Loading);
        None
    }

    pub fn publish(&mut self, pid: u64, name: &str, base: Option<u64>) {
        let state = base.map_or(ModuleState::Missing, ModuleState::Loaded);
        self.names.entry(pid).or_default().insert(name.into(), state);
    }

    pub fn attaching(&mut self, pid: u64, name: &str, base: u64, teb: u64) {
        self.names.entry(pid).or_default().insert(name.into(), ModuleState::Attaching { base, teb });
    }

    /// A rejected process attach can be retried by a later LoadLibrary.
    pub fn fail(&mut self, pid: u64, name: &str) -> u32 {
        let names = self.names.entry(pid).or_default();
        if matches!(names.get(name), Some(ModuleState::Attaching { .. })) {
            names.remove(name);
            return 1114; // ERROR_DLL_INIT_FAILED
        }
        names.insert(name.into(), ModuleState::Missing);
        126 // ERROR_MOD_NOT_FOUND
    }

    pub fn address(&self, pid: u64, name: &str, caller: u64) -> Option<u64> {
        match self.names.get(&pid)?.get(name)? {
            ModuleState::Loaded(addr) => Some(*addr),
            ModuleState::Attaching { base, teb } if *teb == caller => Some(*base),
            _ => None,
        }
    }

    pub fn retire_pid(&mut self, pid: u64) {
        self.executables.remove(&pid);
        self.names.remove(&pid);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn module_index_retire_pid_removes_only_target_process() {
        let mut idx = ModuleIndex::default();
        idx.publish_executable(100, "steam.exe", 0x1000);
        idx.publish_executable(102, "steamwebhelper.exe", 0x2000);
        idx.publish(102, "libcef.dll", Some(0x3000));
        idx.retire_pid(102);
        assert_eq!(idx.executable(100), Some(0x1000));
        assert_eq!(idx.executable(102), None);
        assert_eq!(idx.address(102, "libcef.dll", 0), None);
    }
}

#[test]
fn dll_instances_recursive_loads_and_lookup_failures_are_process_local() {
    let mut index = ModuleIndex::default();
    assert_eq!(index.begin(1, "runtime.dll"), None);
    assert_eq!(index.begin(1, "runtime.dll"), Some(ModuleState::Loading));
    assert_eq!(index.begin(2, "runtime.dll"), None);
    index.publish(2, "runtime.dll", Some(0x20000));
    index.publish(1, "runtime.dll", Some(0x10000));
    index.publish(3, "runtime.dll", None);
    assert_eq!(index.begin(3, "runtime.dll"), Some(ModuleState::Missing));
    assert_eq!(index.address(1, "runtime.dll", 0), Some(0x10000));
    assert_eq!(index.address(2, "runtime.dll", 0), Some(0x20000));
    assert_eq!(index.address(3, "runtime.dll", 0), None);
}


#[test]
fn unnamed_module_is_the_callers_executable() {
    let mut index = ModuleIndex::default();
    index.publish_executable(10, "host.exe", 0x10000);
    index.publish_executable(11, "worker.exe", 0x20000);
    index.publish_executable(12, "worker.exe", 0x30000);
    index.publish(11, "worker.dll", Some(0x40000));
    assert_eq!(index.executable(10), Some(0x10000));
    assert_eq!(index.executable(11), Some(0x20000));
    assert_eq!(index.executable(12), index.address(12, "worker.exe", 0));
    assert_eq!(index.executable(13), None);
}

#[test]
fn rejected_attach_revokes_recursive_lookup_and_allows_retry() {
    let mut index = ModuleIndex::default();
    index.attaching(1, "reject.dll", 0x20000, 101);
    assert_eq!(index.address(1, "reject.dll", 101), Some(0x20000));
    assert_eq!(index.address(1, "reject.dll", 102), None);
    assert_eq!(index.fail(1, "reject.dll"), 1114);
    assert_eq!(index.address(1, "reject.dll", 101), None);
    assert_eq!(index.begin(1, "reject.dll"), None);
    assert_eq!(index.fail(1, "reject.dll"), 126);
}
