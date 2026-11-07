#![forbid(unsafe_code)]
//! Fixed-home ext4 service. Device ownership stays here through task shutdown;
//! clients borrow only the channel, never the worker or its mounted session.
use crate::{acpi_host::BootstrapHost, ext4_channel::Channel};
use aluminos_block::BlockDevice;
use aluminos_ext4::{Error, mailbox::Worker, owner::Owner};
use aluminos_scheduler::{Thread, ThreadId};
use core::cell::{Cell, RefCell};

#[derive(Clone,Copy,PartialEq,Eq)]
enum Phase { Ready, Running, Stopped }

/// Retain this owner for the full mount lifetime. It can be stack-owned for a
/// bounded invocation or permanently allocated by the runtime before dispatch.
/// Its borrowing API does not extend lifetimes or permit cross-CPU access.
pub struct Service<'h,D:BlockDevice> {
    channel:Channel<'h>,
    home:ThreadId,
    worker:RefCell<Option<Worker<D>>>,
    phase:Cell<Phase>,
}
impl<'h,D:BlockDevice> Service<'h,D> {
    /// Construction is performed under the caller's allocator mask. A failed
    /// setup returns the original device owner instead of abandoning it.
    pub fn new(host:&'h BootstrapHost,home:ThreadId,owner:Owner<D>)->Result<Self,(Error,Owner<D>)>{
        let channel=match Channel::new(host,home){Ok(channel)=>channel,Err(error)=>return Err((error,owner))};
        let worker=Worker::new(owner).map_err(|owner|(Error::State,owner))?;
        Ok(Self{channel,home,worker:RefCell::new(Some(worker)),phase:Cell::new(Phase::Ready)})
    }
    pub fn channel(&self)->&Channel<'h>{&self.channel}
    pub fn share(&mut self,clients:&'static crate::personality_backend::NativeSchedulerAccess)->Result<(),Error>{
        if self.phase.get()!=Phase::Ready{return Err(Error::State)}
        self.channel.share(clients)
    }
    /// Run on the retained home scheduler without an outer IRQ mask. The caller
    /// asks to stop only after it has stopped publishing new client work. Live
    /// handles, accepted requests and deferred closes still prevent shutdown.
    /// A false predicate runs for the lifetime of a permanent mount.
    pub fn run(&self,thread:&dyn Thread,mut stopping:impl FnMut()->bool)->Result<(),Error>{
        if thread.scheduler_id()!=self.home||self.phase.get()!=Phase::Ready{return Err(Error::State)}
        self.phase.set(Phase::Running);
        loop {
            // step never switches tasks; no RefCell borrow survives a wait.
            self.channel.step(thread,self.worker.borrow_mut().as_mut().ok_or(Error::State)?);
            if self.channel.idle(){
                if stopping()&&self.channel.retirement_status().0==0{
                    self.channel.seal(thread)?;
                    self.phase.set(Phase::Stopped);return Ok(())
                }
                self.channel.wait_for_work(thread,&mut ||stopping()&&self.channel.retirement_status().0==0);
            }else{thread.yield_now();}
        }
    }
    /// A permanent service allocation may return its device after shutdown;
    /// stale channel references remain sealed. Extraction succeeds only once.
    pub fn take_owner(&self)->Result<Owner<D>,Error>{
        if self.phase.get()!=Phase::Stopped||!self.channel.idle()||self.channel.retirement_status()!=(0,None){return Err(Error::State)}
        let worker=self.worker.borrow_mut().take().ok_or(Error::State)?;
        match worker.into_owner(){Ok(owner)=>Ok(owner),Err(worker)=>{*self.worker.borrow_mut()=Some(worker);Err(Error::State)}}
    }
    /// Call after joining the service task. Borrowed channels/files prevent
    /// moving the service while in use. Incomplete shutdown returns ownership
    /// intact; a failed owner must not be turned into an apparently clean mount.
    pub fn into_owner(self)->Result<Owner<D>,Self>{
        if self.phase.get()!=Phase::Stopped||!self.channel.idle()||self.channel.retirement_status()!=(0,None){return Err(self)}
        let Some(worker)=self.worker.borrow_mut().take()else{return Err(self)};
        match worker.into_owner(){Ok(owner)=>Ok(owner),Err(worker)=>{*self.worker.borrow_mut()=Some(worker);Err(self)}}
    }
}
