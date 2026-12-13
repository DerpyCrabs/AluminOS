#![forbid(unsafe_code)]
//! Restricted Win64 children get private frames and a reservation in the
//! global address allocator. No host code, TEB, heap or stack is mapped.
//! Only the parent can supply an image. Imports are checked before admission.
use aluminos_win64::{pe::PeImage, security::Token};

use crate::{
    win64_runtime::ImageReservation,
    arch::{
        vmx::{self, UserCpu, UserExit},
    },
    frame_owner::Pages,
};
use alloc::{vec, vec::Vec};
use aluminos_acpi::host::Host;
use aluminos_hypervisor::private_space::{Access, PrivateSpace, Roots};
use aluminos_win64::{
    abi::Win32Api,
    isolated::{Gates, Images},
    loader::LoadedImagePlan,
    pe::SectionAccess,
    teb::{Peb, Teb},
};
use core::mem::{offset_of, size_of};

const PAGE: usize = 4096;
const ACCESS_VIOLATION: u32 = 0xc0000005;
const ILLEGAL_INSTRUCTION: u32 = 0xc000001d;
const NOT_SUPPORTED: u32 = 50;
const NO_MEMORY: u32 = 8;
const BAD_IMAGE: u32 = 193;

struct Initializer {
    address: u64,
    module: u64,
    dll_entry: bool,
}

pub(crate) struct Child {
    window: ImageReservation,
    memory: Pages<'static>,
    control: Pages<'static>,
    access: Vec<Access>,
    roots: Roots,
    entry: u64,
    init: Vec<Initializer>,
    returned: u64,
    gates: Gates,
    base: u64,
    peb: usize,
    teb: usize,
    ansi: usize,
    wide: usize,
    stack: usize,
    token: Token,
}

