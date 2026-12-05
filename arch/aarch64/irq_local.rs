//! CPU-local IRQ-mask stacks with explicit identity checks (ADR0116).
use core::{arch::asm, marker::PhantomData, sync::atomic::{AtomicBool, AtomicU64, Ordering}};
use crate::irq_tokens::{Error as TokenError, Stack};
const CPUS: usize = super::CPU_CAPACITY;
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Error { Unadmitted, WrongCpu, ActiveMasks, ChangedVector, Token(TokenError) }
#[must_use]
pub struct Token { id: usize, _local: PhantomData<*mut ()> }
impl Token {
    pub(crate) fn into_raw(self) -> usize { self.id }
}
pub(crate) struct Local {
    index: u8,
    admitted: AtomicBool,
    affinity: AtomicU64,
    vector: AtomicU64,
    frequency: AtomicU64,
    stack: spin::Mutex<Stack<u64, 64>>,
}
impl Local {
    const fn new(id: u8) -> Self {
        Self { index: id, admitted: AtomicBool::new(false), affinity: AtomicU64::new(0), vector: AtomicU64::new(0), frequency: AtomicU64::new(0),
            stack: spin::Mutex::new(Stack::new(id)) }
    }
    fn check(&self) -> Result<(), Error> {
        if !self.admitted.load(Ordering::Acquire) { return Err(Error::Unadmitted); }
        if self.affinity.load(Ordering::Acquire) != affinity() { return Err(Error::WrongCpu); }
        Ok(())
    }
    pub(crate) fn index(&self) -> Result<usize, Error> {
        self.check()?;
        Ok(usize::from(self.index))
    }
    pub(crate) fn vector(&self) -> Result<u64, Error> {
        self.check()?;
        let installed = self.vector.load(Ordering::Acquire);
        if installed == 0 || installed != resources().0 { return Err(Error::ChangedVector); }
        Ok(installed)
    }
    pub(crate) fn counter_frequency(&self) -> Result<u64, Error> {
        self.check()?;
        let frequency = self.frequency.load(Ordering::Acquire);
        if frequency == 0 || frequency != resources().1 { return Err(Error::Unadmitted); }
        Ok(frequency)
    }
    pub(crate) fn disable(&self) -> Result<Token, Error> {
        self.check()?;
        let saved = mask();
        let result = self.stack.lock().push(saved);
        match result {
            Ok(id) => Ok(Token { id, _local: PhantomData }),
            Err(error) => { restore(saved); Err(Error::Token(error)) }
        }
    }
    /// # Safety
    /// No critical-section borrow still needs this mask. Token belongs to the
    /// current CPU's LIFO top; rejection leaves both hardware and stack unchanged.
    pub(crate) unsafe fn restore(&self, token: Token) -> Result<(), Error> {
        // SAFETY: same contract; the affine token supplies the issued identity.
        unsafe { self.restore_raw(token.id) }
    }
    /// # Safety
    /// Only the Host opaque-token adapter or finite architecture test may call.
    /// The same no-live-critical-borrow obligation as restore applies. Wrong
    /// CPU, stale and out-of-order numbers confer no restoration authority.
    pub(crate) unsafe fn restore_raw(&self, token: usize) -> Result<(), Error> {
        self.check()?;
        let saved = self.stack.lock().pop(token).map_err(Error::Token)?;
        // The guard is gone before any interrupt becomes unmasked.
        restore(saved);
        Ok(())
    }
    pub(crate) fn depth(&self) -> Result<usize, Error> {
        self.check()?;
        // Reading depth is also a critical section: callers may be unmasked.
        Ok(super::runtime::with_local_interrupts_masked(|| self.stack.lock().depth()))
    }
}
const fn locals() -> [Local; CPUS] {
    let mut locals=[const {Local::new(0)}; CPUS];
    let mut id=0;
    while id<CPUS {locals[id]=Local::new(id as u8);id+=1;}
    locals
}
static LOCALS: [Local; CPUS] = locals();
/// # Safety
/// Authentic bootstrap/MP CPU with this unique admitted index, retained local
/// IRQ resources and shared roots. VBAR is the authenticated, image-owned local
/// IRQ vector whose handlers never call mapping/heap/Host services. No migration
/// or IRQ/fault service entry; no live local mapping context across re-admission.
/// EL2 permits physical counter access, with a stable shared epoch and CNTFRQ.
/// Re-admission (CPU0's terminal test handoff) requires the same CPU and no masks.
pub(crate) unsafe fn admit(id: usize) -> Result<&'static Local, Error> {
    let local = LOCALS.get(id).ok_or(Error::Unadmitted)?;
    let stack = local.stack.lock();
    if stack.depth() != 0 { return Err(Error::ActiveMasks); }
    let current = affinity();
    let (installed, frequency) = resources();
    if installed == 0 || installed & 2047 != 0 || frequency == 0 { return Err(Error::ChangedVector); }
    if local.admitted.load(Ordering::Acquire) {
        if local.affinity.load(Ordering::Acquire) != current { return Err(Error::WrongCpu); }
    } else {
        local.affinity.store(current, Ordering::Relaxed);
    }
    local.vector.store(installed, Ordering::Release);
    local.frequency.store(frequency, Ordering::Release);
    local.admitted.store(true, Ordering::Release);
    drop(stack);
    Ok(local)
}
pub(crate) fn current() -> Result<&'static Local, Error> {
    let cpu = affinity();
    LOCALS.iter().find(|local| local.admitted.load(Ordering::Acquire)
        && local.affinity.load(Ordering::Acquire) == cpu).ok_or(Error::Unadmitted)
}
/// Mask local IRQs first so preemptive migration cannot move the caller away
/// between resolving the executing CPU's `Local` and pushing its LIFO token.
pub(crate) fn disable_current() -> Result<Token, Error> {
    let saved = mask();
    let cpu = affinity();
    let Some(local) = LOCALS.iter().find(|local| {
        local.admitted.load(Ordering::Acquire) && local.affinity.load(Ordering::Acquire) == cpu
    }) else {
        restore(saved);
        return Err(Error::Unadmitted);
    };
    if let Err(error) = local.check() {
        restore(saved);
        return Err(error);
    }
    match local.stack.lock().push(saved) {
        Ok(id) => Ok(Token { id, _local: PhantomData }),
        Err(error) => {
            restore(saved);
            Err(Error::Token(error))
        }
    }
}
fn mask() -> u64 {
    let saved;
    // SAFETY: admission authenticates this EL1 CPU. Mask before the stack
    // lock; IRQ handlers never touch the stack, allocate or call services.
    unsafe { asm!("mrs {},daif", "msr daifset,#15", "isb", out(reg) saved, options(nostack)); }
    saved
}
fn affinity() -> u64 {
    let value;
    // SAFETY: nontrapping current EL1 identity; no pointer or mutable CPU state.
    unsafe { asm!("mrs {},mpidr_el1",out(reg) value,options(nostack,preserves_flags)); }
    value
}
fn resources() -> (u64, u64) {
    let (vector, frequency);
    // SAFETY: admitted EL1 VBAR/CNTFRQ observations; no access authority alone.
    unsafe { asm!("mrs {},vbar_el1", "mrs {},cntfrq_el0",out(reg) vector,out(reg) frequency,options(nostack,preserves_flags)); }
    (vector, frequency)
}
fn restore(saved: u64) {
    // SAFETY: only private pop of an authenticated same-CPU saved DAIF, or exact
    // rollback after failed push. No lock/borrow survives the restoration.
    unsafe { asm!("msr daif,{}", "isb", in(reg) saved, options(nostack)); }
}
