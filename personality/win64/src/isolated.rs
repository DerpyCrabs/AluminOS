use crate::{abi::Win32Api, derpl_ffi::process_sync::*, process::EngineProcess};
use alloc::vec::Vec;

// Bind relative to an aligned image even during the zero-base admission pass.
// The kernel checks the physical VM controls before it creates a guest.
const ORIGIN: u64 = 65536;
const GATE_PAGE: u64 = ORIGIN + 4096;
const SLOT: [u8; 4] = [0x0f, 0x0b, 0xc3, 0xcc];

fn begin() -> Option<EngineProcess> {
    let mut process = EngineProcess::new();
    let pid = process.start().ok()?;
    (wps_image_begin(pid, ORIGIN, true, 1, 1 << 38, false, 0).error == 0).then_some(process)
}

fn api(number: u64) -> Option<&'static str> {
    const NAMES: [&str; 14] = [
        "ExitProcess",
        "ExitThread",
        "GetLastError",
        "SetLastError",
        "GetCurrentThreadId",
        "GetCurrentProcessId",
        "GetCurrentThread",
        "GetCurrentProcess",
        "GetCommandLineA",
        "GetCommandLineW",
        "GetTickCount",
        "GetTickCount64",
        "QueryPerformanceCounter",
        "QueryPerformanceFrequency",
    ];
    NAMES.get(number.checked_sub(1)? as usize).copied()
}

pub fn lookup(dll: &str, name: &str) -> Option<Win32Api> {
    let mut gates = Gates::new(0);
    let address = gates.bind(dll, name)?;
    gates.decode(address)
}

pub struct Gates {
    base: u64,
    process: EngineProcess,
    bytes: usize,
}
impl Gates {
    pub fn new(base: u64) -> Self {
        Self { base, process: EngineProcess::new(), bytes: 0 }
    }
    pub fn bind(&mut self, dll: &str, name: &str) -> Option<u64> {
        if self.process.pid() == 0 {
            let process = begin()?;
            if wps_image_add(process.pid(), &[], false, 4096, 0, 0, 0).error != 0 {
                return None;
            }
            self.process = process;
        }
        let r = wps_image_bind(self.process.pid(), 0, dll.as_bytes(), name.as_bytes(), 0);
        let offset = r.value.checked_sub(GATE_PAGE)?;
        let address = self.base.checked_add(offset)?;
        self.bytes = self.bytes.max(offset as usize + SLOT.len());
        Some(address)
    }
    pub fn emit(&self, window: &mut [u8]) -> Option<()> {
        for slot in window.get_mut(..self.bytes)?.chunks_exact_mut(SLOT.len()) {
            slot.copy_from_slice(&SLOT);
        }
        Some(())
    }
    pub fn decode(&self, rip: u64) -> Option<Win32Api> {
        let offset = rip.checked_sub(self.base)?;
        if offset >= self.bytes as u64 {
            return None;
        }
        let r = wps_image_decode(self.process.pid(), GATE_PAGE + offset);
        Win32Api::lookup("kernel32.dll", api(r.value)?)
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
        assert_eq!(gates.bind("api-ms-win-core-processthreads-l1-1-0.dll", "ExitProcess"), Some(0x10004));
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
    process: EngineProcess,
}
impl<'a> Images<'a> {
    pub fn new(
        main: &'a PeImage<'a>,
        libraries: impl Iterator<Item = (&'a str, &'a PeImage<'a>)>,
    ) -> Result<Self, PeError> {
        let process = begin().ok_or(PeError::Bounds)?;
        let pid = process.pid();
        let mut files = Vec::new();
        let mut end = 0;
        let mut tls_bytes = 0;
        for (index, (name, pe)) in core::iter::once(("", main)).chain(libraries).enumerate() {
            if index >= 128 || pe.is_dll != (index != 0) || pe.size_of_image == 0 {
                return Err(PeError::Invalid);
            }
            let storage = pe.tls_storage()?;
            let r = wps_image_add(
                pid,
                name.as_bytes(),
                pe.is_dll,
                pe.size_of_image as u64,
                storage as u64,
                pe.entry_rva as u64,
                pe.size_of_headers as u64,
            );
            if r.error != 0 {
                return Err(PeError::Bounds);
            }
            let offset = (r.value - ORIGIN) as usize;
            let tls = r.extra as usize;
            end = (offset + pe.size_of_image as usize).next_multiple_of(4096);
            tls_bytes = tls + storage.next_multiple_of(16);
            if let Some(exports) = &pe.exports {
                for e in &exports.entries {
                    let (rva, forward) = match &e.target {
                        ExportTarget::Rva(rva) if *rva != 0 && *rva < pe.size_of_image => (*rva, ""),
                        ExportTarget::Forwarder(f) if !f.is_empty() => (0, f.as_str()),
                        _ => continue,
                    };
                    let name = e.name.as_deref().unwrap_or_default();
                    if wps_image_define(
                        pid,
                        index,
                        name.as_bytes(),
                        e.ordinal as u32,
                        rva as u64,
                        forward.as_bytes(),
                    )
                    .error
                        != 0
                    {
                        return Err(PeError::Invalid);
                    }
                }
            }
            files.push(Image { name, pe, offset, tls });
        }
        Ok(Self { files, end, tls_bytes, process })
    }
    fn index(&self, dll: &str) -> Option<usize> {
        if dll.is_empty() {
            return None;
        }
        self.files.iter().position(|f| {
            f.name.eq_ignore_ascii_case(dll)
                || f.name.strip_suffix(".dll").is_some_and(|stem| stem.eq_ignore_ascii_case(dll))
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
        let (name, ordinal) = match symbol {
            ImportSymbol::Name(s) => (s, 0),
            ImportSymbol::Ordinal(n) => ("", n as u32),
        };
        let r = wps_image_bind(self.process.pid(), 0, dll.as_bytes(), name.as_bytes(), ordinal);
        if r.error != 0 {
            return None;
        }
        if r.extra != 0 {
            return gates.bind("kernel32.dll", api(r.extra)?);
        }
        base.checked_add(r.value.checked_sub(ORIGIN)?)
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
