//! AArch64 bootstrap. Architectural registers never escape this module.
/// Representational ceiling; online CPU count is discovered separately.
pub(crate) const CPU_CAPACITY: usize = 64;
pub mod win64;
pub mod linux_syscall;
#[allow(dead_code)]
pub mod vmx;
pub mod dma;
pub mod boot_state;
use core::arch::{asm, global_asm};

global_asm!(
    r#"
.section .text.entry
.global __aluminos_arm_required_lse
.set __aluminos_arm_required_lse, {require_lse}
.global _start
_start:
    mrs x0, CurrentEL
    cmp x0, #4
    b.ne 2f
    // The authenticated C++ artifact may require FEAT_LSE. Check before
    // entering Rust or calling any linked C routine/constructor. The baseline
    // image has no additional requirement. Reserved Atomic values fail closed.
    .if {require_lse}
    mrs x0, id_aa64isar0_el1
    ubfx x0, x0, #20, #4
    cmp x0, #2
    b.lo 2f
    cmp x0, #3
    b.hi 2f
    .endif
    // Scalar C memory routines use unaligned accesses to Normal RAM. Reject
    // alignment trapping before any Rust code can call them; never change SCTLR.
    mrs x0, sctlr_el1
    tbnz x0, #1, 2f
    // Rust and C may emit SIMD even for structure copies.
    mov x0, #(3 << 20)
    msr cpacr_el1, x0
    isb
    // Admit the exact fill instruction paths before any generated C memory
    // call. Reuse image-owned stackless fatal vectors during this probe, then
    // restore inherited VBAR for the ordinary boot-state/takeover contract.
    mov x0, sp
    tst x0, #15
    b.ne 2f
    mrs x0, daif
    and x0, x0, #0x3c0
    cmp x0, #0x3c0
    b.ne 2f
    mrs x19, vbar_el1
    adrp x0, __aluminos_transition_vectors
    add x0, x0, :lo12:__aluminos_transition_vectors
    msr vbar_el1, x0
    isb
    sub sp, sp, #256
    mov x0, sp
    mov w1, #0
    mov x2, #256
    bl aluminos_arm_fill_candidate
    .if {require_lse}
    // Exercise the admitted instruction on our aligned, zeroed stack storage
    // while stackless fatal vectors are installed. No shared/device address.
    .arch_extension lse
    mov x0, #1
    ldaddal x0, x1, [sp]
    cbnz x1, 2f
    ldr x0, [sp]
    cmp x0, #1
    b.ne 2f
    .arch_extension nolse
    .endif
    add sp, sp, #256
    msr vbar_el1, x19
    isb
    mov x0, #1
    bl kernel_main
2:  wfe
    b 2b
"#,
    require_lse = const cfg!(aluminos_arm_cxx_lse) as u8,
);

pub fn halt() -> ! {
    loop {
        unsafe { asm!("wfe", options(nomem, nostack)) };
    }
}

#[repr(C, align(4096))]
struct Tables([[u64; 512]; 4]);
static mut TABLES: Tables = Tables([[0; 512]; 4]);
const DEVICE_WINDOW: u64 = 0x1000_0000;

