//! Finite test-image-only faults. See MEMORY-PROBES.md for the boundary.
use crate::memory_probe as shared;
use shared::PostCase;

pub(super) const STATUS_MASK: u64 = 0xffff_ffff_fe00_07ff;
pub(super) const fn status_mask(case: PostCase) -> u64 {
    match case { PostCase::ExecuteData => u64::MAX, _ => STATUS_MASK }
}
pub(super) const fn expected_status(case: PostCase) -> u64 {
    match case {
        PostCase::WriteText | PostCase::WriteRodata => 0x9600_004f,
        PostCase::ExecuteData => 0x8600_000f,
        PostCase::RetiredAlias => 0x9600_0006,
    }
}
pub(super) fn accepts(case: PostCase, vector: u64, pc: u64, address: u64,
    status: u64, count: u64, expected_pc: u64, expected_address: u64) -> bool {
    matches!(vector, 0 | 0x200) && pc == expected_pc && address == expected_address
        && status & status_mask(case) == expected_status(case) && count == 1
}

#[cfg(not(test))]
pub use hardware::{restoration_diagnostic, FaultEvidence, RejectionEvidence, reject_before_activation, run_after_activation};

#[cfg(not(test))]
pub(super) use hardware::image_extents;

#[cfg(not(test))]
mod hardware {
    use super::*;
    use shared::{Case, FaultRecord, PreCase, ProbeError, RejectionRecord};
    use crate::{boot_memory::{BootManifest, Image}, boot_store};
    use crate::arch::memory;
    use core::arch::global_asm;

