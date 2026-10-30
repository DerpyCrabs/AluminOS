use aluminos_platform::Error;
/// Read-only stable counter capability, admitted by the per-CPU SMP owner.
#[derive(Clone, Copy)]
pub struct CounterReader {
    hz: u64,
}
impl CounterReader {
    #[cfg(feature = "test-smp")]
    pub(crate) fn for_current() -> Result<Self, Error> {
        super::smp::counter_frequency()
            .map(|hz| Self { hz })
            .ok_or(Error::Unsupported)
    }
    pub fn frequency(&self) -> u64 {
        self.hz
    }
    pub fn now_ticks(&self) -> Result<u64, Error> {
        #[cfg(feature = "test-smp")]
        if super::smp::counter_frequency() == Some(self.hz)
            || (!super::smp::mappings_active() && super::smp::current_cpu_index() == Some(0))
        {
            return Ok(super::smp::counter_ticks());
        }
        Err(Error::Unsupported)
    }
    pub fn now_ns(&self) -> Result<u64, Error> {
        aluminos_platform::ticks_to_ns(self.now_ticks()?, self.hz)
    }
}
pub fn cpuid_frequency(denominator: u32, numerator: u32, crystal: u32) -> Result<u64, Error> {
    if denominator == 0 || numerator == 0 || crystal == 0 {
        return Err(Error::Unsupported);
    }
    let scaled = crystal as u64 * numerator as u64;
    if scaled % denominator as u64 != 0 {
        return Err(Error::Unsupported);
    }
    Ok(scaled / denominator as u64)
}

#[cfg(target_arch = "x86_64")]
mod hardware {
    use super::super::interrupt::{read_msr, write_msr};
    use super::cpuid_frequency;
    use aluminos_platform::{Error, Timer, ns_to_ticks, ticks_to_ns};
    use core::{
        arch::{asm, x86_64::__cpuid},
        marker::PhantomData,
        sync::atomic::{AtomicBool, Ordering},
    };
    static CLAIMED: AtomicBool = AtomicBool::new(false);
    pub struct DeadlineTimer {
        hz: u64,
        _cpu: PhantomData<*mut ()>,
    }
    impl DeadlineTimer {
        /// # Safety
        /// Sole CPL0 CPU, stable invariant TSC epoch; controller bind_timer already
        /// configured LVT deadline mode and owns it permanently. No other MSR owner.
        /// CPUID features are truthful; no migration or external TSC adjustment.
        pub unsafe fn initialize() -> Result<Self, Error> {
            if __cpuid(0).eax < 0x15
                || __cpuid(1).ecx & (1 << 24) == 0
                || __cpuid(1).edx & (1 << 4) == 0
                || __cpuid(0x8000_0000).eax < 0x8000_0007
                || __cpuid(0x8000_0007).edx & (1 << 8) == 0
            {
                return Err(Error::Unsupported);
            }
            let leaf = __cpuid(0x15);
            let hz = cpuid_frequency(leaf.eax, leaf.ebx, leaf.ecx)?;
            if CLAIMED.swap(true, Ordering::AcqRel) {
                return Err(Error::Busy);
            }
            unsafe {
                asm!("mfence", options(nostack, preserves_flags));
                write_msr(0x6e0, 0);
            }
            Ok(Self {
                hz,
                _cpu: PhantomData,
            })
        }
        #[cfg(feature = "test-smp-host")]
        pub(crate) fn counter_reader(&self) -> super::CounterReader {
            super::CounterReader { hz: self.hz }
        }
        pub fn frequency(&self) -> u64 {
            self.hz
        }
        pub fn now_ticks(&self) -> u64 {
            let lo: u32;
            let hi: u32;
            unsafe {
                asm!("lfence","rdtsc","lfence",out("eax") lo,out("edx") hi,options(nostack,preserves_flags));
            }
            ((hi as u64) << 32) | lo as u64
        }
        pub fn armed_ticks(&self) -> u64 {
            unsafe { read_msr(0x6e0) }
        }
    }
    impl Timer for DeadlineTimer {
        fn now_ns(&self) -> Result<u64, Error> {
            ticks_to_ns(self.now_ticks(), self.hz)
        }
        fn arm_deadline(&mut self, ns: u64) -> Result<(), Error> {
            let ticks = ns_to_ticks(ns, self.hz)?.max(1);
            unsafe {
                asm!("mfence", options(nostack, preserves_flags));
                write_msr(0x6e0, ticks);
            }
            Ok(())
        }
        fn cancel(&mut self) {
            unsafe {
                write_msr(0x6e0, 0);
            }
        }
    }
}
#[cfg(target_arch = "x86_64")]
pub use hardware::DeadlineTimer;