/// One bootstrap mapping in a fresh lower-half translation tree.
/// Safety: called once on the sole running CPU; image offset matches Limine;
/// caller owns the physical device and retains this image's table storage.
pub unsafe fn map_device_page(
    page: aluminos_acpi::SerialMmioPage,
    image_physical: u64,
    image_virtual: u64,
) -> Option<*mut u32> {
    let physical = page.physical();
    if physical & 4095 != 0 || physical >> 48 != 0 {
        return None;
    }
    let base = core::ptr::addr_of_mut!(TABLES).cast::<u64>();
    let table_phys = (base as u64)
        .checked_sub(image_virtual)?
        .checked_add(image_physical)?;
    if table_phys & 4095 != 0 || table_phys >> 48 != 0 {
        return None;
    }
    // The bootloader's MAIR entries 0/1 stay intact. Base revision 6 reserves 2+.
    unsafe {
        base.add(0).write(table_phys + 4096 | 3);
        base.add(512).write(table_phys + 8192 | 3);
        base.add(1024 + ((DEVICE_WINDOW >> 21) & 511) as usize)
            .write(table_phys + 12288 | 3);
        // Page, AF, inner-shareable, Attr2 Device-nGnRnE, PXN and UXN.
        base.add(1536)
            .write(physical | 3 | (2 << 2) | (3 << 8) | (1 << 10) | (3 << 53));
        let mut mair: u64;
        let mut tcr: u64;
        asm!("mrs {0}, mair_el1", out(reg) mair, options(nomem, nostack));
        asm!("mrs {0}, tcr_el1", out(reg) tcr, options(nomem, nostack));
        mair &= !(0xff << 16);
        // Replace only TTBR0 controls: 48-bit VA, 4KiB, WBWA table walks, inner-shareable.
        tcr = (tcr & !0xffff) | 16 | (1 << 8) | (1 << 10) | (3 << 12);
        asm!("dsb ishst", "msr mair_el1, {mair}", "msr ttbr0_el1, {root}",
            "msr tcr_el1, {tcr}", "isb", "tlbi vmalle1", "dsb ish", "isb",
            mair=in(reg) mair, root=in(reg) table_phys, tcr=in(reg) tcr, options(nostack));
    }
    Some(DEVICE_WINDOW as *mut u32)
}

pub struct Mmio {
    base: *mut u32,
}
impl Mmio {
    /// Safety: base refers to an exclusively owned 4KiB Device-mapped UART page.
    pub unsafe fn new(base: *mut u32) -> Self {
        Self { base }
    }
}
impl aluminos_serial::Registers for Mmio {
    fn read(&mut self, offset: usize) -> u32 {
        assert!(offset < 4096 && offset % 4 == 0);
        unsafe {
            let value = self.base.byte_add(offset).read_volatile();
            asm!("dmb oshld", options(nostack));
            value
        }
    }
    fn write(&mut self, offset: usize, value: u32) {
        assert!(offset < 4096 && offset % 4 == 0);
        unsafe {
            asm!("dmb oshst", options(nostack));
            self.base.byte_add(offset).write_volatile(value);
            asm!("dsb oshst", options(nostack));
        }
    }
}

/// PSCI v0.2 SYSTEM_OFF. Caller checked FADT PSCI compliance/conduit.
pub unsafe fn power_off(hvc: bool) -> ! {
    unsafe { psci_power(hvc, 0x84000008) }
}

pub(crate) unsafe fn psci_power(hvc: bool, function: u64) -> ! {
    unsafe {
        if hvc {
            asm!("hvc #0", inout("x0") function => _, inout("x1") 0u64 => _,
                inout("x2") 0u64 => _, inout("x3") 0u64 => _, clobber_abi("C"));
        } else {
            asm!("smc #0", inout("x0") function => _, inout("x1") 0u64 => _,
                inout("x2") 0u64 => _, inout("x3") 0u64 => _, clobber_abi("C"));
        }
    }
    halt()
}

pub mod display;
pub mod paging;
pub mod transition;
pub mod memory;
pub mod memory_probe;
pub const BOOT_PAGING_MODE: limine::paging::PagingMode = limine::paging::PagingMode::AARCH64_4LVL;

pub mod interrupt;
pub use interrupt::preemption;
pub mod time;
pub mod irq_boot;
pub mod runtime;
pub mod entropy;
pub mod wall_clock;

pub mod personality_tls;

pub mod cxx_image;

mod memory_ops;

pub mod smp;

pub(crate) mod smp_probe;
pub(crate) mod smp_retirement;
pub(crate) mod smp_memory;

pub(crate) mod smp_surfaces;

pub(crate) mod irq_local;

pub(crate) mod smp_masks;

pub(crate) mod smp_heap;

pub(crate) mod smp_executor;

pub(crate) mod smp_personality;

pub(crate) mod smp_scheduler;

pub(crate) const FRAME_POINTER_REGISTER: i32 = 29;

/// # Safety
/// The two aligned words at frame must be readable in the current stack.
pub(crate) unsafe fn read_frame_record(frame: usize) -> (usize, usize) {
    let (next, pc);
    unsafe {
        core::arch::asm!("ldp {next}, {pc}, [{frame}]",
            next=out(reg) next, pc=out(reg) pc, frame=in(reg) frame,
            options(readonly, nostack, preserves_flags));
    }
    (next, pc)
}

