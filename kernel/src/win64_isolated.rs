#![forbid(unsafe_code)]
//! Restricted Win64 children get private frames and a reservation in the
//! global address allocator. No host code, TEB, heap or stack is mapped.
//! Only the parent can supply an image. Imports are checked before admission.
use aluminos_win64::{pe::PeImage, security::Token};

use crate::{
    arch::vmx::{self, UserCpu, UserExit},
    frame_owner::Pages,
    win64_runtime::ImageReservation,
};
use alloc::{vec, vec::Vec};
use aluminos_acpi::host::Host;
use aluminos_hypervisor::private_space::{Access, PrivateSpace, Roots};
use aluminos_win64::{
    abi::Win32Api,
    derpl_ffi::process_sync::*,
    isolated::{Gates, Images},
    loader::LoadedImagePlan,
    pe::SectionAccess,
    teb::{Peb, Teb},
};
use core::mem::{offset_of, size_of};

const PAGE: usize = 4096;
const ACCESS_VIOLATION: u32 = 0xc0000005;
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
    cmd_len: usize,
    cmd_units: usize,
    tls_bytes: usize,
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
            pending.extend(dep.imports_dlls.iter().cloned());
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
            cmd_len: cmd.len(),
            cmd_units: cmd.encode_utf16().count(),
            tls_bytes: images.tls_bytes,
            stack,
            token,
        })
    }

    // The loader has already relocated all dependencies into one private
    // window. Describe its final page permissions and gate addresses using
    // the assigned PID, which is only available when the worker starts.
    fn bind_window(&self, pid: u32, pin: u64, low: bool) -> Result<(), u32> {
        fn check(r: WpsResult) -> Result<u64, u32> {
            if r.error == 0 {
                Ok(r.value)
            } else {
                Err(r.error)
            }
        }
        check(wps_image_begin(
            pid,
            self.base,
            self.token.restricted,
            self.token.kind,
            pin,
            low,
            self.control.range().end().get(),
        ))?;
        let image = self.peb - PAGE;
        check(wps_image_add(
            pid,
            &[],
            false,
            image as u64,
            self.tls_bytes as u64,
            0,
            0,
        ))?;
        let mut start = 0;
        for pages in self.access[..image / PAGE].chunk_by(|a, b| a == b) {
            let size = pages.len() * PAGE;
            let mode = match pages[0] {
                Access::Absent => 0,
                Access::Read => 1,
                Access::Data => 3,
                Access::Code => 5,
            };
            if mode != 0 {
                check(wps_image_protect(pid, 0, start as u64, size as u64, mode))?;
            }
            start += size;
        }
        let mut rip = self.base + image as u64;
        while let Some(api) = self.gates.decode(rip) {
            macro_rules! gate_name {
                ($($name:ident),*)=>{match api{$(Win32Api::$name=>stringify!($name),)* _=>return Err(NOT_SUPPORTED)}};
            }
            let name = gate_name!(
                ExitProcess,
                ExitThread,
                GetLastError,
                SetLastError,
                GetCurrentThreadId,
                GetCurrentProcessId,
                GetCurrentThread,
                GetCurrentProcess,
                GetCommandLineA,
                GetCommandLineW,
                GetTickCount,
                GetTickCount64,
                QueryPerformanceCounter,
                QueryPerformanceFrequency
            );
            if check(wps_image_bind(pid, 0, b"kernel32.dll", name.as_bytes(), 0))? != rip {
                return Err(BAD_IMAGE);
            }
            rip += 4;
        }
        let layout = wps_image_layout(pid, self.cmd_len as u64, self.cmd_units as u64);
        if check(layout)? != self.bytes() || layout.extra != self.peb() {
            return Err(BAD_IMAGE);
        }
        Ok(())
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
        let Ok(pid) = u32::try_from(pid) else {
            return BAD_IMAGE;
        };
        if let Err(e) = self.bind_window(pid, caps.pin_controls, caps.requires_low_4g) {
            return e;
        }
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
            let arg = cpu.regs.rcx;
            let error =
                u32::from_le_bytes(self.memory.as_bytes()[last..last + 4].try_into().unwrap());
            let r = wps_image_invoke(
                pid,
                cpu.rip,
                tid,
                arg,
                Host::now_ns(self.window.host),
                error,
                true,
            );
            if r.error != 0 {
                return r.error;
            }
            match r.flags {
                1 => return r.value as u32,
                2 => self.memory.as_bytes_mut()[last..last + 4]
                    .copy_from_slice(&(r.extra as u32).to_le_bytes()),
                3 if !self.write_word(arg, r.extra) => return ACCESS_VIOLATION,
                _ => {}
            }
            cpu.regs.rax = r.value;
            cpu.rip += 2;
        }
        1
    }
}