    use core::sync::atomic::{AtomicU64, Ordering};
    static RESTORE_DIAGNOSTIC: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
    /// Failure-only scalars; no handler, address or ownership capability.
    pub fn restoration_diagnostic() -> [u64; 3] {
        core::array::from_fn(|i| RESTORE_DIAGNOSTIC[i].load(Ordering::Relaxed))
    }
    fn save_diagnostic(values: [u64; 3]) {
        for (slot, value) in RESTORE_DIAGNOSTIC.iter().zip(values) {
            slot.store(value, Ordering::Relaxed);
        }
    }
    pub struct FaultEvidence { case: PostCase, raw: Raw, pc: u64, address: u64 }
    impl FaultEvidence {
        pub fn record(&self) -> FaultRecord {
            FaultRecord {
                case: case_id(self.case), vector: self.raw.vector as u32,
                pc: self.raw.pc, address: self.raw.address, status: self.raw.status,
                expected_pc: self.pc, expected_address: self.address,
                expected_status: expected_status(self.case), status_mask: status_mask(self.case),
                fault_count: self.raw.count as u32, restored: self.raw.restored == 1,
            }
        }
    }
    pub struct RejectionEvidence { record: RejectionRecord }
    impl RejectionEvidence {
        pub fn record(&self) -> RejectionRecord {
            let r = &self.record;
            RejectionRecord { case: r.case, stage: r.stage, error: r.error,
                root0_before: r.root0_before, root1_before: r.root1_before,
                root0_after: r.root0_after, root1_after: r.root1_after,
                activation_calls: r.activation_calls, injection_count: r.injection_count }
        }
    }
    fn case_id(case: PostCase) -> Case {
        match case { PostCase::WriteText => Case::WriteText,
            PostCase::WriteRodata => Case::WriteRodata,
            PostCase::ExecuteData => Case::ExecuteData,
            PostCase::RetiredAlias => Case::RetiredAlias }
    }
    #[repr(C)]
    #[derive(Default)]
    struct Raw { vector: u64, pc: u64, address: u64, status: u64, count: u64, restored: u64, restore_stage: u64, restore_expected: u64, restore_actual: u64 }
    unsafe extern "C" {
        fn __aluminos_probe_run(case: u64, raw: *mut Raw);
        static __aluminos_probe_write_text: u8;
        static __aluminos_probe_write_rodata: u8;
        static __aluminos_probe_read_alias: u8;
        static __aluminos_probe_text: u8;
        static __aluminos_probe_rodata: u8;
        static __aluminos_probe_data: u8;
        static __aluminos_probe_vectors: u8;
        static __aluminos_probe_code_end: u8;
    }
    pub(crate) fn image_extents() -> [(u64, u64, aluminos_memory::Permissions); 4] {
        use aluminos_memory::Permissions::{ReadExecute, ReadOnly, ReadWrite};
        let page = |start: u64, end: u64, p| (start & !4095, (end + 4095) & !4095, p);
        let vectors = core::ptr::addr_of!(__aluminos_probe_vectors) as u64;
        let end = core::ptr::addr_of!(__aluminos_probe_code_end) as u64;
        let rodata = core::ptr::addr_of!(__aluminos_probe_rodata) as u64;
        let data = core::ptr::addr_of!(__aluminos_probe_data) as u64;
        let rust = run_after_activation as *const () as u64;
        [page(vectors, end, ReadExecute), page(rodata, rodata + 4, ReadOnly),
            page(data, data + 4, ReadWrite), page(rust, rust + 1, ReadExecute)]
    }
    pub fn run_after_activation(active: &mut memory::Active, case: PostCase) -> Result<FaultEvidence, ProbeError> {
        if !crate::SELECTED_MEMORY_CASES.contains(&case_id(case)) { return Err(ProbeError::WrongPhase); }
        let before = active.begin_probe(case)?;
        let (index, pc, address) = match case {
            PostCase::WriteText => (0, core::ptr::addr_of!(__aluminos_probe_write_text) as u64,
                core::ptr::addr_of!(__aluminos_probe_text) as u64),
            PostCase::WriteRodata => (1, core::ptr::addr_of!(__aluminos_probe_write_rodata) as u64,
                core::ptr::addr_of!(__aluminos_probe_rodata) as u64),
            PostCase::ExecuteData => (2, core::ptr::addr_of!(__aluminos_probe_data) as u64,
                core::ptr::addr_of!(__aluminos_probe_data) as u64),
            PostCase::RetiredAlias => (3, core::ptr::addr_of!(__aluminos_probe_read_alias) as u64, 0x2000_0000),
        };
        let mut raw = Raw::default();
        // SAFETY: Active owns the verified, unchanged roots and retained image/stack.
        // Only the four assembly-owned symbols and common fixed recovery are used.
        // No Rust executes under temporary VBAR; raw is a unique live stack output.
        unsafe { __aluminos_probe_run(index, &mut raw); }
        save_diagnostic([raw.restore_stage, raw.restore_expected, raw.restore_actual]);
        if let Err(error) = active.end_probe(before) {
            save_diagnostic([100, 0, 0]);
            return Err(error);
        }
        if raw.restored != 1 { return Err(ProbeError::Restore); }
        if raw.count == 0 { return Err(ProbeError::NoFault); }
        if raw.count != 1 { return Err(ProbeError::RepeatedFault); }
        if !accepts(case, raw.vector, raw.pc, raw.address, raw.status, raw.count, pc, address) {
            return Err(ProbeError::UnexpectedFault);
        }
        Ok(FaultEvidence { case, raw, pc, address })
    }

    /// Reject an inactive candidate without an activation capability.
    /// # Safety
    /// Same authentic image, live stack, sole-PE, disjoint unused arenas and
    /// nontrapping register contract as memory::takeover / TRANSITION.md.
    pub unsafe fn reject_before_activation(case: PreCase, manifest: BootManifest, image: Image,
        port: aluminos_acpi::SerialPort) -> Result<RejectionEvidence, ProbeError> {
        let selected = match case { PreCase::Capacity => Case::Capacity, PreCase::MalformedTable => Case::MalformedTable };
        if selected != crate::SELECTED_MEMORY_CASE { return Err(ProbeError::WrongPhase); }
        let prepared = memory::prepare(manifest, image, port).map_err(|_| ProbeError::Setup)?;
        let before = prepared.before;
        // SAFETY: exact production preparation plus caller's takeover obligations.
        let store = unsafe { boot_store::take(image.physical, image.virtual_start, image.virtual_end) }
            .map_err(|_| ProbeError::Setup)?;
        let result = crate::probe_store::reject::<_, _, {boot_store::TABLE_PAGES}, {crate::boot_memory::MAP_CAPACITY}>(
            case, store, prepared.encoder, prepared.manifest);
        let after = memory::capture();
        if !before.same_controls(after) { return Err(ProbeError::StateChanged); }
        let (stage, error, injection_count) = result?;
        Ok(RejectionEvidence { record: RejectionRecord {
            case: selected, stage, error, root0_before: before.roots[0], root1_before: before.roots[1],
            root0_after: after.roots[0], root1_after: after.roots[1], activation_calls: 0, injection_count,
        } })
    }

