//! Permanent minimal fatal resources; no interrupt service or recoverable faults.
#[cfg(test)]
use core::mem::offset_of;
use core::mem::size_of;

// Limine revision 6 enters with data selectors 0x30 and zero FS/GS bases.
// Also admit an earlier bootstrap step that has already cleared both selectors.
fn supported_boot_segments(fs:u16,gs:u16)->bool { fs==gs && matches!(fs,0|0x30) }

// Published only for a supervised boot, after validation of the FADT reset GAS.
pub(crate) static TRIAL_RESET: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
pub(crate) static TERMINAL_FAULT: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

// Written by the first terminal exception without locks or allocation.
use core::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
static FAULT_VECTOR: AtomicU64 = AtomicU64::new(0);
static FAULT_PC: AtomicU64 = AtomicU64::new(0);
static FAULT_FRAME_SP: AtomicU64 = AtomicU64::new(0);
static FAULT_BP: AtomicU64 = AtomicU64::new(0);
static FAULT_FLAGS: AtomicU64 = AtomicU64::new(0);
static FAULT_ADDRESS: AtomicU64 = AtomicU64::new(0);
static FAULT_ERROR_CODE: AtomicU64 = AtomicU64::new(0);
static FAULT_OLD_RSP: AtomicU64 = AtomicU64::new(0);
static FAULT_RAX: AtomicU64 = AtomicU64::new(0);
static FAULT_RBX: AtomicU64 = AtomicU64::new(0);
static FAULT_RCX: AtomicU64 = AtomicU64::new(0);
static FAULT_RDX: AtomicU64 = AtomicU64::new(0);
static FAULT_RSI: AtomicU64 = AtomicU64::new(0);
static FAULT_RDI: AtomicU64 = AtomicU64::new(0);
static FAULT_R8: AtomicU64 = AtomicU64::new(0);
static FAULT_R9: AtomicU64 = AtomicU64::new(0);
static FAULT_R10: AtomicU64 = AtomicU64::new(0);
static FAULT_R11: AtomicU64 = AtomicU64::new(0);
static FAULT_R12: AtomicU64 = AtomicU64::new(0);
static FAULT_R13: AtomicU64 = AtomicU64::new(0);
static FAULT_R14: AtomicU64 = AtomicU64::new(0);
static FAULT_R15: AtomicU64 = AtomicU64::new(0);
pub(crate) static REPORT_TICKS: AtomicU64 = AtomicU64::new(0);

pub(crate) fn terminal_exception() -> Option<(u64, u64, u64)> {
    let vector = FAULT_VECTOR.load(AtomicOrdering::Acquire);
    (vector != 0).then(|| (vector, FAULT_PC.load(AtomicOrdering::Relaxed),
                           FAULT_ADDRESS.load(AtomicOrdering::Relaxed)))
}

/// The entry stack can be an IST stack. Report the address of the hardware
/// frame explicitly so postmortem tools do not mistake it for the old RSP.
pub(crate) fn terminal_frame_sp() -> u64 {
    if FAULT_VECTOR.load(AtomicOrdering::Acquire) != 0 {
        FAULT_OLD_RSP.load(AtomicOrdering::Relaxed)
    } else {
        0
    }
}

pub(crate) fn describe_terminal_frame(output: &mut impl core::fmt::Write) {
    if FAULT_VECTOR.load(AtomicOrdering::Acquire) != 0 {
        let _ = write!(output, concat!(
            " err={:#x} rsp={:#x} frame_sp={:#x} rbp={:#x} rflags={:#x}",
            " rax={:#x} rbx={:#x} rcx={:#x} rdx={:#x} rsi={:#x} rdi={:#x}",
            " r8={:#x} r9={:#x} r10={:#x} r11={:#x} r12={:#x} r13={:#x} r14={:#x} r15={:#x}",
        ),
            FAULT_ERROR_CODE.load(AtomicOrdering::Relaxed),
            FAULT_OLD_RSP.load(AtomicOrdering::Relaxed),
            FAULT_FRAME_SP.load(AtomicOrdering::Relaxed),
            FAULT_BP.load(AtomicOrdering::Relaxed),
            FAULT_FLAGS.load(AtomicOrdering::Relaxed),
            FAULT_RAX.load(AtomicOrdering::Relaxed),
            FAULT_RBX.load(AtomicOrdering::Relaxed),
            FAULT_RCX.load(AtomicOrdering::Relaxed),
            FAULT_RDX.load(AtomicOrdering::Relaxed),
            FAULT_RSI.load(AtomicOrdering::Relaxed),
            FAULT_RDI.load(AtomicOrdering::Relaxed),
            FAULT_R8.load(AtomicOrdering::Relaxed),
            FAULT_R9.load(AtomicOrdering::Relaxed),
            FAULT_R10.load(AtomicOrdering::Relaxed),
            FAULT_R11.load(AtomicOrdering::Relaxed),
            FAULT_R12.load(AtomicOrdering::Relaxed),
            FAULT_R13.load(AtomicOrdering::Relaxed),
            FAULT_R14.load(AtomicOrdering::Relaxed),
            FAULT_R15.load(AtomicOrdering::Relaxed),
        );
    }
}

