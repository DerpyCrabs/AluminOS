//! Shared Rust state transactions protected against local preemption.
#![forbid(unsafe_code)]
#[cfg(debug_assertions)]
use core::sync::atomic::{AtomicU64, Ordering};

pub(crate) struct LocalLock<T> {
    inner: spin::Mutex<T>,
    #[cfg(debug_assertions)]
    entrants: AtomicU64,
}

impl<T> LocalLock<T> {
    pub(crate) const fn new(value: T) -> Self {
        Self {
            inner: spin::Mutex::new(value),
            #[cfg(debug_assertions)]
            entrants: AtomicU64::new(0),
        }
    }

    pub(crate) fn with<R>(&self, operation: impl FnOnce(&mut T) -> R) -> R {
        crate::arch::runtime::with_local_interrupts_masked(|| {
            #[cfg(debug_assertions)]
            let _entry = crate::arch::runtime::current_cpu_index().map(|cpu| {
                let bit = 1u64 << cpu;
                assert_eq!(self.entrants.fetch_or(bit, Ordering::Relaxed) & bit, 0,
                    "recursive IRQ-masked lock acquisition on CPU {cpu}");
                Entry(&self.entrants, bit)
            });
            operation(&mut self.inner.lock())
        })
    }

    pub(crate) fn try_with<R>(&self, operation: impl FnOnce(&mut T) -> R) -> Option<R> {
        crate::arch::runtime::with_local_interrupts_masked(|| {
            let mut guard = self.inner.try_lock()?;
            Some(operation(&mut guard))
        })
    }
}

#[cfg(debug_assertions)]
struct Entry<'a>(&'a AtomicU64, u64);
#[cfg(debug_assertions)]
impl Drop for Entry<'_> {
    fn drop(&mut self) { self.0.fetch_and(!self.1, Ordering::Relaxed); }
}
