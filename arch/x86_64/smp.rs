//! Limine x86 AP admission and terminal per-CPU deadline/IPI gate (ADR0115).
//! Focused gates admit shared mappings and fixed-home schedulers after IRQ proof.
use super::{
    memory::Active,
    runtime::Runtime,
    smp_topology::{Processor, Topology},
};
use core::{
    arch::{asm, global_asm},
    fmt::Write,
    mem::MaybeUninit,
    sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
};
const CAPACITY: usize = super::CPU_CAPACITY;
#[path = "smp_memory.rs"]
mod memory_gate;
#[path = "smp_host.rs"]
mod native;
#[path = "smp_probe.rs"]
pub(super) mod probe;
pub(crate) use native::{Prepared, Running, ServiceDestination, prepare};
pub(crate) use native::{dispatcher_stack, enter_primary, idle, primary_idle, enable_idle_timing, idle_counts, idle_accounting, spin_accounting, SHORT_DEADLINE_SPIN_NS};
const TIMER: u8 = 240;
const IPI: u8 = 241;
#[used]
#[unsafe(link_section = ".requests")]
static MP: limine::request::MpRequest =
    limine::request::MpRequest::new(limine::mp::MP_FLAG_X2APIC);
#[repr(C, align(64))]
struct Cpu {
    timer: AtomicU64,
    ipi: AtomicU64,
    ready: AtomicU64,
    failed: AtomicU64,
    stopped: AtomicU64,
    lapic: AtomicU64,
    x2: AtomicU64,
    apic: AtomicU64,
    irq_sp: AtomicU64,
    tlb_epoch: AtomicU64,
    tlb_ack: AtomicU64,
    root: AtomicU64,
    nmi: AtomicU64,
    linux_scratch_rsp: u64,
    index: AtomicU64,
    nmi_sp: AtomicU64,
    fault_address: AtomicU64,
    fault_pc: AtomicU64,
    fault_count: AtomicU64,
    fault_status: AtomicU64,
    mapping_wait: AtomicU64,
    nmi_wait: AtomicU64,
    irq_base: AtomicU64,
    work_done: AtomicU64,
    service_delivered: [AtomicU64; 64],
    base_reads: AtomicBool,
    linux_entry_sp: AtomicU64,
}
impl Cpu {
    const fn new() -> Self {
        Self {
            timer: AtomicU64::new(0),
            ipi: AtomicU64::new(0),
            ready: AtomicU64::new(0),
            failed: AtomicU64::new(0),
            stopped: AtomicU64::new(0),
            lapic: AtomicU64::new(0),
            x2: AtomicU64::new(0),
            apic: AtomicU64::new(0),
            irq_sp: AtomicU64::new(0),
            tlb_epoch: AtomicU64::new(0),
            tlb_ack: AtomicU64::new(0),
            root: AtomicU64::new(0),
            nmi: AtomicU64::new(0),
            linux_scratch_rsp: 0,
            index: AtomicU64::new(0),
            nmi_sp: AtomicU64::new(0),
            fault_address: AtomicU64::new(0),
            fault_pc: AtomicU64::new(0),
            fault_count: AtomicU64::new(0),
            fault_status: AtomicU64::new(0),
            mapping_wait: AtomicU64::new(0),
            nmi_wait: AtomicU64::new(0),
            irq_base: AtomicU64::new(0),
            work_done: AtomicU64::new(0),
            service_delivered: [const { AtomicU64::new(0) }; 64],
            base_reads: AtomicBool::new(false),
            linux_entry_sp: AtomicU64::new(0),
        }
    }
}
static CPUS: [Cpu; CAPACITY] = [const { Cpu::new() }; CAPACITY];
#[unsafe(no_mangle)]
static X86_SMP_STACKS: [AtomicUsize; CAPACITY] = [const { AtomicUsize::new(0) }; CAPACITY];
static X86_NMI_RANGE: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];
static PREPARED: AtomicBool = AtomicBool::new(false);
static PUBLISHED: AtomicBool = AtomicBool::new(false);
static NMI_PROBE: AtomicBool = AtomicBool::new(false);
static NMI_TURN: AtomicUsize = AtomicUsize::new(0);
static NMI_MASKED: [AtomicBool; CAPACITY] = [const { AtomicBool::new(false) }; CAPACITY];
static TLB_LAZY: [AtomicBool; CAPACITY] = [const { AtomicBool::new(false) }; CAPACITY];
static MEMORY_WORK: AtomicBool = AtomicBool::new(false);
static MEMORY_DONE: [AtomicBool; CAPACITY] = [const { AtomicBool::new(false) }; CAPACITY];
static ALL_ADMITTED: AtomicBool = AtomicBool::new(false);
static PREPARED_COUNT: AtomicUsize = AtomicUsize::new(1);
static STOP: AtomicBool = AtomicBool::new(false);
struct Boot {
    roots: super::transition::SecondaryBoot,
    count: usize,
    lapic: usize,
    physical: u64,
    hz: u64,
    root: u64,
    tlb: &'static super::shootdown::Shootdown,
    maps: Option<&'static super::memory::host::HostMappings>,
    frames: &'static crate::frame_owner::Frames,
    host: Option<&'static crate::acpi_host::BootstrapHost>,
    entry: Option<
        fn(usize, &'static crate::acpi_host::BootstrapHost, &'static crate::frame_owner::Frames),
    >,
    primary_timer: u64,
}
impl Boot {
    fn memory_maps(&self) -> &'static super::memory::host::HostMappings { self.maps.expect("SMP memory diagnostic owner") }
    fn native_primary(&self, cpu: usize) -> bool {
        {
            cpu == 0 && self.host.is_some()
        }
    }
}
static mut BOOT: MaybeUninit<Boot> = MaybeUninit::uninit();
#[repr(C, packed)]
#[derive(Clone, Copy)]
struct Gate {
    low: u16,
    cs: u16,
    ist: u8,
    access: u8,
    mid: u16,
    high: u32,
    zero: u32,
}
impl Gate {
    const ZERO: Self = Self {
        low: 0,
        cs: 0,
        ist: 0,
        access: 0,
        mid: 0,
        high: 0,
        zero: 0,
    };
    fn irq(address: u64, cs: u16) -> Self {
        Self {
            low: address as u16,
            cs,
            ist: 4,
            access: 0x8e,
            mid: (address >> 16) as u16,
            high: (address >> 32) as u32,
            zero: 0,
        }
    }
}
#[repr(C, packed)]
struct Descriptor {
    limit: u16,
    base: u64,
}
#[repr(C, align(4096))]
struct Idt([Gate; 256]);
static mut IDTS: [Idt; CAPACITY] = [const { Idt([Gate::ZERO; 256]) }; CAPACITY];
unsafe extern "C" {
    fn x86_smp_entry(info: &limine::mp::MpInfo) -> !;
    fn x86_smp_timer();
    fn x86_smp_ipi();
    fn x86_smp_spurious();
    fn x86_smp_nmi();
    static x86_smp_service_stubs: [i32; 64];
}
const _: () = {
    assert!(core::mem::size_of::<limine::mp::MpInfo>() == 32);
    assert!(core::mem::offset_of!(Cpu, timer) == 0);
    assert!(core::mem::offset_of!(Cpu, ipi) == 8);
    assert!(core::mem::offset_of!(Cpu, lapic) == 40);
    assert!(core::mem::offset_of!(Cpu, x2) == 48);
    assert!(core::mem::offset_of!(Cpu, irq_sp) == 64);
    assert!(core::mem::offset_of!(Cpu, tlb_epoch) == 72);
    assert!(core::mem::offset_of!(Cpu, tlb_ack) == 80);
    assert!(core::mem::offset_of!(Cpu, root) == 88);
    assert!(core::mem::offset_of!(Cpu, nmi) == 96);
    assert!(core::mem::offset_of!(Cpu, linux_scratch_rsp) == 104);
    assert!(core::mem::offset_of!(Cpu, index) == 112);
    assert!(core::mem::offset_of!(Cpu, nmi_sp) == 120);
    assert!(core::mem::offset_of!(Cpu, fault_address) == 128);
    assert!(core::mem::offset_of!(Cpu, fault_pc) == 136);
    assert!(core::mem::offset_of!(Cpu, fault_count) == 144);
    assert!(core::mem::offset_of!(Cpu, fault_status) == 152);
    assert!(core::mem::offset_of!(Cpu, mapping_wait) == 160);
    assert!(core::mem::offset_of!(Cpu, nmi_wait) == 168);
        assert!(core::mem::offset_of!(Cpu, service_delivered) == 192);
    assert!(core::mem::offset_of!(Cpu, linux_entry_sp) == 712);
};
// No TLS or Rust runs until a private permanent stack is selected. Limine's
// extra_argument is at24 in limine0.6.5; RDI is its genuine retained MpInfo.
// IRQ entry is counter-only, preserves all touched GPRs and uses private IST4.
global_asm!(r#"
.section .text
.global x86_smp_entry
x86_smp_entry:
    cli
    mov rax,[rdi+24]
    test rax,rax
    jz x86_smp_fatal
    cmp rax,{capacity}
    jae x86_smp_fatal
    lea rcx,[rip+X86_SMP_STACKS]
    mov rsp,[rcx+rax*8]
    // Acquire the Release-published permanent stack top before any stack use.
    // Keep the ordering explicit here, as ARM does with LDAR; the later Rust
    // PUBLISHED Acquire cannot authenticate accesses made before Rust entry.
    lfence
    test rsp,rsp
    jz x86_smp_fatal
    and rsp,-16
    xor ebp,ebp
    // Same baseline as the BSP, before the hardfloat Rust ABI is entered.
    mov rax,cr0
    and rax,-13
    mov cr0,rax
    mov rax,cr4
    or rax,576
    mov cr4,rax
    fninit
    sub rsp,16
    mov dword ptr [rsp],0x1f80
    ldmxcsr [rsp]
    add rsp,16
    call x86_smp_main
x86_smp_fatal:
    jmp aluminos_x86_fatal
.global x86_smp_timer
x86_smp_timer:
    push rax
    xor eax,eax
    jmp x86_smp_irq
.global x86_smp_ipi
x86_smp_ipi:
    push rax
    mov eax,8
x86_smp_irq:
    push rcx
    push rdx
    cmp qword ptr [rip+ALUMINOS_WIN64_GS_ACTIVE],0
    jne .Lactive_irq
.macro BODY_irq switched
    // Locked operations are Release publication even in TCG; the Rust readers
    // still Acquire. GS remains CPU-private; FS is reserved for ABI TLS.
    mov rdx,rsp
    mov qword ptr gs:[64],rdx
    lock inc qword ptr gs:[rax]
    cmp eax,8
    jne 7f
    cmp qword ptr gs:[112],0
    jne 7f
    // Vector241 is reserved for CPU0's retained scheduler wake Binding.
    lea rcx,[rip+IRQ_COUNTS]
    lock inc qword ptr [rcx+241*8]
7:  cmp qword ptr gs:[48],0
    je 2f
    mov ecx,0x80b
    xor eax,eax
    xor edx,edx
    wrmsr
    jmp 3f
2:  mov rdx,qword ptr gs:[40]
    mov dword ptr [rdx+0xb0],0
3:  lea rdx,[rsp+24+8*\switched]
    call aluminos_preempt_redirect_x86
    .if \switched
    pop rdx
    test rdx,rdx
    jz 11f
    swapgs
11:
    .endif
    pop rdx
    pop rcx
    pop rax
    iretq
.endm
    BODY_irq 0
.Lactive_irq:
    push rax
    call aluminos_win64_read_teb
    test rax,rax
    jz 10f
    swapgs
10: xchg [rsp],rax
    BODY_irq 1
.altmacro
.macro X86_SERVICE n
x86_smp_service_\n:
    push rax
    mov eax,(160+\n)
    jmp x86_smp_service
.endm
.set service_n,0
.rept 64
X86_SERVICE %service_n
.set service_n,service_n+1
.endr
.balign 4
.global x86_smp_service_stubs
x86_smp_service_stubs:
.macro X86_SERVICE_OFFSET n
    .long x86_smp_service_\n-x86_smp_service_stubs
.endm
.set service_n,0
.rept 64
X86_SERVICE_OFFSET %service_n
.set service_n,service_n+1
.endr
x86_smp_service:
    push rcx
    push rdx
    cmp qword ptr [rip+ALUMINOS_WIN64_GS_ACTIVE],0
    jne .Lactive_service
.macro BODY_service switched
    mov ecx,eax
    sub ecx,160
    lock inc qword ptr gs:[rcx*8+192]
    lea rcx,[rip+IRQ_COUNTS]
    lock inc qword ptr [rcx+rax*8]
    cmp qword ptr gs:[48],0
    je 8f
    mov ecx,0x80b
    xor eax,eax
    xor edx,edx
    wrmsr
    jmp 9f
8:  mov rdx,qword ptr gs:[40]
    mov dword ptr [rdx+0xb0],0
9:  // The completion counter is visible before scheduling, and EOI must
    // precede the interrupt-return tail. As for timer/IPI, keep the complete
    // interrupted state on its task stack; no Rust runs on this IRQ stack.
    lea rdx,[rsp+24+8*\switched]
    call aluminos_preempt_redirect_x86
    .if \switched
    pop rdx
    test rdx,rdx
    jz 11f
    swapgs
11:
    .endif
    pop rdx
    pop rcx
    pop rax
    iretq
.endm
    BODY_service 0
.Lactive_service:
    push rax
    call aluminos_win64_read_teb
    test rax,rax
    jz 10f
    swapgs
10: xchg [rsp],rax
    BODY_service 1
.global x86_smp_spurious
x86_smp_spurious:
    iretq
.global x86_smp_nmi
x86_smp_nmi:
    push rax
    push rcx
    push rdx
    cmp qword ptr [rip+ALUMINOS_WIN64_GS_ACTIVE],0
    jne .Lactive_nmi
.macro BODY_nmi switched
    mov rcx,rsp
    mov qword ptr gs:[120],rcx
    mov rcx,qword ptr gs:[72]
    mov rdx,qword ptr gs:[80]
    test rcx,rcx
    jz .Lnmi_null_request_\@
    test rdx,rdx
    jz .Lnmi_null_ack_\@
    // Acquire request publication. No lock, Rust call, allocation or EOI.
    mov rax,[rcx]
    lfence
    test rax,rax
    jz .Lnmi_zero_epoch_\@
    cmp rax,[rdx]
    je 5f
    mov rcx,cr4
    test ecx,0x20080
    jnz .Lnmi_forbidden_cr4_\@
    mov rcx,cr3
    cmp rcx,qword ptr gs:[88]
    jne .Lnmi_wrong_cr3_\@
    cmp qword ptr gs:[160],0
    je 6f
    lock inc qword ptr gs:[168]
6:
    // PGE/PCIDE are forbidden. When this CPU is exactly 1 epoch behind and the
    // serialized shootdown specifies a small 1..=16 page range, invalidate only
    // those pages via INVLPG instead of discarding the entire TLB with mov cr3.
    mov rcx, [rdx]
    inc rcx
    cmp rcx, rax
    jne .Lnmi_full_cr3_\@
    mov rcx, qword ptr [rip + {nmi_range} + 8]
    test rcx, rcx
    jz .Lnmi_full_cr3_\@
    cmp rcx, 16
    ja .Lnmi_full_cr3_\@
    push rsi
    mov rsi, qword ptr [rip + {nmi_range}]
.Lnmi_invlpg_loop_\@:
    invlpg [rsi]
    add rsi, 4096
    dec rcx
    jnz .Lnmi_invlpg_loop_\@
    pop rsi
    jmp .Lnmi_flushed_\@
.Lnmi_full_cr3_\@:
    mov rcx, qword ptr gs:[88]
    mov cr3, rcx
.Lnmi_flushed_\@:
    // Release ACK only after architectural completion. Explicit fence keeps
    // this backend's contract independent of relying on a relaxed TSO access.
    mfence
    mov [rdx],rax
5:  lock inc qword ptr gs:[96]
    .if \switched
    pop rdx
    test rdx,rdx
    jz 11f
    swapgs
11:
    .endif
    pop rdx
    pop rcx
    pop rax
    iretq
.Lnmi_null_request_\@:
    mov eax,1
    jmp .Lnmi_report_\@
.Lnmi_null_ack_\@:
    mov eax,2
    jmp .Lnmi_report_\@
.Lnmi_zero_epoch_\@:
    mov eax,3
    jmp .Lnmi_report_\@
.Lnmi_forbidden_cr4_\@:
    mov eax,4
    jmp .Lnmi_report_\@
.Lnmi_wrong_cr3_\@:
    mov eax,5
.Lnmi_report_\@:
    .if \switched
    add rsp,8
    .endif
    pop rdx
    pop rcx
    // Restore interrupted RAX and leave the reason immediately below RIP.
    xchg [rsp],rax
    push 2
    jmp aluminos_x86_exception_common
.endm
    BODY_nmi 0
.Lactive_nmi:
    push rax
    call aluminos_win64_read_teb
    test rax,rax
    jz 10f
    swapgs
10: xchg [rsp],rax
    BODY_nmi 1
"#, capacity = const CAPACITY, nmi_range = sym X86_NMI_RANGE);
fn ticks() -> u64 {
    let (lo, hi): (u32, u32);
    // SAFETY: x86 CPL0, architectural TSC feature was admitted by Runtime.
    unsafe {
        asm!("lfence","rdtsc",out("eax")lo,out("edx")hi,options(nostack,preserves_flags));
    }
    (u64::from(hi) << 32) | u64::from(lo)
}
#[track_caller]
fn park_after_failure() -> ! {
    let loc = core::panic::Location::caller();
    crate::boot_journal::record_reason(format_args!("SMP failure at {loc}"));
    super::tco::reset_active_trial();
    super::halt()
}
unsafe fn local_read(cpu: usize, reg: usize) -> u32 {
    if CPUS[cpu].x2.load(Ordering::Acquire) != 0 {
        // SAFETY: local_init validated x2APIC support/mode and register identity.
        unsafe { super::interrupt::read_msr(0x800 + (reg as u32 >> 4)) as u32 }
    } else {
        // SAFETY: admitted permanent UC LAPIC mapping; no remote register access.
        unsafe {
            ((CPUS[cpu].lapic.load(Ordering::Acquire) as usize + reg) as *const u32).read_volatile()
        }
    }
}
unsafe fn local_write(cpu: usize, reg: usize, value: u32) {
    if CPUS[cpu].x2.load(Ordering::Acquire) != 0 {
        // SAFETY: local_init admitted supported writable LAPIC register.
        unsafe {
            super::interrupt::write_msr(0x800 + (reg as u32 >> 4), value.into());
        }
    } else {
        // SAFETY: same exclusively owned local controller, permanent UC mapping.
        unsafe {
            ((CPUS[cpu].lapic.load(Ordering::Acquire) as usize + reg) as *mut u32)
                .write_volatile(value);
        }
    }
}
/// Safety: private stack, owned fault resources and frozen root installed; IF=0.
/// CPU0 terminally transfers its old Runtime's local IRQ/timer programming here.
unsafe fn local_start(cpu: usize, boot: &Boot) -> Result<(), &'static str> {
    super::hwp::configure(cpu);
    CPUS[cpu].lapic.store(boot.lapic as u64, Ordering::Release);
    let features = core::arch::x86_64::__cpuid(1);
    if features.ecx & (1 << 24) == 0
        || core::arch::x86_64::__cpuid(0x8000_0000).eax < 0x8000_0007
        || core::arch::x86_64::__cpuid(0x8000_0007).edx & (1 << 8) == 0
    {
        return Err("local deadline counter capability");
    }
    if super::time::counter_frequency()
        .map_err(|_| "local counter frequency unavailable")?
        != boot.hz
    {
        return Err("local counter frequency mismatch");
    }

    // SAFETY: actual Runtime-proven APIC/MSR support; no competing local owner.
    unsafe {
        if super::interrupt::fast_cpu_identity() {
            if !super::interrupt::has_rdtscp() { return Err("local CPU identity capability"); }
            if cpu != 0 {
                // APs must never inherit the bootstrap foreground identity.
                super::interrupt::write_msr(0xc0000103, 0);
                if super::interrupt::is_foreground_context() { return Err("AP foreground identity"); }
            }
        }
        let base = super::interrupt::read_msr(0x1b);
        if base & 0xffff_ffff_ffff_f000 != boot.physical || base & (1 << 11) == 0 {
            return Err("APIC base");
        }
        if features.ecx & (1 << 21) != 0 {
            super::interrupt::write_msr(0x1b, base | (1 << 10));
            CPUS[cpu].x2.store(1, Ordering::Release);
        } else if base & (1 << 10) != 0 {
            return Err("unsupported APIC mode");
        }
        let expected = CPUS[cpu].apic.load(Ordering::Acquire) as u32;
        let actual = local_read(cpu, 0x20);
        if (if CPUS[cpu].x2.load(Ordering::Acquire) != 0 {
            actual
        } else {
            actual >> 24
        }) != expected
        {
            return Err("APIC identity");
        }
        if !boot.native_primary(cpu) {
            super::interrupt::write_msr(0x6e0, 0);
            for reg in [0x320, 0x330, 0x340, 0x350, 0x360, 0x370] {
                local_write(cpu, reg, 1 << 16);
            }
            local_write(cpu, 0x80, 0);
        }
        // SAFETY: local_start follows the final root transition on each CPU.
        if cpu!=0 {
            CPUS[cpu].base_reads.store(aluminos_scheduler::context::admit_base_reads(), Ordering::Release);
            let _ = aluminos_scheduler::context::admit_xsave();
        }
        // No SWAPGS: all admitted execution is CPL0, no GS-based foreign TLS.
        // Never repurpose FS; ADR0059 retains it for mlibc TCB/context switches.
        if super::interrupt::read_msr(0xc0000100) != 0
            || super::interrupt::read_msr(0xc0000101) != 0
        {
            return Err("unexpected AP FS");
        }
        let base = core::ptr::from_ref(&CPUS[cpu]) as u64;
        if cpu == 0 {
            let range = CPUS.as_slice().as_ptr_range();
            super::win64::ALUMINOS_SMP_CPUS_START.store(range.start as usize, Ordering::Release);
            super::win64::ALUMINOS_SMP_CPUS_END.store(range.end as usize, Ordering::Release);
        }
        super::interrupt::write_msr(0xc0000102, base);
        super::interrupt::write_msr(0xc0000101, base);
        let (epoch, ack) = boot.tlb.slots(cpu);
        CPUS[cpu]
            .tlb_epoch
            .store(epoch as *const AtomicU64 as u64, Ordering::Release);
        CPUS[cpu]
            .tlb_ack
            .store(ack as *const AtomicU64 as u64, Ordering::Release);
        CPUS[cpu].root.store(boot.root, Ordering::Release);
        CPUS[cpu].index.store(cpu as u64, Ordering::Release);
        super::faults::install_shootdown(cpu, x86_smp_nmi as *const () as u64)
            .map_err(|_| "NMI owner")?;
        let mut prior = Descriptor { limit: 0, base: 0 };
        let cs: u16;
        asm!("sidt [{}]","mov {cs:x},cs",in(reg)&mut prior,cs=out(reg)cs,options(nostack,preserves_flags));
        if prior.limit != 4095 {
            return Err("fault IDT extent");
        }
        let table = if boot.native_primary(cpu) {
            // Retain the actual Runtime IDT address and all device stub targets.
            // Only this masked CPU owns it; every IRQ gets its private IST4.
            let table = prior.base as *mut Gate;
            for vector in 32..256 {
                if vector == super::interrupt::FAST_FAIL_VECTOR as usize { continue; }
                (*table.add(vector)).ist = 4;
            }
            table
        } else {
            let table = core::ptr::addr_of_mut!(IDTS)
                .cast::<Idt>()
                .add(cpu)
                .cast::<Gate>();
            core::ptr::copy_nonoverlapping(prior.base as *const Gate, table, 256);
            table
        };
        CPUS[cpu].irq_base.store(table as u64, Ordering::Release);
        let mut nmi = Gate::irq(x86_smp_nmi as *const () as u64, cs);
        nmi.ist = 1;
        table.add(2).write(nmi);
        if !boot.native_primary(cpu) {
            table
                .add(TIMER as usize)
                .write(Gate::irq(x86_smp_timer as *const () as u64, cs));
        } else {
            CPUS[cpu].timer.store(boot.primary_timer, Ordering::Release);
        }
        table
            .add(IPI as usize)
            .write(Gate::irq(x86_smp_ipi as *const () as u64, cs));
        table
            .add(255)
            .write(Gate::irq(x86_smp_spurious as *const () as u64, cs));
        let descriptor = Descriptor {
            limit: 4095,
            base: table as u64,
        };
        asm!("lidt [{}]",in(reg)&descriptor,options(nostack,preserves_flags));
        if !boot.native_primary(cpu) {
            local_write(cpu, 0xf0, 0x100 | 255);
            local_write(cpu, 0x320, u32::from(TIMER) | (2 << 17));
            // Bound every wait by TSC time as well as caller's host watchdog. No TSC
            // offsets or migration are allowed by the pinned deadline launch.
            super::interrupt::write_msr(
                0x6e0,
                if !crate::browser_diagnostics::qualify_cpu_irqs() { 0 } else { ticks().checked_add(boot.hz / 100).ok_or("deadline overflow")? },
            );
        }
        CPUS[cpu].ready.store(1, Ordering::Release);
        CPUS[cpu].linux_entry_sp.store(super::linux_syscall::init_cpu(cpu, cs), Ordering::Release);
        super::irq_local::admit(cpu).map_err(|_| "local token admission")?;
        asm!("sti", options(nostack));
    }
    Ok(())
}
unsafe fn notify(source: usize, target: usize, boot: &Boot) -> Result<(), &'static str> {
    // SAFETY: same authenticated ICR ownership and destination contract.
    unsafe { send(source, target, u32::from(IPI), boot) }
}
unsafe fn send(
    source: usize,
    target: usize,
    command: u32,
    boot: &Boot,
) -> Result<(), &'static str> {
    let apic = CPUS[target].apic.load(Ordering::Acquire);
    // SAFETY: authenticated admitted destination; serialized source CPU ICR.
    unsafe {
        if CPUS[source].x2.load(Ordering::Acquire) != 0 {
            super::interrupt::write_msr(0x830, (apic << 32) | u64::from(command));
        } else {
            if apic >= 255 {
                return Err("xAPIC destination");
            }
            let start = ticks();
            while local_read(source, 0x300) & (1 << 12) != 0 {
                if ticks().wrapping_sub(start) > boot.hz {
                    return Err("ICR timeout");
                }
                core::hint::spin_loop();
            }
            local_write(source, 0x310, (apic as u32) << 24);
            local_write(source, 0x300, command);
        }
    }
    Ok(())
}
#[unsafe(no_mangle)]
unsafe extern "C" fn x86_smp_main(info: &limine::mp::MpInfo) -> ! {
    let cpu = info.extra_argument() as usize;
    if !PUBLISHED.load(Ordering::Acquire) || cpu == 0 || cpu >= CAPACITY {
        park_after_failure();
    }
    // SAFETY: Release publication precedes Limine handoff; BOOT immutable forever.
    let boot = unsafe { (&*core::ptr::addr_of!(BOOT)).assume_init_ref() };
    if cpu >= boot.count || u64::from(info.lapic_id) != CPUS[cpu].apic.load(Ordering::Acquire) {
        park_after_failure();
    }
    // SAFETY: topology-authenticated index; private stack, retained image/fault
    // storage in both roots. No CPU mutates the shared root during admission.
    let result = unsafe { super::faults::install_cpu(cpu) }
        .map_err(|_| "AP fault install")
        .and_then(|faults| unsafe {
            boot.roots.enter(&faults).map_err(|e| {
                crate::boot_console::try_journal_line(format_args!("AluminOS: AP cpu={cpu} root-enter={e:?}"));
                "AP root admission"
            })
        })
        .and_then(|()| unsafe { local_start(cpu, boot) });
    if let Err(err) = result {
        crate::boot_console::try_journal_line(format_args!("AluminOS: AP cpu={cpu} failed={err}"));
        CPUS[cpu].failed.store(1, Ordering::Release);
        super::halt()
    }
    if let Some(host) = boot.host {
        while !native::work_started() {
            core::hint::spin_loop();
        }
        (boot.entry.expect("native AP entry"))(cpu, host, boot.frames);
        CPUS[cpu].work_done.store(1, Ordering::Release);
    }
    loop {
        // STI's interrupt shadow makes check/STI/HLT atomic with respect to a
        // pending maskable IPI; an already serviced wake is rechecked masked.
        unsafe {
            asm!("cli", options(nostack));
        }
        if NMI_PROBE.load(Ordering::Acquire) {
            NMI_MASKED[cpu].store(true, Ordering::Release);
            while NMI_PROBE.load(Ordering::Acquire) {
                if NMI_TURN.load(Ordering::Acquire) == cpu {
                    flush_cpu(cpu, boot, 0, 0, u64::MAX);
                    NMI_TURN.store(cpu + 1, Ordering::Release);
                }
                core::hint::spin_loop();
            }
        }
        if MEMORY_WORK.load(Ordering::Acquire) && !MEMORY_DONE[cpu].load(Ordering::Acquire) {
            memory_gate::run(cpu, boot);
            MEMORY_DONE[cpu].store(true, Ordering::Release);
        }
        if super::smp_scheduler::started() && !super::smp_scheduler::cpu_finished(cpu) {
            // The scheduler owns its idle mask/deadline; initial dispatcher IF=1.
            unsafe {
                asm!("sti", options(nostack));
            }
            super::smp_scheduler::run(cpu, boot.frames);
            unsafe {
                asm!("cli", options(nostack));
            }
        }
        if STOP.load(Ordering::Acquire) {
            break;
        }
        unsafe {
            asm!("sti", "hlt", options(nostack));
        }
    }
    // SAFETY: terminal local shutdown; keep every stack/root/descriptor retained.
    unsafe {
        super::interrupt::write_msr(0x6e0, 0);
    }
    CPUS[cpu].stopped.store(1, Ordering::Release);
    super::halt()
}
/// Terminal bring-up gate through the same shared kernel entry as ARM.
/// # Safety
/// Authentic retained Active/Runtime/ACPI/Frames before Host/foreign admission.
/// No previous AP release. This operation revokes further Runtime/Active use;
/// roots stay frozen until every CPU joins. Thereafter only the consumed common
/// mapping owner may mutate them through completed shootdowns. Errors are
/// terminal: every root, stack, descriptor and backing lease stays retained.
pub unsafe fn exercise(
    active: &'static mut Active,
    runtime: &Runtime,
    acpi: &aluminos_acpi::Acpi,
    frames: &'static crate::frame_owner::Frames,
    out: &mut impl Write,
) -> Result<(), &'static str> {
    if PREPARED.swap(true, Ordering::AcqRel) {
        return Err("SMP repeated");
    }
    let response = MP.response().ok_or("Limine MP response")?;
    let mp = response.cpus();
    if mp.len() != 4 {
        return Err("stage1 requires four CPUs");
    }
    let madt = aluminos_acpi::interrupts::Madt::parse(acpi.madt()).map_err(|_| "MADT")?;
    let processors: alloc::vec::Vec<_> = mp
        .iter()
        .map(|cpu| Processor {
            uid: cpu.processor_id,
            apic: cpu.lapic_id,
        })
        .collect();
    let topology = Topology::reconcile(response.bsp_lapic_id, &processors, madt.entries())
        .map_err(|_| "Limine/MADT topology")?;
    let (lapic, physical) = runtime
        .secondary_lapic_region()
        .map_err(|_| "LAPIC mapping")?;
    let roots = active.secondary_boot()?;
    let root = active.roots()[0];
    // SAFETY: consume authentic unique Active before AP release; root mutation
    // remains closed until every CPU joins and NMI retirement is qualified.
    let maps = if crate::browser_diagnostics::selected() == crate::browser_diagnostics::Diagnostic::SmpMemory {
        Some(&*alloc::boxed::Box::leak(alloc::boxed::Box::new(unsafe {
            super::memory::host::HostMappings::new(active, runtime, frames)
        }?)))
    } else {None};
    let boot = Boot {
        roots,
        count: mp.len(),
        lapic,
        physical,
        hz: runtime.frequency_hz(),
        root,
        primary_timer: runtime.timer_count(),
        host: None,
        entry: None,
        tlb: alloc::boxed::Box::leak(alloc::boxed::Box::new(super::shootdown::Shootdown::new(
            mp.len(),
        ))),
        maps,
        frames,
    };
    let mut ordered = [None; CAPACITY];
    for (cpu, processor) in topology.cpus().iter().enumerate() {
        ordered[cpu] = mp
            .iter()
            .copied()
            .find(|info| info.lapic_id == processor.apic);
        CPUS[cpu]
            .apic
            .store(processor.apic.into(), Ordering::Release);
        if cpu != 0 {
            let mut pages = frames
                .allocate(
                    if crate::browser_diagnostics::selected() == crate::browser_diagnostics::Diagnostic::SmpMemory || matches!(crate::browser_diagnostics::selected(), crate::browser_diagnostics::Diagnostic::SmpScheduler | crate::browser_diagnostics::Diagnostic::SmpPersonality) {
                        256
                    } else {
                        16
                    },
                    1,
                )
                .map_err(|_| "AP stack allocation")?;
            let bytes = pages.as_bytes_mut();
            X86_SMP_STACKS[cpu].store(bytes.as_mut_ptr() as usize + bytes.len(), Ordering::Release);
            core::mem::forget(pages);
        }
    }
    writeln!(out, "AluminOS: SMP BEGIN cpus={}", boot.count).map_err(|_| "console")?;
    // SAFETY: single writer, immutable before Release; owner lives to guest exit.
    unsafe {
        core::ptr::addr_of_mut!(BOOT).write(MaybeUninit::new(boot));
    }
    PREPARED_COUNT.store(topology.cpus().len(), Ordering::Release);
    PUBLISHED.store(true, Ordering::Release);
    // SAFETY: immutable initialized state; no Rust mutable reference can survive.
    let boot = unsafe { (&*core::ptr::addr_of!(BOOT)).assume_init_ref() };
    for info in ordered[1..boot.count].iter().flatten() {
        let cpu = topology
            .cpus()
            .iter()
            .position(|p| p.apic == info.lapic_id)
            .ok_or("AP identity")?;
        // SAFETY: true Limine descriptor, permanent private stack, frozen root.
        info.bootstrap(x86_smp_entry, cpu as u64);
    }
    // SAFETY: terminal exclusive transfer from primary Runtime, whose devices
    // are still masked; CPU0 retains its actual owned GDT/TSS/IST stacks.
    unsafe { local_start(0, boot) }?;
    let start = ticks();
    while CPUS[..boot.count]
        .iter()
        .any(|cpu| cpu.ready.load(Ordering::Acquire) == 0)
    {
        if CPUS[..boot.count]
            .iter()
            .any(|cpu| cpu.failed.load(Ordering::Acquire) != 0)
        {
            return Err("AP entry failed");
        }
        if ticks().wrapping_sub(start) > boot.hz * 10 {
            return Err("AP entry timeout");
        }
        core::hint::spin_loop();
    }
    for cpu in 0..boot.count {
        unsafe { notify(0, cpu, boot) }?;
    }
    let start = ticks();
    while CPUS[..boot.count]
        .iter()
        .any(|cpu| cpu.timer.load(Ordering::Acquire) == 0 || cpu.ipi.load(Ordering::Acquire) == 0)
    {
        if ticks().wrapping_sub(start) > boot.hz * 10 {
            return Err("per-CPU IRQ timeout");
        }
        core::hint::spin_loop();
    }
    ALL_ADMITTED.store(true, Ordering::Release);
    // All destinations deliberately retain IF=0 while every home initiates an
    // epoch. This must work without taking a mapping/service lock in the NMI.
    unsafe {
        asm!("cli", options(nostack));
    }
    NMI_PROBE.store(true, Ordering::Release);
    for cpu in 1..boot.count {
        unsafe { notify(0, cpu, boot) }?;
    }
    let start = ticks();
    while NMI_MASKED[1..boot.count]
        .iter()
        .any(|flag| !flag.load(Ordering::Acquire))
    {
        if ticks().wrapping_sub(start) > boot.hz * 10 {
            return Err("masked NMI rendezvous");
        }
        core::hint::spin_loop();
    }
    flush_cpu(0, boot, 0, 0, u64::MAX);
    NMI_TURN.store(1, Ordering::Release);
    let start = ticks();
    while NMI_TURN.load(Ordering::Acquire) != boot.count {
        if ticks().wrapping_sub(start) > boot.hz * 20 {
            return Err("masked shootdown turn timeout");
        }
        core::hint::spin_loop();
    }
    let start = ticks();
    while CPUS[..boot.count]
        .iter()
        .any(|cpu| cpu.nmi.load(Ordering::Acquire) < (boot.count - 1) as u64)
    {
        if ticks().wrapping_sub(start) > boot.hz * 5 {
            return Err("NMI completion counter timeout");
        }
        core::hint::spin_loop();
    }
    for cpu in 0..boot.count {
        if CPUS[cpu].nmi.load(Ordering::Acquire) < (boot.count - 1) as u64
            || !super::faults::nmi_stack_contains(cpu, CPUS[cpu].nmi_sp.load(Ordering::Acquire))
        {
            return Err("NMI shootdown/IST proof");
        }
        writeln!(
            out,
            "AluminOS: X86-TLB CPU id={cpu} nmi={} epochs={} masked=true nmi-stack=private",
            CPUS[cpu].nmi.load(Ordering::Acquire),
            boot.count
        )
        .map_err(|_| "console")?;
    }
    writeln!(
        out,
        "AluminOS: X86-TLB PASS cpus={} epochs={} initiators=all masked=true",
        boot.count, boot.count
    )
    .map_err(|_| "console")?;
    NMI_PROBE.store(false, Ordering::Release);
    unsafe {
        asm!("sti", options(nostack));
    }
    if crate::browser_diagnostics::selected() == crate::browser_diagnostics::Diagnostic::SmpMemory {
        memory_gate::initialize(boot);
        MEMORY_WORK.store(true, Ordering::Release);
        for cpu in 1..boot.count {
            unsafe { notify(0, cpu, boot) }?;
        }
        memory_gate::run(0, boot);
        MEMORY_DONE[0].store(true, Ordering::Release);
        let start = ticks();
        while MEMORY_DONE[..boot.count]
            .iter()
            .any(|done| !done.load(Ordering::Acquire))
        {
            if ticks().wrapping_sub(start) > boot.hz * 300 {
                return Err("memory work completion timeout");
            }
            core::hint::spin_loop();
        }
    }
    if matches!(crate::browser_diagnostics::selected(), crate::browser_diagnostics::Diagnostic::SmpScheduler | crate::browser_diagnostics::Diagnostic::SmpPersonality) {
        super::smp_scheduler::initialize(boot.frames)?;
        for cpu in 1..boot.count {
            unsafe { notify(0, cpu, boot) }?;
        }
        super::smp_scheduler::run(0, boot.frames);
        let start = ticks();
        while !super::smp_scheduler::finished() {
            if ticks().wrapping_sub(start) > boot.hz * 600 {
                return Err("scheduler completion timeout");
            }
            core::hint::spin_loop();
        }
    }
    STOP.store(true, Ordering::Release);
    for cpu in 1..boot.count {
        unsafe { notify(0, cpu, boot) }?;
    }
    let start = ticks();
    while CPUS[1..boot.count]
        .iter()
        .any(|cpu| cpu.stopped.load(Ordering::Acquire) == 0)
    {
        if ticks().wrapping_sub(start) > boot.hz * 10 {
            return Err("AP stop timeout");
        }
        core::hint::spin_loop();
    }
    // SAFETY: no more local deadlines; terminal exit follows, never old Runtime.
    unsafe {
        asm!("cli", options(nostack));
        super::interrupt::write_msr(0x6e0, 0);
    }
    for cpu in 0..boot.count {
        if !super::faults::irq_stack_contains(cpu, CPUS[cpu].irq_sp.load(Ordering::Acquire)) {
            return Err("IRQ outside private IST");
        }
        writeln!(
            out,
            "AluminOS: X86-SMP CPU id={cpu} apic={} timer={} ipi={} mode={} irq-stack=private",
            CPUS[cpu].apic.load(Ordering::Acquire),
            CPUS[cpu].timer.load(Ordering::Acquire),
            CPUS[cpu].ipi.load(Ordering::Acquire),
            if CPUS[cpu].x2.load(Ordering::Acquire) == 0 {
                "xapic"
            } else {
                "x2apic"
            }
        )
        .map_err(|_| "console")?;
    }
    for cpu in 0..boot.count {
        writeln!(
            out,
            "AluminOS: SMP CPU id={cpu} online=true timer=true sgi=true"
        )
        .map_err(|_| "console")?;
    }
    writeln!(out, "AluminOS: SMP PASS cpus={}", boot.count).map_err(|_| "console")?;
    if crate::browser_diagnostics::selected() == crate::browser_diagnostics::Diagnostic::SmpMemory { memory_gate::report(boot, out)?; }
    if matches!(crate::browser_diagnostics::selected(), crate::browser_diagnostics::Diagnostic::SmpScheduler | crate::browser_diagnostics::Diagnostic::SmpPersonality) { super::smp_scheduler::finish(boot.frames, out)?; }
    Ok(())
}

