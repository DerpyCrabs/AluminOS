//! Finite image-owned probes; no caller-supplied address or recovery capability.
use crate::memory_probe::PostCase;
#[cfg(not(test))]
use crate::memory_probe as shared;
pub(super) const fn expected_status(case: PostCase) -> u64 {
    match case { PostCase::WriteText | PostCase::WriteRodata => 3,
        PostCase::ExecuteData => 17, PostCase::RetiredAlias => 0 }
}
pub(super) fn accepts(case: PostCase, vector: u64, pc: u64, address: u64,
    status: u64, count: u64, expected_pc: u64, expected_address: u64) -> bool {
    vector == 14 && pc == expected_pc && address == expected_address
        && status == expected_status(case) && count == 1
}
#[cfg(not(test))]
pub use hardware::{FaultEvidence, RejectionEvidence, reject_before_activation, run_after_activation};
#[cfg(not(test))]
pub(super) use hardware::{Raw, current_root, image_extents, handler_address, execute};
#[cfg(not(test))]
mod hardware {
    use super::*;
    use shared::{Case, PreCase, ProbeError, RejectionRecord, FaultRecord};
    use crate::{boot_memory::{BootManifest, Image, MAP_CAPACITY}, boot_store};
    use core::arch::{asm, global_asm};
    fn case_id(case: PostCase) -> Case {
        match case { PostCase::WriteText => Case::WriteText, PostCase::WriteRodata => Case::WriteRodata,
            PostCase::ExecuteData => Case::ExecuteData, PostCase::RetiredAlias => Case::RetiredAlias }
    }
    pub struct RejectionEvidence { record: RejectionRecord }
    impl RejectionEvidence {
        pub fn record(&self) -> RejectionRecord {
            let r = &self.record;
            RejectionRecord { case: r.case, stage: r.stage, error: r.error,
                root0_before: r.root0_before, root1_before: 0, root0_after: r.root0_after,
                root1_after: 0, activation_calls: 0, injection_count: r.injection_count }
        }
    }
    pub struct FaultEvidence { case: PostCase, raw: Raw }
    impl FaultEvidence {
        pub fn record(&self) -> FaultRecord {
            let r = &self.raw;
            FaultRecord { case: case_id(self.case), vector: 14, pc: r.pc, address: r.address,
                status: r.status, expected_pc: r.expected_pc, expected_address: r.expected_address,
                expected_status: expected_status(self.case), status_mask: u64::MAX,
                fault_count: r.count as u32, restored: true }
        }
    }
    pub(crate) fn current_root() -> u64 { controls()[1] }
    fn controls() -> [u64; 4] {
        let (cr0, cr3, cr4, lo, hi): (u64, u64, u64, u32, u32);
        // SAFETY: private read-only fixed CPL0 registers; boot CPU contract.
        unsafe { asm!("mov {a}, cr0", "mov {b}, cr3", "mov {c}, cr4", "rdmsr",
            a=out(reg) cr0, b=out(reg) cr3, c=out(reg) cr4,
            in("ecx") 0xc0000080u32, out("eax") lo, out("edx") hi,
            options(nostack,preserves_flags)); }
        [cr0, cr3, cr4, (hi as u64) << 32 | lo as u64]
    }
    /// # Safety
    /// Same authentic boot image, sole CPL0 CPU, IF=0, reserved arena and live
    /// stack/descriptor obligations as memory::takeover. No concurrent mutation.
    pub unsafe fn reject_before_activation(case: PreCase, manifest: BootManifest, image: Image,
        port: aluminos_acpi::SerialPort) -> Result<RejectionEvidence, ProbeError> {
        let selected = match case { PreCase::Capacity => Case::Capacity, PreCase::MalformedTable => Case::MalformedTable };
        if selected != crate::SELECTED_MEMORY_CASE { return Err(ProbeError::WrongPhase); }
        let before = controls();
        let prepared = super::super::memory::prepare(manifest, image, port).map_err(|_| ProbeError::Setup)?;
        // SAFETY: caller's production takeover obligations and shared preparation.
        let store = unsafe { boot_store::take(image.physical, image.virtual_start, image.virtual_end) }.map_err(|_| ProbeError::Setup)?;
        let result = crate::probe_store::reject::<_, _, {boot_store::TABLE_PAGES}, MAP_CAPACITY>(case, store, prepared.format, prepared.manifest);
        let after = controls();
        if before != after { return Err(ProbeError::StateChanged); }
        let (stage, error, injection_count) = result?;
        Ok(RejectionEvidence { record: RejectionRecord { case: selected, stage, error,
            root0_before: before[1], root1_before: 0, root0_after: after[1], root1_after: 0,
            activation_calls: 0, injection_count } })
    }
    pub fn run_after_activation(active: &mut super::super::memory::Active, case: PostCase) -> Result<FaultEvidence, ProbeError> {
        if !crate::SELECTED_MEMORY_CASES.contains(&case_id(case)) { return Err(ProbeError::WrongPhase); }
        active.check_probe()?;
        let before = controls();
        let raw = active.probe(case)?;
        if before != controls() { return Err(ProbeError::Restore); }
        active.check_probe()?;
        if raw.count == 0 { return Err(ProbeError::NoFault); }
        if raw.count != 1 { return Err(ProbeError::RepeatedFault); }
        if !accepts(case, 14, raw.pc, raw.address, raw.status, raw.count, raw.expected_pc, raw.expected_address) {
            return Err(ProbeError::UnexpectedFault);
        }
        Ok(FaultEvidence { case, raw })
    }
    #[repr(C)]
    #[derive(Default)]
    pub(crate) struct Raw { pc: u64, address: u64, status: u64, count: u64, expected_pc: u64, expected_address: u64 }
    unsafe extern "C" {
        fn x86_probe_run(case: u64, raw: *mut Raw);
        fn x86_probe_handler();
        static x86_probe_write_text: u8;
        static x86_probe_write_rodata: u8;
        static x86_probe_read_absent: u8;
        static x86_probe_text: u8;
        static x86_probe_rodata: u8;
        static x86_probe_data: u8;
        static x86_probe_end: u8;
    }
    pub(crate) fn handler_address() -> u64 { x86_probe_handler as *const () as u64 }
    pub(crate) fn image_extents() -> [(u64,u64,aluminos_memory::Permissions); 3] {
        use aluminos_memory::Permissions::*;
        let text = x86_probe_run as *const () as u64;
        let ro = core::ptr::addr_of!(x86_probe_rodata) as u64;
        let data = core::ptr::addr_of!(x86_probe_data) as u64;
        [(text, core::ptr::addr_of!(x86_probe_end) as u64, ReadExecute), (ro,ro+1,ReadOnly), (data,data+1,ReadWrite)]
    }
    /// Private call only under the Installed one-shot temporary IDT, IF=0.
    pub(crate) unsafe fn execute(case: PostCase) -> Raw {
        let (index, pc, address) = match case {
            PostCase::WriteText => (0, core::ptr::addr_of!(x86_probe_write_text) as u64, core::ptr::addr_of!(x86_probe_text) as u64),
            PostCase::WriteRodata => (1, core::ptr::addr_of!(x86_probe_write_rodata) as u64, core::ptr::addr_of!(x86_probe_rodata) as u64),
            PostCase::ExecuteData => (2, core::ptr::addr_of!(x86_probe_data) as u64, core::ptr::addr_of!(x86_probe_data) as u64),
            PostCase::RetiredAlias => (3, core::ptr::addr_of!(x86_probe_read_absent) as u64, 0x2000_0000),
        };
        let mut raw = Raw { expected_pc: pc, expected_address: address, ..Raw::default() };
        // SAFETY: fixed assembly ABI, writable exclusive output on retained stack.
        unsafe { x86_probe_run(index, &mut raw); }
        raw
    }
    global_asm!(r#"
.section .text.x86_memory_probe,"ax",@progbits
.global x86_probe_run
.type x86_probe_run,@function
x86_probe_run:
    push r12
    push r13
    sub rsp, 8
    mov r12, rsi
    lea r13, [rip + .Lresume]
    cmp edi, 0
    je .Ltext
    cmp edi, 1
    je .Lrodata
    cmp edi, 2
    je .Lexecute
    mov eax, 0x20000000
.global x86_probe_read_absent
x86_probe_read_absent:
    mov al, byte ptr [rax]
    jmp .Lresume
.Ltext:
    lea rax, [rip + x86_probe_text]
.global x86_probe_write_text
x86_probe_write_text:
    mov byte ptr [rax], 0xc3
    jmp .Lresume
.Lrodata:
    lea rax, [rip + x86_probe_rodata]
.global x86_probe_write_rodata
x86_probe_write_rodata:
    mov byte ptr [rax], 0xc3
    jmp .Lresume
.Lexecute:
    lea r13, [rip + .Lexecute_fault]
    lea rax, [rip + x86_probe_data]
    call rax
    jmp .Lresume
.Lexecute_fault:
    add rsp, 8
.Lresume:
    add rsp, 8
    pop r13
    pop r12
    ret
.size x86_probe_run, .-x86_probe_run
.global x86_probe_text
x86_probe_text:
    ret
.global x86_probe_handler
.type x86_probe_handler,@function
x86_probe_handler:
    // PF frame: error, RIP, CS, RFLAGS, RSP, SS. No Rust calls.
    push rax
    mov rax, [rsp + 16]
    cmp rax, [r12 + 32]
    jne aluminos_x86_fatal
    cmp qword ptr [r12 + 24], 0
    jne aluminos_x86_fatal
    mov [r12], rax
    mov rax, cr2
    mov [r12 + 8], rax
    mov rax, [rsp + 8]
    mov [r12 + 16], rax
    inc qword ptr [r12 + 24]
    mov [rsp + 16], r13
    pop rax
    add rsp, 8
    iretq
.size x86_probe_handler, .-x86_probe_handler
.global x86_probe_end
x86_probe_end:
.section .rodata.x86_memory_probe,"a",@progbits
.global x86_probe_rodata
x86_probe_rodata: .byte 0xc3
.section .data.x86_memory_probe,"aw",@progbits
.global x86_probe_data
x86_probe_data: .byte 0xc3
"#);
}
