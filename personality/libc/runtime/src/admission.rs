//! Local reentry detection, separate from shared metadata exclusion (ADR0116).
#![forbid(unsafe_code)]
use core::{marker::PhantomData, sync::atomic::{AtomicU64, Ordering}};
use crate::native::{Error, Result};
/// Cpu slots are authenticated by the native backend, never supplied by C.
pub struct Admission { busy: AtomicU64 }
pub struct Guard<'a> { admission: &'a Admission, bit: u64, _local: PhantomData<*mut ()> }
impl Admission {
    pub const fn new() -> Self { Self { busy: AtomicU64::new(0) } }
    pub fn is_idle(&self, cpu: usize) -> bool { cpu < 64 && self.busy.load(Ordering::Acquire) & (1u64 << cpu) == 0 }
    pub fn enter(&self, cpu: usize) -> Result<Guard<'_>> {
        if cpu >= 64 { return Err(Error::Denied); }
        let bit = 1u64 << cpu;
        if self.busy.fetch_or(bit, Ordering::AcqRel) & bit != 0 { return Err(Error::Busy); }
        Ok(Guard { admission: self, bit, _local: PhantomData })
    }
}
impl Drop for Guard<'_> {
    fn drop(&mut self) { self.admission.busy.fetch_and(!self.bit, Ordering::Release); }
}
