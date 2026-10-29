use super::interrupt::ARM_TIMER_INTID;
use aluminos_platform::{Binding, Error, Timer, TickScale, ns_to_ticks};
use core::{arch::asm, marker::PhantomData, sync::atomic::Ordering};
pub struct GenericTimer {
    scale: TickScale,
    _cpu: PhantomData<*mut ()>,
}
/// Read-only physical counter capability; owns no timer interrupt state.
/// Every read checks the current admitted CPU and the retained counter scale.
#[derive(Clone, Copy)]
pub struct CounterReader {
    scale: TickScale,
}
impl CounterReader {
    pub(crate) fn for_current() -> Result<Self, Error> {
        let frequency = super::irq_local::current().and_then(|local| local.counter_frequency())
            .map_err(|_| Error::ChangedHardware)?;
        Ok(Self { scale: TickScale::new(frequency)? })
    }
    pub fn now_ticks(&self) -> Result<u64, Error> {
        let frequency = super::irq_local::current().and_then(|local| local.counter_frequency())
            .map_err(|_| Error::ChangedHardware)?;
        if frequency != self.scale.frequency() { return Err(Error::ChangedHardware); }
        Ok(read_counter())
    }
    pub fn frequency(&self) -> u64 { self.scale.frequency() }
    pub fn now_ns(&self) -> Result<u64, Error> {
        self.scale.ticks_to_ns(self.now_ticks()?)
    }
}
#[inline]
fn read_counter() -> u64 {
    let v: u64;
    unsafe {
        asm!("isb","mrs {},cntpct_el0",out(reg) v,options(nostack,preserves_flags));
    }
    v
}
impl GenericTimer {
    pub fn counter_reader(&self) -> CounterReader {
        CounterReader { scale: self.scale }
    }
    /// # Safety
    /// Sole EL1 CPU; EL2 permits CNTP register/counter access. Binding is the GTDT
    /// nonsecure EL1 physical timer PPI, installed in this CPU's GIC. No other owner.
    /// CNTFRQ and physical counter epoch must remain stable while this timer or
    /// any derived CounterReader remains live.
    pub unsafe fn initialize(binding: &Binding, gtdt_flags: u32) -> Result<Self, Error> {
        if !(16..32).contains(&binding.id()) || gtdt_flags & !7 != 0 || gtdt_flags & 2 != 0 {
            return Err(Error::Unsupported);
        }
        let hz: u64;
        unsafe {
            asm!("mrs {},cntfrq_el0",out(reg) hz,options(nostack,preserves_flags));
        }
        let scale = TickScale::new(hz)?;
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
            scale,
            _cpu: PhantomData,
        })
    }
    pub fn frequency(&self) -> u64 {
        self.scale.frequency()
    }
    pub fn now_ticks(&self) -> u64 {
        read_counter()
    }
}
impl Timer for GenericTimer {
    fn now_ns(&self) -> Result<u64, Error> {
        self.scale.ticks_to_ns(self.now_ticks())
    }
    fn arm_deadline(&mut self, ns: u64) -> Result<(), Error> {
        let t = ns_to_ticks(ns, self.scale.frequency())?;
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
