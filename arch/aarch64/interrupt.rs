//! Bootstrap-owned GICv3 + physical LPIs/ITS, one destination PE and authenticated requesters.
use aluminos_platform::OrderingBackend;
use aluminos_platform::{Binding, Error, InterruptController, MsiMessage, Polarity, Trigger};
#[path="preemption.rs"]
pub mod preemption;
use core::{
    arch::{asm, global_asm},
    mem::ManuallyDrop,
    sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering},
};
#[path="its_routes.rs"]
mod its_routes;
static CLAIMED: AtomicBool = AtomicBool::new(false);
static ARM_FAULT_CLAIMED: AtomicBool = AtomicBool::new(false);
static ARM_FAULT_ESR: AtomicU64 = AtomicU64::new(0);
static ARM_FAULT_ELR: AtomicU64 = AtomicU64::new(0);
static ARM_FAULT_FAR: AtomicU64 = AtomicU64::new(0);
static ARM_FAULT_SPSR: AtomicU64 = AtomicU64::new(0);
static ARM_FAULT_SP: AtomicU64 = AtomicU64::new(0);
static ARM_FAULT_FP: AtomicU64 = AtomicU64::new(0);
static ARM_FAULT_LR: AtomicU64 = AtomicU64::new(0);
static ARM_FAULT_READY: AtomicBool = AtomicBool::new(false);

pub(crate) fn terminal_exception() -> Option<(u64, u64, u64)> {
    if !ARM_FAULT_READY.load(Ordering::Acquire) { return None; }
    Some((
        ARM_FAULT_ESR.load(Ordering::Relaxed),
        ARM_FAULT_ELR.load(Ordering::Relaxed),
        ARM_FAULT_FAR.load(Ordering::Relaxed),
    ))
}

pub(crate) fn terminal_frame_sp() -> u64 {
    if ARM_FAULT_READY.load(Ordering::Acquire) {
        ARM_FAULT_SP.load(Ordering::Relaxed)
    } else {
        0
    }
}

pub(crate) fn describe_terminal_frame(output: &mut impl core::fmt::Write) {
    if ARM_FAULT_READY.load(Ordering::Acquire) {
        let _ = write!(output, " spsr={:#x} sp={:#x} fp={:#x} lr={:#x}",
            ARM_FAULT_SPSR.load(Ordering::Relaxed),
            ARM_FAULT_SP.load(Ordering::Relaxed),
            ARM_FAULT_FP.load(Ordering::Relaxed),
            ARM_FAULT_LR.load(Ordering::Relaxed),
        );
    }
}

