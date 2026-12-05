//! CPU-local LIFO IRQ tokens. GS identifies a home; FS remains task TLS.
use crate::irq_tokens::{Error as TokenError, Stack};
use core::{
    arch::asm,
    marker::PhantomData,
    sync::atomic::{AtomicBool, Ordering},
};
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Error {
    Unadmitted,
    WrongCpu,
    ChangedVector,
    ActiveMasks,
    Token(TokenError),
}
#[must_use]
pub struct Token {
    id: usize,
    _local: PhantomData<*mut ()>,
}
impl Token {
    pub(crate) fn into_raw(self) -> usize {
        self.id
    }
}
pub(crate) struct Local {
    index: u8,
    admitted: AtomicBool,
    stack: spin::Mutex<Stack<u64, 64>>,
}
impl Local {
    const fn new(index: u8) -> Self {
        Self {
            index,
            admitted: AtomicBool::new(false),
            stack: spin::Mutex::new(Stack::new(index)),
        }
    }
    fn check(&self) -> Result<(), Error> {
        if !self.admitted.load(Ordering::Acquire) {
            return Err(Error::Unadmitted);
        }
        if super::smp::current_cpu_index() != Some(self.index as usize) {
            return Err(Error::WrongCpu);
        }
        Ok(())
    }
    pub(crate) fn index(&self) -> Result<usize, Error> {
        self.check()?;
        Ok(self.index as usize)
    }
    pub(crate) fn disable(&self) -> Result<Token, Error> {
        self.check()?;
        let saved = mask();
        if !super::smp::irq_vector_current(self.index as usize) {
            restore(saved);
            return Err(Error::ChangedVector);
        }
        let result = self.stack.lock().push(saved);
        match result {
            Ok(id) => Ok(Token {
                id,
                _local: PhantomData,
            }),
            Err(e) => {
                restore(saved);
                Err(Error::Token(e))
            }
        }
    }
    /// # Safety
    /// No borrow still requires this same-CPU LIFO token; no migration or ISR.
    pub(crate) unsafe fn restore(&self, token: Token) -> Result<(), Error> {
        unsafe { self.restore_raw(token.id) }
    }
    /// # Safety
    /// Only a previously issued Host token; same no-live-borrow contract.
    /// Invalid CPU, order or generation leaves both mask and stack unchanged.
    pub(crate) unsafe fn restore_raw(&self, token: usize) -> Result<(), Error> {
        self.check()?;
        if !super::smp::irq_vector_current(self.index as usize) {
            return Err(Error::ChangedVector);
        }
        let saved = self.stack.lock().pop(token).map_err(Error::Token)?;
        restore(saved);
        Ok(())
    }
    pub(crate) fn depth(&self) -> Result<usize, Error> {
        self.check()?;
        // Reading depth is also a critical section: callers may be unmasked.
        Ok(super::runtime::with_local_interrupts_masked(|| self.stack.lock().depth()))
    }
}
const fn locals() -> [Local; super::CPU_CAPACITY] {
    let mut slots = [const { Local::new(0) }; super::CPU_CAPACITY];
    let mut cpu = 0;
    while cpu < slots.len() {
        slots[cpu] = Local::new(cpu as u8);
        cpu += 1;
    }
    slots
}
static LOCALS: [Local; super::CPU_CAPACITY] = locals();
/// # Safety
/// Unique authentic GS identity, permanent private IDT/GDT/TSS/IST and root;
/// no migration, IRQ Rust entry, or live local token. No re-admission.
pub(crate) unsafe fn admit(cpu: usize) -> Result<(), Error> {
    if super::smp::current_cpu_index() != Some(cpu) {
        return Err(Error::WrongCpu);
    }
    let local = LOCALS.get(cpu).ok_or(Error::Unadmitted)?;
    if local.stack.lock().depth() != 0 {
        return Err(Error::ActiveMasks);
    }
    if !super::smp::irq_vector_current(cpu) {
        return Err(Error::ChangedVector);
    }
    local
        .admitted
        .compare_exchange(false, true, Ordering::Release, Ordering::Acquire)
        .map_err(|_| Error::Unadmitted)?;
    Ok(())
}
pub(crate) fn current() -> Result<&'static Local, Error> {
    let cpu = super::smp::current_cpu_index().ok_or(Error::Unadmitted)?;
    let local = LOCALS.get(cpu).ok_or(Error::Unadmitted)?;
    local.check()?;
    Ok(local)
}
/// Mask local IRQs first so preemptive migration cannot move the caller away
/// between resolving the executing CPU's `Local` and pushing its LIFO token.
pub(crate) fn disable_current() -> Result<Token, Error> {
    let saved = mask();
    let Some(cpu) = super::smp::current_cpu_index() else {
        restore(saved);
        return Err(Error::Unadmitted);
    };
    let Some(local) = LOCALS.get(cpu) else {
        restore(saved);
        return Err(Error::Unadmitted);
    };
    if let Err(e) = local.check() {
        restore(saved);
        return Err(e);
    }
    if !super::smp::irq_vector_current(cpu) {
        restore(saved);
        return Err(Error::ChangedVector);
    }
    match local.stack.lock().push(saved) {
        Ok(id) => Ok(Token {
            id,
            _local: PhantomData,
        }),
        Err(e) => {
            restore(saved);
            Err(Error::Token(e))
        }
    }
}
fn mask() -> u64 {
    let saved;
    // SAFETY: CPL0, save the actual IF before masking; IRQ entries never enter Rust.
    unsafe {
        asm!("pushfq","pop {}","cli",out(reg)saved);
    }
    saved
}
fn restore(saved: u64) {
    // SAFETY: authentic saved IF, no guard or critical borrow survives this call.
    unsafe {
        if saved & (1 << 9) != 0 {
            asm!("sti", options(nostack));
        } else {
            asm!("cli", options(nostack));
        }
    }
}
