//! Intel VMX register contract and per-CPU operations.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VmxError {
    Unsupported,
    FirmwarePolicy,
    VmFailInvalid,
    VmFailValid,
}

#[derive(Clone, Copy, Debug)]
pub struct VmxCapabilities {
    pub revision_id: u32,
    pub region_size: u16,
    pub memory_type: u8,
    pub requires_low_4g: bool,
    pub true_controls: bool,
    pub io_instruction_info: bool,
    pub timer_shift: u32,
    pub cr0_fixed0: u64,
    pub cr0_fixed1: u64,
    pub cr4_fixed0: u64,
    pub cr4_fixed1: u64,
    pub pin_controls: u64,
    pub proc_controls: u64,
    pub secondary_controls: u64,
    pub exit_controls: u64,
    pub entry_controls: u64,
    pub ept_vpid_cap: u64,
}

pub const fn adjust_cr0_for_vmx(current: u64, fixed0: u64, fixed1: u64) -> u64 {
    (current | fixed0) & fixed1
}
pub const fn adjust_cr4_for_vmx(current: u64, fixed0: u64, fixed1: u64) -> u64 {
    (current | fixed0 | (1 << 13)) & fixed1
}
pub const fn apply_vmx_control_mask(desired: u32, allowed0_allowed1: u64) -> u32 {
    (desired | allowed0_allowed1 as u32) & (allowed0_allowed1 >> 32) as u32
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VmxExitReason {
    ExceptionOrNmi,
    ExternalInterrupt,
    TripleFault,
    Cpuid,
    Hlt,
    Vmcall,
    CrAccess,
    IoInstruction,
    Rdmsr,
    Wrmsr,
    EptViolation,
    EptMisconfiguration,
    EntryFailure(u16),
    Other(u16),
}
impl VmxExitReason {
    pub const fn decode(raw: u32) -> Self {
        let basic = raw as u16;
        if raw & (1 << 31) != 0 {
            return Self::EntryFailure(basic);
        }
        match basic {
            0 => Self::ExceptionOrNmi,
            1 => Self::ExternalInterrupt,
            2 => Self::TripleFault,
            10 => Self::Cpuid,
            12 => Self::Hlt,
            18 => Self::Vmcall,
            28 => Self::CrAccess,
            30 => Self::IoInstruction,
            31 => Self::Rdmsr,
            32 => Self::Wrmsr,
            48 => Self::EptViolation,
            49 => Self::EptMisconfiguration,
            n => Self::Other(n),
        }
    }
}
pub struct VmxVmcsField;
impl VmxVmcsField {
    pub const GUEST_ES_SELECTOR: u32 = 0x0800;
    pub const GUEST_CS_SELECTOR: u32 = 0x0802;
    pub const GUEST_SS_SELECTOR: u32 = 0x0804;
    pub const GUEST_DS_SELECTOR: u32 = 0x0806;
    pub const GUEST_FS_SELECTOR: u32 = 0x0808;
    pub const GUEST_GS_SELECTOR: u32 = 0x080a;
    pub const GUEST_LDTR_SELECTOR: u32 = 0x080c;
    pub const GUEST_TR_SELECTOR: u32 = 0x080e;
    pub const HOST_ES_SELECTOR: u32 = 0x0c00;
    pub const HOST_CS_SELECTOR: u32 = 0x0c02;
    pub const HOST_SS_SELECTOR: u32 = 0x0c04;
    pub const HOST_DS_SELECTOR: u32 = 0x0c06;
    pub const HOST_FS_SELECTOR: u32 = 0x0c08;
    pub const HOST_GS_SELECTOR: u32 = 0x0c0a;
    pub const HOST_TR_SELECTOR: u32 = 0x0c0c;
    pub const GUEST_ES_LIMIT: u32 = 0x4800;
    pub const GUEST_CS_LIMIT: u32 = 0x4802;
    pub const GUEST_SS_LIMIT: u32 = 0x4804;
    pub const GUEST_DS_LIMIT: u32 = 0x4806;
    pub const GUEST_FS_LIMIT: u32 = 0x4808;
    pub const GUEST_GS_LIMIT: u32 = 0x480a;
    pub const GUEST_LDTR_LIMIT: u32 = 0x480c;
    pub const GUEST_TR_LIMIT: u32 = 0x480e;
    pub const GUEST_GDTR_LIMIT: u32 = 0x4810;
    pub const GUEST_IDTR_LIMIT: u32 = 0x4812;
    pub const GUEST_ES_ACCESS_RIGHTS: u32 = 0x4814;
    pub const GUEST_CS_ACCESS_RIGHTS: u32 = 0x4816;
    pub const GUEST_SS_ACCESS_RIGHTS: u32 = 0x4818;
    pub const GUEST_DS_ACCESS_RIGHTS: u32 = 0x481a;
    pub const GUEST_FS_ACCESS_RIGHTS: u32 = 0x481c;
    pub const GUEST_GS_ACCESS_RIGHTS: u32 = 0x481e;
    pub const GUEST_LDTR_ACCESS_RIGHTS: u32 = 0x4820;
    pub const GUEST_TR_ACCESS_RIGHTS: u32 = 0x4822;
    pub const GUEST_CR0: u32 = 0x6800;
    pub const GUEST_CR3: u32 = 0x6802;
    pub const GUEST_CR4: u32 = 0x6804;
    pub const GUEST_ES_BASE: u32 = 0x6806;
    pub const GUEST_CS_BASE: u32 = 0x6808;
    pub const GUEST_SS_BASE: u32 = 0x680a;
    pub const GUEST_DS_BASE: u32 = 0x680c;
    pub const GUEST_FS_BASE: u32 = 0x680e;
    pub const GUEST_GS_BASE: u32 = 0x6810;
    pub const GUEST_LDTR_BASE: u32 = 0x6812;
    pub const GUEST_TR_BASE: u32 = 0x6814;
    pub const GUEST_GDTR_BASE: u32 = 0x6816;
    pub const GUEST_IDTR_BASE: u32 = 0x6818;
    pub const GUEST_DR7: u32 = 0x681a;
    pub const GUEST_RSP: u32 = 0x681c;
    pub const GUEST_RIP: u32 = 0x681e;
    pub const GUEST_RFLAGS: u32 = 0x6820;
    pub const HOST_CR0: u32 = 0x6c00;
    pub const HOST_CR3: u32 = 0x6c02;
    pub const HOST_CR4: u32 = 0x6c04;
    pub const HOST_FS_BASE: u32 = 0x6c06;
    pub const HOST_GS_BASE: u32 = 0x6c08;
    pub const HOST_TR_BASE: u32 = 0x6c0a;
    pub const HOST_GDTR_BASE: u32 = 0x6c0c;
    pub const HOST_IDTR_BASE: u32 = 0x6c0e;
    pub const HOST_SYSENTER_ESP: u32 = 0x6c10;
    pub const HOST_SYSENTER_EIP: u32 = 0x6c12;
    pub const HOST_RSP: u32 = 0x6c14;
    pub const HOST_RIP: u32 = 0x6c16;
    pub const EPTP: u32 = 0x201a;
    pub const GUEST_PHYSICAL_ADDRESS: u32 = 0x2400;
    pub const EXIT_REASON: u32 = 0x4402;
    pub const EXIT_QUALIFICATION: u32 = 0x6400;
    pub const GUEST_LINEAR_ADDRESS: u32 = 0x640a;
    pub const PIN_CONTROLS: u32 = 0x4000;
    pub const PROC_CONTROLS: u32 = 0x4002;
    pub const EXIT_CONTROLS: u32 = 0x400c;
    pub const ENTRY_CONTROLS: u32 = 0x4012;
    pub const SECONDARY_CONTROLS: u32 = 0x401e;
    pub const EXCEPTION_BITMAP: u32 = 0x4004;
    pub const EXIT_INSTRUCTION_LENGTH: u32 = 0x440c;
    pub const VM_INSTRUCTION_ERROR: u32 = 0x4400;
}
pub const CONSOLE_MMIO: u64 = 0xd000_0000;
pub const BLOCK_MMIO: u64 = CONSOLE_MMIO + 0x1000;
#[derive(Debug)]
pub enum LinuxStop {
    Hypercall,
    PowerOff,
    Reboot,
    Idle,
    Budget,
    Exit {
        reason: u64,
        rip: u64,
        qualification: u64,
    },
    Memory {
        gpa: u64,
        rip: u64,
    },
}
pub type VmxRunFailure = (VmxError, Option<u64>);

#[repr(C)]
#[derive(Default, Debug)]
pub struct VmxGuestRegs {
    pub rax: u64,
    pub rbx: u64,
    pub rcx: u64,
    pub rdx: u64,
    pub rsi: u64,
    pub rdi: u64,
    pub rbp: u64,
    pub r8: u64,
    pub r9: u64,
    pub r10: u64,
    pub r11: u64,
    pub r12: u64,
    pub r13: u64,
    pub r14: u64,
    pub r15: u64,
    pub launched: u8,
}

#[repr(align(16))]
struct Fx([u8; 512]);
impl Fx {
    fn initial() -> Self {
        let mut state = Self([0; 512]);
        state.0[..2].copy_from_slice(&0x037fu16.to_le_bytes());
        state.0[24..28].copy_from_slice(&0x1f80u32.to_le_bytes());
        state
    }
}

pub struct UserCpu {
    pub rip: u64,
    pub rsp: u64,
    pub gs: u64,
    pub regs: VmxGuestRegs,
    flags: u64,
    fx: Fx,
}

#[derive(Debug)]
pub enum UserExit {
    Slice,
    InvalidOpcode,
    Fault {
        reason: u64,
        vector: u64,
        qualification: u64,
    },
}

impl UserCpu {
    pub fn new(rip: u64, rsp: u64, gs: u64) -> Self {
        Self {
            rip,
            rsp,
            gs,
            regs: VmxGuestRegs::default(),
            flags: 0x202,
            fx: Fx::initial(),
        }
    }

}

#[cfg(target_arch = "x86_64")]
pub use hardware::*;
#[cfg(target_arch = "x86_64")]
mod hardware {
    use super::*;
    use core::arch::{asm, global_asm};

    pub const VMX_ARCH_SUPPORTED: bool = true;

    pub fn read_feature_control() -> u64 {
        #[cfg(test)]
        return 0;
        #[cfg(not(test))]
        unsafe {
            super::super::interrupt::read_msr(0x3a)
        }
    }

    pub fn probe_vmx_capabilities() -> Result<VmxCapabilities, VmxError> {
        if core::arch::x86_64::__cpuid(1).ecx & (1 << 5) == 0 {
            return Err(VmxError::Unsupported);
        }
        #[cfg(test)]
        return Err(VmxError::Unsupported);
        #[cfg(not(test))]
        {
            use super::super::interrupt::read_msr;
            // The kernel probes on the owning CPU. Check each optional MSR's enumeration first.
            unsafe {
                if read_msr(0x3a) & 5 != 5 {
                    return Err(VmxError::FirmwarePolicy);
                }
                let basic = read_msr(0x480);
                let region_size = ((basic >> 32) & 0x1fff) as u16;
                let memory_type = ((basic >> 50) & 15) as u8;
                if region_size == 0 || region_size > 4096 || memory_type != 6 {
                    return Err(VmxError::Unsupported);
                }
                let true_controls = basic & (1 << 55) != 0;
                let first = if true_controls { 0x48d } else { 0x481 };
                let proc_controls = read_msr(first + 1);
                if proc_controls & (1 << 63) == 0 {
                    return Err(VmxError::Unsupported);
                }
                let secondary_controls = read_msr(0x48b);
                if secondary_controls & (1 << 33) == 0 {
                    return Err(VmxError::Unsupported);
                }
                let ept_vpid_cap = read_msr(0x48c);
                let required = (1 << 6) | (1 << 14) | (1 << 16) | (1 << 20) | (1 << 25) | (1 << 26);
                if ept_vpid_cap & required != required {
                    return Err(VmxError::Unsupported);
                }
                Ok(VmxCapabilities {
                    revision_id: basic as u32 & 0x7fff_ffff,
                    region_size,
                    memory_type,
                    requires_low_4g: basic & (1 << 48) != 0,
                    true_controls,
                    io_instruction_info: basic & (1 << 54) != 0,
                    timer_shift: (read_msr(0x485) & 31) as u32,
                    cr0_fixed0: read_msr(0x486),
                    cr0_fixed1: read_msr(0x487),
                    cr4_fixed0: read_msr(0x488),
                    cr4_fixed1: read_msr(0x489),
                    pin_controls: read_msr(first),
                    proc_controls,
                    secondary_controls,
                    exit_controls: read_msr(first + 2),
                    entry_controls: read_msr(first + 3),
                    ept_vpid_cap,
                })
            }
        }
    }

    macro_rules! instruction {
 ($op:literal $(, $name:ident = $kind:ident(reg) $value:expr)*) => {{
 let (carry,zero):(u8,u8);
 unsafe { asm!($op,"setc {carry}","setz {zero}", $($name=$kind(reg) $value,)*
 carry=lateout(reg_byte) carry,zero=lateout(reg_byte) zero,options(nostack)); }
 if carry!=0 {Err(VmxError::VmFailInvalid)} else if zero!=0 {Err(VmxError::VmFailValid)} else {Ok(())}
 }};
}
    pub fn vmxon(phys_addr: u64) -> Result<(), VmxError> {
        instruction!("vmxon [{addr}]",addr=in(reg) &phys_addr)
    }
    pub fn vmxoff() -> Result<(), VmxError> {
        instruction!("vmxoff")
    }
    pub fn vmclear(phys_addr: u64) -> Result<(), VmxError> {
        instruction!("vmclear [{addr}]",addr=in(reg) &phys_addr)
    }
    pub fn vmptrld(phys_addr: u64) -> Result<(), VmxError> {
        instruction!("vmptrld [{addr}]",addr=in(reg) &phys_addr)
    }
    pub fn vmread(field: u32) -> Result<u64, VmxError> {
        let value: u64;
        instruction!("vmread {value},{field}",value=lateout(reg) value,field=in(reg) u64::from(field))?;
        Ok(value)
    }
    pub fn vmwrite(field: u32, value: u64) -> Result<(), VmxError> {
        instruction!("vmwrite {field},{value}",field=in(reg) u64::from(field),value=in(reg) value)
    }
    fn invept(kind: u64, eptp: u64) -> Result<(), VmxError> {
        let descriptor = [eptp, 0];
        instruction!("invept {kind}, [{addr}]",kind=in(reg) kind,addr=in(reg) descriptor.as_ptr())
    }
    pub fn invept_single_context(eptp: u64) -> Result<(), VmxError> {
        invept(1, eptp)
    }
    pub fn invept_all_context() -> Result<(), VmxError> {
        invept(2, 0)
    }

    /// Run a minimal 64-bit V0 guest using an owning CPU's allocated VMXON/VMCS
    /// pages (`base` = VMXON, `base + 4096` = VMCS) and prepared EPTP.
    /// Always retires the VMCS, invalidates EPT, executes `vmxoff`, and restores CR4.
    pub fn run_v0_guest(
        caps: &VmxCapabilities,
        base: u64,
        eptp: u64,
    ) -> Result<(u64, u64), VmxRunFailure> {
        with_vmcs(caps, base, eptp, None, |enter, _interrupt| {
            let mut regs = VmxGuestRegs::default();
            enter(&mut regs, &mut [0; 4])?;
            Ok((vmread(VmxVmcsField::EXIT_REASON)?, regs.rax))
        })
    }

    fn with_vmcs<T>(
        caps: &VmxCapabilities,
        base: u64,
        eptp: u64,
        mut guest_fx: Option<&mut Fx>,
        operation: impl FnOnce(
            &mut dyn FnMut(&mut VmxGuestRegs, &mut [u64; 4]) -> Result<(), VmxError>,
            &mut dyn FnMut(bool),
        ) -> Result<T, VmxError>,
    ) -> Result<T, VmxRunFailure> {
        #[cfg(test)]
        {
            let _ = (caps, base, eptp, guest_fx, operation);
            return Err((VmxError::Unsupported, None));
        }
        #[cfg(not(test))]
        {
            const PAGE: u64 = 4096;
            let mut saved_gdtr = [0u8; 10];
            let mut saved_idtr = [0u8; 10];
            let (cr0, cr3, cr4): (u64, u64, u64);
            unsafe {
                asm!(
                    "sgdt [{}]",
                    "sidt [{}]",
                    "mov {}, cr0",
                    "mov {}, cr3",
                    "mov {}, cr4",
                    in(reg) saved_gdtr.as_mut_ptr(),
                    in(reg) saved_idtr.as_mut_ptr(),
                    lateout(reg) cr0,
                    lateout(reg) cr3,
                    lateout(reg) cr4,
                    options(nostack),
                );
            }
            let vmx_cr0 = adjust_cr0_for_vmx(cr0, caps.cr0_fixed0, caps.cr0_fixed1);
            let enabled = adjust_cr4_for_vmx(cr4, caps.cr4_fixed0, caps.cr4_fixed1);
            if cr4 & (1 << 13) != 0 || enabled & (1 << 13) == 0 {
                return Err((VmxError::Unsupported, None));
            }
            let saved_flags: u64;
            unsafe {
                asm!("pushfq","pop {}",out(reg) saved_flags);
                if guest_fx.is_some() {
                    if saved_flags & 512 == 0 {
                        return Err((VmxError::Unsupported, None));
                    }
                    asm!("cli", options(nostack));
                }
                if vmx_cr0 != cr0 {
                    asm!("mov cr0, {}", in(reg) vmx_cr0, options(nostack));
                }
                asm!("mov cr4, {}", in(reg) enabled, options(nostack));
            }
            let result = vmxon(base).map_err(|e| (e, None)).and_then(|_| {
                let vmcs = base + PAGE;
                let run_result = vmclear(vmcs)
                    .and_then(|_| vmptrld(vmcs))
                    .map_err(|e| (e, None))
                    .and_then(|_| {
                        let mut host_fx = Fx([0; 512]);
                        let mut guest_cr2 = 0u64;
                        configure_v0_vmcs(caps, vmx_cr0, cr3, enabled, eptp)
                            .and_then(|_| unsafe {
                                use super::super::interrupt::{read_msr, write_msr};
                                let mut enter =
                                    |regs: &mut VmxGuestRegs, syscall: &mut [u64; 4]| {
                                        let Some(guest_fx) = guest_fx.as_deref_mut() else {
                                            return vmx_run(regs);
                                        };
                                        let saved = SYSCALL_MSRS.map(|id| read_msr(id));
                                        for (id, value) in
                                            SYSCALL_MSRS.into_iter().zip(syscall.iter())
                                        {
                                            write_msr(id, *value);
                                        }
                                        let status: u32;
                                        asm!(
                                            "call aluminos_vmx_fx_run",
                                            in("rdi") regs as *mut VmxGuestRegs,
                                            in("rsi") host_fx.0.as_mut_ptr(),
                                            in("rdx") guest_fx.0.as_mut_ptr(),
                                            in("rcx") &mut guest_cr2,
                                            lateout("eax") status,
                                            clobber_abi("sysv64"),
                                        );
                                        asm!("lgdt [{}]", "lidt [{}]", in(reg) saved_gdtr.as_ptr(),
                                        in(reg) saved_idtr.as_ptr(), options(nostack));
                                        // SWAPGS changes KERNEL_GS_BASE without an exit.
                                        syscall[3] = read_msr(0xc0000102);
                                        for (id, value) in SYSCALL_MSRS.into_iter().zip(saved) {
                                            write_msr(id, value);
                                        }
                                        match status {
                                            0 => Ok(()),
                                            1 => Err(VmxError::VmFailInvalid),
                                            _ => Err(VmxError::VmFailValid),
                                        }
                                    };
                                operation(&mut enter, &mut |nmi| {
                                    if nmi {
                                        asm!("int 2");
                                    } else {
                                        asm!("sti", "nop", "cli");
                                    }
                                })
                            })
                            .map_err(|e| (e, vmread(VmxVmcsField::VM_INSTRUCTION_ERROR).ok()))
                    });
                let invalidation = invept_single_context(eptp);
                let clear = vmclear(vmcs);
                let off = vmxoff();
                off.and(invalidation).and(clear).map_err(|e| (e, None))?;
                run_result
            });
            unsafe {
                asm!(
                    "lgdt [{}]",
                    "lidt [{}]",
                    "mov cr4, {}",
                    in(reg) saved_gdtr.as_ptr(),
                    in(reg) saved_idtr.as_ptr(),
                    in(reg) cr4,
                    options(nostack),
                );
                if vmx_cr0 != cr0 {
                    asm!("mov cr0, {}", in(reg) cr0, options(nostack));
                }
                if guest_fx.is_some() {
                    asm!("sti", options(nostack));
                }
            }
            result
        }
    }

    #[cfg(not(test))]
    fn configure_v0_vmcs(
        caps: &VmxCapabilities,
        cr0: u64,
        cr3: u64,
        cr4: u64,
        eptp: u64,
    ) -> Result<(), VmxError> {
        use VmxVmcsField as F;
        for (field, desired, mask) in [
            (F::PIN_CONTROLS, 1 << 3, caps.pin_controls),
            (F::PROC_CONTROLS, 1 << 31, caps.proc_controls),
            (F::SECONDARY_CONTROLS, 2, caps.secondary_controls),
            (
                F::EXIT_CONTROLS,
                (1 << 9) | (1 << 20) | (1 << 21),
                caps.exit_controls,
            ),
            (F::ENTRY_CONTROLS, (1 << 9) | (1 << 15), caps.entry_controls),
        ] {
            let value = apply_vmx_control_mask(desired, mask);
            if value & desired != desired {
                return Err(VmxError::Unsupported);
            }
            vmwrite(field, value.into())?;
        }
        let mut gdtr = [0u8; 10];
        let mut idtr = [0u8; 10];
        let (cs, ss, ds, es, fs, gs, tr): (u16, u16, u16, u16, u16, u16, u16);
        let (low, high): (u64, u64);
        let (efer, fs_base, gs_base, sysenter_cs, sysenter_esp, sysenter_eip, pat): (
            u64,
            u64,
            u64,
            u64,
            u64,
            u64,
            u64,
        );
        unsafe {
            asm!(
                "sgdt [{}]",
                "sidt [{}]",
                in(reg) gdtr.as_mut_ptr(),
                in(reg) idtr.as_mut_ptr(),
                options(nostack),
            );
            asm!(
                "mov {:x}, cs",
                "mov {:x}, ss",
                "mov {:x}, ds",
                "mov {:x}, es",
                "mov {:x}, fs",
                "mov {:x}, gs",
                "str {:x}",
                out(reg) cs,
                out(reg) ss,
                out(reg) ds,
                out(reg) es,
                out(reg) fs,
                out(reg) gs,
                out(reg) tr,
                options(nostack),
            );
            let gd = u64::from_le_bytes([
                gdtr[2], gdtr[3], gdtr[4], gdtr[5], gdtr[6], gdtr[7], gdtr[8], gdtr[9],
            ]);
            let limit = u16::from_le_bytes([gdtr[0], gdtr[1]]);
            if tr == 0 || tr & 7 != 0 || tr as usize + 15 > usize::from(limit) {
                return Err(VmxError::Unsupported);
            }
            let descriptor = (gd + u64::from(tr)) as *const u64;
            low = descriptor.read_unaligned();
            high = descriptor.add(1).read_unaligned();
            use super::super::interrupt::read_msr;
            efer = read_msr(0xc000_0080);
            fs_base = read_msr(0xc000_0100);
            gs_base = read_msr(0xc000_0101);
            sysenter_cs = read_msr(0x174);
            sysenter_esp = read_msr(0x175);
            sysenter_eip = read_msr(0x176);
            pat = read_msr(0x277);
        }
        let gd = u64::from_le_bytes([
            gdtr[2], gdtr[3], gdtr[4], gdtr[5], gdtr[6], gdtr[7], gdtr[8], gdtr[9],
        ]);
        let id = u64::from_le_bytes([
            idtr[2], idtr[3], idtr[4], idtr[5], idtr[6], idtr[7], idtr[8], idtr[9],
        ]);
        let tss = ((low >> 16) & 0xff_ffff) | ((low >> 32) & 0xff00_0000) | (high << 32);
        let guest_cr4 = adjust_cr4_for_vmx(
            (cr4 & !((1 << 12) | (1 << 17))) | (1 << 5),
            caps.cr4_fixed0,
            caps.cr4_fixed1,
        );
        for (field, value) in [
            (F::EPTP, eptp),
            (0x2800, u64::MAX),
            (0x2806, efer),
            (0x2c02, efer),
            (F::HOST_CR0, cr0),
            (F::HOST_CR3, cr3),
            (F::HOST_CR4, cr4),
            (F::HOST_GDTR_BASE, gd),
            (F::HOST_IDTR_BASE, id),
            (F::HOST_TR_BASE, tss),
            (F::HOST_FS_BASE, fs_base),
            (F::HOST_GS_BASE, gs_base),
            (0x4c00, sysenter_cs),
            (F::HOST_SYSENTER_ESP, sysenter_esp),
            (F::HOST_SYSENTER_EIP, sysenter_eip),
            (F::GUEST_CR0, cr0),
            (F::GUEST_CR3, 0x2000),
            (F::GUEST_CR4, guest_cr4),
            (F::GUEST_RIP, 0x1000),
            (F::GUEST_RSP, 0x1ff0),
            (F::GUEST_RFLAGS, 2),
            (F::GUEST_DR7, 0x400),
            (F::EXCEPTION_BITMAP, u32::MAX.into()),
            (F::GUEST_GDTR_BASE, 0),
            (F::GUEST_IDTR_BASE, 0),
            (F::GUEST_GDTR_LIMIT, 0),
            (F::GUEST_IDTR_LIMIT, 0),
            (0x4824, 0),
            (0x4826, 0),
            (0x482a, 0),
            (0x6822, 0),
            (0x6824, 0),
            (0x6826, 0),
            (0x2802, 0),
            (0x2804, pat),
            (0x2c00, pat),
            (0x6000, 0),
            (0x6002, 0),
            (0x6004, 0),
            (0x6006, 0),
            (0x4006, 0),
            (0x4008, 0),
            (0x400a, 0),
            (0x400e, 0),
            (0x4010, 0),
            (0x4014, 0),
            (0x4016, 0),
        ] {
            vmwrite(field, value)?;
        }
        if cs == 0 {
            return Err(VmxError::Unsupported);
        }
        for (index, selector) in [es, cs, ss, ds, fs, gs, tr].into_iter().enumerate() {
            if selector & 7 != 0 {
                return Err(VmxError::Unsupported);
            }
            vmwrite(F::HOST_ES_SELECTOR + 2 * index as u32, selector.into())?;
        }
        for (index, (selector, rights, limit)) in [
            (16, 0xc093, u32::MAX),
            (8, 0xa09b, u32::MAX),
            (16, 0xc093, u32::MAX),
            (16, 0xc093, u32::MAX),
            (0, 1 << 16, 0),
            (0, 1 << 16, 0),
            (0, 1 << 16, 0),
            (24, 0x8b, 103),
        ]
        .into_iter()
        .enumerate()
        {
            let delta = 2 * index as u32;
            vmwrite(F::GUEST_ES_SELECTOR + delta, selector)?;
            vmwrite(F::GUEST_ES_BASE + delta, 0)?;
            vmwrite(F::GUEST_ES_LIMIT + delta, u64::from(limit))?;
            vmwrite(F::GUEST_ES_ACCESS_RIGHTS + delta, rights)?;
        }
        Ok(())
    }

    use aluminos_hypervisor::{
        boot::EntryState,
        io_dispatch::{IoBus, MsrState, Width},
        virtio_mmio::{Block, Console, ConsoleIo, VirtioMmio},
    };

    const SYSCALL_MSRS: [u32; 4] = [0xc0000081, 0xc0000082, 0xc0000084, 0xc0000102];
    fn canonical(value: u64) -> bool {
        ((value as i64) << 16 >> 16) as u64 == value
    }

    struct Serial<F> {
        emit: F,
        rx: [u8; 64],
        rx_len: usize,
        line: [u8; 256],
        used: usize,
    }
    impl<F: FnMut(&[u8])> Serial<F> {
        fn flush(&mut self) {
            if self.used != 0 {
                (self.emit)(&self.line[..self.used]);
                self.used = 0;
            }
        }
    }
    impl<F: FnMut(&[u8])> ConsoleIo for Serial<F> {
        fn transmit(&mut self, data: &[u8]) {
            for &byte in data {
                match byte {
                    b'\r' => continue,
                    b'\n' => self.flush(),
                    _ => {
                        self.line[self.used] = byte;
                        self.used += 1;
                        if self.used == self.line.len() {
                            self.flush();
                        }
                    }
                }
            }
        }
        fn receive(&mut self, out: &mut [u8]) -> usize {
            let count = out.len().min(self.rx_len);
            out[..count].copy_from_slice(&self.rx[..count]);
            self.rx.copy_within(count..self.rx_len, 0);
            self.rx_len -= count;
            count
        }
    }

    struct QueueMemory<'a> {
        ram: &'a mut [u8],
        remaining: core::cell::Cell<usize>,
        expired: &'a dyn Fn() -> bool,
    }
    use aluminos_hypervisor::guest_memory::{GuestMemory, MemoryError};
    impl QueueMemory<'_> {
        fn charge(&self, bytes: usize) -> Result<(), MemoryError> {
            if (self.expired)() {
                return Err(MemoryError::Overflow);
            }
            self.remaining.set(
                self.remaining
                    .get()
                    .checked_sub(bytes)
                    .ok_or(MemoryError::Overflow)?,
            );
            Ok(())
        }
    }
    impl GuestMemory for QueueMemory<'_> {
        fn check(&self, at: u64, len: u64, write: bool) -> Result<(), MemoryError> {
            self.ram.check(at, len, write)
        }
        fn read(&self, at: u64, out: &mut [u8]) -> Result<(), MemoryError> {
            self.charge(out.len())?;
            self.ram.read(at, out)
        }
        fn write(&mut self, at: u64, data: &[u8]) -> Result<(), MemoryError> {
            self.charge(data.len())?;
            self.ram.write(at, data)
        }
    }

    fn register(regs: &mut VmxGuestRegs, index: u8) -> Option<&mut u64> {
        Some(match index {
            0 => &mut regs.rax,
            1 => &mut regs.rcx,
            2 => &mut regs.rdx,
            3 => &mut regs.rbx,
            5 => &mut regs.rbp,
            6 => &mut regs.rsi,
            7 => &mut regs.rdi,
            8 => &mut regs.r8,
            9 => &mut regs.r9,
            10 => &mut regs.r10,
            11 => &mut regs.r11,
            12 => &mut regs.r12,
            13 => &mut regs.r13,
            14 => &mut regs.r14,
            15 => &mut regs.r15,
            _ => return None,
        })
    }

    // Fetch through guest paging, including the large identity pages used at entry.
    fn translate(ram: &[u8], cr3: u64, va: u64) -> Option<usize> {
        const ADDRESS: u64 = 0x000f_ffff_ffff_f000;
        let mut table = cr3 & ADDRESS;
        for shift in [39, 30, 21, 12] {
            let at = (table + 8 * ((va >> shift) & 511)) as usize;
            let entry = u64::from_le_bytes(ram.get(at..at + 8)?.try_into().ok()?);
            if entry & 1 == 0 {
                return None;
            }
            table = entry & ADDRESS;
            if shift == 12 || shift != 39 && entry & 128 != 0 {
                let mask = (1 << shift) - 1;
                let physical = ((table & !mask) | (va & mask)) as usize;
                return (physical < ram.len()).then_some(physical);
            }
        }
        None
    }

    // Linux readl/writel emit a 32-bit memory MOV. Compute its length locally:
    // VM_EXIT_INSTRUCTION_LEN is not defined for every EPT violation.
    pub(super) fn mmio_mov(
        mut fetch: impl FnMut(usize) -> Option<u8>,
    ) -> Option<(bool, u8, usize)> {
        let first = fetch(0)?;
        let (rex, mut n) = if (0x40..=0x47).contains(&first) {
            (first, 1)
        } else {
            (0, 0)
        };
        let write = match fetch(n)? {
            0x89 => true,
            0x8b => false,
            _ => return None,
        };
        n += 1;
        let m = fetch(n)?;
        n += 1;
        let mode = m >> 6;
        if mode == 3 {
            return None;
        }
        let base = if m & 7 == 4 {
            let sib = fetch(n)?;
            n += 1;
            sib & 7
        } else {
            m & 7
        };
        n += match mode {
            0 if base == 5 => 4,
            1 => 1,
            2 => 4,
            _ => 0,
        };
        fetch(n - 1)?;
        Some((write, ((m >> 3) & 7) | ((rex & 4) << 1), n))
    }

    fn advance_instruction(rip: u64, len: u64) -> Result<(), VmxError> {
        vmwrite(VmxVmcsField::GUEST_RIP, rip.wrapping_add(len))?;
        let blocking = vmread(0x4824)?;
        if blocking & 3 != 0 {
            vmwrite(0x4824, blocking & !3)?;
        }
        Ok(())
    }

    fn guest_cpuid(regs: &mut VmxGuestRegs) {
        use core::arch::x86_64::__cpuid_count;
        let leaf = regs.rax as u32;
        let mut r = __cpuid_count(leaf, regs.rcx as u32);
        match leaf {
            1 => {
                // One legacy PIC CPU with x87/SSE, no APIC, MCE/MCA, VMX, XSAVE or AVX.
                r.ebx = (r.ebx & 0xffff) | (1 << 16);
                r.ecx &= 1 | (1 << 9) | (1 << 13) | (1 << 19) | (1 << 20) | (1 << 23);
                r.edx &= !(1 << 7 | 1 << 9 | 1 << 12 | 1 << 14 | 1 << 21 | 1 << 28);
            }
            7 | 0xa | 0xb | 0xd | 0x1f | 0x40000000..=0x4fffffff => {
                r.eax = 0;
                r.ebx = 0;
                r.ecx = 0;
                r.edx = 0;
            }
            0x80000001 => {
                r.ecx &= 1;
                r.edx &= !(1 << 27);
            }
            _ => {}
        }
        regs.rax = r.eax.into();
        regs.rbx = r.ebx.into();
        regs.rcx = r.ecx.into();
        regs.rdx = r.edx.into();
    }

    impl UserCpu {
        // Each slice ends VMX operation on its entry CPU before the caller
        // handles an API request, waits, or becomes eligible for migration.
        #[cfg(not(test))]
        pub fn run(
            &mut self,
            caps: &VmxCapabilities,
            base: u64,
            eptp: u64,
            cr3: u64,
        ) -> Result<UserExit, VmxRunFailure> {
            use VmxVmcsField as F;
            let hz = super::super::smp::counter_frequency()
                .filter(|&hz| hz > 0)
                .ok_or((VmxError::Unsupported, None))?;
            self.regs.launched = 0;
            with_vmcs(caps, base, eptp, Some(&mut self.fx), |enter, interrupt| {
                for (field, desired, cap) in [
                    (F::PIN_CONTROLS, 1 | 1 << 3 | 1 << 6, caps.pin_controls),
                    (
                        F::PROC_CONTROLS,
                        1 << 31 | 1 << 24 | 1 << 23 | 1 << 11 | 1 << 7,
                        caps.proc_controls,
                    ),
                ] {
                    let value = apply_vmx_control_mask(desired, cap);
                    if value & desired != desired
                        || field == F::PROC_CONTROLS && value & (1 << 28 | 1 << 25) != 0
                    {
                        return Err(VmxError::Unsupported);
                    }
                    vmwrite(field, value.into())?;
                }
                if vmread(F::EXIT_CONTROLS)? & (1 << 15) != 0 {
                    return Err(VmxError::Unsupported);
                }
                // CPL 3, 64-bit addressing, SSE, NX, no guest system-call
                // entry point. All exceptions exit to the owning worker.
                for (field, value) in [
                    (F::GUEST_RIP, self.rip),
                    (F::GUEST_RSP, self.rsp),
                    (F::GUEST_RFLAGS, self.flags),
                    (F::GUEST_CR3, cr3),
                    (
                        F::GUEST_CR4,
                        adjust_cr4_for_vmx(0x620, caps.cr4_fixed0, caps.cr4_fixed1),
                    ),
                    (0x2806, 0xd00),
                    (F::GUEST_GS_BASE, self.gs),
                ] {
                    vmwrite(field, value)?;
                }
                for i in 0..6 {
                    let code = i == 1;
                    vmwrite(F::GUEST_ES_SELECTOR + 2 * i, if code { 0x1b } else { 0x23 })?;
                    vmwrite(
                        F::GUEST_ES_ACCESS_RIGHTS + 2 * i,
                        if code { 0xa0fb } else { 0xc0f3 },
                    )?;
                    vmwrite(F::GUEST_ES_LIMIT + 2 * i, u32::MAX.into())?;
                }
                vmwrite(
                    0x482e,
                    ((hz / 1000) >> caps.timer_shift).clamp(1, u32::MAX.into()),
                )?;
                enter(&mut self.regs, &mut [0; 4])?;
                let reason = vmread(F::EXIT_REASON)?;
                self.rip = vmread(F::GUEST_RIP)?;
                self.rsp = vmread(F::GUEST_RSP)?;
                self.flags = vmread(F::GUEST_RFLAGS)?;
                let vector = vmread(0x4404)? & 0x7ff;
                match reason {
                    1 | 52 => Ok(UserExit::Slice),
                    0 if vector == 0x202 => {
                        interrupt(true);
                        Ok(UserExit::Slice)
                    }
                    0 if vector == 0x306 => Ok(UserExit::InvalidOpcode),
                    10 => {
                        guest_cpuid(&mut self.regs);
                        self.rip = self.rip.wrapping_add(vmread(F::EXIT_INSTRUCTION_LENGTH)?);
                        Ok(UserExit::Slice)
                    }
                    _ => Ok(UserExit::Fault {
                        reason,
                        vector,
                        qualification: vmread(F::EXIT_QUALIFICATION)?,
                    }),
                }
            })
        }
    }

    #[cfg(not(test))]
    pub fn run_linux_guest(
        caps: &VmxCapabilities,
        base: u64,
        eptp: u64,
        entry: &EntryState,
        ram: &mut [u8],
        disk: Option<&mut [u8]>,
        serial: impl FnMut(&[u8]),
        mut input: impl FnMut(bool, &mut [u8]) -> usize,
    ) -> Result<LinuxStop, VmxRunFailure> {
        use super::super::{runtime::mapping_ticks, smp::counter_frequency};
        use VmxVmcsField as F;
        let hz = counter_frequency()
            .filter(|&hz| hz > 0)
            .ok_or((VmxError::Unsupported, None))?;
        let mut io = IoBus::default();
        let mut msrs = MsrState::default();
        let mut block = disk.map(|bytes| VirtioMmio::new(Block(bytes)));
        let mut device = VirtioMmio::new(Console(Serial {
            emit: serial,
            rx: [0; 64],
            rx_len: 0,
            line: [0; 256],
            used: 0,
        }));
        let result = with_vmcs(caps, base, eptp, Some(&mut Fx::initial()), |enter, interrupt| {
            for (field, desired, cap) in [
                (F::PIN_CONTROLS, 1 | 1 << 3 | 1 << 6, caps.pin_controls),
                (
                    F::PROC_CONTROLS,
                    1 << 31 | 1 << 24 | 1 << 23 | 1 << 20 | 1 << 19 | 1 << 11 | 1 << 7,
                    caps.proc_controls,
                ),
            ] {
                let value = apply_vmx_control_mask(desired, cap);
                if value & desired != desired
                    || field == F::PROC_CONTROLS && value & (1 << 28 | 1 << 25) != 0
                {
                    return Err(VmxError::Unsupported);
                }
                vmwrite(field, value.into())?;
            }
            if vmread(F::EXIT_CONTROLS)? & (1 << 15) != 0 {
                return Err(VmxError::Unsupported);
            }
            // Trap changes to host-owned CR4 bits, including OSXSAVE, VMXE and LA57.
            let cr4 = adjust_cr4_for_vmx(entry.cr4, caps.cr4_fixed0, caps.cr4_fixed1);
            let cr4_mask = !(0x6ffu64) | caps.cr4_fixed0 | !caps.cr4_fixed1;
            for (field, value) in [
                (F::GUEST_RIP, entry.rip),
                (F::GUEST_RSP, entry.rsp),
                (F::GUEST_RFLAGS, entry.rflags),
                (F::GUEST_CR3, entry.cr3),
                (
                    F::GUEST_CR0,
                    adjust_cr0_for_vmx(entry.cr0, caps.cr0_fixed0, caps.cr0_fixed1),
                ),
                (F::GUEST_CR4, cr4),
                (0x6002, cr4_mask),
                (0x6006, entry.cr4),
                (0x2806, entry.efer),
                (F::GUEST_CS_SELECTOR, entry.cs.into()),
                (F::GUEST_DS_SELECTOR, entry.ds.into()),
                (F::GUEST_ES_SELECTOR, entry.es.into()),
                (F::GUEST_SS_SELECTOR, entry.ss.into()),
                (F::GUEST_GDTR_BASE, entry.gdtr_base),
                (F::GUEST_GDTR_LIMIT, entry.gdtr_limit.into()),
                (F::EXCEPTION_BITMAP, 0),
            ] {
                vmwrite(field, value)?;
            }
            let mut regs = VmxGuestRegs {
                rsi: entry.rsi,
                ..Default::default()
            };
            let mut cr8 = 0;
            let mut debug = [0u64; 8];
            debug[6] = 0xffff0ff0;
            debug[7] = 0x400;
            let mut syscall = [0; 4];
            let mut halted = None;
            let start = mapping_ticks();
            let mut previous = start;
            let mut pit_fraction = 0u128;
            let mut pic_base = 8u8;
            let mut pic_icw2 = false;
            let mut in_service = 0u8;
            let mut last_timer = start;
            let mut pit_period = 65536u64;
            let mut pit_low = None;
            let mut pit_mode = 3;
            let mut pit_pending = false;
            for _ in 0..200_000 {
                let now = mapping_ticks();
                if now.wrapping_sub(start) >= hz.saturating_mul(5) {
                    return Ok(LinuxStop::Budget);
                }
                let ticks = u128::from(now.wrapping_sub(previous)) * 1_193_182 + pit_fraction;
                io.advance_pit((ticks / u128::from(hz)) as u32);
                pit_fraction = ticks % u128::from(hz);
                previous = now;
                if u128::from(now.wrapping_sub(last_timer)) * 1_193_182
                    >= u128::from(hz) * u128::from(pit_period)
                {
                    last_timer = now;
                    pit_pending = true;
                }
                let mut uart_input = [0; 16];
                let space = io.uart.rx_space();
                if space > 0 {
                    let count = input(false, &mut uart_input[..space]).min(space);
                    for &byte in &uart_input[..count] {
                        io.uart.push_rx(byte);
                    }
                }
                let console = &mut device.device.0;
                if console.rx_len == 0 {
                    console.rx_len = input(true, &mut console.rx).min(console.rx.len());
                    if console.rx_len != 0 {
                        let mut mem = QueueMemory {
                            ram,
                            remaining: core::cell::Cell::new(65536),
                            expired: &|| {
                                mapping_ticks().wrapping_sub(start) >= hz.saturating_mul(5)
                            },
                        };
                        // A transport error sets NEEDS_RESET and raises its config IRQ.
                        let _ = device.service(0, &mut mem);
                    }
                }
                let pending = (u8::from(pit_pending)
                    | u8::from(io.uart.irq_pending()) << 4
                    | u8::from(device.irq_pending()) << 5
                    | u8::from(block.as_ref().is_some_and(VirtioMmio::irq_pending)) << 6)
                    & !(io.read(0x21, Width::Byte) as u8);
                if pending != 0
                    && in_service == 0
                    && vmread(F::GUEST_RFLAGS)? & 512 != 0
                    && vmread(0x4824)? & 3 == 0
                    && vmread(0x4016)? & (1 << 31) == 0
                {
                    let irq = pending.trailing_zeros() as u8;
                    vmwrite(0x4016, (1 << 31) | u64::from(pic_base + irq))?;
                    halted = None;
                    in_service = 1 << irq;
                    if irq == 0 {
                        pit_pending = false;
                    }
                }
                if let Some(since) = halted {
                    if now.wrapping_sub(since) >= hz / 10 {
                        return Ok(LinuxStop::Idle);
                    }
                    interrupt(false);
                    core::hint::spin_loop();
                    continue;
                }
                // Independent of IF or guest cooperation, the hardware exits when this expires.
                vmwrite(
                    0x482e,
                    ((hz / 1000) >> caps.timer_shift).clamp(1, u32::MAX.into()),
                )?;
                enter(&mut regs, &mut syscall)?;
                let raw = vmread(F::EXIT_REASON)?;
                let rip = vmread(F::GUEST_RIP)?;
                let q = vmread(F::EXIT_QUALIFICATION)?;
                // VM entry event fields can retain stale information on failed entry.
                if raw & (1 << 31) != 0 {
                    return Ok(LinuxStop::Exit {
                        reason: raw,
                        rip,
                        qualification: q,
                    });
                }
                vmwrite(0x4016, 0)?;
                let vectoring = vmread(0x4408)?;
                if vectoring & (1 << 31) != 0 {
                    // Preserve interrupted delivery on asynchronous exits.
                    if !matches!(raw, 0 | 1 | 52) {
                        return Ok(LinuxStop::Exit {
                            reason: raw,
                            rip,
                            qualification: q,
                        });
                    }
                    vmwrite(0x4016, vectoring & !(1 << 12))?;
                    if vectoring & (1 << 11) != 0 {
                        vmwrite(0x4018, vmread(0x440a)?)?;
                    }
                    if (4..=6).contains(&((vectoring >> 8) & 7)) {
                        vmwrite(0x401a, vmread(F::EXIT_INSTRUCTION_LENGTH)?)?;
                    }
                }
                let stop = || LinuxStop::Exit {
                    reason: raw,
                    rip,
                    qualification: q,
                };
                let mut len = vmread(F::EXIT_INSTRUCTION_LENGTH)?;
                match raw {
                    52 => continue,
                    1 => {
                        interrupt(false);
                        continue;
                    }
                    0 if vmread(0x4404)? & 0x7ff == 0x202 => {
                        interrupt(true);
                        continue;
                    }
                    18 => return Ok(LinuxStop::Hypercall),
                    10 => guest_cpuid(&mut regs),
                    12 => {
                        advance_instruction(rip, len)?;
                        if vmread(F::GUEST_RFLAGS)? & 512 == 0 || io.read(0x21, Width::Byte) == 255
                        {
                            return Ok(LinuxStop::Idle);
                        }
                        halted = Some(now);
                        continue;
                    }
                    30 => {
                        let width = match q & 7 {
                            0 => Width::Byte,
                            1 => Width::Word,
                            3 => Width::Dword,
                            _ => return Ok(stop()),
                        };
                        let port = (q >> 16) as u16;
                        let input = q & 8 != 0;
                        let string = q & 16 != 0;
                        let repeat = q & 32 != 0;
                        let mut addresses = [0; 4];
                        let mut addr32 = false;
                        let mut value = regs.rax as u32;
                        if string {
                            if !caps.io_instruction_info {
                                return Ok(stop());
                            }
                            let info = vmread(0x440e)?;
                            addr32 = match (info >> 7) & 7 {
                                1 => true,
                                2 => false,
                                _ => return Ok(stop()),
                            };
                            if repeat
                                && (if addr32 {
                                    u64::from(regs.rcx as u32)
                                } else {
                                    regs.rcx
                                }) == 0
                            {
                                advance_instruction(rip, len)?;
                                continue;
                            }
                            let segment = if input { 0 } else { (info >> 15) & 7 };
                            if segment > 5 {
                                return Ok(stop());
                            }
                            let offset = if input { regs.rdi } else { regs.rsi };
                            let offset = if addr32 {
                                u64::from(offset as u32)
                            } else {
                                offset
                            };
                            let va =
                                vmread(F::GUEST_ES_BASE + 2 * segment as u32)?.wrapping_add(offset);
                            let cr3 = vmread(F::GUEST_CR3)?;
                            let mut bytes = [0; 4];
                            for i in 0..width as usize {
                                let Some(addr) = translate(ram, cr3, va.wrapping_add(i as u64))
                                else {
                                    return Ok(stop());
                                };
                                addresses[i] = addr;
                                bytes[i] = ram[addr];
                            }
                            value = u32::from_le_bytes(bytes);
                        } else if repeat {
                            return Ok(stop());
                        }
                        if input {
                            let data = io.read(port, width);
                            if string {
                                for i in 0..width as usize {
                                    ram[addresses[i]] = data.to_le_bytes()[i];
                                }
                            } else {
                                let mask = match width {
                                    Width::Byte => !255,
                                    Width::Word => !65535,
                                    Width::Dword => 0,
                                };
                                regs.rax = (regs.rax & mask) | u64::from(data);
                            }
                        } else {
                            io.write(port, width, value);
                            if io.shutdown_requested {
                                return Ok(LinuxStop::PowerOff);
                            }
                            if io.reset_requested {
                                return Ok(LinuxStop::Reboot);
                            }
                            let byte = value as u8;
                            match port {
                                0x20 if byte & 16 != 0 => {
                                    pic_icw2 = true;
                                    in_service = 0;
                                }
                                0x21 if pic_icw2 => {
                                    pic_base = byte & 0xf8;
                                    pic_icw2 = false;
                                }
                                0x20 if byte & 32 != 0 => in_service = 0,
                                0x43 if byte >> 6 == 0 && byte & 0x30 != 0 => {
                                    pit_mode = (byte >> 4) & 3;
                                    pit_low = None;
                                }
                                0x40 => {
                                    let reload = match pit_mode {
                                        1 => Some(u16::from(byte)),
                                        2 => Some(u16::from(byte) << 8),
                                        _ => match pit_low.take() {
                                            Some(lo) => Some(u16::from_le_bytes([lo, byte])),
                                            None => {
                                                pit_low = Some(byte);
                                                None
                                            }
                                        },
                                    };
                                    if let Some(value) = reload {
                                        pit_period = if value == 0 { 65536 } else { value.into() };
                                        last_timer = now;
                                    }
                                }
                                _ => {}
                            }
                            while let Some(byte) = io.uart.pop_tx() {
                                device.device.0.transmit(&[byte]);
                            }
                        }
                        if string {
                            let index = if input { &mut regs.rdi } else { &mut regs.rsi };
                            *index = if vmread(F::GUEST_RFLAGS)? & (1 << 10) == 0 {
                                index.wrapping_add(width as u64)
                            } else {
                                index.wrapping_sub(width as u64)
                            };
                            if addr32 {
                                *index = u64::from(*index as u32);
                            }
                            if repeat {
                                regs.rcx = regs.rcx.wrapping_sub(1);
                                if addr32 {
                                    regs.rcx = u64::from(regs.rcx as u32);
                                }
                                if regs.rcx != 0 {
                                    continue;
                                }
                            }
                        }
                    }
                    31 | 32 => {
                        let id = regs.rcx as u32;
                        let field = match id {
                            0xc0000100 => Some(F::GUEST_FS_BASE),
                            0xc0000101 => Some(F::GUEST_GS_BASE),
                            0xc0000080 => Some(0x2806),
                            0x174 => Some(0x482a),
                            0x175 => Some(0x6824),
                            0x176 => Some(0x6826),
                            _ => None,
                        };
                        let slot = SYSCALL_MSRS.iter().position(|&n| n == id);
                        let ok = if raw == 31 {
                            let value = if let Some(slot) = slot {
                                Some(syscall[slot])
                            } else if let Some(field) = field {
                                Some(vmread(field)?)
                            } else {
                                msrs.read(id)
                            };
                            if let Some(v) = value {
                                regs.rax = u64::from(v as u32);
                                regs.rdx = v >> 32;
                                true
                            } else {
                                false
                            }
                        } else {
                            let value = (regs.rdx << 32) | u64::from(regs.rax as u32);
                            if let Some(slot) = slot {
                                if (matches!(slot, 1 | 3) && !canonical(value))
                                    || (slot == 2 && value >> 32 != 0)
                                {
                                    false
                                } else {
                                    syscall[slot] = value;
                                    true
                                }
                            } else if let Some(field) = field {
                                if id == 0xc0000080
                                    && (value & !0xd01 != 0 || value & 0x500 != 0x500)
                                {
                                    false
                                } else {
                                    vmwrite(field, value)?;
                                    true
                                }
                            } else {
                                msrs.write(id, value)
                            }
                        };
                        if !ok {
                            vmwrite(0x4016, (1 << 31) | (1 << 11) | (3 << 8) | 13)?;
                            vmwrite(0x4018, 0)?;
                            continue;
                        }
                    }
                    28 if matches!(q & 0x3f, 3 | 0x13 | 8 | 0x18) => {
                        let id = ((q >> 8) & 15) as u8;
                        let write = q & 0x30 == 0;
                        if write {
                            let value = if id == 4 {
                                vmread(F::GUEST_RSP)?
                            } else {
                                *register(&mut regs, id).unwrap()
                            };
                            if q & 15 == 8 {
                                if value > 15 {
                                    return Ok(stop());
                                }
                                cr8 = value;
                            } else {
                                vmwrite(F::GUEST_CR3, value)?;
                            }
                        } else {
                            let value = if q & 15 == 8 {
                                cr8
                            } else {
                                vmread(F::GUEST_CR3)?
                            };
                            if id == 4 {
                                vmwrite(F::GUEST_RSP, value)?;
                            } else {
                                *register(&mut regs, id).unwrap() = value;
                            }
                        }
                    }
                    29 => {
                        let id = ((q >> 8) & 15) as u8;
                        let slot = (q & 7) as usize;
                        if slot == 4 || slot == 5 {
                            return Ok(stop());
                        }
                        if q & 16 == 0 {
                            let value = if id == 4 {
                                vmread(F::GUEST_RSP)?
                            } else {
                                *register(&mut regs, id).unwrap()
                            };
                            if slot == 7 && value & 0xff != 0 {
                                return Ok(stop());
                            }
                            debug[slot] = value;
                        } else if id == 4 {
                            vmwrite(F::GUEST_RSP, debug[slot])?;
                        } else {
                            *register(&mut regs, id).unwrap() = debug[slot];
                        }
                    }
                    28 if q & 0x3f == 4 => {
                        let id = ((q >> 8) & 15) as u8;
                        let value = if id == 4 {
                            vmread(F::GUEST_RSP)?
                        } else {
                            *register(&mut regs, id).unwrap()
                        };
                        if value & cr4_mask != entry.cr4 & cr4_mask {
                            return Ok(stop());
                        }
                        vmwrite(F::GUEST_CR4, (value & !cr4_mask) | (cr4 & cr4_mask))?;
                    }
                    48 => {
                        let gpa = vmread(F::GUEST_PHYSICAL_ADDRESS)?;
                        let fault = || LinuxStop::Memory { gpa, rip };
                        let page = gpa & !0xfff;
                        if !(page == CONSOLE_MMIO || page == BLOCK_MMIO && block.is_some())
                            || gpa & 3 != 0
                            || q & (1 << 8) == 0
                        {
                            return Ok(fault());
                        }
                        let cr3 = vmread(F::GUEST_CR3)?;
                        let Some((write, index, n)) = mmio_mov(|i| {
                            Some(ram[translate(ram, cr3, rip.checked_add(i as u64)?)?])
                        }) else {
                            return Ok(fault());
                        };
                        if q & 7 != if write { 2 } else { 1 } {
                            return Ok(fault());
                        }
                        let offset = (gpa - page) as u32;
                        if write {
                            let value = if index == 4 {
                                vmread(F::GUEST_RSP)?
                            } else {
                                *register(&mut regs, index).unwrap()
                            };
                            // A block notification may cover several large BIOs.
                            // Keep the time bound on every descriptor and sector transfer.
                            let budget = if page == BLOCK_MMIO { ram.len() } else { 65536 };
                            let mut mem = QueueMemory {
                                ram,
                                remaining: core::cell::Cell::new(budget),
                                expired: &|| {
                                    mapping_ticks().wrapping_sub(start) >= hz.saturating_mul(5)
                                },
                            };
                            let result = match block.as_mut().filter(|_| page == BLOCK_MMIO) {
                                Some(block) => block.write(offset, value as u32, &mut mem),
                                None => device.write(offset, value as u32, &mut mem),
                            };
                            if result.is_err() {
                                return Ok(fault());
                            }
                        } else {
                            let value =
                                u64::from(match block.as_ref().filter(|_| page == BLOCK_MMIO) {
                                    Some(block) => block.read(offset),
                                    None => device.read(offset),
                                });
                            if index == 4 {
                                vmwrite(F::GUEST_RSP, value)?;
                            } else {
                                *register(&mut regs, index).unwrap() = value;
                            }
                        }
                        len = n as u64;
                    }
                    _ => return Ok(stop()),
                }
                advance_instruction(rip, len)?;
            }
            Ok(LinuxStop::Budget)
        });
        device.device.0.flush();
        result
    }

    /// # Safety
    /// Caller owns the current VMCS on this CPU and configures valid host state,
    /// isolated guest mappings, and any extended register state across entry.
    pub unsafe fn vmx_run(regs: &mut VmxGuestRegs) -> Result<(), VmxError> {
        unsafe extern "sysv64" {
            fn aluminos_vmx_run(regs: *mut VmxGuestRegs) -> u32;
        }
        match unsafe { aluminos_vmx_run(regs) } {
            0 => Ok(()),
            1 => Err(VmxError::VmFailInvalid),
            _ => Err(VmxError::VmFailValid),
        }
    }
    global_asm!(
        r#"
.text
# Switch FP state and CR2 at the guest entry boundary.
.global aluminos_vmx_fx_run
aluminos_vmx_fx_run:
    push rsi
    push rdx
    push rcx
    mov rax, cr2
    push rax
    mov rax, [rcx]
    mov cr2, rax
    mov rax, dr7
    push rax
    mov rax, dr6
    push rax
    sub rsp, 8
    fxsave64 [rsi]
    fxrstor64 [rdx]
    call aluminos_vmx_run
    add rsp, 8
    pop rdx
    mov dr6, rdx
    pop rdx
    mov dr7, rdx
    pop rsi
    pop rcx
    mov rdx, cr2
    mov [rcx], rdx
    mov cr2, rsi
    pop rdx
    pop rsi
    fxsave64 [rdx]
    fxrstor64 [rsi]
    ret
.global aluminos_vmx_run
aluminos_vmx_run:
    push rbx
    push rbp
    push r12
    push r13
    push r14
    push r15
    push rdi
    mov rax, rsp
    mov ecx, 0x6c14
    vmwrite rcx, rax
    jc 2f
    jz 3f
    lea rax, [rip + aluminos_vmx_exit_stub]
    mov ecx, 0x6c16
    vmwrite rcx, rax
    jc 2f
    jz 3f
    cmp byte ptr [rdi + 120], 0
    mov rax, [rdi + 0]
    mov rbx, [rdi + 8]
    mov rcx, [rdi + 16]
    mov rdx, [rdi + 24]
    mov rsi, [rdi + 32]
    mov rbp, [rdi + 48]
    mov r8, [rdi + 56]
    mov r9, [rdi + 64]
    mov r10, [rdi + 72]
    mov r11, [rdi + 80]
    mov r12, [rdi + 88]
    mov r13, [rdi + 96]
    mov r14, [rdi + 104]
    mov r15, [rdi + 112]
    mov rdi, [rdi + 40]
    jne 1f
    vmlaunch
    jmp 4f
1:  vmresume
4:  jc 2f
3:  mov eax, 2
    jmp 5f
2:  mov eax, 1
    jmp 5f
aluminos_vmx_exit_stub:
    xchg rdi, [rsp]
    mov [rdi + 0], rax
    mov [rdi + 8], rbx
    mov [rdi + 16], rcx
    mov [rdi + 24], rdx
    mov [rdi + 32], rsi
    mov [rdi + 48], rbp
    mov [rdi + 56], r8
    mov [rdi + 64], r9
    mov [rdi + 72], r10
    mov [rdi + 80], r11
    mov [rdi + 88], r12
    mov [rdi + 96], r13
    mov [rdi + 104], r14
    mov [rdi + 112], r15
    mov rax, [rsp]
    mov [rdi + 40], rax
    mov byte ptr [rdi + 120], 1
    xor eax, eax
5:  add rsp, 8
    pop r15
    pop r14
    pop r13
    pop r12
    pop rbp
    pop rbx
    ret
"#
    );
}
#[cfg(all(test, target_arch = "x86_64"))]
mod tests {
    use super::*;
    #[test]
    fn vmx_fixed_bits() {
        assert_eq!(adjust_cr0_for_vmx(6, 1, 3), 3);
        assert_eq!(adjust_cr4_for_vmx(6, 1, 0x2003), 0x2003);
    }
    #[test]
    fn vmx_control_mask() {
        assert_eq!(apply_vmx_control_mask(6, (3u64 << 32) | 1), 3);
    }
    #[test]
    fn vmx_exit_reason() {
        assert_eq!(VmxExitReason::decode(48), VmxExitReason::EptViolation);
        assert_eq!(
            VmxExitReason::decode(0x80000021),
            VmxExitReason::EntryFailure(33)
        );
        assert_eq!(VmxExitReason::decode(0xffff), VmxExitReason::Other(65535));
    }
    #[test]
    fn mmio_memory_mov_lengths() {
        for (code, expected) in [
            (&[0x8b, 0x01][..], Some((false, 0, 2))),
            (&[0x44, 0x89, 0x54, 0x24, 0x08], Some((true, 10, 5))),
            (&[0x8b, 0x05, 0, 0, 0, 0], Some((false, 0, 6))),
            (&[0x48, 0x89, 0x01], None),
            (&[0x89, 0xc0], None),
            (&[0x89, 0x84], None),
        ] {
            assert_eq!(hardware::mmio_mov(|i| code.get(i).copied()), expected);
        }
    }
    #[test]
    fn vmx_register_offsets() {
        assert_eq!(core::mem::offset_of!(VmxGuestRegs, rax), 0);
        assert_eq!(core::mem::offset_of!(VmxGuestRegs, rbx), 8);
        assert_eq!(core::mem::offset_of!(VmxGuestRegs, rcx), 16);
        assert_eq!(core::mem::offset_of!(VmxGuestRegs, rdx), 24);
        assert_eq!(core::mem::offset_of!(VmxGuestRegs, rsi), 32);
        assert_eq!(core::mem::offset_of!(VmxGuestRegs, rdi), 40);
        assert_eq!(core::mem::offset_of!(VmxGuestRegs, rbp), 48);
        assert_eq!(core::mem::offset_of!(VmxGuestRegs, r8), 56);
        assert_eq!(core::mem::offset_of!(VmxGuestRegs, r9), 64);
        assert_eq!(core::mem::offset_of!(VmxGuestRegs, r10), 72);
        assert_eq!(core::mem::offset_of!(VmxGuestRegs, r11), 80);
        assert_eq!(core::mem::offset_of!(VmxGuestRegs, r12), 88);
        assert_eq!(core::mem::offset_of!(VmxGuestRegs, r13), 96);
        assert_eq!(core::mem::offset_of!(VmxGuestRegs, r14), 104);
        assert_eq!(core::mem::offset_of!(VmxGuestRegs, r15), 112);
        assert_eq!(core::mem::offset_of!(VmxGuestRegs, launched), 120);
        assert_eq!(core::mem::size_of::<VmxGuestRegs>(), 128);
    }
}