#[derive(Clone, Copy)]
pub(crate) struct FirmwareReset(bool);
impl FirmwareReset {
    pub(crate) fn discover(fadt: &[u8]) -> Option<Self> {
        aluminos_acpi::parse_psci(fadt).ok().filter(|psci| psci.compliant).map(|psci| Self(psci.use_hvc))
    }
    pub(crate) unsafe fn trigger(self) {
        unsafe { psci_power(self.0, 0x84000009) }
    }
}
pub(crate) use interrupt::{describe_terminal_frame, terminal_exception, terminal_frame_sp};
pub(crate) fn renew_trial(_now_ns: u64) -> bool { false }
pub(crate) fn reset_active_trial() {}
pub(crate) fn arm_early_trial_reset(_fadt: &[u8]) {}
pub(crate) fn package_temp_c() -> Option<u32> { None }
pub(crate) fn diag_msr_audit() -> Option<(u64, u64, u64, u64, u64, u64, u64)> { None }
pub(crate) fn diag_power_telemetry() -> (u32, u32, u8, u32, char, u32, u32) { (0, 0, 0, 0, '-', 0, 0) }
pub(crate) fn diag_power_domains() -> (u32, u32, u32, u8, u64, u64, u64) { (0, 0, 0, 0, 0, 0, 0) }
pub(crate) fn diag_tier_summary() -> (u32, u32, u32, u8, u8, u8) { (0, 0, 0, 0, 0, 0) }
pub(crate) fn diag_cpu_timers() -> [u64; 16] { [0; 16] }
pub(crate) fn diag_stall_arch(_now_ms: u64) -> (bool, u64, u64, u64, u64, u64) {
    (false, 0, 0, 0, 0, 0)
}
pub(crate) fn boost_for_compute_entry() {}
pub(crate) fn set_power_profile(profile: u8) -> bool { profile <= 2 }
pub(crate) fn fast_now_ns() -> Option<u64> { None }
pub(crate) fn describe_cpu_power(output: &mut alloc::string::String) {
    output.push_str("package_energy=unavailable\n");
}

/// Make writes to this retained object visible in RAM before a firmware reset.
pub(crate) fn persist_record<T>(record: &T) {
    let base = core::ptr::from_ref(record).cast::<u8>();
    let bytes = core::mem::size_of::<T>();
    if bytes == 0 { return; }
    let ctr: u64;
    // SAFETY: EL1 cache maintenance is admitted on this platform. Every
    // operand is within the live record and DC CVAC preserves its contents.
    unsafe {
        asm!("mrs {}, ctr_el0", out(reg) ctr, options(nostack, preserves_flags));
        let line = 4usize << ((ctr >> 16) & 15);
        for offset in (0..bytes).step_by(line) {
            asm!("dc cvac, {}", in(reg) base.add(offset), options(nostack));
        }
        asm!("dc cvac, {}", "dsb sy", in(reg) base.add(bytes - 1), options(nostack));
    }
}
pub(crate) fn reset_location() -> Option<&'static core::panic::Location<'static>> { None }
pub(crate) fn idle_deadline(_now: u64, deadline: Option<u64>) -> Option<u64> { deadline }

pub(crate) const COMPARE_CANDIDATE:Option<crate::memory_compare::Compare>=Some(memory_ops::aluminos_arm_compare_candidate);
pub(crate) const COPY_CANDIDATE:Option<crate::memory_primitives::CopyFn>=Some(memory_ops::aluminos_arm_copy_candidate);
pub(crate) const FILL_CANDIDATE:Option<crate::memory_fill::FillFn>=Some(memory_ops::aluminos_arm_fill_candidate);

#[path = "../../kernel/src/smp_frames.rs"]
pub(crate) mod smp_frames;

#[path = "../../kernel/src/smp_threads.rs"]
pub(crate) mod smp_threads;

#[path = "../../kernel/src/smp_admission.rs"]
pub(crate) mod smp_admission;

#[path = "../../kernel/src/smp_files.rs"]
pub(crate) mod smp_files;

#[path = "../../kernel/src/smp_waits.rs"]
pub(crate) mod smp_waits;