pub(crate) fn current_cpu_index() -> Option<usize> {
    if !PUBLISHED.load(Ordering::Acquire) {
        return Some(0);
    }
    // SAFETY: admitted CPL0 MSR; only compare numeric addresses, no dereference.
    let address = unsafe { aluminos_scheduler::context::base_read::<true>() as u64 };
    let base = CPUS.as_ptr() as u64;
    let stride = core::mem::size_of::<Cpu>() as u64;
    let offset = address.checked_sub(base)?;
    if offset % stride != 0 {
        return None;
    }
    let index = (offset / stride) as usize;
    (index < CAPACITY && CPUS[index].ready.load(Ordering::Acquire) != 0).then_some(index)
}
fn flush_cpu(cpu: usize, boot: &Boot, range_start: u64, range_pages: u64, target_mask: u64) {
    struct Backend<'a> {
        cpu: usize,
        boot: &'a Boot,
        start: u64,
        range_start: u64,
        range_pages: u64,
    }
    impl Backend<'_> {
        fn flush_local(&self, cpu: usize, allow_range: bool) {
            if cpu != self.cpu || current_cpu_index() != Some(cpu) {
                park_after_failure();
            }
            // SAFETY: same admitted root, PGE/PCIDE excluded at admission and
            // retained unchanged. For small 4 KiB ranges on an already caught-up
            // CPU, INVLPG invalidates every modified canonical page without
            // discarding unrelated TLB entries.
            unsafe {
                if allow_range && self.range_pages > 0 && self.range_pages <= 32 {
                    for i in 0..self.range_pages {
                        let addr = self.range_start.wrapping_add(i.wrapping_mul(4096));
                        asm!("invlpg [{}]", in(reg) addr, options(nostack, preserves_flags));
                    }
                } else {
                    asm!("mov cr3, {}", in(reg) self.boot.root, options(nostack, preserves_flags));
                }
            }
        }
    }
    impl super::shootdown::Backend for Backend<'_> {
        fn invalidate_local(&self, cpu: usize) {
            self.flush_local(cpu, false);
        }
        fn invalidate_local_range(&self, cpu: usize) {
            self.flush_local(cpu, true);
        }
        fn notify(&self, cpu: usize) {
            // SAFETY: source owns ICR, target belongs to the immutable ready set.
            if unsafe { send(self.cpu, cpu, (4 << 8) | (1 << 14), self.boot) }.is_err() {
                self.fatal("NMI ICR timeout");
            }
        }
        fn is_lazy(&self, cpu: usize) -> bool {
            TLB_LAZY[cpu].load(Ordering::SeqCst)
        }
        fn poll(&self) {
            if ticks().wrapping_sub(self.start) > self.boot.hz * 5 {
                self.fatal("shootdown deadline");
            }
            core::hint::spin_loop();
        }
        fn fatal(&self, reason: &'static str) -> ! {
            crate::boot_journal::record_reason(format_args!("TLB shootdown: {reason}"));
            CPUS[self.cpu].failed.store(100, Ordering::Release);
            park_after_failure()
        }
    }
    let nmi_pages = if range_pages > 0 && range_pages <= 16 {
        range_pages
    } else {
        0
    };
    X86_NMI_RANGE[0].store(range_start, Ordering::Release);
    X86_NMI_RANGE[1].store(nmi_pages, Ordering::Release);
    boot.tlb.flush_masked(
        cpu,
        target_mask,
        100_000_000,
        &Backend {
            cpu,
            boot,
            start: ticks(),
            range_start,
            range_pages,
        },
    );
}

