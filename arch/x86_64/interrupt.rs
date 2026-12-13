//! Primary LAPIC (CPUID-selected xAPIC/x2APIC) and retained IOAPIC ownership.
//! See INTERRUPTS.md for installation and native SMP handoff contracts.
use aluminos_platform::{Error, MsiMessage, Polarity, Trigger};
#[cfg(not(test))]
#[path="preemption.rs"]
pub mod preemption;
pub fn foreground_context_matches(installed_cpu: usize, current_cpu: usize, irq_depth: usize) -> bool {
    installed_cpu < 255 && installed_cpu == current_cpu && irq_depth == 0
}
// IA32_TSC_AUX is owned by interrupt installation and SMP local admission.
const FOREGROUND_AUX_PREFIX: u32 = 0xa110_0000;
pub fn foreground_aux_matches(installed_cpu: usize, aux: u32, irq_depth: usize) -> bool {
    installed_cpu < 255 && aux == (FOREGROUND_AUX_PREFIX | installed_cpu as u32) && irq_depth == 0
}
/// Numeric LAPIC admission; no register or mapping authority is constructed.
pub(crate) fn lapic_mode(x2_supported:bool,base:u64,physical:u64)->Result<bool,Error>{
    if base&(1<<11)==0||base&0xffff_ffff_ffff_f000!=physical||base&(1<<10)!=0&&!x2_supported{return Err(Error::Unsupported);}
    Ok(x2_supported)
}
/// IOAPIC and direct MSI routing in this closed board require an eight-bit
/// physical destination. Full-width x2APIC IDs remain supported for IPIs.
pub(crate) fn bootstrap_destination(raw:u32,x2:bool)->Result<u8,Error>{
    let id=if x2{raw}else{raw>>24};
    let id=u8::try_from(id).map_err(|_|Error::Unsupported)?;
    if id==255{Err(Error::Unsupported)}else{Ok(id)}
}
/// INT 29h is a synchronous Win64 fail-fast trap on every admitted CPU.
/// It must never be acknowledged or masked as a physical IRQ.
pub(crate) const FAST_FAIL_VECTOR: u32 = 0x29;
const IOAPIC_BASE: u32 = 32;
const MAX_PINS: u32 = 120;

fn ioapic_vector(pin: u32) -> u32 {
    let v = IOAPIC_BASE + pin;
    v + u32::from(v >= FAST_FAIL_VECTOR)
}

fn ioapic_pin(vector: u32, pins: u32) -> Option<u32> {
    if vector == FAST_FAIL_VECTOR { return None; }
    let offset = vector.checked_sub(IOAPIC_BASE)?;
    let pin = offset - u32::from(vector > FAST_FAIL_VECTOR);
    (pin < pins).then_some(pin)
}

pub fn msi_message(destination: u8, vector: u8) -> Result<MsiMessage, Error> {
    if !(32..=254).contains(&vector) || u32::from(vector) == FAST_FAIL_VECTOR {
        return Err(Error::InvalidInterrupt);
    }
    Ok(MsiMessage {
        address: 0xfee0_0000 | ((destination as u64) << 12),
        data: vector as u32,
    })
}
pub fn ioapic_redirection(vector: u8, trigger: Trigger, polarity: Polarity, masked: bool) -> u32 {
    vector as u32
        | if trigger == Trigger::Level {
            1 << 15
        } else {
            0
        }
        | if polarity == Polarity::Low {
            1 << 13
        } else {
            0
        }
        | if masked { 1 << 16 } else { 0 }
}

