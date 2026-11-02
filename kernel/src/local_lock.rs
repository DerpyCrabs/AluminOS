//! Short shared Rust state transactions that cannot strand a local lock owner.
//! No callback into foreign code, wait, scheduler operation or escaping borrow.
#![forbid(unsafe_code)]
pub(crate) struct LocalLock<T>(spin::Mutex<T>);
impl<T> LocalLock<T> {
    pub(crate) fn new(value:T)->Self {Self(spin::Mutex::new(value))}
    pub(crate) fn with<R>(&self, operation:impl FnOnce(&mut T)->R)->R {
        crate::arch::runtime::with_local_interrupts_masked(|| operation(&mut self.0.lock()))
    }
}