pub(crate) fn flush_local_tlb() {
    if let Some(cpu) = current_cpu_index() {
        let root = CPUS[cpu].root.load(Ordering::Acquire);
        if root != 0 {
            // SAFETY: authenticated current CPU reloading its own immutable admitted CR3 root.
            unsafe {
                asm!("mov cr3, {}", in(reg) root, options(nostack, preserves_flags));
            }
        }
    }
}

pub(crate) fn before_host_release()->bool { !PUBLISHED.load(Ordering::Acquire) }
pub(crate) fn mappings_active() -> bool {
    ALL_ADMITTED.load(Ordering::Acquire)
}
pub(crate) struct MappingGuard {
    cpu: usize,
    _mask: super::runtime::LocalMask,
}
impl MappingGuard {
    pub(crate) fn enter() -> Result<Self, &'static str> {
        if !mappings_active() {
            return Err("SMP mapping admission closed");
        }
        // Mask local IRQs FIRST so preemptive migration cannot move this task
        // between resolving `current_cpu_index()` and verifying IDT/CR3.
        let mask = super::runtime::LocalMask::new();
        let cpu = current_cpu_index().ok_or("mapping CPU identity")?;
        let mut prior = Descriptor { base: 0, limit: 0 };
        let root: u64;
        // SAFETY: authenticated current CPU with local IRQs masked; capture its vectors/root only.
        unsafe {
            asm!("sidt [{prior}]","mov {root},cr3",
            prior=in(reg)&mut prior,root=out(reg)root);
        }
        let expected = CPUS[cpu].irq_base.load(Ordering::Acquire);
        if prior.base != expected
            || prior.limit != 4095
            || CPUS[cpu].root.load(Ordering::Acquire) != root
        {
            park_after_failure();
        }
        let (base, limit) =
            super::faults::mapping_vectors(cpu).map_err(|_| "mapping fault vectors")?;
        let descriptor = Descriptor { base, limit };
        // SAFETY: own admitted permanent fatal/NMI vectors; no root/stack move.
        unsafe {
            asm!("lidt [{}]",in(reg)&descriptor,options(nostack,preserves_flags));
        }
        if super::faults::verify_mapping_cpu(cpu).is_err() {
            park_after_failure();
        }
        Ok(Self { cpu, _mask: mask })
    }
}
impl Drop for MappingGuard {
    fn drop(&mut self) {
        if current_cpu_index() != Some(self.cpu)
            || super::faults::verify_mapping_cpu(self.cpu).is_err()
        {
            park_after_failure();
        }
        let descriptor = Descriptor {
            limit: 4095,
            base: CPUS[self.cpu].irq_base.load(Ordering::Acquire),
        };
        // SAFETY: restore only this CPU's known IRQ vectors after table lock
        // release. `_mask` drops after `Drop::drop` returns, restoring IF only
        // once IRQ vectors are back in place.
        unsafe {
            asm!("lidt [{}]",in(reg)&descriptor,options(nostack,preserves_flags));
        }
    }
}
/// Safety: caller owns the serialized verified publication boundary; root is
/// the permanently shared admitted root, non-global and PCIDE disabled.
pub(crate) unsafe fn invalidate_range_masked(
    root: u64,
    start: u64,
    page_count: u64,
    target_mask: u64,
) {
    if !mappings_active() {
        park_after_failure();
    }
    // SAFETY: immutable BOOT initialized before Release admission.
    let boot = unsafe { (&*core::ptr::addr_of!(BOOT)).assume_init_ref() };
    if boot.root != root {
        park_after_failure();
    }
    let cpu = current_cpu_index().unwrap_or_else(|| park_after_failure());
    flush_cpu(cpu, boot, start, page_count, target_mask);
}