// The flat Win64 personality is trusted supervisor code. CPL1 prevents
// POPF from modifying IF while retaining the same CR3 and supervisor pages.
const GDT_ENTRIES: usize = 66;
const GDT_LIMIT: u16 = (size_of::<[u64; GDT_ENTRIES]>() - 1) as u16;
const WIN64_CODE: usize = 64;
const WIN64_DATA: usize = 65;
pub(super) const WIN64_CS: u16 = (WIN64_CODE * 8 + 1) as u16;
pub(super) const WIN64_SS: u16 = (WIN64_DATA * 8 + 1) as u16;
const WIN64_GATE: usize = 31;
pub(super) const DATA: u16 = 61 * 8;
const TSS_SELECTOR: u16 = 62 * 8;
const CODE_DESCRIPTOR: u64 = 0x00af_9b00_0000_ffff;
const DATA_DESCRIPTOR: u64 = 0x00cf_9300_0000_ffff;
const STACK_BYTES: usize = 16 * 1024;
const PF_STACK_BYTES: usize = 128 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    AlreadyInstalled,
    BootstrapState,
    ChangedResources,
}

#[repr(C, packed)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Gate {
    low: u16,
    selector: u16,
    ist: u8,
    access: u8,
    middle: u16,
    high: u32,
    reserved: u32,
}
impl Gate {
    const ZERO: Self = Self {
        low: 0,
        selector: 0,
        ist: 0,
        access: 0,
        middle: 0,
        high: 0,
        reserved: 0,
    };
    fn new(entry: u64, selector: u16, ist: u8) -> Self {
        Self {
            low: entry as u16,
            selector,
            ist,
            access: 0x8e,
            middle: (entry >> 16) as u16,
            high: (entry >> 32) as u32,
            reserved: 0,
        }
    }
}
fn gdt(cs: u16, tss: u64) -> Result<[u64; GDT_ENTRIES], Error> {
    if cs == 0 || cs & 7 != 0 || cs >= DATA {
        return Err(Error::BootstrapState);
    }
    let mut result = [0; GDT_ENTRIES];
    // Preserve the selector number so bootstrap IDT gates work under both GDTs.
    result[(cs / 8) as usize] = CODE_DESCRIPTOR;
    // Populate cs+8 with a flat CPL0 data descriptor so IA32_STAR[47:32]=cs
    // yields valid CS and SS selectors across SYSCALL and subsequent IRETQ.
    if cs + 8 < DATA {
        result[(cs / 8 + 1) as usize] = DATA_DESCRIPTOR;
    }
    result[(DATA / 8) as usize] = DATA_DESCRIPTOR;
    result[WIN64_CODE] = CODE_DESCRIPTOR | (1 << 45);
    result[WIN64_DATA] = DATA_DESCRIPTOR | (1 << 45);
    result[(TSS_SELECTOR / 8) as usize] =
        103 | ((tss & 0xffffff) << 16) | (0x89 << 40) | (((tss >> 24) & 255) << 56);
    result[(TSS_SELECTOR / 8 + 1) as usize] = tss >> 32;
    Ok(result)
}
fn final_gate(entry: u64, cs: u16, vector: usize) -> Gate {
    let mut gate = Gate::new(
        entry,
        cs,
        match vector {
            2 => 1,
            18 => 2,
            8 => 3,
            14 => 5,
            _ => 0,
        },
    );
    // Software invocations from Win64 are limited to INT3, fast-fail and
    // the ABI transition. Hardware exceptions do not consult the gate DPL.
    if matches!(vector, 3 | 0x29 | WIN64_GATE) {
        gate.access |= 1 << 5;
    }
    gate
}
fn valid_boot_code(descriptor: u64) -> bool {
    let required = (1 << 47) | (1 << 44) | (1 << 43) | (1 << 53);
    descriptor & required == required && descriptor & ((3 << 45) | (1 << 54)) == 0
}

#[repr(C, packed)]
#[derive(Clone, Copy)]
struct Tss {
    reserved0: u32,
    rsp: [u64; 3],
    reserved1: u64,
    ist: [u64; 7],
    reserved2: u64,
    reserved3: u16,
    iomap: u16,
}
impl Tss {
    const ZERO: Self = Self {
        reserved0: 0,
        rsp: [0; 3],
        reserved1: 0,
        ist: [0; 7],
        reserved2: 0,
        reserved3: 0,
        iomap: 104,
    };
}
#[repr(C, packed)]
#[derive(Clone, Copy)]
struct Descriptor {
    limit: u16,
    base: u64,
}
#[repr(C, align(4096))]
struct Stack([u8; STACK_BYTES]);
#[repr(C, align(4096))]
struct PfStack([u8; PF_STACK_BYTES]);
#[repr(C, align(4096))]
struct Resources {
    gdt: [u64; GDT_ENTRIES],
    bootstrap_idt: [Gate; 256],
    final_idt: [Gate; 256],
    tss: Tss,
    nmi: Stack,
    machine_check: Stack,
    double_fault: Stack,
    irq: Stack,
    pf: PfStack,
    entry: PfStack,
}

