use super::interrupt::ARM_TIMER_INTID;
use aluminos_platform::{Binding, Error, Timer, ns_to_ticks, ticks_to_ns};
use core::{arch::asm, marker::PhantomData, sync::atomic::Ordering};
pub struct GenericTimer {
    hz: u64,
    _cpu: PhantomData<*mut ()>,
}
impl GenericTimer {
    /// # Safety
    /// Sole EL1 CPU; EL2 permits CNTP register/counter access. Binding is the GTDT
    /// nonsecure EL1 physical timer PPI, installed in this CPU's GIC. No other owner.
    /// CNTFRQ and physical counter epoch must remain stable for this timer's lifetime.
    pub unsafe fn initialize(binding: &Binding, gtdt_flags: u32) -> Result<Self, Error> {
        if !(16..32).contains(&binding.id()) || gtdt_flags & !7 != 0 || gtdt_flags & 2 != 0 {
            return Err(Error::Unsupported);
        }
        let hz: u64;
        unsafe {
            asm!("mrs {},cntfrq_el0",out(reg) hz,options(nostack,preserves_flags));
        }
        if hz == 0 {
            return Err(Error::Unsupported);
        }
        ARM_TIMER_INTID
            .compare_exchange(u32::MAX, binding.id(), Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| Error::Busy)?;
        unsafe {
            asm!(
                "msr cntp_ctl_el0,xzr",
                "isb",
                options(nostack, preserves_flags)
            );
        }
        Ok(Self {
            hz,
            _cpu: PhantomData,
        })
    }
    pub fn frequency(&self) -> u64 {
        self.hz
    }
    pub fn now_ticks(&self) -> u64 {
        let v: u64;
        unsafe {
            asm!("isb","mrs {},cntpct_el0",out(reg) v,options(nostack,preserves_flags));
        }
        v
    }
}
impl Timer for GenericTimer {
    fn now_ns(&self) -> Result<u64, Error> {
        ticks_to_ns(self.now_ticks(), self.hz)
    }
    fn arm_deadline(&mut self, ns: u64) -> Result<(), Error> {
        let t = ns_to_ticks(ns, self.hz)?;
        let now = self.now_ticks();
        if t > now && t - now > i64::MAX as u64 {
            return Err(Error::Overflow);
        }
        // Clamp already-due times to now: architectural signed counter comparison
        // must not turn a very old absolute deadline into a distant future one.
        let target = t.max(now);
        unsafe {
            asm!("msr cntp_ctl_el0,xzr","isb","msr cntp_cval_el0,{t}","msr cntp_ctl_el0,{enable}","isb",t=in(reg) target,enable=in(reg) 1u64,options(nostack,preserves_flags));
        }
        Ok(())
    }
    fn cancel(&mut self) {
        unsafe {
            asm!(
                "msr cntp_ctl_el0,xzr",
                "isb",
                options(nostack, preserves_flags)
            );
        }
    }
}