pub(crate) fn mapping_event(acquired: bool) {
    if !MEMORY_WORK.load(Ordering::Acquire) {
        return;
    }
    let cpu = current_cpu_index().unwrap_or_else(|| park_after_failure());
    CPUS[cpu]
        .mapping_wait
        .store(u64::from(!acquired), Ordering::Release);
    memory_gate::lock_event(cpu, acquired);
}

/// Numeric check only, before a local IRQ token grants mask authority.
pub(crate) fn irq_vector_current(cpu: usize) -> bool {
    if current_cpu_index() != Some(cpu) || cpu >= CAPACITY {
        return false;
    }
    let mut descriptor = Descriptor { limit: 0, base: 0 };
    // SAFETY: CPL0 observation of the current CPU's permanent descriptor table.
    unsafe {
        asm!("sidt [{}]",in(reg)&mut descriptor,options(nostack,preserves_flags));
    }
    descriptor.limit == 4095 && descriptor.base == CPUS[cpu].irq_base.load(Ordering::Acquire)
}
pub(crate) fn counter_frequency() -> Option<u64> {
    current_cpu_index()?;
    counter_frequency_raw()
}
pub(crate) fn counter_frequency_raw() -> Option<u64> {
    if !ALL_ADMITTED.load(Ordering::Acquire) {
        return None;
    }
    // SAFETY: immutable Boot was Release-published before any CPU was admitted.
    Some(unsafe { (&*core::ptr::addr_of!(BOOT)).assume_init_ref() }.hz)
}
pub(crate) fn counter_ticks() -> u64 {
    ticks()
}
pub(crate) fn notify_cpu(target: usize) {
    // SAFETY: all destinations joined the permanent shared root/IRQ admission;
    // only the current CPU writes its ICR. No lock, allocation or callback.
    let boot = unsafe { (&*core::ptr::addr_of!(BOOT)).assume_init_ref() };
    if !ALL_ADMITTED.load(Ordering::Acquire) || target >= boot.count {
        park_after_failure();
    }
    if native::wake_mwait(target) {
        return;
    }
    super::runtime::with_local_interrupts_masked(|| {
        let source = current_cpu_index().expect("notification source CPU");
        if unsafe { notify(source, target, boot) }.is_err() {
            park_after_failure();
        }
    });
}
pub(crate) fn irq_counts(cpu: usize) -> (u64, u64) {
    (
        CPUS[cpu].timer.load(Ordering::Acquire),
        CPUS[cpu].ipi.load(Ordering::Acquire),
    )
}
pub(crate) fn diag_smp() -> (u64, u64) {
    let mut lazy = 0u64;
    let mut timers = 0u64;
    for cpu in 0..CAPACITY {
        if TLB_LAZY[cpu].load(Ordering::Relaxed) {
            lazy |= 1u64 << cpu;
        }
        timers = timers.wrapping_add(CPUS[cpu].timer.load(Ordering::Relaxed));
    }
    (lazy, timers)
}
pub(super) fn active_l3_cpu_count_excluding(idle_cpu: Option<usize>) -> usize {
    let total = cpu_count().min(CAPACITY);
    let mut active = 0usize;
    for cpu in 0..total {
        if Some(cpu) != idle_cpu
            && super::hwp::performance_tier(cpu) >= 2
            && !TLB_LAZY[cpu].load(Ordering::Relaxed)
        {
            active += 1;
        }
    }
    active
}
pub(super) fn active_l3_cpu_count() -> usize {
    active_l3_cpu_count_excluding(None)
}
pub(crate) fn active_compute_cpu_count() -> usize {
    active_l3_cpu_count()
}
pub(crate) fn arm_local_deadline(target: u64) {
    let cpu = current_cpu_index().expect("deadline CPU");
    assert!(irq_vector_current(cpu));
    // SAFETY: terminal admission transferred this CPU's exclusive deadline MSR;
    // caller holds its authentic IRQ token through epoch check/program/STI-HLT.
    unsafe {
        asm!("mfence", options(nostack, preserves_flags));
        super::interrupt::write_msr(0x6e0, target.max(1));
    }
}
pub(crate) fn scheduler_deadline(deadline:Option<u64>)->Result<(), &'static str> {
    let cpu=current_cpu_index().ok_or("scheduler CPU")?;
    if cpu==0 || !irq_vector_current(cpu) || super::runtime::host_mask_depth()==0 {
        return Err("scheduler timer admission");
    }
    let ticks=deadline.map(|ns|aluminos_platform::ns_to_ticks(ns,counter_frequency().ok_or("counter")?)
        .map_err(|_|"deadline range")).transpose()?.unwrap_or(0);
    // SAFETY: admitted AP owns this compare; its Host mask excludes both the
    // IRQ tail and idle programming. Zero cancels, nonzero arms the real timer.
    unsafe {asm!("mfence",options(nostack,preserves_flags));super::interrupt::write_msr(0x6e0,ticks);}
    Ok(())
}