fn put(bytes: &mut [u8], off: usize, value: u64) {
    bytes[off..off + 8].copy_from_slice(&value.to_le_bytes());
}
impl Child {
    pub fn base(&self) -> u64 {
        self.base
    }
    pub fn peb(&self) -> u64 {
        self.base + self.peb as u64
    }
    pub fn bytes(&self) -> u64 {
        (self.access.len() * PAGE) as u64
    }
    pub fn prepare(pe: &PeImage<'_>, cmd: &str, dir: &str, token: Token) -> Result<Self, u32> {
        if !token.restricted || token.kind != 1 || pe.is_dll {
            return Err(NOT_SUPPORTED);
        }
        let mut files = Vec::new();
        let mut pending = pe.imports_dlls.clone();
        let mut seen = alloc::collections::BTreeSet::new();
        while let Some(dll) = pending.pop() {
            if crate::win64_runtime::isolated_system_dll(&dll) {
                continue;
            }
            let key = dll.to_ascii_lowercase();
            if !seen.insert(key.clone()) {
                continue;
            }
            if seen.len() >= 128 {
                return Err(BAD_IMAGE);
            }
            let bytes = crate::win64_runtime::isolated_library(&dll, dir).ok_or(126u32)?;
            let dep = PeImage::parse(&bytes).map_err(|_| BAD_IMAGE)?;
            if !dep.is_dll {
                return Err(BAD_IMAGE);
            }
            pending.extend(dep.imports_dlls);
            files.push((key, bytes));
        }
        let parsed = files
            .iter()
            .map(|(name, data)| PeImage::parse(data).map(|p| (name.as_str(), p)))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| BAD_IMAGE)?;
        let images =
            Images::new(pe, parsed.iter().map(|(name, p)| (*name, p))).map_err(|_| BAD_IMAGE)?;
        let mut probe = Gates::new(0);
        let mut missing = 0;
        let mut linked = 0;
        for file in &images.files {
            for import in file.pe.file_imports(false).map_err(|_| BAD_IMAGE)? {
                for symbol in import.symbols {
                    if images
                        .resolve(0, &mut probe, import.dll, symbol, 0)
                        .is_some()
                    {
                        linked += 1;
                    } else {
                        missing += 1;
                    }
                }
            }
        }
        if crate::browser_guest::wait_tracing::enabled() {
            crate::application_runtime::log_line(format_args!(
                "AluminOS: win64-isolated admission images={} linked={linked} missing={missing} tls_bytes={}",
                images.files.len(),
                images.tls_bytes
            ));
        }
        if missing != 0 {
            return Err(NOT_SUPPORTED);
        }
        let (host, frames) = crate::win64_runtime::isolated_host().ok_or(NO_MEMORY)?;
        let caps = vmx::probe_vmx_capabilities().map_err(|_| NOT_SUPPORTED)?;
        if caps.pin_controls & (1 << 38) == 0 {
            return Err(NOT_SUPPORTED);
        }
        let image = images.end;
        if image == 0 || image > 512 * 1024 * 1024 || cmd.len() > 131072 {
            return Err(BAD_IMAGE);
        }
        let peb = image + PAGE;
        let teb = peb + size_of::<Peb>().next_multiple_of(PAGE);
        let vector = teb + size_of::<Teb>().next_multiple_of(PAGE);
        let tls_data = vector + PAGE;
        let ansi = tls_data + images.tls_bytes;
        let wide = (ansi + cmd.len() + 1).next_multiple_of(2);
        let guard = (wide + 2 * (cmd.encode_utf16().count() + 1)).next_multiple_of(PAGE);
        let stack = guard + PAGE;
        let length = stack + 1024 * 1024;
        let reservation = host
            .reserve_owned(length as u64, 65536)
            .map_err(|_| NO_MEMORY)?;
        let base = reservation.address();
        let window = ImageReservation::new(host, reservation);
        let layout = PrivateSpace::new(base, length / PAGE).map_err(|_| BAD_IMAGE)?;
        let mut memory = frames
            .allocate(layout.pages() as u64, 1)
            .map_err(|_| NO_MEMORY)?;
        let control = frames.allocate(2, 1).map_err(|_| NO_MEMORY)?;
        if caps.requires_low_4g && control.range().end().get() > 1 << 32 {
            return Err(NOT_SUPPORTED);
        }
        let hpa = memory.range().start().get();
        let bytes = memory.as_bytes_mut();
        let mut gates = Gates::new(base + image as u64);
        let mut access = vec![Access::Absent; length / PAGE];
        let mut init = Vec::new();
        let entry = base + u64::from(pe.entry_rva);
        put(
            bytes,
            teb + offset_of!(Teb, tls_pointer),
            base + vector as u64,
        );
        for index in images.initialization_order() {
            let file = &images.files[index];
            let start = file.offset;
            let module = base + start as u64;
            let end = start + file.pe.size_of_image as usize;
            let plan = LoadedImagePlan::prepare_into(
                file.pe,
                module,
                &mut bytes[start..end],
                &mut |dll, sym| images.resolve(base, &mut gates, dll, sym, 0),
            )
            .map_err(|_| BAD_IMAGE)?;
            access[start / PAGE..(start + file.pe.size_of_headers as usize).div_ceil(PAGE)]
                .fill(Access::Read);
            for (span, mode) in plan.protections {
                if span.is_empty() {
                    continue;
                }
                let rights = match mode {
                    SectionAccess::ReadOnly => Access::Read,
                    SectionAccess::ReadWrite => Access::Data,
                    SectionAccess::ReadExecute => Access::Code,
                    SectionAccess::ReadWriteExecute => return Err(NOT_SUPPORTED),
                };
                for page in
                    &mut access[(start + span.start) / PAGE..(start + span.end).div_ceil(PAGE)]
                {
                    if *page != Access::Absent && *page != rights {
                        return Err(BAD_IMAGE);
                    }
                    *page = rights;
                }
            }
            let executable = |va: u64| {
                va.checked_sub(base).is_some_and(|offset| {
                    let offset = offset as usize;
                    (start..end).contains(&offset) && access[offset / PAGE] == Access::Code
                })
            };
            if let Some(tls) = plan.tls {
                let slot = (tls.address_of_index - base) as usize;
                if access[slot / PAGE] != Access::Data || access[(slot + 3) / PAGE] != Access::Data
                {
                    return Err(BAD_IMAGE);
                }
                let data = tls_data + file.tls;
                if plan.tls_template.len() + tls.size_of_zero_fill as usize
                    != file.pe.tls_storage().map_err(|_| BAD_IMAGE)?
                {
                    return Err(BAD_IMAGE);
                }
                bytes[slot..slot + 4].copy_from_slice(&(index as u32).to_le_bytes());
                bytes[data..data + plan.tls_template.len()].copy_from_slice(&plan.tls_template);
                put(bytes, vector + index * 8, base + data as u64);
                for address in tls.callback_vas {
                    if !executable(address) {
                        return Err(BAD_IMAGE);
                    }
                    init.push(Initializer {
                        address,
                        module,
                        dll_entry: false,
                    });
                }
            }
            if plan.entry_va != 0 && !executable(plan.entry_va) {
                return Err(BAD_IMAGE);
            }
            if index != 0 && plan.entry_va != 0 {
                init.push(Initializer {
                    address: plan.entry_va,
                    module,
                    dll_entry: true,
                });
            }
        }
        gates.emit(&mut bytes[image..peb - 4]).ok_or(NO_MEMORY)?;
        bytes[peb - 4..peb].copy_from_slice(&[0x0f, 0x0b, 0xcc, 0xcc]);
        let returned = base + (peb - 4) as u64;
        access[image / PAGE] = Access::Code;
        access[peb / PAGE..].fill(Access::Data);
        access[guard / PAGE] = Access::Absent;
        bytes[ansi..ansi + cmd.len()].copy_from_slice(cmd.as_bytes());
        for (i, c) in cmd.encode_utf16().enumerate() {
            bytes[wide + 2 * i..wide + 2 * i + 2].copy_from_slice(&c.to_le_bytes());
        }
        put(bytes, peb + offset_of!(Peb, image_base_address), base);
        let roots = layout.install(hpa, bytes, &access).map_err(|_| BAD_IMAGE)?;
        Ok(Self {
            window,
            memory,
            control,
            access,
            roots,
            entry,
            init,
            returned,
            gates,
            base,
            peb,
            teb,
            ansi,
            wide,
            stack,
            token,
        })
    }

    fn write_word(&mut self, address: u64, value: u64) -> bool {
        let Some(off) = address.checked_sub(self.base).map(|n| n as usize) else {
            return false;
        };
        let Some(last) = off.checked_add(7) else {
            return false;
        };
        if !self
            .access
            .get(off / PAGE..=last / PAGE)
            .is_some_and(|pages| pages.iter().all(|&a| a == Access::Data))
        {
            return false;
        }
        put(self.memory.as_bytes_mut(), off, value);
        true
    }

    pub fn run(mut self, pid: u64, tid: u64, mut cancelled: impl FnMut() -> bool) -> u32 {
        let trace = crate::browser_guest::wait_tracing::enabled();
        let gs = self.base + self.teb as u64;
        let top = self.base + self.bytes();
        let rsp = top - 40;
        let peb = self.peb();
        let bytes = self.memory.as_bytes_mut();
        for (off, value) in [
            (offset_of!(Teb, exception_list), u64::MAX),
            (offset_of!(Teb, stack_base), top),
            (offset_of!(Teb, stack_limit), self.base + self.stack as u64),
            (offset_of!(Teb, self_ptr), gs),
            (offset_of!(Teb, peb), peb),
            (offset_of!(Teb, client_id_process), pid),
            (offset_of!(Teb, client_id_thread), tid),
        ] {
            put(bytes, self.teb + off, value);
        }
        let last = self.teb + offset_of!(Teb, last_error);
        let mut starts = core::mem::take(&mut self.init).into_iter();
        let mut start = starts.next();
        let entry = self.entry;
        let make_cpu = |start: Option<&Initializer>| {
            let mut cpu = UserCpu::new(entry, rsp, gs);
            if let Some(init) = start {
                cpu.rip = init.address;
                cpu.regs.rcx = init.module;
                cpu.regs.rdx = 1; // DLL_PROCESS_ATTACH
                cpu.regs.r8 = peb;
            }
            cpu
        };
        let mut cpu = make_cpu(start.as_ref());
        put(bytes, (rsp - self.base) as usize, self.returned);
        let Ok(caps) = vmx::probe_vmx_capabilities() else {
            return NOT_SUPPORTED;
        };
        let base = self.control.range().start().get();
        let control = self.control.as_bytes_mut();
        for off in [0, PAGE] {
            control[off..off + 4].copy_from_slice(&caps.revision_id.to_le_bytes());
        }
        if trace {
            crate::application_runtime::log_line(format_args!(
                "AluminOS: win64-isolated enter pid={pid} tid={tid} integrity={:#x} pages={}",
                self.token.integrity,
                self.access.len()
            ));
        }
        while !cancelled() {
            match cpu.run(&caps, base, self.roots.ept.0, self.roots.cr3) {
                Ok(UserExit::Slice) => continue,
                Ok(UserExit::InvalidOpcode) => {}
                Ok(UserExit::Fault {
                    reason,
                    vector,
                    qualification,
                }) => {
                    if trace {
                        crate::application_runtime::log_line(format_args!(
                            "AluminOS: win64-isolated fault pid={pid} reason={reason} vector={vector:#x} qualification={qualification:#x} rip={:#x}",
                            cpu.rip
                        ));
                    }
                    return ACCESS_VIOLATION;
                }
                Err(error) => {
                    if trace {
                        crate::application_runtime::log_line(format_args!(
                            "AluminOS: win64-isolated vmx-error pid={pid} error={error:?}"
                        ));
                    }
                    return NOT_SUPPORTED;
                }
            }
            if cpu.rip == self.returned {
                let Some(finished) = start else {
                    return cpu.regs.rax as u32;
                };
                if finished.dll_entry && cpu.regs.rax as u32 == 0 {
                    return 0xc0000142;
                }
                start = starts.next();
                cpu = make_cpu(start.as_ref());
                put(
                    self.memory.as_bytes_mut(),
                    (rsp - self.base) as usize,
                    self.returned,
                );
                continue;
            }
            let Some(api) = self.gates.decode(cpu.rip) else {
                return ILLEGAL_INSTRUCTION;
            };
            use Win32Api::*;
            let arg = cpu.regs.rcx;
            cpu.regs.rax = match api {
                ExitProcess | ExitThread => return arg as u32,
                GetCurrentProcessId => pid,
                GetCurrentThreadId => tid,
                GetCurrentProcess => u64::MAX,
                GetCurrentThread => u64::MAX - 1,
                GetCommandLineA => self.base + self.ansi as u64,
                GetCommandLineW => self.base + self.wide as u64,
                GetLastError => {
                    u32::from_le_bytes(self.memory.as_bytes()[last..last + 4].try_into().unwrap())
                        .into()
                }
                SetLastError => {
                    self.memory.as_bytes_mut()[last..last + 4]
                        .copy_from_slice(&(arg as u32).to_le_bytes());
                    0
                }
                GetTickCount => (Host::now_ns(self.window.host) / 1_000_000) as u32 as u64,
                GetTickCount64 => Host::now_ns(self.window.host) / 1_000_000,
                QueryPerformanceCounter | QueryPerformanceFrequency => {
                    let value = if api == QueryPerformanceCounter {
                        Host::now_ns(self.window.host)
                    } else {
                        1_000_000_000
                    };
                    if !self.write_word(arg, value) {
                        return ACCESS_VIOLATION;
                    }
                    1
                }
                _ => return NOT_SUPPORTED,
            };
            cpu.rip += 2;
        }
        1
    }
}
