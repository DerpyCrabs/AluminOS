//! x86-64 bootstrap. Architectural port access stays here.
/// Representational ceiling; online CPU count is discovered separately.
pub(crate) const CPU_CAPACITY: usize = 64;
#[cfg(feature = "test-cxx")]
pub mod cxx_image;
#[cfg(feature = "test-cxx")]
pub mod personality_tls;
#[cfg(not(feature = "test-memory"))]
pub mod dma;
pub mod boot_state;
use core::arch::{asm, global_asm};
global_asm!(
    r#"
.section .text.entry
.global _start
_start:
    cli
    // Establish the baseline SysV SSE state before any Rust (including an
    // inlined copy) can execute. Native images compile core with this ABI.
    mov rax,cr0
    and rax,-13
    mov cr0,rax
    mov rax,cr4
    or rax,512
    mov cr4,rax
    fninit
    ldmxcsr [rip+aluminos_initial_mxcsr]
    and rsp, -16
    call checked_kernel_entry
2:  cli
    hlt
    jmp 2b
checked_kernel_entry:
    mov rdi, rsp
    and edi, 15
    cmp edi, 8
    sete dil
    movzx edi, dil
    jmp kernel_main
.section .rodata
.balign 4
aluminos_initial_mxcsr:
    .long 0x1f80
"#
);
pub fn halt() -> ! {
    loop {
        unsafe { asm!("cli", "hlt", options(nomem, nostack)) };
    }
}
pub struct PortIo {
    base: u16,
}
impl PortIo {
    /// Safety: range base..base+7 is an exclusively owned firmware-discovered UART.
    pub unsafe fn new(base: u16) -> Self {
        Self { base }
    }
}
impl aluminos_serial::Registers for PortIo {
    fn read(&mut self, offset: usize) -> u32 {
        assert!(offset < 8);
        let value: u8;
        unsafe {
            asm!("in al, dx", in("dx") self.base + offset as u16, out("al") value, options(nostack));
        }
        value.into()
    }
    fn write(&mut self, offset: usize, value: u32) {
        assert!(offset < 8);
        unsafe {
            asm!("out dx, al", in("dx") self.base + offset as u16, in("al") value as u8, options(nostack));
        }
    }
}
/// Safety: caller owns this 32-bit I/O port and knows its device semantics.
pub unsafe fn write_port32(port: u16, value: u32) {
    unsafe {
        asm!("out dx, eax", in("dx") port, in("eax") value, options(nostack));
    }
}

pub mod display;
pub mod paging;
pub mod transition;
pub mod faults;
pub mod memory;
#[cfg(feature = "test-memory")]
pub mod memory_probe;
pub const BOOT_PAGING_MODE: limine::paging::PagingMode = limine::paging::PagingMode::X86_64_4LVL;

pub mod unwind;
#[cfg(feature = "test-cxx")]
mod native_math;

pub mod interrupt;
pub use interrupt::preemption;
pub mod time;
#[cfg(feature="native-x86-kvm-wall-clock")]
pub mod wall_clock;
pub mod irq_boot;
pub mod runtime;

#[cfg(feature = "test-network")]
pub mod entropy;

// Goal1c topology/retirement core; terminal AP admission is feature-gated below.
mod smp_topology;
mod shootdown;

#[cfg(feature = "test-smp")]
pub mod smp;

#[cfg(feature = "test-smp")]
pub(crate) mod irq_local;
#[cfg(feature = "test-smp-scheduler")]
pub(crate) mod smp_scheduler;

#[cfg(feature="test-smp-runtime")]
pub(crate) mod smp_retirement;