#[cfg(not(test))]
mod hardware {
    use super::*;
    use aluminos_platform::{Binding, InterruptController, OrderingBackend};
    use core::{
        arch::{asm, global_asm},
        mem::ManuallyDrop,
        sync::atomic::{AtomicBool, AtomicUsize, Ordering},
    };
    const TIMER: u32 = 240;
    const SPURIOUS: u32 = 255;
    static CLAIMED: AtomicBool = AtomicBool::new(false);
    static FAST_CPU_IDENTITY: AtomicBool = AtomicBool::new(false);
    static FOREGROUND_CPU: AtomicUsize = AtomicUsize::new(usize::MAX);
    #[unsafe(no_mangle)]
    static ALUMINOS_IRQ_DEPTH: AtomicUsize = AtomicUsize::new(0);
    pub(crate) fn has_rdtscp() -> bool {
        core::arch::x86_64::__cpuid(0x8000_0000).eax >= 0x8000_0001
            && core::arch::x86_64::__cpuid(0x8000_0001).edx & (1 << 27) != 0
    }
    pub(crate) fn fast_cpu_identity() -> bool { FAST_CPU_IDENTITY.load(Ordering::Acquire) }
    /// Published only by successful controller installation. Fatal exceptions
    /// never resume into callers; ordinary IRQ entry tracks its actual extent.
    pub fn is_foreground_context() -> bool {
        let installed = FOREGROUND_CPU.load(Ordering::Acquire);
        if installed >= 255 { return false; }
        if fast_cpu_identity() {
            let mut aux = 0;
            // SAFETY: controller installation admitted RDTSCP and reserved
            // IA32_TSC_AUX on the owner. SMP admission clears it on every AP
            // before publishing that CPU; foreign TLS only uses FS_BASE.
            unsafe { core::arch::x86_64::__rdtscp(&mut aux); }
            foreground_aux_matches(installed, aux, ALUMINOS_IRQ_DEPTH.load(Ordering::Acquire))
        } else {
            foreground_context_matches(installed,
                (core::arch::x86_64::__cpuid(1).ebx >> 24) as usize,
                ALUMINOS_IRQ_DEPTH.load(Ordering::Acquire))
        }
    }
    #[unsafe(no_mangle)]
    static IRQ_LAPIC: AtomicUsize = AtomicUsize::new(0);
    #[unsafe(no_mangle)]
    static IRQ_X2APIC:AtomicBool=AtomicBool::new(false);
    #[unsafe(no_mangle)]
    static IRQ_IOAPIC: AtomicUsize = AtomicUsize::new(0);
    #[unsafe(no_mangle)]
    static IRQ_IOAPIC_PINS: AtomicUsize = AtomicUsize::new(0);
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
        fn new(p: u64, cs: u16) -> Self {
            Self {
                low: p as u16,
                cs,
                ist: 0,
                access: 0x8e,
                mid: (p >> 16) as u16,
                high: (p >> 32) as u32,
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
    static mut IRQ_IDT: Idt = Idt([Gate::ZERO; 256]);
    unsafe extern "C" {
        static aluminos_irq_stubs: [i32; 224];
    }
    // All externally delivered IRQs are counter-only assembly. No Rust calls, FP,
    // SIMD, x87, XSAVE state, or TLS register changes occur in the entry boundary.
    global_asm!(
        r#"
.section .text
.altmacro
.macro IRQ_STUB n
.global aluminos_irq_\n
aluminos_irq_\n:
    push \n
    jmp aluminos_irq_common
.endm
.set n,32
.rept 224
    IRQ_STUB %n
    .set n,n+1
.endr
aluminos_irq_common:
    lock inc qword ptr [rip+ALUMINOS_IRQ_DEPTH]
    push rax
    push rcx
    push rdx
    mov eax, dword ptr [rsp+24]
    cmp eax,255
    je 2f
    lea rcx,[rip+IRQ_COUNTS]
    lock inc qword ptr [rcx+rax*8]
    // Inverse of ioapic_vector. The reserved gate never enters this stub.
    cmp eax,{fast_fail}
    jb 9f
    dec eax
9:  sub eax,{ioapic_base}
    cmp rax,qword ptr [rip+IRQ_IOAPIC_PINS]
    jae 3f
    shl eax,1
    add eax,0x10
    mov rdx,qword ptr [rip+IRQ_IOAPIC]
    mov dword ptr [rdx],eax
    mov eax,dword ptr [rdx+0x10]
    or eax,0x10000
    mov dword ptr [rdx+0x10],eax
3:  cmp byte ptr [rip+IRQ_X2APIC],0
    je 4f
    mov ecx,0x80b
    xor eax,eax
    xor edx,edx
    wrmsr
    jmp 2f
4:  mov rdx,qword ptr [rip+IRQ_LAPIC]
    mov dword ptr [rdx+0xb0],0
2:  // Primary-device MSI uses the retained Runtime IDT, not the AP
    // service stubs. Schedule its owner through the same post-IRET tail.
    mov eax,dword ptr [rsp+24]
    cmp eax,240
    je 7f
    cmp eax,160
    jb 8f
    cmp eax,224
    jae 8f
7:
    lea rdx,[rsp+32]
    call aluminos_preempt_redirect_x86
8:  pop rdx
    pop rcx
    pop rax
    add rsp,8
    lock dec qword ptr [rip+ALUMINOS_IRQ_DEPTH]
    iretq
.section .rodata
.balign 8
.global aluminos_irq_stubs
aluminos_irq_stubs:
.macro IRQ_ADDRESS n
    .long aluminos_irq_\n - aluminos_irq_stubs
.endm
.set n,32
.rept 224
    IRQ_ADDRESS %n
    .set n,n+1
.endr
.noaltmacro
"#,
        fast_fail = const FAST_FAIL_VECTOR,
        ioapic_base = const IOAPIC_BASE,
    );

    pub struct Controller<L, I> {
        lapic: ManuallyDrop<MmioRegion<L>>,
        io: ManuallyDrop<MmioRegion<I>>,
        base: u32,
        pins: u32,
        apic: u8,
        x2:bool,
        bound: [bool; 256],
    }
    impl<L, I> Controller<L, I> {
        pub(crate) fn secondary_region(&self) -> (usize,u64) {
            (self.lapic.virtual_base(),self.lapic.physical())
        }

        /// # Safety
        /// Sole CPL0 CPU, IF=0, owned permanent fault IDT/GDT/TSS installed; all image
        /// storage permanently mapped. No later descriptor changes. Stack supports an
        /// interrupt frame plus 32 bytes; kernel compiled without red zone. No user mode.
        /// ACPI discovered APICs, legacy PIC already masked by its owner; no interrupt
        /// remapping domain. MMIO contracts hold, firmware no longer owns controllers.
        /// Do not invoke this concurrently or use resources on any second CPU.
        pub unsafe fn initialize(
            lapic: MmioRegion<L>,
            io: MmioRegion<I>,
            gsi_base: u32,
        ) -> Result<Self, Error> {
            let mut s = Self {
                lapic: ManuallyDrop::new(lapic),
                io: ManuallyDrop::new(io),
                base: gsi_base,
                pins: 0,
                apic: 0,
                x2:false,
                bound: [false; 256],
            };
            if s.lapic.len() < 4096 || s.io.len() < 4096 {
                return Err(Error::InvalidResource);
            }
            let flags: u64;
            unsafe {
                asm!("pushfq","pop {}",out(reg) flags,options(preserves_flags));
            }
            if flags & 512 != 0 {
                return Err(Error::Busy);
            }
            let features = core::arch::x86_64::__cpuid(1);
            if features.edx & ((1 << 9) | (1 << 5)) != ((1 << 9) | (1 << 5)) {
                return Err(Error::Unsupported);
            }
            let base = unsafe { read_msr(0x1b) };
            let x2=lapic_mode(features.ecx&(1<<21)!=0,base,s.lapic.physical())?;
            if CLAIMED.swap(true, Ordering::AcqRel) {
                return Err(Error::Busy);
            }
            unsafe {
                if x2&&base&(1<<10)==0{write_msr(0x1b,base|(1<<10));}
                s.x2=x2;
                s.apic=bootstrap_destination(s.lapic_read(0x20),x2)?;
                let version = s.lapic_read(0x30);
                if version & 255 < 0x10 || (version >> 16) & 255 < 5 {
                    return Err(Error::Unsupported);
                }
                let io_version = s.io_read(1);
                s.pins = ((io_version >> 16) & 255) + 1;
                if s.pins > MAX_PINS || gsi_base.checked_add(s.pins).is_none() {
                    return Err(Error::Unsupported);
                }
                for pin in 0..s.pins {
                    s.io_write(0x10 + pin * 2, 1 << 16);
                    s.io_write(0x11 + pin * 2, (s.apic as u32) << 24);
                }
                for reg in [0x320, 0x330, 0x340, 0x350, 0x360, 0x370] {
                    s.lapic_write(reg, 1 << 16);
                }
                s.lapic_write(0x80, 0);
                let mut old = Descriptor { limit: 0, base: 0 };
                let cs: u16;
                asm!("sidt [{}]",in(reg) &mut old,options(nostack,preserves_flags));
                asm!("mov {0:x}, cs",out(reg) cs,options(nostack,preserves_flags));
                if old.limit != 4095 {
                    return Err(Error::InvalidResource);
                }
                let dst = core::ptr::addr_of_mut!(IRQ_IDT.0).cast::<Gate>();
                core::ptr::copy_nonoverlapping(old.base as *const Gate, dst, 256);
                for v in 32..256 {
                    if v == FAST_FAIL_VECTOR as usize { continue; }
                    dst.add(v).write(Gate::new(
                        (core::ptr::addr_of!(aluminos_irq_stubs) as u64)
                            .wrapping_add_signed(aluminos_irq_stubs[v - 32] as i64),
                        cs,
                    ));
                }
                IRQ_LAPIC.store(s.lapic.virtual_base(), Ordering::Release);
                IRQ_X2APIC.store(s.x2,Ordering::Release);
                IRQ_IOAPIC.store(s.io.virtual_base(), Ordering::Release);
                IRQ_IOAPIC_PINS.store(s.pins as usize, Ordering::Release);
                let idtr = Descriptor {
                    limit: 4095,
                    base: dst as u64,
                };
                asm!("lidt [{}]",in(reg) &idtr,options(nostack,preserves_flags));
                s.lapic_write(0xf0, 0x100 | SPURIOUS);
                if has_rdtscp() {
                    write_msr(0xc0000103, u64::from(FOREGROUND_AUX_PREFIX | u32::from(s.apic)));
                    FAST_CPU_IDENTITY.store(true, Ordering::Release);
                }
            }
            FOREGROUND_CPU.store(s.apic as usize, Ordering::Release);
            Ok(s)
        }
        /// # Safety
        /// This CPU owns the admitted LAPIC; reg is a supported register offset.
        unsafe fn lapic_read(&self,reg:usize)->u32{
            // SAFETY: initialize selected the CPUID-supported hardware mode;
            // all callers use fixed readable offsets under primary ownership.
            unsafe{if self.x2{read_msr(0x800+(reg as u32>>4)) as u32}else{self.lapic.read32(reg)}}
        }
        /// # Safety
        /// Same owner, a supported writable register, and ordered local access.
        unsafe fn lapic_write(&self,reg:usize,value:u32){
            // SAFETY: only fixed writable offsets; no firmware/peer programming.
            unsafe{if self.x2{write_msr(0x800+(reg as u32>>4),value.into());}else{self.lapic.write32(reg,value);}}
        }
        unsafe fn io_read(&self, reg: u32) -> u32 {
            let _guard = IrqGuard::new();
            unsafe {
                self.io.write32(0, reg);
                self.io.read32(0x10)
            }
        }
        unsafe fn io_write(&self, reg: u32, value: u32) {
            let _guard = IrqGuard::new();
            unsafe {
                self.io.write32(0, reg);
                self.io.write32(0x10, value);
            }
        }
        pub fn bind_timer(&mut self) -> Result<Binding, Error> {
            if core::arch::x86_64::__cpuid(1).ecx & (1 << 24) == 0 {
                return Err(Error::Unsupported);
            }
            if self.bound[TIMER as usize] {
                return Err(Error::Busy);
            }
            self.bound[TIMER as usize] = true;
            unsafe {
                self.lapic_write(0x320, TIMER | (2 << 17) | (1 << 16));
                Ok(Binding::new(TIMER))
            }
        }
        /// Source MSI-X table owns per-vector masking; keep source masked until ready.
        /// Caller must establish direct APIC message delivery, without interrupt remapping.
        pub fn allocate_msi(&mut self) -> Result<(Binding, MsiMessage), Error> {
            let v = (160..224).find(|&v| !self.bound[v]).ok_or(Error::Busy)?;
            self.bound[v] = true;
            Ok((
                unsafe { Binding::new(v as u32) },
                msi_message(self.apic, v as u8)?,
            ))
        }
        pub(crate) fn allocate_msi_to(&mut self,destination:u8)->Result<(Binding,MsiMessage),Error>{
            if destination==255{return Err(Error::Unsupported);}
            let (binding,_)=self.allocate_msi()?;
            let message=msi_message(destination,binding.id() as u8)?;
            Ok((binding,message))
        }
        fn valid(&self, b: &Binding) -> Result<u32, Error> {
            let v = b.id();
            if v >= 256 || !self.bound[v as usize] {
                Err(Error::InvalidInterrupt)
            } else {
                Ok(v)
            }
        }
    }
    impl<L, I> InterruptController for Controller<L, I> {
        fn bind(
            &mut self,
            gsi: u32,
            trigger: Trigger,
            polarity: Polarity,
        ) -> Result<Binding, Error> {
            let _guard = IrqGuard::new();
            let p = gsi
                .checked_sub(self.base)
                .filter(|&p| p < self.pins)
                .ok_or(Error::InvalidInterrupt)?;
            let v = ioapic_vector(p);
            if self.bound[v as usize] {
                return Err(Error::Busy);
            }
            unsafe {
                self.io_write(
                    0x10 + p * 2,
                    ioapic_redirection(v as u8, trigger, polarity, true),
                );
            }
            self.bound[v as usize] = true;
            Ok(unsafe { Binding::new(v) })
        }
        fn mask(&mut self, b: &Binding) -> Result<(), Error> {
            let _guard = IrqGuard::new();
            let v = self.valid(b)?;
            unsafe {
                if v == TIMER {
                    self.lapic_write(0x320, self.lapic_read(0x320) | (1 << 16));
                } else if let Some(pin) = ioapic_pin(v, self.pins) {
                    let r = 0x10 + pin * 2;
                    self.io_write(r, self.io_read(r) | (1 << 16));
                } else {
                    return Err(Error::Unsupported);
                }
            }
            Ok(())
        }
        fn unmask(&mut self, b: &Binding) -> Result<(), Error> {
            let _guard = IrqGuard::new();
            let v = self.valid(b)?;
            unsafe {
                if v == TIMER {
                    self.lapic_write(0x320, self.lapic_read(0x320) & !(1 << 16));
                } else if let Some(pin) = ioapic_pin(v, self.pins) {
                    let r = 0x10 + pin * 2;
                    self.io_write(r, self.io_read(r) & !(1 << 16));
                } else {
                    return Err(Error::Unsupported);
                }
            }
            Ok(())
        }
        unsafe fn acknowledge(&self, _id: u32) {
            unsafe {
                self.lapic_write(0xb0, 0);
            }
        }
    }
    pub(crate) unsafe fn read_msr(reg: u32) -> u64 {
        let lo: u32;
        let hi: u32;
        unsafe {
            asm!("rdmsr",in("ecx") reg,out("eax") lo,out("edx") hi,options(nostack,preserves_flags));
        }
        ((hi as u64) << 32) | lo as u64
    }
    pub(crate) unsafe fn write_msr(reg: u32, value: u64) {
        unsafe {
            asm!("wrmsr",in("ecx") reg,in("eax") value as u32,in("edx") (value>>32) as u32,options(nostack,preserves_flags));
        }
    }

    /// # Safety
    /// Owned IRQ IDT/controller installed and retained, CPL0 sole CPU; caller
    /// deliberately enables the counter-only IRQ environment with a valid stack.
    pub unsafe fn enable_local() {
        unsafe {
            asm!("sti", options(nostack));
        }
    }
    /// # Safety
    /// Sole CPL0 bootstrap CPU. Caller accounts for pending IRQs when restoring.
    pub unsafe fn disable_local() {
        unsafe {
            asm!("cli", options(nostack));
        }
    }
    // Serialize IOREGSEL/IOWIN with the assembly wired-source mask path.
    struct IrqGuard(u64);
    impl IrqGuard {
        fn new() -> Self {
            let flags: u64;
            unsafe {
                asm!("pushfq","pop {}","cli",out(reg) flags);
            }
            Self(flags)
        }
    }
    impl Drop for IrqGuard {
        fn drop(&mut self) {
            if self.0 & 512 != 0 {
                unsafe {
                    asm!("sti", options(nostack));
                }
            }
        }
    }
    /// Ordering for UC APIC registers; x86 RAM ordering still includes compiler fences.
    pub enum Barrier {}
    unsafe impl OrderingBackend for Barrier {
        fn publish() {
            core::sync::atomic::fence(Ordering::Release);
        }
        fn acquire() {
            core::sync::atomic::fence(Ordering::Acquire);
        }
        fn complete() {
            unsafe {
                asm!("mfence", options(nostack, preserves_flags));
            }
        }
    }
    pub type MmioRegion<O> = aluminos_platform::MmioRegion<O, Barrier>;
}
#[cfg(not(test))]
pub use hardware::{Barrier, Controller, MmioRegion, disable_local, enable_local, is_foreground_context};
#[cfg(not(test))]
pub(crate) use hardware::{read_msr, write_msr, has_rdtscp, fast_cpu_identity};

#[cfg(test)]
mod lapic_mode_tests{
    use super::*;
    #[test]
    fn all_wired_pins_roundtrip_without_overwriting_faults_or_msi() {
        for pin in 0..MAX_PINS {
            let vector = ioapic_vector(pin);
            assert!((32..160).contains(&vector));
            assert_ne!(vector, FAST_FAIL_VECTOR);
            assert_eq!(ioapic_pin(vector, MAX_PINS), Some(pin));
            assert_eq!(ioapic_pin(vector, pin), None);
        }
        assert_eq!(ioapic_pin(FAST_FAIL_VECTOR, MAX_PINS), None);
        assert!(msi_message(0, FAST_FAIL_VECTOR as u8).is_err());
        assert_eq!(ioapic_pin(160, MAX_PINS), None);
        assert_eq!(ioapic_vector(9), 42);
    }
    #[test]
    fn cpuid_mode_and_base_agree_before_register_access(){
        let physical=0xfee00000;
        assert_eq!(lapic_mode(false,physical|0x800,physical),Ok(false));
        assert_eq!(lapic_mode(true,physical|0x800,physical),Ok(true));
        assert_eq!(lapic_mode(true,physical|0xc00,physical),Ok(true));
        for (supported,base,address) in [(false,physical|0xc00,physical),(true,physical,physical),(true,physical|0x800,physical+4096)]{assert!(lapic_mode(supported,base,address).is_err());}
    }
    #[test]
    fn direct_device_destination_does_not_truncate_x2apic_ids(){
        assert_eq!(bootstrap_destination(0x03000000,false),Ok(3));
        assert_eq!(bootstrap_destination(3,true),Ok(3));
        for id in [255,256,u32::MAX]{assert!(bootstrap_destination(id,true).is_err());}
    }
}
