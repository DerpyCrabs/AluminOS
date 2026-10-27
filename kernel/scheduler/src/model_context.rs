//! Hosted state-model backend. No architecture source or switching is executed.
#[derive(Default)]
pub struct Context;
impl Context {
    /// # Safety
    /// Same ownership contract as the production context; this backend does not
    /// dereference the stack or TLS and cannot dispatch a task.
    pub unsafe fn initialize(_: usize, _: usize, _: usize, _: extern "C" fn(usize) -> !, _: usize) -> Self {
        Self
    }
}
/// # Safety
/// Hosted tests must never dispatch. Fail loudly rather than simulate a switch.
pub unsafe fn switch(_: *mut Context, _: *const Context) {
    panic!("hosted scheduler model cannot switch contexts")
}
