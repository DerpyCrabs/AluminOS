use crate::derpl_ffi::pe_loader::{self as ffi, WpePublication, safe};
use crate::pe::*;
use alloc::vec::Vec;
use core::ops::Range;
use core::sync::atomic::{AtomicU64, Ordering};
#[derive(Debug)]
pub struct LoadedImagePlan {
    pub exports: Option<alloc::sync::Arc<ExportDirectory>>,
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
        let mut entry_va = 0;
        let mut spans = alloc::vec![ffi::WpeRange::default(); pe.sections.len()];
        check(ffi::wpe_map(
            pe.bytes,
            load_base,
            image,
            &mut spans,
            &mut entry_va,
        ))?;
        let protections = spans
            .into_iter()
            .zip(&pe.sections)
            .map(|(span, s)| (span.at..span.at + span.size, s.access()))
            .collect();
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
            entry_va,
            tls,
            tls_template,
            pdata: pe.directories[3].range()?,
            protections,
        })
    }
}

pub struct ModuleIndex {
    id: u64,
}

impl Default for ModuleIndex {
    fn default() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        loop {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            match ffi::wpe_create(id) {
                0 => return Self { id },
                183 => continue,
                _ => panic!("Win64 loader allocation failed"),
            }
        }
    }
}

impl Drop for ModuleIndex {
    fn drop(&mut self) {
        ffi::wpe_destroy(self.id);
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ModuleState {
    Loading,
    Attaching { base: u64, teb: u64 },
    Loaded(u64),
    Missing,
}

impl ModuleIndex {
    fn set(&mut self, pid: u64, name: &str, item: WpePublication) {
        assert_eq!(ffi::wpe_publish(self.id, pid, name.as_bytes(), item), 0);
    }

    pub fn publish_executable(&mut self, pid: u64, name: &str, base: u64) {
        self.set(
            pid,
            name,
            WpePublication {
                base,
                main: true,
                ..Default::default()
            },
        );
    }

    pub fn executable(&self, pid: u64) -> Option<u64> {
        self.address(pid, "", 0)
    }

    pub fn begin(&mut self, pid: u64, name: &str) -> Option<ModuleState> {
        let mut m = ffi::WpeModule::default();
        if ffi::wpe_index_begin(self.id, pid, name.as_bytes(), &mut m) != 0 {
            return Some(ModuleState::Missing);
        }
        match m.state {
            0 => None,
            1 => Some(ModuleState::Loading),
            2 => Some(ModuleState::Attaching {
                base: m.base,
                teb: m.teb,
            }),
            3 => Some(ModuleState::Loaded(m.base)),
            _ => Some(ModuleState::Missing),
        }
    }

    pub fn publish(&mut self, pid: u64, name: &str, base: Option<u64>) {
        self.set(
            pid,
            name,
            WpePublication {
                base: base.unwrap_or(0),
                missing: base.is_none(),
                ..Default::default()
            },
        );
    }

    pub fn attaching(&mut self, pid: u64, name: &str, base: u64, teb: u64) {
        self.set(
            pid,
            name,
            WpePublication {
                base,
                teb,
                attaching: true,
                ..Default::default()
            },
        );
    }

    pub fn fail(&mut self, pid: u64, name: &str) -> u32 {
        ffi::wpe_index_fail(self.id, pid, name.as_bytes())
    }

    pub fn address(&self, pid: u64, name: &str, caller: u64) -> Option<u64> {
        let mut base = 0;
        (safe::wpe_handle(self.id, pid, name.as_bytes(), 0, caller, 2, &mut base) == 0)
            .then_some(base)
    }

    pub fn retire_pid(&mut self, pid: u64) {
        ffi::wpe_retire(self.id, pid);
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
    index.publish_executable(11, "other.exe", 0x50000);
    assert_eq!(index.executable(11), Some(0x50000));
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

#[test]
fn loader_drop_releases_instance_and_failed_publication_is_hidden() {
    let mut index = ModuleIndex::default();
    let id = index.id;
    index.publish(3, "late.dll", Some(0x10000));
    assert_eq!(index.fail(3, "late.dll"), 126);
    assert_eq!(index.address(3, "late.dll", 0), None);
    assert_eq!(index.begin(3, "late.dll"), Some(ModuleState::Missing));
    drop(index);
    assert_eq!(ffi::wpe_retire(id, 3), 4);
}
