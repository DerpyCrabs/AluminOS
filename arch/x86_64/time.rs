use aluminos_platform::{Error, TickScale};
/// Read-only stable counter capability, admitted by the timer or per-CPU owner.
#[derive(Clone, Copy)]
pub struct CounterReader {
    scale: TickScale,
}
impl CounterReader {
    #[cfg(feature = "test-smp")]
    pub(crate) fn for_current() -> Result<Self, Error> {
        super::smp::counter_frequency()
            .map(TickScale::new).transpose()?.map(|scale| Self { scale })
            .ok_or(Error::Unsupported)
    }
    pub fn frequency(&self) -> u64 {
        self.scale.frequency()
    }
    pub fn now_ticks(&self) -> Result<u64, Error> {
        #[cfg(feature = "test-smp")]
        if super::smp::counter_frequency() == Some(self.scale.frequency())
            || (!super::smp::mappings_active() && super::smp::current_cpu_index() == Some(0))
        {
            return Ok(super::smp::counter_ticks());
        }
        #[cfg(feature = "test-smp")]
        return Err(Error::Unsupported);
        #[cfg(all(not(feature = "test-smp"), target_arch = "x86_64"))]
        { Ok(hardware::read_counter()) }
        // Host predicate tests also compile this module on ARM. They cannot
        // acquire or read an x86 counter capability there.
        #[cfg(all(not(feature = "test-smp"), not(target_arch = "x86_64")))]
        { Err(Error::Unsupported) }
    }
    pub fn now_ns(&self) -> Result<u64, Error> {
        self.scale.ticks_to_ns(self.now_ticks()?)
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

/// QEMU/KVM's frequency leaf reports the invariant TSC rate in kHz. Do not
/// interpret this vendor-specific leaf on another hypervisor or without its
/// advertised upper bound. The caller separately requires invariant TSC and
/// TSC-deadline support, just as for the architectural ratio leaf.
pub fn kvm_cpuid_frequency(signature: [u32; 3], highest: u32, khz: u32) -> Result<u64, Error> {
    if signature != [0x4b4d564b, 0x564b4d56, 0x0000004d]
        || highest < 0x40000010 || highest >= 0x40000100 || khz == 0
    {
        return Err(Error::Unsupported);
    }
    Ok(u64::from(khz) * 1000)
}

#[cfg(target_arch = "x86_64")]
pub(crate) fn counter_frequency() -> Result<u64, Error> { hardware::counter_frequency() }

#[cfg(target_arch = "x86_64")]
mod hardware {
    use super::super::interrupt::{read_msr, write_msr};
    use super::{cpuid_frequency, kvm_cpuid_frequency};
    use aluminos_platform::{Error, Timer, TickScale};
    use core::{
        arch::{asm, x86_64::__cpuid},
        marker::PhantomData,
        sync::atomic::{AtomicBool, Ordering},
    };
    pub(super) fn read_counter() -> u64 {
        let lo: u32;
        let hi: u32;
        unsafe {
            asm!("lfence","rdtsc","lfence",out("eax") lo,out("edx") hi,options(nostack,preserves_flags));
        }
        ((hi as u64) << 32) | lo as u64
    }
    pub(super) fn counter_frequency() -> Result<u64, Error> {
        let architectural = if __cpuid(0).eax >= 0x15 {
            let leaf = __cpuid(0x15);
            cpuid_frequency(leaf.eax, leaf.ebx, leaf.ecx)
        } else { Err(Error::Unsupported) };
        architectural.or_else(|_| {
            if __cpuid(1).ecx & (1 << 31) == 0 { return Err(Error::Unsupported); }
            let vendor = __cpuid(0x40000000);
            // Check vendor/upper bound before reading its frequency leaf.
            kvm_cpuid_frequency([vendor.ebx, vendor.ecx, vendor.edx], vendor.eax, 1)?;
            kvm_cpuid_frequency([vendor.ebx, vendor.ecx, vendor.edx], vendor.eax, __cpuid(0x40000010).eax)
        })
    }
    static CLAIMED: AtomicBool = AtomicBool::new(false);
    pub struct DeadlineTimer {
        scale: TickScale,
        _cpu: PhantomData<*mut ()>,
    }
    impl DeadlineTimer {
        /// # Safety
        /// Sole CPL0 CPU, stable invariant TSC epoch; controller bind_timer already
        /// configured LVT deadline mode and owns it permanently. No other MSR owner.
        /// CPUID features are truthful; no migration or external TSC adjustment.
        pub unsafe fn initialize() -> Result<Self, Error> {
            if __cpuid(1).ecx & (1 << 24) == 0
                || __cpuid(1).edx & (1 << 4) == 0
                || __cpuid(0x8000_0000).eax < 0x8000_0007
                || __cpuid(0x8000_0007).edx & (1 << 8) == 0
            {
                return Err(Error::Unsupported);
            }
            let hz = counter_frequency()?;
            if CLAIMED.swap(true, Ordering::AcqRel) {
                return Err(Error::Busy);
            }
            unsafe {
                asm!("mfence", options(nostack, preserves_flags));
                write_msr(0x6e0, 0);
            }
            Ok(Self {
                scale: TickScale::new(hz)?,
                _cpu: PhantomData,
            })
        }
        pub(crate) fn counter_reader(&self) -> super::CounterReader {
            super::CounterReader { scale: self.scale }
        }
        pub fn frequency(&self) -> u64 {
            self.scale.frequency()
        }
        pub fn now_ticks(&self) -> u64 { read_counter() }
        pub fn armed_ticks(&self) -> u64 {
            unsafe { read_msr(0x6e0) }
        }
    }
    impl Timer for DeadlineTimer {
        fn now_ns(&self) -> Result<u64, Error> {
            self.scale.ticks_to_ns(self.now_ticks())
        }
        fn arm_deadline(&mut self, ns: u64) -> Result<(), Error> {
            let ticks = self.scale.ns_to_ticks(ns)?.max(1);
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