#[cfg(not(test))]
mod hardware {
    use super::*;
    use core::{
        arch::{asm, global_asm},
        cell::UnsafeCell,
        marker::PhantomData,
        ptr,
        sync::atomic::{AtomicBool, AtomicU64, Ordering},
    };

    #[repr(C, align(4096))]
    struct Owned {
        claimed: AtomicBool,
        code: AtomicU64,
        resources: UnsafeCell<Resources>,
    }
    // SAFETY: one AcqRel CAS authorizes initialization on the bootstrap CPU.
    // Afterwards only CPU descriptor/stack writes occur; no Rust references to
    // the contents are exposed. There is no reset/drop/reacquisition operation.
    unsafe impl Sync for Owned {}
    const FAULT_CPUS: usize = super::super::CPU_CAPACITY;
    static OWNED: [Owned; FAULT_CPUS] = [const { Owned {
        claimed: AtomicBool::new(false),
        code: AtomicU64::new(0),
        resources: UnsafeCell::new(Resources {
            gdt: [0; GDT_ENTRIES],
            bootstrap_idt: [Gate::ZERO; 256],
            final_idt: [Gate::ZERO; 256],
            tss: Tss::ZERO,
            nmi: Stack([0; STACK_BYTES]),
            machine_check: Stack([0; STACK_BYTES]),
            double_fault: Stack([0; STACK_BYTES]),
            irq: Stack([0; STACK_BYTES]),
            pf: PfStack([0; PF_STACK_BYTES]),
            entry: PfStack([0; PF_STACK_BYTES]),
        }),
    } }; FAULT_CPUS];
    global_asm!(
        r#"
        .section .text.aluminos_x86_fatal,"ax",@progbits
        .macro exception name, vector, has_err
        .global \name
        \name:
            .if \has_err == 0
            push 0
            .endif
            push \vector
            jmp aluminos_x86_exception_common
        .endm
        exception aluminos_x86_de, 256, 0
        .global aluminos_x86_db
    aluminos_x86_db:
        cmp qword ptr [rip + ALUMINOS_WIN64_PF_HANDLER],0
        jne aluminos_x86_win64_db_entry
        .global aluminos_x86_db_fatal
    aluminos_x86_db_fatal:
        push 0
        push 1
        jmp aluminos_x86_exception_common
        // Win64 software traps share the page-fault frame. The synthetic
        // error word identifies vectors that have no architectural error code.
        .macro win64_trap name, fatal, vector
        .global \name
        \name:
        cmp qword ptr [rip + ALUMINOS_WIN64_PF_HANDLER],0
        je \fatal
        push (0x7fff0000 + \vector)
        jmp aluminos_x86_win64_pf_entry
        exception \fatal, \vector, 0
        .endm
        win64_trap aluminos_x86_bp, aluminos_x86_bp_fatal, 3
        win64_trap aluminos_x86_fastfail, aluminos_x86_fastfail_fatal, 41
        exception aluminos_x86_of, 4, 0
        exception aluminos_x86_br, 5, 0
        win64_trap aluminos_x86_ud, aluminos_x86_ud_fatal, 6
        exception aluminos_x86_nm, 7, 0
        exception aluminos_x86_df, 8, 1
        exception aluminos_x86_ts, 10, 1
        exception aluminos_x86_np, 11, 1
        exception aluminos_x86_ss, 12, 1
        .global aluminos_x86_gp
    aluminos_x86_gp:
        // Only a zero selector error is eligible for a guest access violation.
        cmp qword ptr [rsp], 0
        jne aluminos_x86_gp_fatal
        cmp qword ptr [rip + ALUMINOS_WIN64_PF_HANDLER],0
        je aluminos_x86_gp_fatal
        mov qword ptr [rsp], 0x7fff000d
        jmp aluminos_x86_win64_pf_entry
        exception aluminos_x86_gp_fatal, 13, 1
        exception aluminos_x86_mf, 16, 0
        exception aluminos_x86_ac, 17, 1
        exception aluminos_x86_mc, 18, 0
        exception aluminos_x86_xm, 19, 0
        exception aluminos_x86_cp, 21, 1
        exception aluminos_x86_unknown, 255, 0
        .global aluminos_x86_pf
    aluminos_x86_pf:
        cmp qword ptr [rip + ALUMINOS_WIN64_PF_HANDLER],0
        jne aluminos_x86_win64_pf_entry
        cmp qword ptr [rip + ALUMINOS_LINUX_PF_HANDLER],0
        jne aluminos_x86_linux_pf_entry
        .global aluminos_x86_pf_fatal
    aluminos_x86_pf_fatal:
        push 14
        .global aluminos_x86_exception_common
    aluminos_x86_exception_common:
        cli
        push rax
        mov al, 1
        xchg byte ptr [rip + {fault}], al
        test al, al
        jnz 2f
        mov rax, [rsp]
        mov [rip + {s_rax}], rax
        mov [rip + {s_rbx}], rbx
        mov [rip + {s_rcx}], rcx
        mov [rip + {s_rdx}], rdx
        mov [rip + {s_rsi}], rsi
        mov [rip + {s_rdi}], rdi
        mov [rip + {s_r8}], r8
        mov [rip + {s_r9}], r9
        mov [rip + {s_r10}], r10
        mov [rip + {s_r11}], r11
        mov [rip + {s_r12}], r12
        mov [rip + {s_r13}], r13
        mov [rip + {s_r14}], r14
        mov [rip + {s_r15}], r15
        mov [rip + {bp}], rbp
        lea rax, [rsp + 16]
        mov [rip + {frame_sp}], rax
        mov rax, [rsp + 16]
        mov [rip + {err_code}], rax
        mov rax, [rsp + 24]
        mov [rip + {pc}], rax
        mov rax, [rsp + 40]
        mov [rip + {flags}], rax
        mov rax, [rsp + 48]
        mov [rip + {old_rsp}], rax
        mov rax, cr2
        mov [rip + {address}], rax
        mov rax, [rsp + 8]
        mov [rip + {vector}], rax
        // Permit a healthy network CPU to export the last fault before reset.
        mov rdi, [rip + {ticks}]
        rdtsc
        shl rdx, 32
        or rax, rdx
        mov rsi, rax
    3:  pause
        rdtsc
        shl rdx, 32
        or rax, rdx
        sub rax, rsi
        cmp rax, rdi
        jb 3b
        jmp aluminos_x86_fatal
        .global aluminos_x86_fatal
        .type aluminos_x86_fatal,@function
    aluminos_x86_fatal:
        cli
        // A fault can arrive with a broken stack or while holding any lock.
        // Use the published reset port directly without calling into Rust.
        mov byte ptr [rip + {fault}], 1
        mov eax, dword ptr [rip + {reset}]
        test eax, eax
        jz 2f
        mov edx, eax
        shr edx, 8
        out dx, al
    2:  hlt
        jmp 2b
        .size aluminos_x86_fatal, .-aluminos_x86_fatal
    "#, fault = sym super::TERMINAL_FAULT, reset = sym super::TRIAL_RESET,
        pc = sym super::FAULT_PC, address = sym super::FAULT_ADDRESS,
        frame_sp = sym super::FAULT_FRAME_SP, bp = sym super::FAULT_BP, flags = sym super::FAULT_FLAGS,
        err_code = sym super::FAULT_ERROR_CODE, old_rsp = sym super::FAULT_OLD_RSP,
        s_rax = sym super::FAULT_RAX,
        s_rbx = sym super::FAULT_RBX,
        s_rcx = sym super::FAULT_RCX,
        s_rdx = sym super::FAULT_RDX,
        s_rsi = sym super::FAULT_RSI,
        s_rdi = sym super::FAULT_RDI,
        s_r8 = sym super::FAULT_R8,
        s_r9 = sym super::FAULT_R9,
        s_r10 = sym super::FAULT_R10,
        s_r11 = sym super::FAULT_R11,
        s_r12 = sym super::FAULT_R12,
        s_r13 = sym super::FAULT_R13,
        s_r14 = sym super::FAULT_R14,
        s_r15 = sym super::FAULT_R15,
        vector = sym super::FAULT_VECTOR, ticks = sym super::REPORT_TICKS
    );
    unsafe extern "C" {
        fn aluminos_x86_fatal();
        fn aluminos_win64_gate();
        fn aluminos_x86_de();
        fn aluminos_x86_db();
        fn aluminos_x86_bp();
        fn aluminos_x86_of();
        fn aluminos_x86_br();
        fn aluminos_x86_ud();
        fn aluminos_x86_nm();
        fn aluminos_x86_df();
        fn aluminos_x86_ts();
        fn aluminos_x86_np();
        fn aluminos_x86_ss();
        fn aluminos_x86_gp();
        fn aluminos_x86_pf();
        fn aluminos_x86_mf();
        fn aluminos_x86_ac();
        fn aluminos_x86_mc();
        fn aluminos_x86_xm();
        fn aluminos_x86_cp();
        fn aluminos_x86_fastfail();
        fn aluminos_x86_unknown();
    }

