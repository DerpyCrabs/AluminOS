//! Bounded TCB identity registry shared by the personality's native tasks.
#![forbid(unsafe_code)]
use crate::native::{Error, Result, TaskId};

#[derive(Clone, Copy)]
struct Registration {
    address: usize,
    task: TaskId,
}

/// This table owns identities, never TCB memory or task execution. Callers must
/// keep registered addresses live and quiesce all name queries before removal.
/// Methods are bounded and never schedule or invoke callbacks. Callers mask local
/// IRQs before entry if an IRQ could otherwise reenter this service.
pub struct Registry<const N: usize> {
    entries: spin::Mutex<[Option<Registration>; N]>,
}
impl<const N: usize> Registry<N> {
    pub const fn new() -> Self {
        Self { entries: spin::Mutex::new([None; N]) }
    }
    pub fn insert(&self, address: usize, task: TaskId) -> Result<()> {
        if address == 0 || address % 8 != 0 { return Err(Error::Invalid); }
        let mut entries = self.entries.lock();
        if entries.iter().flatten().any(|r| r.address == address || r.task == task) {
            return Err(Error::AlreadyExists);
        }
        let slot = entries.iter_mut().find(|r| r.is_none()).ok_or(Error::HandleLimit)?;
        *slot = Some(Registration { address, task });
        Ok(())
    }
    pub fn remove(&self, address: usize) -> Result<()> {
        let mut entries = self.entries.lock();
        let slot = entries.iter_mut().find(|r| r.is_some_and(|r| r.address == address))
            .ok_or(Error::Missing)?;
        *slot = None;
        Ok(())
    }
    pub fn task(&self, address: usize) -> Result<TaskId> {
        self.entries.lock().iter().flatten().find(|r| r.address == address)
            .map(|r| r.task).ok_or(Error::Missing)
    }
}