/// Prepared topology count only; no per-CPU execution authority is returned.
pub(crate) fn cpu_count() -> usize {
    PREPARED_COUNT.load(Ordering::Acquire)
}

/// Permanent read-only receipt for a real destination-specific LAPIC MSI route.
#[derive(Clone, Copy)]
pub(crate) struct ServiceIrq {
    home: usize,
    binding: &'static aluminos_platform::Binding,
}
impl ServiceIrq {
    pub(crate) fn source(&self)->aluminos_platform::IrqSource {self.binding.source()}
    pub(crate) fn home(self) -> usize {
        self.home
    }
    pub(crate) fn id(self) -> u32 {
        self.binding.id()
    }
    pub(crate) fn count(self) -> u64 {
        self.binding.count()
    }
    pub(crate) fn delivered(self) -> u64 {
        CPUS[self.home].service_delivered[(self.id() - 160) as usize].load(Ordering::Acquire)
    }
    pub(crate) fn observe(self) -> aluminos_platform::IrqObservation {
        self.binding.observe()
    }
}
pub(crate) fn install_service_msi(
    home: usize,
    binding: &'static aluminos_platform::Binding,
) -> Result<ServiceIrq, &'static str> {
    native::destination_including_primary(home)?;
    if !(160..224).contains(&binding.id()) {
        return Err("service vector range");
    }
    let index = (binding.id() - 160) as usize;
    // SAFETY: genuine reserved binding, source still MSI-X masked and target
    // private IDT admitted. No device can deliver this vector until return and
    // subsequent source table programming/readback; handlers never enter Rust.
    unsafe {
        let table = CPUS[home].irq_base.load(Ordering::Acquire) as *mut Gate;
        let cs = (*table.add(TIMER as usize)).cs;
        let base = core::ptr::addr_of!(x86_smp_service_stubs).cast::<i32>();
        let address = (base as *const u8).offset(base.add(index).read() as isize) as u64;
        table
            .add(binding.id() as usize)
            .write(Gate::irq(address, cs));
        asm!("mfence", options(nostack, preserves_flags));
    }
    Ok(ServiceIrq { home, binding })
}

pub(crate) fn native_destination(home: usize) -> Result<ServiceDestination, &'static str> {
    native::destination(home)
}

pub(crate) fn write_idle_counters(f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
    let (halts, ipis) = idle_counts(0);
    let [returns, elapsed, _, _, timers] = idle_accounting(0);
    write!(f, " smp=true arch-idle-available=true hlt={halts} hlt-return={returns} hlt-ns={elapsed} hlt-timer={timers} hlt-ipi={ipis}")
}