#[unsafe(no_mangle)]
pub(crate) static ARM_TIMER_INTID: AtomicU32 = AtomicU32::new(u32::MAX);
#[unsafe(no_mangle)]
static IRQ_GICD: AtomicUsize = AtomicUsize::new(0);
#[unsafe(no_mangle)]
static IRQ_GICR: AtomicUsize = AtomicUsize::new(0);
static FOREGROUND_AFFINITY: AtomicUsize = AtomicUsize::new(usize::MAX);
#[unsafe(no_mangle)]
static ALUMINOS_ARM_IRQ_DEPTH: AtomicUsize = AtomicUsize::new(0);
/// Only the successfully installed bootstrap PE, outside its actual IRQ entry.
/// Fatal exceptions never return to foreground callers.
pub fn is_foreground_context() -> bool {
    let installed = FOREGROUND_AFFINITY.load(Ordering::Acquire);
    if installed == usize::MAX { return false; }
    let mpidr: u64;
    // SAFETY: successful controller installation established nontrapping EL1;
    // this read-only observation neither grants nor changes CPU ownership.
    unsafe { asm!("mrs {}, mpidr_el1", out(reg) mpidr, options(nostack, preserves_flags)); }
    installed == (mpidr & 0xff00_ffffff) as usize
        && ALUMINOS_ARM_IRQ_DEPTH.load(Ordering::Acquire) == 0
}
const LIMIT: usize = 1_000_000;
#[repr(C, align(4096))]
struct ExceptionStack([u8; 16384]);
static mut IRQ_STACK: ExceptionStack = ExceptionStack([0; 16384]);
unsafe extern "C" {
    static aluminos_irq_vectors: u8;
    fn aluminos_prepare_irq_stack(top: *mut u8);
}
/// Permanent image-backed exception stack; include the complete RW/NX extent in
/// the owned image mapping before installation. EL1t exceptions use this stack.
pub fn stack_extent() -> (u64, u64) {
    let start = core::ptr::addr_of!(IRQ_STACK) as u64;
    (start, start + 16384)
}
// Hardware saves PSTATE/PC in SPSR/ELR. IRQs remain masked throughout. The entire
// entry and its redirect helper are integer-only assembly. They never enter
// Rust or touch FP/SIMD/SVE/SME/TLS; a reschedule tail runs only after ERET.
global_asm!(
    r#"
.section .text
.balign 2048
.global aluminos_irq_vectors
aluminos_irq_vectors:
    b aluminos_arm_sync
    .balign 128
    b aluminos_arm_irq
    .balign 128
.rept 2
    b aluminos_irq_fatal
    .balign 128
.endr
    b aluminos_arm_sync
    .balign 128
    b aluminos_arm_irq
    .balign 128
.rept 10
    b aluminos_irq_fatal
    .balign 128
.endr
// Called under DAIF=1111. Never access SP or memory while the bank differs
// from the caller's bank. SP_EL1 is not directly accessible from EL1 via MSR.
.global aluminos_prepare_irq_stack
aluminos_prepare_irq_stack:
    mrs x1,SPSel
    cbnz x1,8f
    msr SPSel,#1
    mov sp,x0
    msr SPSel,#0
8:  ret
.global aluminos_arm_sync
aluminos_arm_sync:
    stp x0,x1,[sp,#-16]!
    mrs x0,esr_el1
    ubfx x1,x0,#26,#6
    cmp x1,#0x15
    b.ne 1f
    tst x0,#0xffff
    b.ne 2f
    adrp x0,{syscall}
    add x0,x0,:lo12:{syscall}
    ldar x0,[x0]
    cbz x0,2f
    b aluminos_linux_svc_entry
1:  cmp x1,#0x25
    b.ne 2f
    adrp x0,{page_fault}
    add x0,x0,:lo12:{page_fault}
    ldar x0,[x0]
    cbz x0,2f
    b aluminos_linux_pf_entry
2:  ldp x0,x1,[sp],#16
.global aluminos_irq_fatal
aluminos_irq_fatal:
    msr daifset,#15
    adrp x16,{fault_claimed}
    add x16,x16,:lo12:{fault_claimed}
12: ldaxrb w17,[x16]
    cbnz w17,1f
    mov w17,#1
    stlxrb w15,w17,[x16]
    cbnz w15,12b
    mrs x17,esr_el1
    adrp x16,{fault_esr}
    str x17,[x16,:lo12:{fault_esr}]
    mrs x17,elr_el1
    adrp x16,{fault_elr}
    str x17,[x16,:lo12:{fault_elr}]
    mrs x17,far_el1
    adrp x16,{fault_far}
    str x17,[x16,:lo12:{fault_far}]
    mrs x17,spsr_el1
    adrp x16,{fault_spsr}
    str x17,[x16,:lo12:{fault_spsr}]
    mov x17,sp
    adrp x16,{fault_sp}
    str x17,[x16,:lo12:{fault_sp}]
    adrp x16,{fault_fp}
    str x29,[x16,:lo12:{fault_fp}]
    adrp x16,{fault_lr}
    str x30,[x16,:lo12:{fault_lr}]
    adrp x16,{fault_ready}
    add x16,x16,:lo12:{fault_ready}
    mov w17,#1
    stlrb w17,[x16]
1:  wfi
    b 1b
aluminos_arm_irq:
    sub sp,sp,#64
    stp x0,x1,[sp]
    stp x2,x3,[sp,#16]
    stp x4,x5,[sp,#32]
    str x30,[sp,#48]
    adrp x1,ALUMINOS_ARM_IRQ_DEPTH
    add x1,x1,:lo12:ALUMINOS_ARM_IRQ_DEPTH
    ldar x2,[x1]
    add x2,x2,#1
    stlr x2,[x1]
    mrs x0,icc_iar1_el1
    isb
    cmp x0,#1020
    b.lo 2f
    cmp x0,#1023
    b.ls 4f
2:  mov x1,#16384
    cmp x0,x1
    b.hs aluminos_irq_fatal
    // Reserved scheduler SGI1 stays enabled; it has no device callback.
    cmp x0,#1
    b.eq 3f
    adrp x1,ARM_TIMER_INTID
    ldr w1,[x1,:lo12:ARM_TIMER_INTID]
    cmp w0,w1
    b.ne 6f
    mrs x1,cntp_ctl_el0
    tbz x1,#2,3f
    msr cntp_ctl_el0,xzr
    isb
    b 3f
6:  cmp x0,#1020
    b.hs 3f
    mov w2,#1
    lsl w2,w2,w0
    cmp x0,#32
    b.hs 7f
    adrp x1,IRQ_GICR
    ldr x1,[x1,:lo12:IRQ_GICR]
    add x1,x1,#0x10000
    str w2,[x1,#0x180]
    sub x1,x1,#0x10000
    mov w4,#8
    b 9f
7:  adrp x1,IRQ_GICD
    ldr x1,[x1,:lo12:IRQ_GICD]
    add x1,x1,#0x180
    lsr x3,x0,#5
    str w2,[x1,x3,lsl #2]
    sub x1,x1,#0x180
    mov w4,#0x80000000
9:  dsb sy
    mov w3,#4096
10: ldr w2,[x1]
    tst w2,w4
    b.eq 3f
    subs w3,w3,#1
    b.ne 10b
    b aluminos_irq_fatal
3:  adrp x1,IRQ_COUNTS
    add x1,x1,:lo12:IRQ_COUNTS
    add x1,x1,x0,lsl #3
    ldar x2,[x1]
    add x2,x2,#1
    stlr x2,[x1]
    dsb sy
    msr icc_eoir1_el1,x0
    isb
4:  adrp x1,ALUMINOS_ARM_IRQ_DEPTH
    add x1,x1,:lo12:ALUMINOS_ARM_IRQ_DEPTH
    ldar x2,[x1]
    sub x2,x2,#1
    stlr x2,[x1]
    cmp x0,#1020
    b.hs 11f
    bl aluminos_preempt_redirect_arm
11: ldr x30,[sp,#48]
    ldp x4,x5,[sp,#32]
    ldp x2,x3,[sp,#16]
    ldp x0,x1,[sp]
    add sp,sp,#64
    eret
"#,
    syscall = sym super::linux_syscall::ALUMINOS_LINUX_SYSCALL_HANDLER,
    page_fault = sym super::linux_syscall::ALUMINOS_LINUX_PF_HANDLER,
    fault_claimed = sym ARM_FAULT_CLAIMED,
    fault_esr = sym ARM_FAULT_ESR,
    fault_elr = sym ARM_FAULT_ELR,
    fault_far = sym ARM_FAULT_FAR,
    fault_spsr = sym ARM_FAULT_SPSR,
    fault_sp = sym ARM_FAULT_SP,
    fault_fp = sym ARM_FAULT_FP,
    fault_lr = sym ARM_FAULT_LR,
    fault_ready = sym ARM_FAULT_READY,
);

pub struct Controller<D, R> {
    dist: ManuallyDrop<MmioRegion<D>>,
    redist: ManuallyDrop<MmioRegion<R>>,
    lines: u32,
    affinity: u64,
    bound: [bool; 1020],
}
impl<D, R> Controller<D, R> {
    /// # Safety
    /// Sole EL1 bootstrap CPU with DAIF=1111, SPSel=0 or 1, no EL0, permanently
    /// mapped code/storage including stack_extent(). EL1t uses the owned exception
    /// stack; EL1h requires 48 bytes plus exception headroom on its live stack.
    /// EL2/3 permit GIC system registers and nonsecure physical timer. Firmware
    /// relinquished these discovered GICv3 resources. Selected redistributor belongs
    /// to this CPU. MMIO and future table owners remain pinned even on failure.
    pub unsafe fn initialize(dist: MmioRegion<D>, redist: MmioRegion<R>) -> Result<Self, Error> {
        let mut s = Self {
            dist: ManuallyDrop::new(dist),
            redist: ManuallyDrop::new(redist),
            lines: 0,
            affinity: 0,
            bound: [false; 1020],
        };
        if s.dist.len() < 65536 || s.redist.len() < 131072 {
            return Err(Error::InvalidResource);
        }
        let daif: u64;
        let el: u64;
        let sp: u64;
        let mpidr: u64;
        unsafe {
            asm!("mrs {0},daif","mrs {1},CurrentEL","mrs {2},SPSel","mrs {3},mpidr_el1",out(reg) daif,out(reg) el,out(reg) sp,out(reg) mpidr,options(nostack,preserves_flags));
        }
        if daif & 0x3c0 != 0x3c0 || el != 4 || sp > 1 {
            return Err(Error::Unsupported);
        }
        let pfr0: u64;
        unsafe {
            asm!("mrs {},id_aa64pfr0_el1",out(reg) pfr0,options(nostack,preserves_flags));
        }
        if (pfr0 >> 24) & 15 != 1 {
            return Err(Error::Unsupported);
        }
        s.affinity = mpidr & 0xff00_ffffff;
        unsafe {
            if (s.dist.read32(0xffe8) >> 4) & 15 != 3 || (s.redist.read32(0xffe8) >> 4) & 15 != 3 {
                return Err(Error::Unsupported);
            }
            let typer = s.redist.read64(8);
            let packed = (mpidr & 0xffffff) | ((mpidr >> 8) & 0xff000000);
            if typer >> 32 != packed || s.redist.read32(0) & 1 != 0 {
                return Err(Error::Unsupported);
            }
            if CLAIMED.swap(true, Ordering::AcqRel) {
                return Err(Error::Busy);
            }
            let ds = s.dist.read32(0) & (1 << 6);
            s.dist.write32(0, ds);
            s.wait_dist()?;
            s.dist.write32(0, ds | (1 << 4));
            s.wait_dist()?;
            if s.dist.read32(0) & (1 << 4) == 0 {
                return Err(Error::Unsupported);
            }
            s.lines = (((s.dist.read32(4) & 31) + 1) * 32).min(1020);
            for n in 1..s.lines.div_ceil(32) as usize {
                s.dist.write32(0x180 + n * 4, u32::MAX);
                s.dist.write32(0x280 + n * 4, u32::MAX);
                s.dist.write32(0x380 + n * 4, u32::MAX);
                s.dist.write32(0x80 + n * 4, u32::MAX);
                s.dist.write32(0xd00 + n * 4, 0);
            }
            s.wait_dist()?;
            s.redist.write32(0x14, s.redist.read32(0x14) & !2);
            s.wait_r(0x14, 4, 0)?;
            s.redist.write32(0x10180, u32::MAX);
            s.redist.write32(0x10280, u32::MAX);
            s.redist.write32(0x10380, u32::MAX);
            s.redist.write32(0x10080, u32::MAX);
            s.redist.write32(0x10d00, 0);
            s.wait_r(0, 8, 0)?;
            let mut sre: u64;
            asm!("mrs {0},icc_sre_el1",out(reg) sre,options(nostack,preserves_flags));
            sre |= 1;
            asm!("msr icc_sre_el1,{0}","isb","mrs {0},icc_sre_el1",inout(reg) sre,options(nostack,preserves_flags));
            if sre & 1 == 0 {
                return Err(Error::Unsupported);
            }
            aluminos_prepare_irq_stack(core::ptr::addr_of_mut!(IRQ_STACK).cast::<u8>().add(16384));
            IRQ_GICD.store(s.dist.virtual_base(), Ordering::Release);
            IRQ_GICR.store(s.redist.virtual_base(), Ordering::Release);
            let mut ctl: u64;
            asm!("mrs {},icc_ctlr_el1",out(reg) ctl,options(nostack,preserves_flags));
            ctl &= !2;
            asm!("msr tpidrro_el0,{}", in(reg) super::smp::irq_record(0), options(nostack,preserves_flags));
            asm!("msr icc_ctlr_el1,{ctl}","msr icc_pmr_el1,{pmr}","msr icc_bpr1_el1,xzr","msr vbar_el1,{vbar}","isb","msr icc_igrpen1_el1,{one}","isb",ctl=in(reg) ctl,pmr=in(reg) 255u64,vbar=in(reg) core::ptr::addr_of!(aluminos_irq_vectors),one=in(reg) 1u64,options(nostack,preserves_flags));
            s.dist.write32(0, ds | (1 << 4) | 2);
            s.wait_dist()?;
        }
        FOREGROUND_AFFINITY.store(s.affinity as usize, Ordering::Release);
        Ok(s)
    }
    fn wait_dist(&self) -> Result<(), Error> {
        for _ in 0..LIMIT {
            if unsafe { self.dist.read32(0) } & (1 << 31) == 0 {
                return Ok(());
            }
            core::hint::spin_loop();
        }
        Err(Error::Timeout)
    }
    fn wait_r(&self, off: usize, mask: u32, want: u32) -> Result<(), Error> {
        for _ in 0..LIMIT {
            if unsafe { self.redist.read32(off) } & mask == want {
                return Ok(());
            }
            core::hint::spin_loop();
        }
        Err(Error::Timeout)
    }
    fn valid(&self, b: &Binding) -> Result<u32, Error> {
        let id = b.id();
        if id >= self.lines || !self.bound[id as usize] {
            Err(Error::InvalidInterrupt)
        } else {
            Ok(id)
        }
    }
    fn enable(&self, id: u32, enabled: bool) -> Result<(), Error> {
        let offset = if enabled { 0x100 } else { 0x180 };
        unsafe {
            if id < 32 {
                self.redist.write32(0x10000 + offset, 1 << id);
                self.wait_r(0, 8, 0)
            } else {
                self.dist
                    .write32(offset + (id / 32) as usize * 4, 1 << (id % 32));
                self.wait_dist()
            }
        }
    }
}
impl<D, R> InterruptController for Controller<D, R> {
    fn bind(&mut self, id: u32, trigger: Trigger, polarity: Polarity) -> Result<Binding, Error> {
        if !(16..self.lines).contains(&id) || polarity != Polarity::High {
            return Err(Error::InvalidInterrupt);
        }
        if self.bound[id as usize] {
            return Err(Error::Busy);
        }
        self.enable(id, false)?;
        unsafe {
            let field = (id % 16) * 2;
            let bits = if trigger == Trigger::Edge { 2 } else { 0 };
            if id < 32 {
                if self.redist.read32(0x10080) & (1 << id) == 0 {
                    return Err(Error::Unsupported);
                }
                let cfg = self.redist.read32(0x10c04);
                self.redist
                    .write32(0x10c04, (cfg & !(3 << field)) | (bits << field));
                if self.redist.read32(0x10c04) & (3 << field) != bits << field {
                    return Err(Error::Unsupported);
                }
                let off = 0x10400 + (id / 4) as usize * 4;
                let shift = (id % 4) * 8;
                self.redist.write32(
                    off,
                    (self.redist.read32(off) & !(255 << shift)) | (0xa0 << shift),
                );
            } else {
                if self.dist.read32(0x80 + (id / 32) as usize * 4) & (1 << (id % 32)) == 0 {
                    return Err(Error::Unsupported);
                }
                let off = 0xc00 + (id / 16) as usize * 4;
                self.dist.write32(
                    off,
                    (self.dist.read32(off) & !(3 << field)) | (bits << field),
                );
                let off = 0x400 + (id / 4) as usize * 4;
                let shift = (id % 4) * 8;
                self.dist.write32(
                    off,
                    (self.dist.read32(off) & !(255 << shift)) | (0xa0 << shift),
                );
                self.dist.write64(0x6000 + id as usize * 8, self.affinity);
            }
        }
        self.bound[id as usize] = true;
        Ok(unsafe { Binding::new(id) })
    }
    fn mask(&mut self, b: &Binding) -> Result<(), Error> {
        self.enable(self.valid(b)?, false)
    }
    fn unmask(&mut self, b: &Binding) -> Result<(), Error> {
        self.enable(self.valid(b)?, true)
    }
    unsafe fn acknowledge(&self, id: u32) {
        unsafe {
            asm!("dsb sy","msr icc_eoir1_el1,{}","isb",in(reg) id as u64,options(nostack,preserves_flags));
        }
    }
}

/// Six independently owned physical allocations. All must be coherent WB RAM;
/// no allocation is released, including on partially completed initialization.
pub struct ItsMemory<O> {
    pub commands: TableMemory<O>,
    pub devices: TableMemory<O>,
    pub collections: TableMemory<O>,
    pub itt: TableMemory<O>,
    pub properties: TableMemory<O>,
    pub pending: TableMemory<O>,
}
#[derive(Clone, Copy, Debug)]
pub struct ItsInitError {
    pub phase: &'static str,
    pub cause: Error,
    pub values: [u64; 4],
}
pub struct Its<I, O, R> {
    regs: ManuallyDrop<MmioRegion<I>>,
    redist: ManuallyDrop<MmioRegion<R>>,
    memory: ManuallyDrop<ItsMemory<O>>,
    target: u64,
    writer: u64,
    event_bits: u8,
    routes: Option<its_routes::Routes>,
    poisoned: bool,
}
#[path="its_fields.rs"]
mod its_fields;
pub use its_fields::its_table_extent_is_valid;
use its_fields::{its_target_address, mapd, mapti};

impl<I, O, R> Its<I, O, R> {
    /// # Safety
    /// Called on the installed bootstrap foreground with local IRQs masked.
    /// Controller stays bootstrap-owned. `redist` owns the selected PE's RD frame,
    /// independently authenticated against MADT/MP affinity; its startup has
    /// finished and no CPU can concurrently configure its LPI registers. Keep
    /// the selected PE, entry/stack and all mappings retained for the route's life.
    /// The region must not duplicate any existing LPI configuration authority;
    /// its LPIs are disabled and shared property-table requirements are satisfied.
    /// IORT has resolved this PCI requester's
    /// DeviceID to this discovered ITS, with no translation/remapping domain. Caller
    /// has proven coherent table walkers and direct PCI MSI writes to TRANSLATER.
    /// No devices issue messages until successful return; hardware initially quiescent.
    /// These resources remain permanently pinned; failure requires reboot, not reuse.
    pub unsafe fn initialize<D, B>(
        controller: &mut Controller<D, B>,
        redist: MmioRegion<R>,
        affinity: u64,
        regs: MmioRegion<I>,
        memory: ItsMemory<O>,
        device: u32,
        event_bits: u8,
    ) -> Result<Self, ItsInitError> {
        let mut phase="owned-extents";
        let mut values=[0;4];
        let result=(|| {
        let mut s = Self {
            regs: ManuallyDrop::new(regs),
            redist: ManuallyDrop::new(redist),
            memory: ManuallyDrop::new(memory),
            target: 0,
            writer: 0,
            event_bits,
            routes: None,
            poisoned: false,
        };
        if s.regs.len() < 0x20000 || s.redist.len() != 65536 || !(1..=13).contains(&event_bits) {
            return Err(Error::InvalidResource);
        }
        for table in [
            &s.memory.commands,
            &s.memory.devices,
            &s.memory.collections,
            &s.memory.itt,
            &s.memory.properties,
            &s.memory.pending,
        ] {
            if !its_table_extent_is_valid(table.virtual_base(), table.physical(), table.len()) {
                return Err(Error::InvalidResource);
            }
        }
        unsafe {
            phase="bootstrap-context";
            let daif: u64;
            asm!("mrs {}, daif", out(reg) daif, options(nostack, preserves_flags));
            if !is_foreground_context() || daif & 0x80 == 0 {
                return Err(Error::Unsupported);
            }
            phase="component-identity";
            values=[u64::from(s.regs.read32(0xffe8)),u64::from(s.regs.read32(0)),
                u64::from(s.redist.read32(0xffe8)),0];
            if (values[0] >> 4) & 15 != 3 || values[1] & 1 != 0
                || (values[2] >> 4) & 15 != 3 {
                return Err(Error::Unsupported);
            }
            phase="ITS-quiescent";
            s.wait_quiet()?;
            if s.redist.read32(0) & 1 != 0 {
                return Err(Error::Busy);
            }
            let typer = s.regs.read64(8);
            let rdtyper = s.redist.read64(8);
            phase="target-and-LPI-capabilities";
            values=[typer,rdtyper,u64::from(controller.dist.read32(4)),affinity];
            s.target = its_target_address(typer, rdtyper, s.redist.physical(), affinity)?;
            if typer & 1 == 0
                || rdtyper & 1 == 0
                || controller.dist.read32(4) & (1 << 17) == 0
                || (controller.dist.read32(4) >> 19) & 31 < 13
            {
                return Err(Error::Unsupported);
            }
            let devbits = ((typer >> 13) & 31) + 1;
            let idbits = ((typer >> 8) & 31) + 1;
            let ittesize = ((typer >> 4) & 15) + 1;
            phase="device-event-capacity";
            values=[u64::from(device),devbits,u64::from(event_bits),idbits];
            if (device as u64) >= (1u64 << devbits) || event_bits as u64 > idbits {
                return Err(Error::Unsupported);
            }
            if (s.memory.itt.len() as u64) < (1u64 << event_bits) * ittesize {
                return Err(Error::InvalidResource);
            }
            s.memory.commands.zero();
            s.memory.devices.zero();
            s.memory.collections.zero();
            s.memory.itt.zero();
            s.memory.properties.zero();
            s.memory.pending.zero();
            let mut found_device = false;
            let mut device_capacity=0;
            let mut found_collection = false;
            for index in 0..8 {
                let off = 0x100 + index * 8;
                let old = s.regs.read64(off);
                phase="BASER-format";
                values=[off as u64,old,0,0];
                let kind = (old >> 56) & 7;
                let (pa, len, entries) = match kind {
                    0 => continue,
                    1 => {
                        if found_device {
                            return Err(Error::Unsupported);
                        }
                        found_device = true;
                        (
                            s.memory.devices.physical(),
                            s.memory.devices.len(),
                            device as u64 + 1,
                        )
                    }
                    4 => {
                        if found_collection {
                            return Err(Error::Unsupported);
                        }
                        found_collection = true;
                        (
                            s.memory.collections.physical(),
                            s.memory.collections.len(),
                            1,
                        )
                    }
                    _ => return Err(Error::Unsupported),
                };
                let entry_bytes = ((old >> 48) & 31) + 1;
                let required = entries.checked_mul(entry_bytes).ok_or(Error::Overflow)?;
                let pages = required.div_ceil(65536).max(1);
                if pages > 256 || pages * 65536 > len as u64 {
                    return Err(Error::InvalidResource);
                }
                if kind==1 {device_capacity=(pages*65536/entry_bytes).min(1u64<<devbits);}
                // Direct, valid, InnerShareable, inner WB RaWa, outer SameAsInner,
                // 64 KiB pages. KVM canonicalizes explicit outer cache policies
                // to SameAsInner; request that equivalent policy explicitly and
                // retain strict readback for every field.
                let value = (old & 0x071f_0000_0000_0000)
                    | (1 << 63)
                    | (7 << 59)
                    | (1 << 10)
                    | (2 << 8)
                    | pa
                    | (pages - 1);
                s.regs.write64(off, value);
                phase="BASER-readback";
                let actual=s.regs.read64(off);
                values=[off as u64,old,value,actual];
                if actual != value {
                    return Err(Error::Unsupported);
                }
            }
            if !found_device {
                return Err(Error::Unsupported);
            }
            s.routes=Some(its_routes::Routes::new(device,event_bits,ittesize,s.memory.itt.len(),device_capacity)?);
            // Collection storage may be entirely internal; HCC must cover collection 0.
            phase="collection-capacity";
            if !found_collection && ((typer >> 24) & 255) == 0 {
                return Err(Error::Unsupported);
            }
            let cb =
                (1 << 63) | (7 << 59) | (1 << 10) | s.memory.commands.physical() | 15;
            s.regs.write64(0x80, cb);
            phase="CBASER-readback";
            let actual=s.regs.read64(0x80);
            values=[0x80,0,cb,actual];
            if actual != cb {
                return Err(Error::Unsupported);
            }
            s.regs.write64(0x88, 0);
            phase="CREADR-initial";
            values=[0x90,0,0,s.regs.read64(0x90)];
            if values[3] != 0 {
                return Err(Error::Unsupported);
            }
            // 14 INTID bits: 8192 property bytes and 2048 pending bytes, both in
            // retained 64KiB zeroed allocations. PTZ only on this first publication.
            let prop = s.memory.properties.physical() | (7 << 7) | (1 << 10) | 13;
            let pend = s.memory.pending.physical() | (7 << 7) | (1 << 10) | (1 << 62);
            s.redist.write64(0x70, prop);
            s.redist.write64(0x78, pend);
            phase="PROPBASER-readback";
            values=[0x70,0,prop,s.redist.read64(0x70)];
            if values[3] != prop { return Err(Error::Unsupported); }
            phase="PENDBASER-readback";
            values=[0x78,0,pend,s.redist.read64(0x78)];
            if values[3] & !(1 << 62) != pend & !(1 << 62) {
                return Err(Error::Unsupported);
            }
            phase="EnableLPIs";
            s.redist.write32(0, s.redist.read32(0) | 1);
            let mut ready = false;
            for _ in 0..LIMIT {
                if s.redist.read32(0) & 8 == 0 { ready = true; break; }
                core::hint::spin_loop();
            }
            if !ready { return Err(Error::Timeout); }
            if s.redist.read32(0) & 1 == 0 {
                return Err(Error::Unsupported);
            }
            s.regs.write32(0, 1);
            phase="ITS-enable";
            if s.regs.read32(0) & 1 == 0 {
                return Err(Error::Unsupported);
            }
        }
        phase="MAPC";
        s.command([0x09, 0, s.target | (1 << 63), 0])?;
        phase="MAPD";
        s.command(mapd(device, s.memory.itt.physical(), event_bits)?)?;
        phase="INVALL";
        s.command([0x0d, 0, 0, 0])?;
        phase="SYNC";
        s.sync()?;
        Ok(s)
        })();
        result.map_err(|cause|ItsInitError { phase,cause,values })
    }
    fn wait_quiet(&self) -> Result<(), Error> {
        for _ in 0..LIMIT {
            if unsafe { self.regs.read32(0) } & (1 << 31) != 0 {
                return Ok(());
            }
            core::hint::spin_loop();
        }
        Err(Error::Timeout)
    }
    fn command(&mut self, words: [u64; 4]) -> Result<(), Error> {
        if self.poisoned {
            return Err(Error::ChangedHardware);
        }
        unsafe {
            for (i, v) in words.into_iter().enumerate() {
                self.memory
                    .commands
                    .write64(self.writer as usize + i * 8, v);
            }
            Barrier::complete();
            self.writer = (self.writer + 32) & 65535;
            self.regs.write64(0x88, self.writer);
        }
        for _ in 0..LIMIT {
            let reader = unsafe { self.regs.read64(0x90) };
            if reader & 1 != 0 {
                self.poisoned = true;
                return Err(Error::ChangedHardware);
            }
            if reader == self.writer {
                Barrier::acquire();
                return Ok(());
            }
            core::hint::spin_loop();
        }
        self.poisoned = true;
        Err(Error::Timeout)
    }
    fn sync(&mut self) -> Result<(), Error> {
        self.command([5, 0, self.target, 0])
    }
    /// One EventID/INTID per permanently retained binding; no reuse while device lives.
    pub fn allocate_msi(&mut self) -> Result<(Binding, MsiMessage), Error> {
        self.allocate_source_msi(0)
    }
    pub(crate) fn address(&self)->u64 {self.regs.physical()}
    /// Add an independently authenticated requester to this retained ITS owner.
    /// No existing table or DeviceID is remapped; failed slots are never reused.
    /// # Safety
    /// Caller proves this requester's IORT-resolved DeviceID belongs to this
    /// exact ITS and coherent direct-MSI domain, with all its interrupts disabled.
    /// Run on the bootstrap foreground under its local mask, with no concurrent
    /// controller mutation. Enable the device only after installing the returned
    /// binding at this controller's retained destination. Failure retains owners.
    pub unsafe fn allocate_device_msi(&mut self,device:u32)->Result<(Binding,MsiMessage),Error> {
        if self.poisoned {return Err(Error::ChangedHardware);}
        let (slot,offset)=self.routes.as_mut().ok_or(Error::InvalidResource)?.reserve_device(device)?;
        // All ITT storage was zeroed before ITS publication. Disjoint reserved
        // slots are untouched until their sole MAPD; no live table is cleared.
        let address=self.memory.itt.physical().checked_add(offset as u64).ok_or(Error::Overflow)?;
        self.command(mapd(device,address,self.event_bits)?)?;
        self.sync()?;
        self.allocate_source_msi(slot)
    }
    fn allocate_source_msi(&mut self,slot:usize)->Result<(Binding,MsiMessage),Error> {
        if self.poisoned {return Err(Error::ChangedHardware);}
        let (device,event,id)=self.routes.as_mut().ok_or(Error::InvalidResource)?.reserve_event(slot)?;
        unsafe {self.memory.properties.write8((id-8192) as usize,0xa2);}
        self.command(mapti(device,event,id)?)?;
        self.command([0x0c|((device as u64)<<32),event as u64,0,0])?;
        self.sync()?;
        Ok((unsafe {Binding::new(id)},MsiMessage{address:self.regs.physical()+0x10040,data:event}))
    }
    pub fn set_enabled(&mut self, b: &Binding, enabled: bool) -> Result<(), Error> {
        if self.poisoned {return Err(Error::ChangedHardware);}
        let (device,event,offset)=self.routes.as_ref().ok_or(Error::InvalidResource)?.owner(b.id())?;
        unsafe {self.memory.properties.write8(offset,0xa2|u8::from(enabled));}
        self.command([0x0c|((device as u64)<<32),event as u64,0,0])?;
        self.sync()
    }

}

/// Architectural ordering for coherent Normal-WB tables and Device-nGnRnE registers.
pub enum Barrier {}
unsafe impl OrderingBackend for Barrier {
    fn publish() {
        unsafe {
            asm!("dmb oshst", options(nostack, preserves_flags));
        }
    }
    fn acquire() {
        unsafe {
            asm!("dmb oshld", options(nostack, preserves_flags));
        }
    }
    fn complete() {
        unsafe {
            asm!("dsb sy", options(nostack, preserves_flags));
        }
    }
}
pub type MmioRegion<O> = aluminos_platform::MmioRegion<O, Barrier>;
pub type TableMemory<O> = aluminos_platform::TableMemory<O, Barrier>;

/// # Safety
/// Successful controller installation and all source/stack ownership contracts
/// remain live; caller deliberately enters the counter-only IRQ environment.
pub unsafe fn enable_local() {
    unsafe {
        asm!("msr daifclr,#2", "isb", options(nostack));
    }
}
/// # Safety
/// Sole EL1 bootstrap CPU. Caller accounts for pending interrupts when restoring.
pub unsafe fn disable_local() {
    unsafe {
        asm!("msr daifset,#2", "isb", options(nostack));
    }
}

/// Reserve only SGI1 on the already installed primary redistributor.
/// # Safety
/// CPU0 foreground with local IRQs masked; the retained primary Controller
/// owns all other sources and no caller previously claimed scheduler SGI1.
pub(crate) unsafe fn scheduler_wake_binding()->Result<Binding,Error>{
    if !is_foreground_context(){return Err(Error::InvalidResource);}
    let base=IRQ_GICR.load(Ordering::Acquire);
    if base==0{return Err(Error::InvalidResource);}
    // SAFETY: installed permanent redistributor mapping, current primary only;
    // SGI1 is outside generic bind's admitted IDs and is exclusively reserved.
    unsafe{
        let group=(base+0x10080) as *mut u32;
        group.write_volatile(group.read_volatile()|2);
        let priority=(base+0x10400) as *mut u32;
        priority.write_volatile((priority.read_volatile()&!(255<<8))|(0xa0<<8));
        ((base+0x10100) as *mut u32).write_volatile(2);
        asm!("dsb sy","isb",options(nostack));
        for _ in 0..4096 {
            if (base as *const u32).read_volatile()&8==0{return Ok(Binding::new(1));}
            core::hint::spin_loop();
        }
        Err(Error::Timeout)
    }
}