    /// Noncloneable, !Send/!Sync evidence for this CPU; not an interrupt handle.
    pub struct Installed {
        apic: u32,
        gdtr: Descriptor,
        idtr: Descriptor,
        cs: u16,
        _cpu: PhantomData<*mut ()>,
        probe_used: crate::memory_probe::ProbeSet,
    }
    struct Machine {
        gdtr: Descriptor,
        idtr: Descriptor,
        cs: u16,
        ss: u16,
        ds: u16,
        es: u16,
        fs: u16,
        gs: u16,
        tr: u16,
        flags: u64,
        cr4: u64,
    }
    fn machine() -> Machine {
        let mut gdtr = Descriptor { limit: 0, base: 0 };
        let mut idtr = Descriptor { limit: 0, base: 0 };
        let (cs, ss, ds, es, fs, gs, tr, flags, cr4);
        // SAFETY: bootstrap CPL0; stack and output operands are valid. No nomem:
        // SGDT/SIDT write their ten-byte outputs; flags are saved with push/pop.
        unsafe {
            asm!(
            "sgdt [{gdt}]", "sidt [{idt}]", "mov {cs:x}, cs", "mov {ss:x}, ss",
            "mov {ds:x}, ds", "mov {es:x}, es", "mov {fs:x}, fs", "mov {gs:x}, gs",
            "str {tr:x}", "pushfq", "pop {flags}", "mov {cr4}, cr4",
            gdt=in(reg) &mut gdtr,idt=in(reg) &mut idtr,
            cs=out(reg) cs,ss=out(reg) ss,ds=out(reg) ds,es=out(reg) es,
            fs=out(reg) fs,gs=out(reg) gs,tr=out(reg) tr,flags=out(reg) flags,cr4=out(reg) cr4,
            options(preserves_flags));
        }
        Machine {
            gdtr,
            idtr,
            cs,
            ss,
            ds,
            es,
            fs,
            gs,
            tr,
            flags,
            cr4,
        }
    }
    fn equal(a: Descriptor, b: Descriptor) -> bool {
        a.limit == b.limit && a.base == b.base
    }
    impl Installed {
        pub(crate) fn probe(&mut self, case: crate::memory_probe::PostCase) -> Result<super::super::memory_probe::Raw, crate::memory_probe::ProbeError> {
            use crate::memory_probe::ProbeError;
            use super::super::memory_probe;
            self.verify_current().map_err(|_| ProbeError::Setup)?;
            self.probe_used.claim(case)?;
            let mut temporary = [Gate::ZERO; 256];
            // SAFETY: private permanent IDT, initialized by this Installed token;
            // sole CPU, no writable aliases. Copy preserves fatal IST gates.
            unsafe { ptr::copy_nonoverlapping(self.idtr.base as *const Gate, temporary.as_mut_ptr(), 256); }
            temporary[14] = Gate::new(memory_probe::handler_address(), self.cs, 0);
            let descriptor = Descriptor { limit: 4095, base: temporary.as_ptr() as u64 };
            let old_cr2: u64;
            // SAFETY: complete temporary IDT on retained stack; unchanged selectors,
            // IF=0. Only fixed finite assembly operation runs before restoration.
            let raw = unsafe {
                asm!("mov {}, cr2", out(reg) old_cr2, options(nostack,preserves_flags));
                asm!("lidt [{}]", in(reg) &descriptor, options(nostack,preserves_flags));
                let raw = memory_probe::execute(case);
                asm!("lidt [{}]", "mov cr2, {}", in(reg) &self.idtr, in(reg) old_cr2, options(nostack,preserves_flags));
                raw
            };
            self.verify_current().map_err(|_| ProbeError::Restore(None))?;
            let actual_cr2: u64;
            // SAFETY: fixed read-only CPL0 register after restoring its saved value.
            unsafe { asm!("mov {}, cr2", out(reg) actual_cr2, options(nostack,preserves_flags)); }
            if actual_cr2 != old_cr2 { return Err(ProbeError::Restore(None)); }
            Ok(raw)
        }
        /// Read back hardware selectors/table pointers before root replacement.
        /// Descriptor contents have no exposed mutable Rust access after install.
        pub(crate) fn verify_current(&self) -> Result<(), Error> {
            let m = machine();
            if (core::arch::x86_64::__cpuid(1).ebx >> 24) != self.apic
                || !equal(m.gdtr, self.gdtr)
                || !equal(m.idtr, self.idtr)
                || m.cs != self.cs
                || m.tr != TSS_SELECTOR
                || m.ss != DATA
                || m.ds != DATA
                || m.es != DATA
                || m.fs != 0
                || m.gs != 0
                || m.flags & (1 << 9) != 0
            {
                return Err(Error::ChangedResources);
            }
            Ok(())
        }
    }
    /// Entire permanent writable image extent, including claim flag and IST stacks.
    /// Half-open VIRTUAL range; parent verifies image identity/permissions/coverage.
    pub fn storage_extent() -> (u64, u64) {
        let start = ptr::addr_of!(OWNED) as u64;
        (start, start + size_of::<[Owned; FAULT_CPUS]>() as u64)
    }
    /// Numeric private IRQ-stack bounds; no mapping/access authority is granted.
    pub(crate) fn irq_stack_contains(cpu: usize, sp: u64) -> bool {
        let Some(owned)=OWNED.get(cpu) else {return false;};
        let bottom=owned.resources.get() as u64 + core::mem::offset_of!(Resources,irq) as u64;
        bottom <= sp && sp < bottom + STACK_BYTES as u64
    }
    pub(crate) fn nmi_stack_contains(cpu:usize,sp:u64)->bool {
        let Some(owned)=OWNED.get(cpu) else{return false;};
        let bottom=owned.resources.get()as u64+core::mem::offset_of!(Resources,nmi)as u64;
        bottom<=sp && sp<bottom+STACK_BYTES as u64
    }
    /// Numeric address of this CPU's permanently owned fatal/mapping vectors.
    pub(crate) fn mapping_vectors(cpu:usize)->Result<(u64,u16),Error> {
        let owned=OWNED.get(cpu).ok_or(Error::BootstrapState)?;
        if owned.code.load(Ordering::Acquire)==0 {return Err(Error::BootstrapState);}
        Ok((owned.resources.get()as u64+core::mem::offset_of!(Resources,final_idt)as u64,4095))
    }
    /// Authenticate private GDT/TSS/IST and current mapping IDT, IF=0.
    pub(crate) fn verify_mapping_cpu(cpu:usize)->Result<(),Error> {
        let owned=OWNED.get(cpu).ok_or(Error::BootstrapState)?;
        let storage=owned.resources.get()as u64;
        let code=owned.code.load(Ordering::Acquire);
        if code==0 {return Err(Error::BootstrapState);}
        let token=Installed {apic:core::arch::x86_64::__cpuid(1).ebx>>24,
            gdtr:Descriptor{base:storage+core::mem::offset_of!(Resources,gdt)as u64,limit:GDT_LIMIT},
            idtr:Descriptor{base:mapping_vectors(cpu)?.0,limit:4095},cs:code as u16,_cpu:PhantomData,
            probe_used:crate::memory_probe::ProbeSet::new()};
        token.verify_current()
    }
    /// Reserve NMI exclusively for lock-free shootdown on the closed SMP board.
    /// # Safety
    /// Current CPU exclusively owns this record, IF=0, valid image handler and
    /// private GS publication installed. No request/peer NMI may be in flight
    /// during installation. Entry preserves all state and uses this CPU's IST1.
    pub(crate) unsafe fn install_shootdown(cpu:usize,entry:u64)->Result<(),Error> {
        let owned=OWNED.get(cpu).ok_or(Error::BootstrapState)?;
        let code=owned.code.load(Ordering::Acquire);
        if code==0 {return Err(Error::BootstrapState);}
        // SAFETY: exclusive initialization before protocol admission; permanent
        // private IDT, no shared reference or later descriptor mutation.
        unsafe {ptr::addr_of_mut!((*owned.resources.get()).final_idt).cast::<Gate>().add(2)
            .write(Gate::new(entry,code as u16,1));}
        Ok(())
    }
    /// Executable image entry; all gates terminate here without Rust/stdio/IRET.
    pub fn fatal_address() -> u64 {
        aluminos_x86_fatal as *const () as u64
    }

