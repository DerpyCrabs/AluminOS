//! Import gates for a process whose addresses cannot be dereferenced by
//! native Win64 thunks. Only a fault at the exact gate entry is a call.
use crate::{abi::Win32Api, extended_abi::canonical_system_dll};
use alloc::vec::Vec;

pub fn lookup(dll: &str, name: &str) -> Option<Win32Api> {
    use Win32Api::*;
    if !canonical_system_dll(dll).eq_ignore_ascii_case("kernel32") {
        return None;
    }
    let api = Win32Api::lookup("kernel32.dll", name)?;
    match api {
        ExitProcess
        | ExitThread
        | GetLastError
        | SetLastError
        | GetCurrentThreadId
        | GetCurrentProcessId
        | GetCurrentThread
        | GetCurrentProcess
        | GetCommandLineA
        | GetCommandLineW
        | GetTickCount
        | GetTickCount64
        | QueryPerformanceCounter
        | QueryPerformanceFrequency => Some(api),
        _ => None,
    }
}

const SLOT: [u8; 4] = [0x0f, 0x0b, 0xc3, 0xcc]; // ud2; ret; int3
pub struct Gates {
    base: u64,
    calls: Vec<Win32Api>,
}
impl Gates {
    pub fn new(base: u64) -> Self {
        Self {
            base,
            calls: Vec::new(),
        }
    }
    pub fn bind(&mut self, dll: &str, name: &str) -> Option<u64> {
        let api = lookup(dll, name)?;
        let slot = self
            .calls
            .iter()
            .position(|&a| a == api)
            .unwrap_or_else(|| {
                self.calls.push(api);
                self.calls.len() - 1
            });
        self.base.checked_add((slot * SLOT.len()) as u64)
    }
    pub fn emit(&self, window: &mut [u8]) -> Option<()> {
        let bytes = window.get_mut(..self.calls.len() * SLOT.len())?;
        for slot in bytes.chunks_exact_mut(SLOT.len()) {
            slot.copy_from_slice(&SLOT);
        }
        Some(())
    }
    pub fn decode(&self, rip: u64) -> Option<Win32Api> {
        let off = usize::try_from(rip.checked_sub(self.base)?).ok()?;
        if off % SLOT.len() != 0 {
            return None;
        }
        self.calls.get(off / SLOT.len()).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_issued_entries_are_calls() {
        let mut gates = Gates::new(0x10000);
        assert_eq!(gates.bind("kernel32.dll", "GetLastError"), Some(0x10000));
        assert_eq!(gates.bind("kernelbase.dll", "GetLastError"), Some(0x10000));
        assert_eq!(
            gates.bind("api-ms-win-core-processthreads-l1-1-0.dll", "ExitProcess"),
            Some(0x10004)
        );
        assert!(gates.bind("kernel32.dll", "CreateProcessW").is_none());
        assert!(gates.bind("other.dll", "GetLastError").is_none());
        let mut bytes = [0; 8];
        assert_eq!(gates.emit(&mut bytes[..7]), None);
        gates.emit(&mut bytes).unwrap();
        assert_eq!(bytes[..4], SLOT);
        for bad in [0, 0xffff, 0x10001, 0x10006, 0x10008, u64::MAX] {
            assert_eq!(gates.decode(bad), None);
        }
        assert_eq!(gates.decode(0x10004), Some(Win32Api::ExitProcess));
    }
}

use crate::pe::{ExportTarget, ImportSymbol, PeError, PeImage};

// Images are all assigned addresses before imports are bound, so an import
// cycle does not recursively instantiate another copy of a DLL.
pub struct Image<'a> {
    pub name: &'a str,
    pub pe: &'a PeImage<'a>,
    pub offset: usize,
    pub tls: usize,
}
pub struct Images<'a> {
    pub files: Vec<Image<'a>>,
    pub end: usize,
    pub tls_bytes: usize,
}
impl<'a> Images<'a> {
    pub fn new(
        main: &'a PeImage<'a>,
        libraries: impl Iterator<Item = (&'a str, &'a PeImage<'a>)>,
    ) -> Result<Self, PeError> {
        let mut files = Vec::new();
        let mut end = 0usize;
        let mut tls_bytes = 0usize;
        for (name, pe) in core::iter::once(("", main)).chain(libraries) {
            if files.len() >= 128 || pe.is_dll != !files.is_empty() || pe.size_of_image == 0 {
                return Err(PeError::Invalid);
            }
            let offset = end.next_multiple_of(65536);
            end = offset
                .checked_add(pe.size_of_image as usize)
                .ok_or(PeError::Bounds)?
                .next_multiple_of(4096);
            let tls = tls_bytes;
            tls_bytes = tls_bytes
                .checked_add(pe.tls_storage()?.next_multiple_of(16))
                .ok_or(PeError::Bounds)?;
            if end > 512 * 1024 * 1024 || tls_bytes > 16 * 1024 * 1024 {
                return Err(PeError::Bounds);
            }
            files.push(Image {
                name,
                pe,
                offset,
                tls,
            });
        }
        Ok(Self {
            files,
            end,
            tls_bytes,
        })
    }
    fn index(&self, dll: &str) -> Option<usize> {
        if dll.is_empty() {
            return None;
        }
        self.files.iter().position(|f| {
            f.name.eq_ignore_ascii_case(dll)
                || f.name
                    .strip_suffix(".dll")
                    .is_some_and(|stem| stem.eq_ignore_ascii_case(dll))
        })
    }
    pub fn resolve(
        &self,
        base: u64,
        gates: &mut Gates,
        dll: &str,
        symbol: ImportSymbol<'_>,
        depth: usize,
    ) -> Option<u64> {
        if depth >= 16 {
            return None;
        }
        let Some(index) = self.index(dll) else {
            return match symbol {
                ImportSymbol::Name(name) => gates.bind(dll, name),
                _ => None,
            };
        };
        let file = &self.files[index];
        let exports = file.pe.exports.as_ref()?;
        let target = match symbol {
            ImportSymbol::Name(name) => exports.find_by_name(name)?,
            ImportSymbol::Ordinal(num) => exports.find_by_ordinal(num)?,
        };
        match target {
            ExportTarget::Rva(rva) if *rva != 0 && *rva < file.pe.size_of_image => {
                base.checked_add(file.offset as u64 + u64::from(*rva))
            }
            ExportTarget::Forwarder(text) => {
                let (dll, name) = text.rsplit_once('.')?;
                let symbol = if let Some(n) = name.strip_prefix('#') {
                    ImportSymbol::Ordinal(n.parse().ok()?)
                } else {
                    ImportSymbol::Name(name)
                };
                self.resolve(base, gates, dll, symbol, depth + 1)
            }
            _ => None,
        }
    }

    pub fn initialization_order(&self) -> Vec<usize> {
        fn visit(set: &Images<'_>, idx: usize, seen: &mut [bool], out: &mut Vec<usize>) {
            if core::mem::replace(&mut seen[idx], true) {
                return;
            }
            for name in &set.files[idx].pe.imports_dlls {
                if let Some(dep) = set.index(name) {
                    visit(set, dep, seen, out);
                }
            }
            out.push(idx);
        }
        let mut out = Vec::new();
        visit(self, 0, &mut [false; 128], &mut out);
        out
    }
}
