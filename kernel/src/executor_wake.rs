//! Fixed-owner executor wait/notify over authentic native scheduler homes.
#![forbid(unsafe_code)]
use aluminos_scheduler::{home::Access, Error, Thread, ThreadId, WaitResult, WaitToken};
use core::sync::atomic::{AtomicU64,Ordering};
use crate::thread_runtime::ClockIrq;

pub struct ExecutorWake {
    schedulers: Access<ClockIrq<'static>>,
    owner: ThreadId,
    token: WaitToken,
}
impl ExecutorWake {
    pub fn new(schedulers:impl Into<Access<ClockIrq<'static>>>,owner:ThreadId)->Result<Self,Error>{
        let schedulers=schedulers.into();
        if schedulers.current()?.current_id()!=owner{return Err(Error::UnknownThread);}
        Ok(Self{schedulers,owner,token:WaitToken::new()?})
    }
    /// Independent wait identity for the calling task on the same admitted homes.
    pub fn for_current(&self)->Result<Self,Error> {
        Self::new(self.schedulers,self.current_id()?)
    }
    pub fn current_id(&self)->Result<ThreadId,Error>{Ok(self.schedulers.current()?.current_id())}
    pub fn is_owner(&self)->Result<bool,Error>{Ok(self.current_id()?==self.owner)}
    pub fn wait(&self,epoch:&AtomicU64,observed:u64,deadline_ns:Option<u64>)->Result<WaitResult,Error>{
        if !self.is_owner()?{return Err(Error::UnknownThread);}
        Ok(self.schedulers.current()?.wait(&self.token,deadline_ns,&mut ||epoch.load(Ordering::Acquire)==observed))
    }
    pub fn notify(&self)->Result<usize,Error>{
        // This is the producer's own scheduler. The shared WaitDomain selects
        // owner waiters and publishes their CPU epochs before issuing IPIs.
        Ok(self.schedulers.current()?.wake(&self.token,true))
    }
}
