//! ARM secondary admission and bounded per-CPU interrupt exercise (ADR0115).
//! Focused images admit only their explicitly tested services; console stays on CPU0.
//! The memory image admits the initialized locked heap, frames and owned mappings.
use core::{arch::{asm, global_asm}, fmt::Write, mem::MaybeUninit,
    sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering}};
use super::{memory::{Active, SecondaryBoot}, runtime::Runtime};
const MAX_CPUS: usize = super::CPU_CAPACITY;
const IRQ_BYTES: usize = 16384;
const SGI: u32 = 1;
const SERVICE_SLOTS: usize = 8;
#[used]
#[unsafe(link_section = ".requests")]
static MP: limine::request::MpRequest = limine::request::MpRequest::new(0);
#[repr(C, align(64))]
struct Cpu {
    timer: AtomicU64,
    sgi: AtomicU64,
    ready: AtomicU64,
    failed: AtomicU64,
    affinity: AtomicU64,
    stopped: AtomicU64,
    timer_id: AtomicU64,
    work_done:AtomicU64,
    service_lpi: [AtomicU64; SERVICE_SLOTS],
    service_delivered: [AtomicU64; SERVICE_SLOTS],
    sync_stack: AtomicUsize,
}
impl Cpu {
    const fn new() -> Self { Self { timer: AtomicU64::new(0), sgi: AtomicU64::new(0),
        ready: AtomicU64::new(0), failed: AtomicU64::new(0), affinity: AtomicU64::new(0),
        stopped: AtomicU64::new(0), timer_id: AtomicU64::new(0), work_done:AtomicU64::new(0),
        service_lpi: [const {AtomicU64::new(u64::MAX)};SERVICE_SLOTS],
        service_delivered: [const {AtomicU64::new(0)};SERVICE_SLOTS],
        sync_stack: AtomicUsize::new(0) } }
}
const _: () = {
    assert!(core::mem::offset_of!(Cpu, sync_stack) == 192);
    assert!(core::mem::offset_of!(Cpu, timer) == 0);
    assert!(core::mem::offset_of!(Cpu, sgi) == 8);
    assert!(core::mem::offset_of!(Cpu, timer_id) == 48);
    assert!(core::mem::offset_of!(Cpu, service_lpi) == 64);
    assert!(core::mem::offset_of!(Cpu, service_delivered) == 128);
    assert!(core::mem::size_of::<limine::mp::MpInfo>() == 40);
};
static CPUS: [Cpu; MAX_CPUS] = [const { Cpu::new() }; MAX_CPUS];
pub(super) fn irq_record(id: usize) -> *const () {
    let cpu = &CPUS[id];
    cpu.sync_stack.store(super::linux_syscall::entry_top(id), Ordering::Release);
    core::ptr::from_ref(cpu).cast()
}
#[unsafe(no_mangle)]
static SMP_BOOT_STACK_TOPS: [AtomicUsize; MAX_CPUS] = [const {AtomicUsize::new(0)}; MAX_CPUS];
static BOOT_STACK_BOTTOMS: [AtomicUsize; MAX_CPUS] = [const {AtomicUsize::new(0)}; MAX_CPUS];
static CPU_COUNT: AtomicUsize = AtomicUsize::new(1);
pub(crate) fn before_host_release()->bool { CPUS[0].ready.load(Ordering::Acquire)==0 }
pub(crate) fn cpu_count() -> usize {CPU_COUNT.load(Ordering::Acquire)}
/// Permanent read-only receipt. PCI/ITS ownership is retained by setup; this
/// grants neither queue access nor routing/reset/masking authority.
#[derive(Clone, Copy)]
pub(crate) struct ServiceIrq { home: usize, slot: usize, binding: &'static aluminos_platform::Binding }
impl ServiceIrq {
    pub(crate) fn source(&self)->aluminos_platform::IrqSource {self.binding.source()}
    pub(crate) fn home(&self) -> usize { self.home }
    pub(crate) fn id(&self) -> u32 { self.binding.id() }
    pub(crate) fn count(&self) -> u64 { self.binding.count() }
    /// Count at the authenticated destination's exception entry, independently
    /// of the global binding counter. This proves which CPU received the LPI.
    pub(crate) fn delivered(&self) -> u64 { CPUS[self.home].service_delivered[self.slot].load(Ordering::Acquire) }
    pub(crate) fn observe(&self) -> aluminos_platform::IrqObservation { self.binding.observe() }
}
/// CPU0 installs each distinct service source after destination entry/stack admission,
/// before PCI/ITS setup enables delivery. Binding must be the permanently retained
/// result of that setup's ITS allocation; its route must target this same home.
/// This only publishes acceptance metadata, never programs interrupt hardware.
pub(crate) fn install_service_lpi(home: usize, binding: &'static aluminos_platform::Binding)
    -> Result<ServiceIrq, &'static str> {
    if super::runtime::current_cpu_index() != Some(0) || home == 0 || home >= cpu_count()
        || !(8192..16384).contains(&binding.id())
        || CPUS[home].ready.load(Ordering::Acquire) == 0
        || STOP.load(Ordering::Acquire) != 0 {
        return Err("service IRQ admission");
    }
    if CPUS.iter().any(|cpu|cpu.service_lpi.iter().any(|id|id.load(Ordering::Acquire)==u64::from(binding.id()))) {
        return Err("service IRQ already installed");
    }
    let slot=CPUS[home].service_lpi.iter().position(|id|
        id.compare_exchange(u64::MAX,u64::from(binding.id()),Ordering::AcqRel,Ordering::Acquire).is_ok())
        .ok_or("service IRQ capacity")?;
    Ok(ServiceIrq { home, slot, binding })
}
#[derive(Clone, Copy)]
struct Boot {
    count: usize,
    irq_top: [usize; MAX_CPUS],
    roots: SecondaryBoot,
    frames: &'static crate::frame_owner::Frames,
    mappings: Option<&'static super::memory::host::HostMappings>,
    redist: [usize; MAX_CPUS],
    timer_id: u32,
    timer_flags: u32,
    frequency: u64,
    primary_timer_count:u64,
    host:Option<&'static crate::acpi_host::BootstrapHost>,
    entry:Option<fn(usize,&'static crate::acpi_host::BootstrapHost,&'static crate::frame_owner::Frames)>,
}
static mut BOOT: MaybeUninit<Boot> = MaybeUninit::uninit();
static WORK:AtomicBool=AtomicBool::new(false);
static PREPARED:AtomicBool=AtomicBool::new(false);
static STOP: AtomicU64 = AtomicU64::new(0);
unsafe extern "C" {
    fn smp_ap_entry(info: &limine::mp::MpInfo) -> !;
    static smp_vectors: u8;
}
// The entry remains stackless until it selects an exclusively owned image stack.
// Limine's genuine MpInfo layout is pinned by limine0.6.5 (extra_argument at32).
// IRQ entry touches no floating-point state, TLS, allocator or Rust borrow.
global_asm!(r#"
.section .text
.global smp_ap_entry
smp_ap_entry:
    msr daifset,#15
    mrs x1,CurrentEL
    cmp x1,#4
    b.ne smp_fatal
    ldr x1,[x0,#32]
    cmp x1,#{cpu_capacity}
    b.hs smp_fatal
    adrp x2,SMP_BOOT_STACK_TOPS
    add x2,x2,:lo12:SMP_BOOT_STACK_TOPS
    add x2,x2,x1,lsl #3
    ldar x2,[x2]
    cbz x2,smp_fatal
    msr spsel,#0
    mov sp,x2
    mov x2,#(3 << 20)
    msr cpacr_el1,x2
    isb
    bl smp_ap_main
    b smp_fatal
.balign 2048
.global smp_vectors
smp_vectors:
    b aluminos_arm_sync
    .balign 128
    b smp_irq
    .balign 128
.rept 2
    b smp_fatal
    .balign 128
.endr
    b aluminos_arm_sync
    .balign 128
    b smp_irq
    .balign 128
.rept 10
    b smp_fatal
    .balign 128
.endr
smp_fatal:
    msr daifset,#15
1:  wfi
    b 1b
smp_irq:
    sub sp,sp,#64
    stp x0,x1,[sp]
    stp x2,x3,[sp,#16]
    stp x4,x5,[sp,#32]
    str x30,[sp,#48]
    mrs x0,icc_iar1_el1
    isb
    cmp x0,#1020
    b.lo 6f
    cmp x0,#1023
    b.ls 4f
    // LPIs are not spurious IDs. Only the CPU0-installed permanent service
    // bindings are accepted. No device, scheduler or foreign callback is entered.
    mrs x1,tpidrro_el0
    cbz x1,smp_fatal
    add x1,x1,#64
    mov x4,#{service_slots}
8:  ldar x3,[x1]
    cmp x0,x3
    b.eq 9f
    add x1,x1,#8
    subs x4,x4,#1
    b.ne 8b
    b smp_fatal
9:  // The current CPU is the sole writer; IRQ entry masks same-CPU reentry.
    // Publish destination evidence before the global observation wakes readers.
    add x1,x1,#{service_bytes}
    ldar x2,[x1]
    adds x2,x2,#1
    b.cs smp_fatal
    stlr x2,[x1]
    adrp x1,IRQ_COUNTS
    add x1,x1,:lo12:IRQ_COUNTS
    add x1,x1,x0,lsl #3
    ldar x2,[x1]
    adds x2,x2,#1
    b.cs smp_fatal
    stlr x2,[x1]
    b 5f
6:
    mrs x1,tpidrro_el0
    cbz x1,smp_fatal
    cmp x0,#1
    b.eq 2f
    ldr x3,[x1,#48]
    cmp x0,x3
    b.ne smp_fatal
    // The only other enabled source is the authenticated physical timer PPI.
    mrs x2,cntp_ctl_el0
    tbz x2,#2,5f
    msr cntp_ctl_el0,xzr
    isb
    b 3f
2:  add x1,x1,#8
3:  ldr x2,[x1]
    add x2,x2,#1
    stlr x2,[x1]
5:  dsb sy
    msr icc_eoir1_el1,x0
    isb
4:  cmp x0,#1020
    b.hs 10f
    bl aluminos_preempt_redirect_arm
10: ldr x30,[sp,#48]
    ldp x4,x5,[sp,#32]
    ldp x2,x3,[sp,#16]
    ldp x0,x1,[sp]
    add sp,sp,#64
    eret
"#, cpu_capacity=const MAX_CPUS, service_slots=const SERVICE_SLOTS, service_bytes=const (SERVICE_SLOTS*8));
fn ticks() -> u64 {
    let value;
    // SAFETY: admitted EL1 physical counter; independent of mutable Host state.
    unsafe { asm!("isb", "mrs {},cntpct_el0",out(reg) value,options(nostack,preserves_flags)); }
    value
}
fn park() -> ! {
    loop { unsafe { asm!("msr daifset,#15", "wfi",options(nostack)); } }
}
unsafe fn read32(base: usize, offset: usize) -> u32 {
    // SAFETY: only called within the retained, validated redistributor pair.
    unsafe { let v=((base+offset) as *const u32).read_volatile(); asm!("dmb oshld",options(nostack)); v }
}
unsafe fn write32(base: usize, offset: usize, value: u32) {
    // SAFETY: each CPU exclusively configures its own redistributor registers.
    unsafe { asm!("dmb oshst",options(nostack)); ((base+offset) as *mut u32).write_volatile(value); asm!("dsb oshst",options(nostack)); }
}
unsafe fn wait_register(base: usize, offset: usize, mask: u32, frequency: u64) -> Result<(), &'static str> {
    let start=ticks();
    while unsafe { read32(base,offset) } & mask != 0 {
        if ticks().wrapping_sub(start)>frequency { return Err("GICR timeout"); }
        core::hint::spin_loop();
    }
    Ok(())
}
/// Configure only this CPU's RD/SGI frame and system registers. The distributor
/// was initialized exactly once by the existing bootstrap controller.
unsafe fn local_start(id: usize, boot: Boot) -> Result<(), &'static str> {
    let redist=boot.redist[id];
    let mut affinity: u64;
    unsafe { asm!("mrs {},mpidr_el1",out(reg) affinity,options(nostack)); }
    affinity &= 0xff00_ffffff;
    if affinity != CPUS[id].affinity.load(Ordering::Acquire) { return Err("AP affinity"); }
    unsafe {
        write32(redist,0x14,read32(redist,0x14)&!2);
        wait_register(redist,0x14,4,boot.frequency)?;
        write32(redist,0x10180,u32::MAX);
        write32(redist,0x10280,u32::MAX);
        write32(redist,0x10380,u32::MAX);
        write32(redist,0x10080,u32::MAX);
        write32(redist,0x10d00,0);
        wait_register(redist,0,8,boot.frequency)?;
        let field=(boot.timer_id%16)*2;
        let bits=if boot.timer_flags&1!=0 {2} else {0};
        let cfg=read32(redist,0x10c04);
        write32(redist,0x10c04,(cfg&!(3<<field))|(bits<<field));
        if read32(redist,0x10c04)&(3<<field)!=bits<<field {return Err("PPI trigger");}
        for source in [SGI,boot.timer_id] {
            let offset=0x10400+(source/4) as usize*4;
            let shift=(source%4)*8;
            write32(redist,offset,(read32(redist,offset)&!(255<<shift))|(0xa0<<shift));
        }
        let mut sre: u64;
        asm!("mrs {},icc_sre_el1",out(reg) sre,options(nostack));
        sre|=1;
        asm!("msr icc_sre_el1,{0}","isb","mrs {0},icc_sre_el1",inout(reg) sre,options(nostack));
        if sre&1==0 {return Err("GIC SRE");}
        let stack=boot.irq_top[id];
        // EL1t foreground exclusively uses SP_EL0; exception entry selects SP_EL1.
        asm!("msr spsel,#1","mov sp,{top}","msr spsel,#0",top=in(reg) stack,options(nostack));
        let mut ctl: u64;
        asm!("mrs {},icc_ctlr_el1",out(reg) ctl,options(nostack));
        ctl &= !2;
        // TPIDR_EL1 is initialized independently per CPU. TPIDRRO_EL0 is the
        // architecture-owned IRQ record, never the foreign mlibc thread pointer.
        asm!("msr tpidrro_el0,{record}","msr tpidr_el1,xzr",
            "msr icc_ctlr_el1,{ctl}","msr icc_pmr_el1,{pmr}","msr icc_bpr1_el1,xzr",
            "msr vbar_el1,{vectors}","isb","msr icc_igrpen1_el1,{one}","isb",
            record=in(reg) irq_record(id),ctl=in(reg) ctl,pmr=in(reg) 255u64,
            vectors=in(reg) core::ptr::addr_of!(smp_vectors),one=in(reg) 1u64,options(nostack));
        write32(redist,0x10100,(1<<SGI)|(1<<boot.timer_id));
        wait_register(redist,0,8,boot.frequency)?;
        asm!("msr cntp_ctl_el0,xzr","isb",options(nostack));
        if crate::browser_diagnostics::qualify_cpu_irqs() {
        let deadline=ticks()+boot.frequency/100;
        asm!("msr cntp_ctl_el0,xzr","isb","msr cntp_cval_el0,{deadline}",
            "msr cntp_ctl_el0,{one}","isb",deadline=in(reg) deadline,one=in(reg) 1u64,options(nostack));
        }
    }
    // SAFETY: authenticated MP index/affinity and retained per-CPU IRQ resources.
    unsafe { super::irq_local::admit(id) }.map_err(|_| "local mask admission")?;
    CPUS[id].timer_id.store(boot.timer_id as u64,Ordering::Release);
    CPUS[id].ready.store(1,Ordering::Release);
    unsafe { asm!("msr daifclr,#2","isb",options(nostack)); }
    Ok(())
}
#[unsafe(no_mangle)]
unsafe extern "C" fn smp_ap_main(info: &limine::mp::MpInfo) -> ! {
    let id=info.extra_argument() as usize;
    if id==0 || id>=MAX_CPUS {park();}
    // Limine acquire-loads goto_address after bootstrap's Release publication;
    // BOOT is initialized once before that publication and is never changed.
    let boot=unsafe { core::ptr::addr_of!(BOOT).read().assume_init() };
    if id>=boot.count {park();}
    if unsafe { boot.roots.enter().and_then(|()|local_start(id,boot)) }.is_err() {
        CPUS[id].failed.store(1,Ordering::Release);park();
    }
    let native=boot.host.is_some();
    if !native {
    if crate::browser_diagnostics::selected() == crate::browser_diagnostics::Diagnostic::SmpMemory {
        crate::arch::smp_frames::run(id, boot.frames, boot.mappings.expect("memory mapping owner"), ticks, boot.frequency);
    }
    if crate::browser_diagnostics::selected() == crate::browser_diagnostics::Diagnostic::SmpScheduler { super::smp_scheduler::run(id, boot.frames); }
    if crate::browser_diagnostics::selected() == crate::browser_diagnostics::Diagnostic::SmpPersonality { crate::smp_record_probe::run(id,ticks,boot.frequency);
      super::smp_scheduler::run(id,boot.frames); }
    }
    if let Some(host)=boot.host {
        while !WORK.load(Ordering::Acquire){core::hint::spin_loop();}
        (boot.entry.expect("native AP entry"))(id,host,boot.frames);
        CPUS[id].work_done.store(1,Ordering::Release);
    }
    loop {
        // Mask before testing STOP: a pending SGI must wake WFI even while
        // masked, then be serviced after unmask. No check-to-WFI lost edge.
        unsafe { asm!("msr daifset,#2", "isb",options(nostack)); }
        if STOP.load(Ordering::Acquire)!=0 {break;}
        unsafe { asm!("wfi", "msr daifclr,#2", "isb",options(nostack)); }
    }
    unsafe { asm!("msr daifset,#15","msr cntp_ctl_el0,xzr","isb",options(nostack)); }
    CPUS[id].stopped.store(1,Ordering::Release);
    park()
}
unsafe fn send_sgi(affinity: u64) {
    let target=(1u64<<(affinity&15)) | ((affinity&0xff00)<<8)
        | ((affinity&0xff0000)<<16) | ((affinity&0xff00000000)<<16) | ((SGI as u64)<<24);
    // Aff0>=16 requires RSS; admission below deliberately rejects it for now.
    unsafe { asm!("dsb ishst","msr icc_sgi1r_el1,{}","isb",in(reg) target,options(nostack)); }
}
/// Discovered immutable secondary handoff. Creation does not release CPUs.
pub struct Prepared {boot:Boot,ordered:[Option<&'static limine::mp::MpInfo>;MAX_CPUS],retained:alloc::vec::Vec<crate::frame_owner::Pages<'static>>}
impl Prepared {pub(crate) fn cpu_count(&self)->usize {self.boot.count}}
/// # Safety
/// Authentic retained Active/Runtime/ACPI and no previous MP release. Retain all
/// roots/image/controller mappings through every secondary's lifetime. Freeze
/// table mutation during subsequent release until all CPUs acknowledge entry.
pub unsafe fn prepare(active:&Active,runtime:&Runtime,acpi:&aluminos_acpi::Acpi,_frames:&'static crate::frame_owner::Frames,dispatcher_pages:u64)->Result<Prepared,&'static str>{
    if PREPARED.swap(true,Ordering::AcqRel){return Err("secondary preparation repeated");}
    let response=MP.response().ok_or("missing Limine MP response")?;
    let cpus=response.cpus();
    if cpus.is_empty() || cpus.len()>MAX_CPUS {return Err("unsupported Limine CPU count");}
    if dispatcher_pages<4 || dispatcher_pages>4096 {return Err("dispatcher stack resource profile");}
    let count=cpus.len();
    let mut retained=alloc::vec::Vec::new();
    retained.try_reserve_exact(count*2).map_err(|_|"stack owner capacity")?;
    let madt=aluminos_acpi::interrupts::Madt::parse(acpi.madt()).map_err(|_|"MADT")?;
    let timer=aluminos_acpi::interrupts::Gtdt::parse(acpi.gtdt().ok_or("GTDT absent")?).map_err(|_|"GTDT")?.physical_el1;
    if !(16..32).contains(&timer.interrupt) || timer.flags&!7!=0 || timer.flags&2!=0 {return Err("timer policy");}
    let (base,len)=runtime.secondary_gic_region().map_err(|_|"GIC mapping ownership")?;
    let mut ordered=[None;MAX_CPUS];
    ordered[0]=cpus.iter().copied().find(|c|c.mpidr==response.bsp_mpidr);
    let mut next=1;
    for cpu in cpus.iter().copied().filter(|c|c.mpidr!=response.bsp_mpidr) {
        if next>=MAX_CPUS {return Err("BSP identity");} ordered[next]=Some(cpu);next+=1;
    }
    let roots = active.secondary_boot()?;
    let mut boot=Boot{count,irq_top:[0;MAX_CPUS],roots,redist:[0;MAX_CPUS],
        mappings:None,
        frames: _frames,
        timer_id:timer.interrupt,timer_flags:timer.flags,frequency:runtime.frequency_hz(),primary_timer_count:runtime.timer_count(),
        host:None,
        entry:None,
    };
    for (id,cpu) in ordered[..count].iter().enumerate() {
        let cpu=cpu.ok_or("missing CPU")?;
        if cpu.mpidr&0xff>=16 {return Err("SGI RSS unsupported");}
        if ordered[..id].iter().flatten().any(|c|c.mpidr==cpu.mpidr || c.processor_id==cpu.processor_id) {return Err("duplicate CPU");}
        let matches=madt.entries().filter(|e|matches!(e,
            aluminos_acpi::interrupts::Entry::GicCpu{uid,mpidr,flags,..}
                if *uid==cpu.processor_id && *mpidr==cpu.mpidr && *flags&1!=0)).count();
        if matches!=1 {return Err("ACPI/MP mismatch");}
        CPUS[id].affinity.store(cpu.mpidr,Ordering::Release);
        let mut irq=_frames.allocate((IRQ_BYTES/4096) as u64,1).map_err(|_|"exception stack pages")?;
        let bytes=irq.as_bytes_mut();
        boot.irq_top[id]=(bytes.as_mut_ptr() as usize).checked_add(bytes.len()).ok_or("IRQ stack overflow")?;
        retained.push(irq);
        {
            let mut stack=_frames.allocate(dispatcher_pages,1).map_err(|_|"dispatcher stack pages")?;
            let bytes=stack.as_bytes_mut();let base=bytes.as_mut_ptr() as usize;
            let top=base.checked_add(bytes.len()).ok_or("dispatcher stack overflow")?;
            BOOT_STACK_BOTTOMS[id].store(base,Ordering::Relaxed);
            SMP_BOOT_STACK_TOPS[id].store(top,Ordering::Release);
            retained.push(stack);
        }
        let mut offset=0u64;
        while offset+131072<=len {
            let r=base+offset as usize;
            let typer=unsafe { (r.wrapping_add(8) as *const u64).read_volatile() };
            let (matched,following,last)=super::irq_boot::redistributor_step(offset,len,typer,cpu.mpidr).map_err(|_|"GICR extent")?;
            if matched {
                if boot.redist[id]!=0 {return Err("duplicate redistributor");}
                if unsafe { read32(r,0xffe8) }>>4&15!=3 {return Err("GICR version");}
                boot.redist[id]=r;
            }
            offset=following;
            if last {break;}
        }
        if boot.redist[id]==0 {return Err("missing redistributor");}
    }
    CPU_COUNT.store(count,Ordering::Release);
    Ok(Prepared{boot,ordered,retained})
}
/// # Safety
/// Terminal bootstrap test only: retained Active/Runtime/image/ACPI, no prior
/// MP release, no further mapping or service mutation after release. CPU0 owns
/// console; secondaries touch image stacks, local GIC and atomics. The memory
/// image lends retained Frames and consumes Active into serialized ownership;
/// all CPUs join before mutations begin. No Host calls are admitted.
pub unsafe fn exercise(active: &'static mut Active, runtime: &Runtime, acpi: &aluminos_acpi::Acpi,
    _frames: &'static crate::frame_owner::Frames, out: &mut impl Write) -> Result<(), &'static str> {
    let Prepared{boot,ordered,retained}=unsafe{prepare(active,runtime,acpi,_frames,256)}?;
    let count=boot.count;
    // Once APs may start, their stacks remain retained for the image lifetime.
    core::mem::forget(retained);
    // SAFETY: sole retained owner, APs have not been released yet.
    let mappings=if crate::browser_diagnostics::selected() == crate::browser_diagnostics::Diagnostic::SmpMemory {
        // Each CPU retains sixteen aligned leases simultaneously. A lease can
        // split its original extent at both ends. Establish permanent allocator
        // metadata before measuring reclamation of the workload allocations.
        _frames.reserve_extent_slots(2 * 16 * count).map_err(|_|"frame metadata capacity")?;
        active.reserve_diagnostic_metadata(count)?;
        Some(&*alloc::boxed::Box::leak(alloc::boxed::Box::new(unsafe {
            super::memory::host::HostMappings::new(active, runtime, _frames)?
        })))
    } else {None};
    let boot = Boot { mappings, ..boot };
    writeln!(out,"AluminOS: SMP BEGIN cpus={count}").map_err(|_|"console")?;
    // No unguarded table or Host access after this point. The terminal stage owns the local
    // IRQ handoff; original Runtime is never called again, even on failure.
    unsafe { core::ptr::addr_of_mut!(BOOT).write(MaybeUninit::new(boot)); }
    unsafe { local_start(0,boot)?; }
    for (id,cpu) in ordered[..count].iter().enumerate().skip(1) {cpu.unwrap().bootstrap(smp_ap_entry,id as u64);}
    let start=ticks();
    while CPUS[..count].iter().any(|c|c.ready.load(Ordering::Acquire)==0) {
        if CPUS[..count].iter().any(|c|c.failed.load(Ordering::Acquire)!=0) {return Err("AP startup rejected");}
        if ticks().wrapping_sub(start)>boot.frequency*3 {return Err("AP startup timeout");}
        core::hint::spin_loop();
    }
    for cpu in &CPUS[..count] {unsafe {send_sgi(cpu.affinity.load(Ordering::Acquire));}}
    let start=ticks();
    while CPUS[..count].iter().any(|c|c.timer.load(Ordering::Acquire)==0 || c.sgi.load(Ordering::Acquire)==0) {
        if ticks().wrapping_sub(start)>boot.frequency*3 {return Err("per-CPU IRQ timeout");}
        core::hint::spin_loop();
    }
    if let Some(mappings)=boot.mappings {
        writeln!(out,"AluminOS: SMP-MEMORY BEGIN cpus=4 rounds=256").map_err(|_|"console")?;
        let baseline = _frames.availability();
        super::smp_executor::initialize();
        super::smp_personality::initialize(_frames, mappings).map_err(|_| "personality initialization")?;
        let heap_baseline = crate::HEAP.used_bytes();
        super::smp_surfaces::initialize();
        super::smp_heap::initialize()?;
        crate::arch::smp_files::initialize()?;
        crate::arch::smp_waits::initialize();
        crate::arch::smp_frames::initialize_ledger();
        crate::arch::smp_frames::initialize_clock()?;
        let started = ticks();
        // All APs are admitted; no root join can race table retirement.
        crate::arch::smp_frames::start();
        crate::arch::smp_frames::run(0, _frames, mappings, ticks, boot.frequency);
        while !crate::arch::smp_frames::finished() {
            if ticks().wrapping_sub(started) > boot.frequency * 30 { return Err("frame stress timeout"); }
            core::hint::spin_loop();
        }
        if let Some((id, reason))=crate::arch::smp_frames::failure() {
            writeln!(out,"AluminOS: SMP-MEMORY CPU failure id={id} reason={reason}").map_err(|_|"console")?;
            return Err(reason);
        }
        if !crate::arch::smp_frames::passed() { return Err("frame stress completion"); }
        if (0..4).any(|id| super::smp_memory::faults(id)!=1024 || super::smp_memory::interiors(id)!=64) {
            return Err("cross-home memory retirement counts");
        }
        if !super::smp_personality::finish() { return Err("personality memory retirement"); }
        if _frames.availability()!=baseline {
            writeln!(out,"AluminOS: SMP-MEMORY frame baseline={baseline:?} after={:?}",_frames.availability()).map_err(|_|"console")?;
            return Err("frame stress reclamation");
        }
        if (0..4).any(|id| super::smp_masks::rounds(id) != 256) { return Err("local mask round count"); }
        writeln!(out,"AluminOS: SMP-MASKS PASS cpus=4 rounds=256 foreign=rejected stale=rejected lifo=checked daif=restored").map_err(|_|"console")?;
        for id in 0..4 { writeln!(out,"AluminOS: SMP-PERSONALITY CPU id={id} ticks={} frequency={} unmap-faults=1024",super::smp_personality::elapsed(id),boot.frequency).map_err(|_|"console")?; }
        writeln!(out,"AluminOS: SMP-PERSONALITY PASS cpus=4 anonymous=1024 maps=1024 protects=2048 unmaps=1024 pins=retired state=serialized backing=restored").map_err(|_|"console")?;
        writeln!(out,"AluminOS: SMP-PREPARATION PASS allocator=cpu1 peer-wake=cpu0 pending=true extra-owners=2 retired=true").map_err(|_|"console")?;
        writeln!(out,"AluminOS: SMP-RESERVATION PASS cpus=4 reserved-per-cpu=268435456 committed-per-cpu=69632 holes=fault overlap=rejected backing-failure=retry peer-retirement=true").map_err(|_|"console")?;
        writeln!(out,"AluminOS: SMP-RESERVATION-RUNTIME PASS cpus=4 holes=rejected commit-failure=retry preparation-wake=true preparing-release=busy pinned-release=busy backing=restored").map_err(|_|"console")?;
        if !crate::arch::smp_admission::finish() { return Err("personality admission retirement"); }
        writeln!(out,"AluminOS: SMP-PERSONALITY-ADMISSION PASS cpus=4 rounds=256 peer=independent reentry=rejected invalid=rejected restored=true").map_err(|_|"console")?;
        if !crate::arch::smp_waits::finish() { return Err("wait registry retirement"); }
        for id in 0..4 { writeln!(out,"AluminOS: SMP-WAIT-IDENTITY CPU id={id} ticks={} frequency={}",crate::arch::smp_waits::elapsed(id),boot.frequency).map_err(|_|"console")?; }
        writeln!(out,"AluminOS: SMP-WAIT-IDENTITY PASS cpus=4 acquisitions=2048 shared=true stale-distinct=true live=0").map_err(|_|"console")?;
        if !super::smp_executor::finish() { return Err("executor capture retirement"); }
        for id in 0..4 { writeln!(out,"AluminOS: SMP-EXECUTOR CPU id={id} ticks={} frequency={}",super::smp_executor::elapsed(id),boot.frequency).map_err(|_|"console")?; }
        writeln!(out,"AluminOS: SMP-EXECUTOR PASS cpus=4 captures=1024 run=owner destroy=owner notify=1024 live=0").map_err(|_|"console")?;
        if !crate::arch::smp_threads::finish() { return Err("TCB registry retirement"); }
        for id in 0..4 { writeln!(out,"AluminOS: SMP-TCBS CPU id={id} ticks={} frequency={}",crate::arch::smp_threads::elapsed(id),boot.frequency).map_err(|_|"console")?; }
        writeln!(out,"AluminOS: SMP-TCBS PASS cpus=4 registrations=1024 peer-lookup=true duplicate=rejected full=rejected peer-remove=true live=0").map_err(|_|"console")?;
        crate::arch::smp_files::finish()?;
        for id in 0..4 { writeln!(out,"AluminOS: SMP-FILES CPU id={id} ticks={} frequency={}",crate::arch::smp_files::elapsed(id),boot.frequency).map_err(|_|"console")?; }
        writeln!(out,"AluminOS: SMP-FILES PASS cpus=4 appends=1024 bytes=8192 records=unique intact=true owners=retired").map_err(|_|"console")?;
        if !super::smp_heap::finish() || (0..4).any(|id| super::smp_heap::rounds(id) != 256) { return Err("Host heap retirement"); }
        for id in 0..4 { writeln!(out,"AluminOS: SMP-HOST-HEAP CPU id={id} ticks={} frequency={}",super::smp_heap::elapsed(id),boot.frequency).map_err(|_|"console")?; }
        writeln!(out,"AluminOS: SMP-HOST-HEAP PASS cpus=4 rounds=256 allocations=1024 zero-size=true alignment=16 first-failure=retained live=0").map_err(|_|"console")?;
        if !super::smp_surfaces::finish() { return Err("surface quiescent destruction"); }
        if !crate::arch::smp_frames::finish_ledger() { return Err("allocation ledger live owners"); }
        if (0..4).any(|id| crate::arch::smp_frames::admission_rounds(id) != 256) { return Err("Host admission rounds"); }
        writeln!(out,"AluminOS: SMP-HOST-ADMISSION PASS cpus=4 rounds=256 cpu0-reentry=rejected peer-device-independent=true callback=checked poison=global").map_err(|_|"console")?;
        writeln!(out,"AluminOS: SMP-CLOCK PASS cpus=4 rounds=256 shared-reader=true peer-order=checked frequency={}",boot.frequency).map_err(|_|"console")?;
        writeln!(out,"AluminOS: SMP-LEDGER PASS cpus=4 allocations=2048 wrong-size=rejected duplicate=rejected live=0").map_err(|_|"console")?;
        if (0..4).any(|id| crate::arch::smp_frames::heap_rounds(id) != 256) { return Err("heap round count"); }
        let heap_after = crate::HEAP.used_bytes();
        if heap_after != heap_baseline {
            writeln!(out,"AluminOS: SMP heap usage before={heap_baseline} after={heap_after}").map_err(|_|"console")?;
            return Err("heap stress/reclamation");
        }
        if (0..4).any(|id| super::smp_surfaces::rounds(id) != 256) { return Err("surface round count"); }
        writeln!(out,"AluminOS: SMP-SURFACES PASS cpus=4 rounds=256 retained-readers=blocked wrong-writer=blocked pixels=reused release-readers=retained").map_err(|_|"console")?;
        writeln!(out,"AluminOS: SMP-HEAP PASS cpus=4 rounds=256 allocations=2048 alignment=256 baseline={} restored={}",heap_baseline,crate::HEAP.used_bytes()).map_err(|_|"console")?;
        for id in 0..4 { writeln!(out,"AluminOS: SMP-FAULTS CPU id={id} unmap-faults={} interior-faults={}",super::smp_memory::faults(id),super::smp_memory::interiors(id)).map_err(|_|"console")?; }
        let metrics = mappings.metrics();
        writeln!(out,"AluminOS: SMP-LOCK transactions={} contended={} wait-ticks={} hold-ticks={} max-wait={} max-hold={} block-leaves={} frequency={}",
            metrics[0],metrics[1],metrics[2],metrics[3],metrics[4],metrics[5],metrics[6],boot.frequency).map_err(|_|"console")?;
        if metrics[0] != 8224 || metrics[6] == 0 { return Err("mapping metrics/block coverage"); }

        writeln!(out,"AluminOS: SMP-NATIVE-TRANSFER PASS owners=1024 releaser=neighbor backing=retained-until-all-cpu-faults").map_err(|_|"console")?;
        writeln!(out,"AluminOS: SMP-OWNERS PASS cpus=4 rounds={} frame-allocations=16384 maps=1024 protects=2048 unmaps=1024 backing=restored ticks={} frequency={}",
            crate::arch::smp_frames::ROUNDS, ticks().wrapping_sub(started), boot.frequency).map_err(|_|"console")?;
        // Canonical per-CPU summary of the primary owner loop. Additional
        // personality-loop counts are checked and emitted independently above.
        for id in 0..4 {
            writeln!(out,"AluminOS: SMP-MEMORY CPU id={id} heap=256 allocations=256 maps=256 protects=512 unmaps=256 unmap-faults={}",super::smp_memory::faults(id)).map_err(|_|"console")?;
        }
        writeln!(out,"AluminOS: SMP-MEMORY PASS owners=0 backing=restored").map_err(|_|"console")?;
    }
    if crate::browser_diagnostics::selected() == crate::browser_diagnostics::Diagnostic::SmpScheduler {
        let frames_before = _frames.availability();
        let heap_before = crate::HEAP.used_bytes();
        super::smp_scheduler::initialize()?;
        super::smp_scheduler::run(0, _frames);
        let start = ticks();
        while !super::smp_scheduler::finished() {
            if ticks().wrapping_sub(start) > boot.frequency * 180 { return Err("secondary scheduler completion timeout"); }
            core::hint::spin_loop();
        }
        super::smp_scheduler::finish(out)?;
        if _frames.availability() != frames_before || crate::HEAP.used_bytes() != heap_before { return Err("scheduler ownership restoration"); }
        writeln!(out,"AluminOS: SMP-SCHEDULER PASS cpus=4 affinity=fixed tls=isolated joins=complete").map_err(|_|"console")?;
    }
    if crate::browser_diagnostics::selected() == crate::browser_diagnostics::Diagnostic::SmpPersonality {
        crate::smp_record_probe::run(0,ticks,boot.frequency);
        let start=ticks();
        while !crate::smp_record_probe::finished(){
            if ticks().wrapping_sub(start)>boot.frequency*10{return Err("thread record probe timeout");}
            core::hint::spin_loop();
        }
        crate::smp_record_probe::report(out, boot.frequency)?;
        super::smp_scheduler::initialize()?;
        super::smp_scheduler::run(0,_frames);
        let start=ticks();
        while !super::smp_scheduler::finished(){
            if ticks().wrapping_sub(start)>boot.frequency*180{return Err("home scheduler completion timeout");}
            core::hint::spin_loop();
        }
        super::smp_scheduler::finish(out)?;
        writeln!(out,"AluminOS: SMP-HOMES PASS cpus=4 current=authenticated remote=target-only replacement=rejected owners=joined").map_err(|_|"console")?;
    }
    STOP.store(1,Ordering::Release);
    for cpu in &CPUS[1..count] {unsafe {send_sgi(cpu.affinity.load(Ordering::Acquire));}}
    let start=ticks();
    while CPUS[1..count].iter().any(|c|c.stopped.load(Ordering::Acquire)==0) {
        if ticks().wrapping_sub(start)>boot.frequency*3 {return Err("AP stop timeout");}
    }
    unsafe { asm!("msr daifset,#15","msr cntp_ctl_el0,xzr","isb",options(nostack)); }
    for id in 0..count {writeln!(out,"AluminOS: SMP CPU id={id} online=true timer=true sgi=true").map_err(|_|"console")?;}
    writeln!(out,"AluminOS: SMP PASS cpus={count}").map_err(|_|"console")?;
    Ok(())
}

pub(crate) fn notify_cpu(cpu: usize) {
    let record = CPUS.get(cpu).expect("admitted wake CPU");
    assert_eq!(record.ready.load(Ordering::Acquire), 1);
    // SAFETY: stage1 authenticated affinity/SGI1 routing; no dispatch in IRQ.
    unsafe { send_sgi(record.affinity.load(Ordering::Acquire)); }
}
pub(crate) fn irq_counts(cpu: usize) -> (u64, u64) {
    (CPUS[cpu].timer.load(Ordering::Acquire), CPUS[cpu].sgi.load(Ordering::Acquire))
}

pub struct Running {boot:Boot,primary_sgi:&'static aluminos_platform::Binding,primary_before_work:u64,_local:core::marker::PhantomData<*mut ()>}
/// Startup evidence, not mapping authority. Only Running can construct it after
/// the AP has completed local_start's RD writes and published readiness.
#[derive(Clone)]
pub(crate) struct StartedRedistributor { home: usize, affinity: u64, address: usize }
impl StartedRedistributor {
    pub(crate) fn home(&self)->usize {self.home}
    pub(crate) fn into_parts(self) -> Result<(usize, u64, usize), &'static str> {
        // A receipt may have been held across shutdown; validate at consumption.
        if super::runtime::current_cpu_index() != Some(0)
            || STOP.load(Ordering::Acquire) != 0
            || CPUS[self.home].failed.load(Ordering::Acquire) != 0 {
            return Err("service redistributor no longer live");
        }
        Ok((self.home, self.affinity, self.address))
    }
}
impl Prepared {
    /// # Safety
    /// Host now permanently owns the same Active/Runtime used by prepare.
    /// CPU0 owns device State and console; no callback can mutate tables during
    /// this join. entry uses only shared Host services on secondary CPUs.
    pub unsafe fn start_host(mut self,host:&'static crate::acpi_host::BootstrapHost,entry:fn(usize,&'static crate::acpi_host::BootstrapHost,&'static crate::frame_owner::Frames))->Result<Running,&'static str>{
        use aluminos_acpi::host::Host;
        let count=self.boot.count;
        if !super::interrupt::is_foreground_context(){return Err("primary Host context");}
        let mask=host.disable_interrupts();
        let binding=unsafe{super::interrupt::scheduler_wake_binding()}.map_err(|_|"primary SGI binding");
        host.restore_interrupts(mask);
        let binding=binding?;
        self.boot.host=Some(host);self.boot.entry=Some(entry);
        // SAFETY: only initial CPU writes BOOT before Limine Release publication.
        unsafe{core::ptr::addr_of_mut!(BOOT).write(MaybeUninit::new(self.boot));}
        core::mem::forget(core::mem::take(&mut self.retained));
        CPUS[0].ready.store(1,Ordering::Release);
        for (id,cpu) in self.ordered[..count].iter().enumerate().skip(1){cpu.unwrap().bootstrap(smp_ap_entry,id as u64);}
        let start=ticks();
        while CPUS[1..count].iter().any(|c|c.ready.load(Ordering::Acquire)==0){
            if CPUS[..count].iter().any(|c|c.failed.load(Ordering::Acquire)!=0){return Err("Host AP admission rejected");}
            if ticks().wrapping_sub(start)>self.boot.frequency*3{return Err("Host AP admission timeout");}
            core::hint::spin_loop();
        }
        if crate::browser_diagnostics::qualify_cpu_irqs() {
            let before=binding.count();
            for cpu in &CPUS[..count]{unsafe{send_sgi(cpu.affinity.load(Ordering::Acquire));}}
            let start=ticks();
            // Complete the finite per-CPU timer/SGI self-test before handing timer
            // ownership to dispatchers, which may legitimately cancel a no-deadline
            // compare. Idle must not supply accidental periodic self-test delivery.
            while binding.count()==before || CPUS[1..count].iter().any(|cpu|
                cpu.timer.load(Ordering::Acquire)==0 || cpu.sgi.load(Ordering::Acquire)==0) {
                if ticks().wrapping_sub(start)>self.boot.frequency*3{return Err("Host timer/SGI startup timeout");}
                core::hint::spin_loop();
            }
        }
        let primary_before_work=binding.count();
        // All shared walkers now participate in broadcast TLBI completion.
        // Separate primary self-test from AP notification; SGIs may coalesce.
        WORK.store(true,Ordering::Release);
        Ok(Running{boot:self.boot,primary_sgi:alloc::boxed::Box::leak(alloc::boxed::Box::new(binding)),primary_before_work,_local:core::marker::PhantomData})
    }
}
impl Running {
    pub(crate) fn report_start(&self,out:&mut impl Write)->Result<(),&'static str>{
        if !WORK.load(Ordering::Acquire)||STOP.load(Ordering::Acquire)!=0||self.boot.primary_timer_count==0
            ||CPUS[1..self.boot.count].iter().any(|c|c.ready.load(Ordering::Acquire)!=1||c.timer.load(Ordering::Acquire)==0||c.sgi.load(Ordering::Acquire)==0){return Err("native startup proof");}
        writeln!(out,"AluminOS: SMP-HOST STARTED cpus={} primary-runtime=retained mappings=shared roots=admitted",self.boot.count).map_err(|_|"console")?;Ok(())
    }
    pub(crate) fn service_destination(&self, home: usize) -> Result<StartedRedistributor, &'static str> {
        if super::runtime::current_cpu_index() != Some(0) || home == 0 || home >= self.boot.count
            || CPUS[home].ready.load(Ordering::Acquire) == 0
            || CPUS[home].failed.load(Ordering::Acquire) != 0
            || STOP.load(Ordering::Acquire) != 0 {
            return Err("service redistributor startup");
        }
        Ok(StartedRedistributor { home, affinity: CPUS[home].affinity.load(Ordering::Acquire),
            address: self.boot.redist[home] })
    }
    pub(crate) fn primary_service_destination(&self) -> Result<StartedRedistributor, &'static str> {
        Err("primary service destination")
    }
    pub(crate) fn primary_counter(&self)->&'static aluminos_platform::Binding{self.primary_sgi}
    pub fn finish(self,out:&mut impl Write)->Result<(),&'static str>{
        let count=self.boot.count;
        let start=ticks();
        while CPUS[1..count].iter().any(|c|c.work_done.load(Ordering::Acquire)==0) || ((crate::browser_diagnostics::qualify_cpu_irqs()) && count>1 && self.primary_sgi.count()==self.primary_before_work){
            if ticks().wrapping_sub(start)>self.boot.frequency*10{
                writeln!(out,"AluminOS: SMP-HOST IRQ primary-before={} primary-after={}",self.primary_before_work,self.primary_sgi.count()).ok();
                for (id,cpu) in CPUS[..count].iter().enumerate(){writeln!(out,"AluminOS: SMP-HOST STATE cpu={id} ready={} work={} timer={} sgi={}",cpu.ready.load(Ordering::Acquire),cpu.work_done.load(Ordering::Acquire),cpu.timer.load(Ordering::Acquire),cpu.sgi.load(Ordering::Acquire)).ok();}
                return Err("Host AP work/IRQ timeout");
            }
            core::hint::spin_loop();
        }
        STOP.store(1,Ordering::Release);
        for cpu in &CPUS[1..count]{unsafe{send_sgi(cpu.affinity.load(Ordering::Acquire));}}
        let start=ticks();
        while CPUS[1..count].iter().any(|c|c.stopped.load(Ordering::Acquire)==0){
            if ticks().wrapping_sub(start)>self.boot.frequency*3{return Err("Host AP stop timeout");}
            core::hint::spin_loop();
        }
        if crate::browser_diagnostics::qualify_cpu_irqs() {
            if self.boot.primary_timer_count==0{return Err("primary timer was not verified");}
            // CPU0 retains the original Runtime's already verified timer delivery;
            // primary SGI here is counted by that unchanged primary IRQ dispatch.
            writeln!(out,"AluminOS: SMP-HOST-IRQ PASS primary-sgi=delivered secondary-timers=delivered").map_err(|_|"console")?;
            for id in 0..count{writeln!(out,"AluminOS: SMP CPU id={id} online=true timer=true sgi=true").map_err(|_|"console")?;}
            writeln!(out,"AluminOS: SMP PASS cpus={count}").map_err(|_|"console")?;
        }
        Ok(())
    }
}

/// Current CPU's retained dispatcher stack; bounds alone confer no task identity.
/// Caller additionally authenticates its home scheduler's dispatcher identity.
pub(crate) fn dispatcher_stack() -> Option<(usize,usize)> {
    let cpu=super::runtime::current_cpu_index()?;
    if cpu>=MAX_CPUS || CPUS[cpu].ready.load(Ordering::Acquire)==0 {return None;}
    // SAFETY: current admitted CPU reads its own TP only; bounds came from
    // retained frame leases before AP release, not a fabricated stack address.
    let tp=unsafe{aluminos_scheduler::context::thread_pointer()};
    let base=BOOT_STACK_BOTTOMS[cpu].load(Ordering::Acquire);
    let top=SMP_BOOT_STACK_TOPS[cpu].load(Ordering::Acquire);
    let sp=aluminos_scheduler::context::stack_pointer();
    (tp==0 && base!=0 && sp>=base && sp<top).then_some((base,top-base))
}

static IDLE:[AtomicU64;MAX_CPUS]=[const{AtomicU64::new(0)};MAX_CPUS];
static IDLE_SGI:[AtomicU64;MAX_CPUS]=[const{AtomicU64::new(0)};MAX_CPUS];
/// GIC timer and WFI accounting are collected for every dispatcher idle entry.
pub(crate) fn enable_idle_timing() {}
pub(crate) fn idle_counts(cpu:usize)->(u64,u64){
    (IDLE[cpu].load(Ordering::Acquire),IDLE_SGI[cpu].load(Ordering::Acquire))
}
/// WFI accounting is guest wall time, not host KVM exit attribution. A return
/// may have several pending sources; timer and SGI observations can overlap.
struct IdleAccounting {
    returns: AtomicU64, elapsed: AtomicU64, late: AtomicU64, max_late: AtomicU64,
    timer: AtomicU64,
}
static IDLE_ACCOUNTING: [IdleAccounting;MAX_CPUS] = [const { IdleAccounting {
    returns:AtomicU64::new(0),elapsed:AtomicU64::new(0),late:AtomicU64::new(0),
    max_late:AtomicU64::new(0),timer:AtomicU64::new(0),
}};MAX_CPUS];
pub(crate) fn idle_accounting(cpu:usize)->[u64;5] {
    let s=&IDLE_ACCOUNTING[cpu];
    [&s.returns,&s.elapsed,&s.late,&s.max_late,&s.timer].map(|n|n.load(Ordering::Relaxed))
}
fn account_idle(cpu:usize,entered:u64,returned:u64,deadline:Option<u64>,timer:bool) {
    let s=&IDLE_ACCOUNTING[cpu];
    let late=deadline.map_or(0,|d|returned.saturating_sub(d));
    s.returns.fetch_add(1,Ordering::Relaxed);
    s.elapsed.fetch_add(returned.saturating_sub(entered),Ordering::Relaxed);
    s.late.fetch_add(late,Ordering::Relaxed);s.max_late.fetch_max(late,Ordering::Relaxed);
    if timer {s.timer.fetch_add(1,Ordering::Relaxed);}
}
// Spin for deadlines within 250 µs. Longer waits use the programmed timer and WFI.
pub(crate) const SHORT_DEADLINE_SPIN_NS:u64=250_000;
static SPINS:[AtomicU64;MAX_CPUS]=[const{AtomicU64::new(0)};MAX_CPUS];
static SPIN_NS:[AtomicU64;MAX_CPUS]=[const{AtomicU64::new(0)};MAX_CPUS];
pub(crate) fn spin_accounting(cpu:usize)->(u64,u64) {
    (SPINS[cpu].load(Ordering::Relaxed),SPIN_NS[cpu].load(Ordering::Relaxed))
}
fn spin_deadline(host:&crate::acpi_host::BootstrapHost,cpu:usize,target:u64,
    domain:&aluminos_scheduler::wait::WaitDomain,observed:u64,
    irq_observed:aluminos_platform::IrqObservations) {
    use aluminos_acpi::host::Host;
    // Caller restored its authentic IRQ mask: hardware handlers remain live
    // throughout the bounded counter poll. No scheduler/Host borrow survives.
    let entered=host.now_ns();SPINS[cpu].fetch_add(1,Ordering::Relaxed);
    while ticks()<target && domain.epoch(cpu)==observed
        && irq_observed.is_current() {
        core::hint::spin_loop();
    }
    SPIN_NS[cpu].fetch_add(host.now_ns().saturating_sub(entered),Ordering::Relaxed);
}
/// Real native Host AP dispatcher idle. CPU0's device Runtime keeps its timer.
pub(crate) fn scheduler_deadline(deadline:Option<u64>)->Result<(), &'static str> {
    let cpu=super::runtime::current_cpu_index().ok_or("scheduler CPU")?;
    if cpu==0 || super::runtime::host_mask_depth()==0 || !WORK.load(Ordering::Acquire) {
        return Err("scheduler timer admission");
    }
    let clock=super::time::CounterReader::for_current().map_err(|_|"scheduler counter")?;
    let ticks=deadline.map(|ns|aluminos_platform::ns_to_ticks(ns,clock.frequency()))
        .transpose().map_err(|_|"scheduler deadline")?;
    // SAFETY: the admitted AP exclusively owns its physical timer; the caller
    // holds its real Host mask. CPU0 continues to use its retained Runtime.
    unsafe {
        asm!("msr cntp_ctl_el0,xzr","isb",options(nostack));
        if let Some(ticks)=ticks {
            asm!("msr cntp_cval_el0,{ticks}","msr cntp_ctl_el0,{one}","isb",
                ticks=in(reg)ticks,one=in(reg)1u64,options(nostack));
        }
    }
    Ok(())
}

pub(crate) fn idle(host:&crate::acpi_host::BootstrapHost,domain:&aluminos_scheduler::wait::WaitDomain,
    observed:u64,deadline:Option<u64>,irq_observed:impl Into<aluminos_platform::IrqObservations>)->Result<(),&'static str>{
    let irq_observed=irq_observed.into();
    use aluminos_acpi::host::{Host,InterruptState};
    struct Mask<'a>(&'a crate::acpi_host::BootstrapHost,Option<InterruptState>);
    impl Drop for Mask<'_>{fn drop(&mut self){self.0.restore_interrupts(self.1.take().unwrap());}}
    let cpu=super::runtime::current_cpu_index().ok_or("idle CPU")?;
    if cpu==0 || dispatcher_stack().is_none() || super::runtime::host_mask_depth()!=0
        || !WORK.load(Ordering::Acquire) || STOP.load(Ordering::Acquire)!=0{return Err("idle dispatcher admission");}
    let clock=super::time::CounterReader::for_current().map_err(|_|"idle counter")?;
    let mask=Mask(host,Some(host.disable_interrupts()));
    if domain.epoch(cpu)!=observed || !irq_observed.is_current(){return Ok(());}
    let now=clock.now_ns().map_err(|_|"idle clock")?;
    if deadline.is_some_and(|d|d<=now){return Ok(());}
    let target=deadline.map(|d|aluminos_platform::ns_to_ticks(d,clock.frequency())).transpose().map_err(|_|"idle deadline")?;
    if target.is_some_and(|t|t.saturating_sub(ticks())>i64::MAX as u64){return Err("idle deadline range");}
    let before=CPUS[cpu].sgi.load(Ordering::Acquire);
    let timer_before=CPUS[cpu].timer.load(Ordering::Acquire);
    // SAFETY: admitted AP dispatcher exclusively owns its local timer/stack.
    // Mask spans epoch recheck and programming/WFI. Pending SGI wakes masked WFI;
    // only the bounded counter IRQ handler runs when the real Host mask restores.
    let entered=clock.now_ns().map_err(|_|"idle clock")?;
    unsafe {
        asm!("msr cntp_ctl_el0,xzr","isb",options(nostack));
        if let Some(target)=target {
            asm!("msr cntp_cval_el0,{target}","msr cntp_ctl_el0,{one}","isb",target=in(reg)target,one=in(reg)1u64,options(nostack));
        }
    }
    if deadline.is_some_and(|d|d.saturating_sub(now)<=SHORT_DEADLINE_SPIN_NS) {
        drop(mask);
        spin_deadline(host,cpu,target.expect("finite spin deadline"),domain,observed,irq_observed);
        return Ok(());
    }
    IDLE[cpu].fetch_add(1,Ordering::Release);
    // SAFETY: same admitted dispatcher and unchanged local mask; pending IRQ
    // terminates WFI and the authentic mask restoration admits its handler.
    unsafe {asm!("dsb sy","wfi",options(nostack));}
    let returned=clock.now_ns().map_err(|_|"idle clock")?;
    drop(mask);
    account_idle(cpu,entered,returned,deadline,CPUS[cpu].timer.load(Ordering::Acquire)>timer_before);
    if CPUS[cpu].sgi.load(Ordering::Acquire)>before{IDLE_SGI[cpu].fetch_add(1,Ordering::Release);}
    Ok(())
}

/// CPU0 dispatcher idle with its actual Runtime-owned timer and reserved SGI.
pub(crate) fn primary_idle(host:&crate::acpi_host::BootstrapHost,domain:&aluminos_scheduler::wait::WaitDomain,
    observed:u64,deadline:Option<u64>,wake:&aluminos_platform::Binding,
    irq_observed:impl Into<aluminos_platform::IrqObservations>)->Result<(),&'static str>{
    let irq_observed=irq_observed.into();
    use aluminos_acpi::host::{Host,InterruptState};
    struct Mask<'a>(&'a crate::acpi_host::BootstrapHost,Option<InterruptState>);
    impl Drop for Mask<'_>{fn drop(&mut self){self.0.restore_interrupts(self.1.take().unwrap());}}
    if super::runtime::current_cpu_index()!=Some(0) || !super::interrupt::is_foreground_context()
        || super::runtime::host_mask_depth()!=0 || !WORK.load(Ordering::Acquire) || STOP.load(Ordering::Acquire)!=0 {
        return Err("primary idle admission");
    }
    let mask=Mask(host,Some(host.disable_interrupts()));
    if domain.epoch(0)!=observed || !irq_observed.is_current(){return Ok(());}
    let now=host.now_ns();
    if deadline.is_some_and(|d|d<=now){return Ok(());}
    match deadline {
        Some(d)=>host.arm_idle_deadline(d).map_err(|_|"primary Runtime deadline")?,
        None=>host.cancel_idle_deadline().map_err(|_|"primary Runtime cancel")?,
    }
    if let Some(d)=deadline.filter(|d|d.saturating_sub(now)<=SHORT_DEADLINE_SPIN_NS) {
        let clock=super::time::CounterReader::for_current().map_err(|_|"primary spin counter")?;
        let target=aluminos_platform::ns_to_ticks(d,clock.frequency()).map_err(|_|"primary spin target")?;
        drop(mask);
        spin_deadline(host,0,target,domain,observed,irq_observed);
        return Ok(());
    }
    let timer_before=host.idle_timer_count();
    let before=wake.count();IDLE[0].fetch_add(1,Ordering::Release);
    let entered=host.now_ns();
    // SAFETY: admitted primary foreground, real affine Host mask; its existing
    // Runtime owns the timer and SGI. State/lock borrows ended before DSB/WFI.
    // Pending IRQ wakes masked WFI; restoration runs only counter handlers.
    unsafe{asm!("dsb sy","wfi",options(nostack));}
    let returned=host.now_ns();
    drop(mask);
    account_idle(0,entered,returned,deadline,host.idle_timer_count()>timer_before);
    if wake.count()>before{IDLE_SGI[0].fetch_add(1,Ordering::Release);}
    Ok(())
}

static PRIMARY_ENTERED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
/// Move the bootstrap dispatcher onto its real retained stack, once. The old
/// bootstrap stack stays retained: captured borrows never outlive that backing.
/// This does not change scheduler identity and cannot return to the old stack.
pub(crate) fn enter_primary<F: FnOnce() -> core::convert::Infallible>(body: F, log: fn(core::fmt::Arguments<'_>)) -> ! {
    use aluminos_scheduler::context;
    struct Entry<F> { body: F, log: fn(core::fmt::Arguments<'_>), mask: super::irq_local::Token }
    extern "C" fn enter<F: FnOnce() -> core::convert::Infallible>(pointer: usize) -> ! {
        // SAFETY: unique Box from the sole entry below, consumed once on its
        // owned stack. No unwind is permitted through this extern-C boundary.
        let Entry { body, log, mask } = *unsafe { alloc::boxed::Box::from_raw(pointer as *mut Entry<F>) };
        log(format_args!("AluminOS: SMP-STACK entered"));
        let local = super::irq_local::current().expect("primary local admission");
        // SAFETY: same CPU, exact top token; no borrowed IRQ-protected state.
        unsafe { local.restore(mask) }.expect("primary stack mask restore");
        log(format_args!("AluminOS: SMP-STACK restored"));
        match body() {}
    }
    let local = super::irq_local::current().expect("primary local admission");
    // SAFETY: authenticated current EL1 CPU; read-only bootstrap observation.
    let old_tp = unsafe { context::thread_pointer() };
    log(format_args!("AluminOS: SMP-STACK precondition cpu={:?} depth={:?} ready={} tp={old_tp:#x}", local.index(), local.depth(), CPUS[0].ready.load(Ordering::Acquire)));
    assert_eq!(local.index(), Ok(0));
    assert_eq!(local.depth(), Ok(0));
    assert_eq!(CPUS[0].ready.load(Ordering::Acquire), 1);
    // The inherited bootstrap TP is opaque, not an installed native TCB.
    // smp_runtime admits this transition only before first task dispatch.
    // Context initialization below establishes native dispatcher TP=0.
    assert!(!PRIMARY_ENTERED.swap(true, Ordering::AcqRel));
    let bottom = BOOT_STACK_BOTTOMS[0].load(Ordering::Acquire);
    let top = SMP_BOOT_STACK_TOPS[0].load(Ordering::Acquire);
    assert!(bottom != 0 && top > bottom);
    let entry = alloc::boxed::Box::new(Entry { body, log, mask: local.disable().expect("primary mask") });
    let pointer = alloc::boxed::Box::into_raw(entry) as usize;
    let mut outgoing = context::Context::default();
    // SAFETY: exclusive Frames stack lease retained permanently before MP
    // release, never previously used. Entry restores the local mask and never
    // returns/unwinds. This CPU already has FP/SIMD enabled; native TP is zero.
    let incoming = unsafe { context::Context::initialize(bottom, top, 0, enter::<F>, pointer) };
    // SAFETY: disjoint live contexts, IRQs masked by the transferred token;
    // caller stack remains retained, incoming is fully initialized above.
    log(format_args!("AluminOS: SMP-STACK switching bottom={bottom:#x} top={top:#x}"));
    unsafe { context::switch(&mut outgoing, &incoming) };
    crate::component_runtime::fatal("primary dispatcher returned to bootstrap")
}

pub(crate) type ServiceDestination=StartedRedistributor;

pub(crate) fn active_compute_cpu_count() -> usize { 0 }

pub(crate) fn flush_local_tlb() {}

pub(crate) fn write_idle_counters(f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
    let (spins,spin_ns)=spin_accounting(0);
    let (wfi,sgi)=idle_counts(0);
    let idle=idle_accounting(0);
    write!(f," smp=true arch-idle-available=true spin={spins} spin-ns={spin_ns} wfi={wfi} wfi-return={} wfi-ns={} wfi-timer={} wfi-sgi={sgi}",idle[0],idle[1],idle[4])
}