    /// Install owned fatal descriptor resources exactly once, before validation.
    ///
    /// # Safety
    /// Single bootstrap CPU at CPL0 in 64-bit mode, IF=0, CET disabled, no concurrent/reentrant
    /// caller or descriptor/control mutation, valid fully mapped writable live
    /// stack with enough room for nested fatal delivery. Current GDT and its CS
    /// descriptor must be readable. Existing CS must select a present ring-0
    /// 64-bit GDT code descriptor with selector 8..480; FS/GS selectors both 0x30 or both zero, with zero bases and
    /// no TLS/segment-base-dependent code. Image text and the entire storage_extent
    /// must be permanently mapped at their original VAs (RW/NX storage, RX code).
    /// Installation occurs on inherited mappings; preserve those mappings until
    /// complete. Parent must retain the same resources in the new root. Fatal
    /// exceptions during installation terminate on the existing stack; stack
    /// corruption before the final IST IDT is installed is unsupported.
    /// Never re-enable interrupts, mutate resources through raw aliases, reload
    /// descriptors or execute on another CPU while relying on the returned token.
    pub unsafe fn install_fault_resources() -> Result<Installed, Error> {
        // SAFETY: the bootstrap entry exclusively owns logical CPU zero.
        unsafe { install_cpu(0) }
    }
    /// Install a distinct permanent GDT/TSS/IST on an admitted logical CPU.
    /// # Safety
    /// All install_fault_resources preconditions apply to this CPU. The caller
    /// authenticates its immutable topology index and owns its private stack.
    /// Peer CPUs use distinct entries; no returned token may migrate.
    pub(crate) unsafe fn install_cpu(cpu: usize) -> Result<Installed, Error> {
        let owned = OWNED.get(cpu).ok_or(Error::BootstrapState)?;
        let before = machine();
        if before.cr4 & (1 << 23) != 0
            || before.flags & (1 << 9) != 0
            || !supported_boot_segments(before.fs,before.gs)
            || before.cs == 0
            || before.cs & 7 != 0
            || before.cs >= DATA
            || before.cs as u32 + 7 > before.gdtr.limit as u32
        {
            return Err(Error::BootstrapState);
        }
        let address = before
            .gdtr
            .base
            .checked_add(before.cs as u64)
            .ok_or(Error::BootstrapState)?;
        let end = address.checked_add(7).ok_or(Error::BootstrapState)?;
        let canonical = |v: u64| matches!((v as i64) >> 47, 0 | -1);
        if !canonical(address) || !canonical(end) {
            return Err(Error::BootstrapState);
        }
        // SAFETY: caller guarantees inherited GDT readable; checked exact selector
        // bounds/canonical arithmetic. Packed descriptors may be unaligned.
        let code = unsafe { ptr::read_unaligned(address as *const u64) };
        if !valid_boot_code(code) {
            return Err(Error::BootstrapState);
        }
        owned
            .claimed
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| Error::AlreadyInstalled)?;
        let storage = owned.resources.get();
        let (gdtr, bootstrap, final_idt);
        // SAFETY: exclusive one-shot claim, static permanent backing; pointer writes
        // avoid references to memory that hardware will subsequently modify.
        unsafe {
            let tss_address = ptr::addr_of!((*storage).tss) as u64;
            ptr::write(
                ptr::addr_of_mut!((*storage).gdt),
                gdt(before.cs, tss_address)?,
            );
            let mut tss = Tss::ZERO;
            // RSP0 is separate from the page-fault IST and IRQ stack. A
            // Win64 INT3 or #UD may dispatch the full exception machinery.
            tss.rsp[0] = ptr::addr_of!((*storage).entry) as u64 + PF_STACK_BYTES as u64;
            tss.ist[0] = ptr::addr_of!((*storage).nmi) as u64 + STACK_BYTES as u64;
            tss.ist[1] = ptr::addr_of!((*storage).machine_check) as u64 + STACK_BYTES as u64;
            tss.ist[2] = ptr::addr_of!((*storage).double_fault) as u64 + STACK_BYTES as u64;
            tss.ist[3] = ptr::addr_of!((*storage).irq) as u64 + STACK_BYTES as u64;
            tss.ist[4] = ptr::addr_of!((*storage).pf) as u64 + PF_STACK_BYTES as u64;
            ptr::write(ptr::addr_of_mut!((*storage).tss), tss);
            for vector in 0..256 {
                ptr::write(
                    ptr::addr_of_mut!((*storage).bootstrap_idt)
                        .cast::<Gate>()
                        .add(vector),
                    Gate::new(fatal_address(), before.cs, 0),
                );
                ptr::write(
                    ptr::addr_of_mut!((*storage).final_idt)
                        .cast::<Gate>()
                        .add(vector),
                    final_gate(match vector {
                        0 => aluminos_x86_de as *const () as u64,
                        1 => aluminos_x86_db as *const () as u64,
                        3 => aluminos_x86_bp as *const () as u64,
                        4 => aluminos_x86_of as *const () as u64,
                        5 => aluminos_x86_br as *const () as u64,
                        6 => aluminos_x86_ud as *const () as u64,
                        7 => aluminos_x86_nm as *const () as u64,
                        8 => aluminos_x86_df as *const () as u64,
                        10 => aluminos_x86_ts as *const () as u64,
                        11 => aluminos_x86_np as *const () as u64,
                        12 => aluminos_x86_ss as *const () as u64,
                        13 => aluminos_x86_gp as *const () as u64,
                        14 => aluminos_x86_pf as *const () as u64,
                        16 => aluminos_x86_mf as *const () as u64,
                        17 => aluminos_x86_ac as *const () as u64,
                        18 => aluminos_x86_mc as *const () as u64,
                        19 => aluminos_x86_xm as *const () as u64,
                        21 => aluminos_x86_cp as *const () as u64,
                        WIN64_GATE => aluminos_win64_gate as *const () as u64,
                        0x29 => aluminos_x86_fastfail as *const () as u64,
                        _ => aluminos_x86_unknown as *const () as u64,
                    }, before.cs, vector),
                );
            }
            gdtr = Descriptor {
                limit: GDT_LIMIT,
                base: ptr::addr_of!((*storage).gdt) as u64,
            };
            bootstrap = Descriptor {
                limit: 4095,
                base: ptr::addr_of!((*storage).bootstrap_idt) as u64,
            };
            final_idt = Descriptor {
                limit: 4095,
                base: ptr::addr_of!((*storage).final_idt) as u64,
            };
        }
        // SAFETY: bootstrap IDT first uses the validated current CS selector and
        // no IST, so it works with either GDT without firmware TSS dependencies.
        // New GDT preserves that selector. Only after LTR installs the owned TSS
        // do we publish gates using IST. No partially initialized live IDT writes.
        unsafe {
            asm!(
                "lidt [{bootstrap}]",
                "xor eax, eax", "mov fs, ax", "mov gs, ax",
                "lgdt [{gdt}]",
                "push {code}", "lea rax, [rip + 2f]", "push rax", "retfq", "2:",
                "mov ax, {data}", "mov ds, ax", "mov es, ax", "mov ss, ax",
                "mov ax, {tss}", "ltr ax", "lidt [{final_idt}]",
                bootstrap=in(reg) &bootstrap,gdt=in(reg) &gdtr,final_idt=in(reg) &final_idt,
                code=in(reg) before.cs as u64,data=const DATA,tss=const TSS_SELECTOR,
                out("rax") _,
            );
        }
        let installed = Installed {
            apic: core::arch::x86_64::__cpuid(1).ebx >> 24,
            gdtr,
            idtr: final_idt,
            cs: before.cs,
            _cpu: PhantomData,
            probe_used: crate::memory_probe::ProbeSet::new(),
        };
        installed.verify_current()?;
        owned.code.store(before.cs.into(),Ordering::Release);
        Ok(installed)
    }
}
#[cfg(not(test))]
pub(crate) use hardware::{install_cpu,irq_stack_contains,nmi_stack_contains,mapping_vectors,verify_mapping_cpu,install_shootdown};
#[cfg(not(test))]
pub use hardware::{Installed, fatal_address, install_fault_resources, storage_extent};

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shootdown_nmi_routes_each_failed_check_to_its_diagnostic_code() {
        let body = include_str!("smp.rs").split_once(".macro BODY_nmi switched").unwrap()
            .1.split_once(".endm").unwrap().0;
        for (condition, branch, label, reason) in [
            ("test rcx,rcx", "jz", "null_request", 1),
            ("test rdx,rdx", "jz", "null_ack", 2),
            ("test rax,rax", "jz", "zero_epoch", 3),
            ("test ecx,0x20080", "jnz", "forbidden_cr4", 4),
            ("cmp rcx,qword ptr gs:[88]", "jne", "wrong_cr3", 5),
        ] {
            let target = format!(r".Lnmi_{label}_\@");
            assert!(body.contains(&format!("{condition}\n    {branch} {target}\n")));
            assert!(body.contains(&format!("{target}:\n    mov eax,{reason}\n")));
        }
        assert!(body.contains("push 2\n    jmp aluminos_x86_exception_common"));
    }

    #[test]
    fn fixed_gate_bits_and_address() {
        let gate = Gate::new(0xffff_ffff_8123_4567, 0x28, 3);
        assert_eq!(
            gate,
            Gate {
                low: 0x4567,
                selector: 0x28,
                ist: 3,
                access: 0x8e,
                middle: 0x8123,
                high: 0xffff_ffff,
                reserved: 0
            }
        );
    }
    #[test]
    fn gdt_tss_fixed_encoding_and_selectors() {
        let table = gdt(0x28, 0xffff_ffff_8123_4000).unwrap();
        assert_eq!(table[5], CODE_DESCRIPTOR);
        assert_eq!(table[61], DATA_DESCRIPTOR);
        assert_eq!(table[62], 0x8100_8923_4000_0067);
        assert_eq!(table[63], 0x0000_0000_ffff_ffff);
        assert_eq!(table[0], 0);
        assert_eq!(GDT_LIMIT as usize + 1, size_of_val(&table));
        assert_eq!(table[64], 0x00af_bb00_0000_ffff);
        assert_eq!(table[65], 0x00cf_b300_0000_ffff);
        for cs in [0, 3, 4, 8 | 3, 61 * 8, 62 * 8, 63 * 8, 64 * 8] {
            assert_eq!(gdt(cs, 0), Err(Error::BootstrapState));
        }
        for cs in [8, 16, 24, 32, 40, 60 * 8] {
            assert_eq!(gdt(cs, 0).unwrap()[(cs / 8) as usize], CODE_DESCRIPTOR);
        }
    }
    #[test]
    fn current_code_must_support_ring_zero_long_mode() {
        assert!(valid_boot_code(CODE_DESCRIPTOR));
        for bit in [47, 44, 43, 53] {
            assert!(!valid_boot_code(CODE_DESCRIPTOR & !(1 << bit)));
        }
        for bit in [45, 46, 54] {
            assert!(!valid_boot_code(CODE_DESCRIPTOR | (1 << bit)));
        }
    }
    #[test]
    fn layouts_and_emergency_stack_alignment() {
        assert_eq!(size_of::<Gate>(), 16);
        assert_eq!(size_of::<Tss>(), 104);
        assert_eq!(size_of::<Descriptor>(), 10);
        assert_eq!(offset_of!(Tss, ist), 36);
        assert_eq!(offset_of!(Tss, iomap), 102);
        for offset in [
            offset_of!(Resources, nmi),
            offset_of!(Resources, machine_check),
            offset_of!(Resources, double_fault),
            offset_of!(Resources, irq),
            offset_of!(Resources, pf),
            offset_of!(Resources, entry),
        ] {
            assert_eq!(offset % 4096, 0);
        }
        assert_eq!(size_of::<Resources>() % 4096, 0);
        assert!(size_of::<PfStack>() >= 128 * 1024);
    }
    #[test]
    fn all_vectors_present_and_only_dedicated_ist_stacks() {
        let mut counts = [0usize; 6];
        for vector in 0..256 {
            let gate = final_gate(0xffff_ffff_8123_4567, 0x28, vector);
            assert_eq!(gate.access, if matches!(vector, 3 | 31 | 41) { 0xae } else { 0x8e });
            let reserved = gate.reserved;
            assert_eq!(reserved, 0);
            counts[gate.ist as usize] += 1;
            assert_eq!(
                gate.ist,
                match vector {
                    2 => 1,
                    18 => 2,
                    8 => 3,
                    14 => 5,
                    _ => 0,
                }
            );
        }
        assert_eq!(counts, [252, 1, 1, 1, 0, 1]);
    }
}

#[test]
fn limine_data_selectors_are_accepted_before_owned_installation() {
    assert!(supported_boot_segments(0x30,0x30));
    assert!(supported_boot_segments(0,0));
    assert!(!supported_boot_segments(0x30,0));
    assert!(!supported_boot_segments(0x33,0x33));
}
