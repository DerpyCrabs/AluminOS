//! Permanent Host adapter: no access to or mutation of its private Runtime.
use crate::{
    acpi_host::BootstrapHost,
    frame_owner::{Frames, Pages},
};
use aluminos_acpi::host::{Host as AcpiHost, InterruptState};
use aluminos_scheduler::{Host, Stack};
#[path="thread_preemption.rs"]
pub(crate) mod preemption;

/// Task migration tag identifying Win64 threads that must join `WIN64_CPU_MASK`
/// before executing their first instruction on a new CPU.
pub(crate) const WIN64_TASK_TAG: u32 = 1;

pub struct ClockIrq<'a> {
    host: &'a BootstrapHost,
    cpu: usize,
}
impl<'a> ClockIrq<'a> {
    pub fn new(host: &'a BootstrapHost) -> Self {
        Self { host, cpu: crate::arch::runtime::current_cpu_index().expect("scheduler CPU admission") }
    }
    fn check_home(&self) {
        assert_eq!(crate::arch::runtime::current_cpu_index(), Some(self.cpu), "foreign scheduler Host");
    }
}
// SAFETY: BootstrapHost owns the real monotonic clock and per-CPU LIFO masks.
// Each operation authenticates the construction CPU; the scheduler's acquisition
// contract excludes IRQ entry, migration and unwinding across context switches.
unsafe impl Host for ClockIrq<'_> {
    type Mask = InterruptState;
    fn disable(&self) -> Self::Mask {
        if !crate::component_runtime::native_threads_allowed() {
            crate::component_runtime::fatal("thread-panic-boundary");
        }
        // Mask local IRQs FIRST so migration cannot move us between check_home
        // and disabling interrupts; verify home CPU while already masked.
        let mask = self.host.disable_interrupts();
        if crate::arch::runtime::current_cpu_index() != Some(self.cpu) {
            self.host.restore_interrupts(mask);
            self.check_home();
        }
        mask
    }
    fn try_disable(&self) -> Option<Self::Mask> {
        if !crate::component_runtime::native_threads_allowed() {
            crate::component_runtime::fatal("thread-panic-boundary");
        }
        let mask = self.host.disable_interrupts();
        if crate::arch::runtime::current_cpu_index() == Some(self.cpu) {
            Some(mask)
        } else {
            self.host.restore_interrupts(mask);
            None
        }
    }
    fn restore(&self, mask: Self::Mask) {
        self.check_home();
        self.host.restore_interrupts(mask);
    }
    fn now_ns(&self) -> u64 {
        self.check_home();
        self.host.now_ns()
    }
    fn service_pending(&self) {
        self.check_home();
        crate::completion_event::service(self.cpu);
    }
    fn task_running(&self,running:bool) {
        if crate::mesa_runtime::panicking() { crate::component_runtime::fatal("mesa-unwind-schedule"); }
        if !running {
            debug_assert_eq!(crate::arch::runtime::host_mask_depth(), 1, "task suspended with outer IRQ mask on CPU {}", self.cpu);
            debug_assert_eq!(crate::arch::win64::current_teb_raw(), 0, "switch out with Win64 TEB in GS");
        }
        self.check_home();
        preemption::task_running(self.host,running);
    }
    fn has_pending_external(&self) -> bool {
        self.check_home();
        crate::smp_runtime::has_pending_external(self.cpu)
    }
    fn rearm_timer(&self) {
        self.check_home();
        preemption::rearm_timer(self.host);
    }
    fn migrated_in(&self, tag: u32) {
        self.check_home();
        if tag == WIN64_TASK_TAG {
            crate::win64_runtime::on_thread_migrated_in();
        }
    }
    fn flush_local_tlb(&self) {
        self.check_home();
        crate::arch::smp::flush_local_tlb();
    }
    fn freq_scale_q10(&self) -> u16 {
        crate::arch::runtime::cpu_freq_scale_q10(self.cpu)
    }
}
/// Authentic RAM lease; no numeric-to-stack constructor and no fabricated guard.
/// Current Frames mappings have no guard-page facility. Parent must supply a
/// guarded Stack implementation before advertising guarded personality stacks.
pub struct PageStack<'a> {
    _pages: Pages<'a>,
    bottom: usize,
    top: usize,
}
impl<'a> PageStack<'a> {
    pub fn allocate(frames: &'a Frames, pages: u64) -> Result<Self, crate::frame_owner::Error> {
        if pages == 0 {
            return Err(crate::frame_owner::Error::InvalidRange);
        }
        let mut pages = frames.allocate(pages, 1)?;
        let bytes = pages.as_bytes_mut();
        let bottom = bytes.as_mut_ptr() as usize;
        let top = bottom
            .checked_add(bytes.len())
            .ok_or(crate::frame_owner::Error::InvalidBacking)?;
        Ok(Self {
            _pages: pages,
            bottom,
            top,
        })
    }
}
// SAFETY: authentic exclusive Pages lease retained until this owner is dropped;
// stable Normal RW/NX backing; no slice or raw pointer is exposed to callers.
unsafe impl Stack for PageStack<'_> {
    fn bounds(&self) -> (usize, usize) {
        (self.bottom, self.top)
    }
}

/// Native smoke TLS only: one owned initialized word at TP. Not an mlibc TCB,
/// PT_TLS image, DTV, canary, errno slot or thread-local panic state.
pub struct ProbeTls<'a> {
    _pages: Pages<'a>,
    pointer: usize,
}
impl<'a> ProbeTls<'a> {
    pub fn allocate(frames: &'a Frames, word: usize) -> Result<Self, crate::frame_owner::Error> {
        let mut pages = frames.allocate(1, 1)?;
        let bytes = pages.as_bytes_mut();
        bytes[..core::mem::size_of::<usize>()].copy_from_slice(&word.to_ne_bytes());
        let pointer = bytes.as_mut_ptr() as usize;
        Ok(Self { _pages: pages, pointer })
    }
}
// SAFETY: owns exclusive stable RW/NX backing until join; native smoke code
// requires only its initialized first word. No personality code may use this TP.
unsafe impl aluminos_scheduler::Tls for ProbeTls<'_> {
    fn thread_pointer(&self) -> usize {
        self.pointer
    }
}
