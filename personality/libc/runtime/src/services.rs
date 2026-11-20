//! Borrow-free scheduling facade: never takes a mutable Runtime/descriptor ledger.
use crate::{
    abi::{self, Timespec},
    native::*,
};
use core::sync::atomic::AtomicI32;
pub struct Services<'a, B: NativeServices>(pub &'a B);
impl<B: NativeServices> Services<'_, B> {
    pub fn futex_tid(&self) -> i32 {
        self.0.task_id().get() as i32
    }
    pub fn component_id(&self) -> i32 {
        self.0.component_id().get() as i32
    }
    pub fn wait(&self, word: &AtomicI32, expected: i32, timeout: Option<Timespec>) -> Result<()> {
        let timeout = timeout.map(abi::timeout).transpose()?;
        self.0.compare_park(word, expected, timeout)
    }
    pub fn wake(&self, word: &AtomicI32, all: bool) -> Result<()> {
        self.0.wake(word, if all { Wake::All } else { Wake::One }).map(|_| ())
    }
    pub fn yield_now(&self) {
        self.0.yield_now();
    }
    pub fn clock(&self, id: i32) -> Result<Timespec> {
        let time = self.0.clock(abi::clock(id)?)?;
        if time.nanos >= 1_000_000_000 {
            return Err(Error::Io);
        }
        Ok(Timespec {
            seconds: time.seconds,
            nanos: i64::from(time.nanos),
        })
    }
    pub fn entropy(&self, output: &mut [u8]) -> Result<()> {
        self.0.entropy(output)
    }
    pub fn diagnostic(&self, message: &[u8]) {
        self.0.diagnostic(message);
    }
    pub fn fatal(&self) -> ! {
        self.0.fatal()
    }
    pub fn exit_task(&self) -> ! {
        self.0.exit_task()
    }
    pub fn task_name(&self, task: TaskId, output: &mut [u8]) -> Result<usize> {
        self.0.task_name(task, output)
    }
}