    global_asm!(r#"
.section .text.memory_probe, "ax"
.balign 2048
.global __aluminos_probe_vectors
__aluminos_probe_vectors:
    mov x14, #0
    b .Lprobe_sync
    .balign 128
.rept 3
    b .Lprobe_fatal
    .balign 128
.endr
    mov x14, #0x200
    b .Lprobe_sync
    .balign 128
.rept 11
    b .Lprobe_fatal
    .balign 128
.endr

// AAPCS64 call: x0 finite case; x1 exclusive Raw output. No Rust calls.
.global __aluminos_probe_run
.type __aluminos_probe_run, %function
__aluminos_probe_run:
    stp x19, x20, [sp, #-128]!
    stp x21, x22, [sp, #16]
    stp x23, x24, [sp, #32]
    stp x25, x26, [sp, #48]
    stp x27, x28, [sp, #64]
    stp x29, x30, [sp, #80]
    mov x19, x1
    mrs x9, elr_el1
    mrs x10, spsr_el1
    stp x9, x10, [sp, #96]
    mrs x9, far_el1
    mrs x10, esr_el1
    stp x9, x10, [sp, #112]
    mrs x24, vbar_el1
    mrs x26, daif
    mov x12, #10
    str x12, [x19, #48]
    mov x12, #0x3c0
    stp x12, x26, [x19, #56]
    cmp x26, #0x3c0
    b.ne .Lprobe_return
    mrs x9, SPSel
    mov x12, #11
    str x12, [x19, #48]
    mov x12, #1
    stp x12, x9, [x19, #56]
    cmp x9, #1
    b.hi .Lprobe_return
    mov x9, sp
    mov x12, #12
    str x12, [x19, #48]
    and x12, x9, #15
    stp xzr, x12, [x19, #56]
    tst x9, #15
    b.ne .Lprobe_return
    mov x25, #0
    mov x28, #{status_mask_low}
    movk x28, #0xfe00, lsl #16
    movk x28, #0xffff, lsl #32
    movk x28, #0xffff, lsl #48
    adr x22, .Lprobe_resume
    mov x23, #0x4f
    movk x23, #0x9600, lsl #16
    cmp x0, #0
    b.eq .Lsetup_text
    cmp x0, #1
    b.eq .Lsetup_rodata
    cmp x0, #2
    b.eq .Lsetup_execute
    mov x12, #13
    str x12, [x19, #48]
    mov x12, #3
    stp x12, x0, [x19, #56]
    cmp x0, #3
    b.ne .Lprobe_return
    adr x20, __aluminos_probe_read_alias
    mov x21, #0x20000000
    mov x27, x20
    mov x23, #6
    movk x23, #0x9600, lsl #16
    b .Lprobe_install
.Lsetup_text:
    adr x20, __aluminos_probe_write_text
    adr x21, __aluminos_probe_text
    mov x27, x20
    b .Lprobe_install
.Lsetup_rodata:
    adr x20, __aluminos_probe_write_rodata
    adrp x21, __aluminos_probe_rodata
    add x21, x21, :lo12:__aluminos_probe_rodata
    mov x27, x20
    b .Lprobe_install
.Lsetup_execute:
    mov x28, #-1
    adrp x20, __aluminos_probe_data
    add x20, x20, :lo12:__aluminos_probe_data
    mov x21, x20
    adr x27, .Lprobe_execute
    mov x23, #15
    movk x23, #0x8600, lsl #16
.Lprobe_install:
    // No stack access in either vector. ERET restores the incoming SP bank.
    mrs x0, SPSel
    mov x1, #0x3c4
    orr x1, x1, x0
    lsl x0, x0, #9
    adr x9, __aluminos_probe_vectors
    msr vbar_el1, x9
    isb
    br x27
.global __aluminos_probe_write_text
__aluminos_probe_write_text:
    str wzr, [x21]
    b .Lprobe_resume
.global __aluminos_probe_write_rodata
__aluminos_probe_write_rodata:
    str wzr, [x21]
    b .Lprobe_resume
.Lprobe_execute:
    blr x21
    b .Lprobe_resume
.global __aluminos_probe_read_alias
__aluminos_probe_read_alias:
    ldr w9, [x21]
    b .Lprobe_resume

.Lprobe_sync:
    // Only the exact current-EL synchronous slot matching incoming SPSel recovers.
    cbnz x25, .Lprobe_fatal
    cmp x14, x0
    b.ne .Lprobe_fatal
    mrs x9, elr_el1
    cmp x9, x20
    b.ne .Lprobe_fatal
    mrs x10, far_el1
    cmp x10, x21
    b.ne .Lprobe_fatal
    mrs x11, esr_el1
    and x12, x11, x28
    cmp x12, x23
    b.ne .Lprobe_fatal
    mrs x12, spsr_el1
    and x12, x12, #0x3ff
    cmp x12, x1
    b.ne .Lprobe_fatal
    mov x25, #1
    stp x14, x9, [x19]
    stp x10, x11, [x19, #16]
    str x25, [x19, #32]
    msr elr_el1, x22
    eret
.Lprobe_resume:
    // Restore the incoming exception resources before returning to Rust.
    msr vbar_el1, x24
    isb
    mrs x9, vbar_el1
    mov x12, #1
    str x12, [x19, #48]
    stp x24, x9, [x19, #56]
    cmp x9, x24
    b.ne .Lprobe_return
    mrs x9, daif
    mov x12, #2
    str x12, [x19, #48]
    stp x26, x9, [x19, #56]
    cmp x9, x26
    b.ne .Lprobe_return
    ldp x9, x10, [sp, #96]
    msr elr_el1, x9
    msr spsr_el1, x10
    mrs x11, elr_el1
    mov x12, #3
    str x12, [x19, #48]
    stp x9, x11, [x19, #56]
    cmp x11, x9
    b.ne .Lprobe_return
    mrs x11, spsr_el1
    mov x12, #4
    str x12, [x19, #48]
    stp x10, x11, [x19, #56]
    cmp x11, x10
    b.ne .Lprobe_return
    ldp x9, x10, [sp, #112]
    msr far_el1, x9
    msr esr_el1, x10
    mrs x11, far_el1
    mov x12, #5
    str x12, [x19, #48]
    stp x9, x11, [x19, #56]
    cmp x11, x9
    b.ne .Lprobe_return
    mrs x11, esr_el1
    mov x12, #6
    str x12, [x19, #48]
    stp x10, x11, [x19, #56]
    cmp x11, x10
    b.ne .Lprobe_return
    mov x9, #1
    str x9, [x19, #40]
.Lprobe_return:
    ldp x21, x22, [sp, #16]
    ldp x23, x24, [sp, #32]
    ldp x25, x26, [sp, #48]
    ldp x27, x28, [sp, #64]
    ldp x29, x30, [sp, #80]
    ldp x19, x20, [sp], #128
    ret
.Lprobe_fatal:
    msr daifset, #15
1:  wfe
    b 1b
.size __aluminos_probe_run, . - __aluminos_probe_run
.balign 4
.global __aluminos_probe_text
__aluminos_probe_text:
    nop
.global __aluminos_probe_code_end
__aluminos_probe_code_end:
.section .rodata.memory_probe, "a"
.balign 4
.global __aluminos_probe_rodata
__aluminos_probe_rodata:
    .word 0x13579bdf
.section .data.memory_probe, "aw"
.balign 4
.global __aluminos_probe_data
__aluminos_probe_data:
    .word 0xd65f03c0 // ret: bounded no-fault path if NX were broken
"#, status_mask_low = const (STATUS_MASK & 0xffff));
}
