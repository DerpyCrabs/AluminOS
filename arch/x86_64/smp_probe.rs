//! Finite owned-view fault oracle for the x86 SMP gate; not fault recovery API.
use super::{CPUS, Gate};
use core::{
    arch::{asm, global_asm},
    sync::atomic::Ordering,
};
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Access {
    Value(u8),
    TranslationFault,
    ProtectionFault,
}
unsafe extern "C" {
    fn x86_smp_access(address: u64, write: u64) -> u64;
    fn x86_smp_page_fault();
}
global_asm!(
    r#"
.section .text
.global x86_smp_access
x86_smp_access:
    mov qword ptr gs:[128],rdi
    mov qword ptr gs:[144],0
    mov qword ptr gs:[152],0
    test rsi,rsi
    jnz 2f
    lea rax,[rip+x86_smp_read_pc]
    mov qword ptr gs:[136],rax
x86_smp_read_pc:
    movzx eax,byte ptr [rdi]
    ret
2:  lea rax,[rip+x86_smp_write_pc]
    mov qword ptr gs:[136],rax
x86_smp_write_pc:
    // Atomic no-op RMW tests write permission without racing peer bytes even
    // when a deliberately defective permission backend accidentally permits it.
    lock or byte ptr [rdi],0
    movzx eax,byte ptr [rdi]
    ret
x86_smp_fault_resume:
    mov rax,qword ptr gs:[152]
    or rax,0x100
    ret
.global x86_smp_page_fault
x86_smp_page_fault:
    push rax
    push rcx
    push rdx
    mov rax,[rsp+32]
    cmp rax,qword ptr gs:[136]
    jne 9f
    mov rdx,cr2
    cmp rdx,qword ptr gs:[128]
    jne 9f
    cmp qword ptr gs:[144],0
    jne 9f
    mov rax,[rsp+24]
    mov qword ptr gs:[152],rax
    mov qword ptr gs:[144],1
    lea rcx,[rip+x86_smp_fault_resume]
    mov [rsp+32],rcx
    pop rdx
    pop rcx
    pop rax
    add rsp,8
    iretq
9:  cli
8:  hlt
    jmp 8b
"#
);
/// # Safety
/// Address is this fixture's authentic live mapping, or its retired VA with
/// backing retained until every CPU completes its probe. All legitimate data
/// accesses are quiescent; no Rust reference aliases these byte operations.
/// Current CPU has its admitted private IRQ/NMI vectors and dispatcher stack.
pub(crate) unsafe fn access(address: u64, write: bool) -> Result<Access, &'static str> {
    let cpu = super::current_cpu_index().ok_or("probe CPU identity")?;
    let flags: u64;
    let cs: u16;
    // SAFETY: same CPU, retained valid stack and architectural selectors.
    unsafe {
        asm!("pushfq","pop {flags}","cli","mov {cs:x},cs",flags=out(reg)flags,cs=out(reg)cs);
    }
    // SAFETY: disjoint permanent per-CPU table; ordinary IRQs masked, NMI2
    // remains unchanged on a distinct IST. No table reference is exposed.
    let raw = unsafe {
        if !super::irq_vector_current(cpu) {
            return Err("probe IRQ table identity");
        }
        let slot = (CPUS[cpu].irq_base.load(Ordering::Acquire) as *mut Gate).add(14);
        let prior = slot.read();
        slot.write(Gate::irq(x86_smp_page_fault as *const () as u64, cs));
        let raw = x86_smp_access(address, u64::from(write));
        slot.write(prior);
        if flags & 512 != 0 {
            asm!("sti", options(nostack));
        }
        raw
    };
    let count = CPUS[cpu].fault_count.load(Ordering::Acquire);
    match (raw, count, write) {
        (0..=255, 0, _) => Ok(Access::Value(raw as u8)),
        (0x100, 1, false) => Ok(Access::TranslationFault),
        (0x103, 1, true) => Ok(Access::ProtectionFault),
        _ => Err("unexpected owned-view page fault"),
    }
}
