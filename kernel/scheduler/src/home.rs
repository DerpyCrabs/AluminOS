//! Authenticated home-CPU access to permanent schedulers; no remote Core access.
use crate::{Error, Host, Scheduler, SpawnTarget, TaskTransfer, wait::WaitDomain};
use alloc::{collections::VecDeque, sync::Arc};
use core::{ptr, sync::atomic::{AtomicPtr, Ordering}};
struct Slot<H: Host + 'static> {
    scheduler: AtomicPtr<Scheduler<'static, H>>,
    target: spin::Mutex<Option<SpawnTarget>>,
    pending: spin::Mutex<VecDeque<TaskTransfer<'static>>>,
}
pub struct Homes<H: Host + 'static> {
    slots: [Slot<H>; 64],
    cpus: usize,
    capacity: usize,
    domain: Arc<WaitDomain>,
    current_cpu: fn() -> Option<usize>,
}
// SAFETY: no shared access to Scheduler is granted across CPUs. current() only
// dereferences the authenticated home slot. Remote callers can copy SpawnTarget
// under its mutex, never obtain a scheduler pointer. All owners are permanent.
unsafe impl<H: Host> Sync for Homes<H> {}
impl<H: Host> Homes<H> {
    /// # Safety
    /// current_cpu authenticates a fixed CPU; unsupported entry returns None.
    /// IRQ handlers must never enter this service (or must return None there).
    /// All execution is cooperative without CPU
    /// migration. A returned scheduler reference must stay on that CPU for its
    /// entire lifetime of use; the Scheduler remains !Send and !Sync. The CPU
    /// identities and this authentication function never change or get reused.
    pub unsafe fn new(domain:Arc<WaitDomain>, capacity:usize, current_cpu: fn() -> Option<usize>) -> Result<Self, Error> {
        let cpus=domain.cpu_count();
        if capacity==0 { return Err(Error::Capacity); }
        let mut slots:[Slot<H>;64]=core::array::from_fn(|_| Slot { scheduler: AtomicPtr::new(ptr::null_mut()), target: spin::Mutex::new(None), pending:spin::Mutex::new(VecDeque::new()) });
        for slot in &mut slots[..cpus] {slot.pending.get_mut().try_reserve_exact(capacity).map_err(|_|Error::Capacity)?;}
        Ok(Self {slots,cpus,capacity,domain,current_cpu})
    }
    pub fn cpu_count(&self)->usize{self.cpus}
    /// Wake the home dispatcher after publishing work outside the transfer queue.
    pub fn notify_home(&self, cpu:usize)->Result<(),Error>{
        if cpu>=self.cpus {return Err(Error::UnknownThread);}
        self.domain.notify_cpu(cpu);
        Ok(())
    }
    fn cpu(&self) -> Result<usize, Error> { (self.current_cpu)().filter(|cpu| *cpu < self.cpus).ok_or(Error::UnknownThread) }
    /// Publish an already pinned, permanently retained home scheduler once.
    /// A sole-CPU scheduler is admitted only to the one-CPU home0 registry.
    pub fn install(&self, scheduler: &'static Scheduler<'static, H>) -> Result<(), Error> {
        let cpu = self.cpu()?;
        let target = scheduler.target();
        if target.cpu() != Some(cpu) && !(self.cpus == 1 && cpu == 0 && target.cpu().is_none()) { return Err(Error::UnknownThread); }
        if let Some((domain,_))=&scheduler.shared {
            if !Arc::ptr_eq(domain,&self.domain) {return Err(Error::UnknownThread);}
        }
        let slot = &self.slots[cpu];
        let mut published = slot.target.lock();
        if published.is_some() { return Err(Error::Busy); }
        slot.scheduler.compare_exchange(ptr::null_mut(), scheduler as *const _ as *mut _, Ordering::Release, Ordering::Relaxed).map_err(|_| Error::Busy)?;
        *published = Some(target);
        Ok(())
    }
    pub fn current(&self) -> Result<&'static Scheduler<'static, H>, Error> {
        let pointer = self.slots[self.cpu()?].scheduler.load(Ordering::Acquire);
        if pointer.is_null() { return Err(Error::UnknownThread); }
        // SAFETY: install retains a pinned static scheduler, validates its home,
        // and publishes only once. The constructor authenticates this exact CPU.
        Ok(unsafe { &*pointer })
    }
    pub fn target(&self, cpu: usize) -> Result<SpawnTarget, Error> {
        if cpu >= self.cpus { return Err(Error::UnknownThread); }
        self.slots[cpu].target.lock().ok_or(Error::UnknownThread)
    }
    /// Ownership stays with the caller on rejection. Allocate and dispose owners
    /// under their usual Host masks; no queue guard spans notify/spawn/drop.
    pub fn submit(&self,cpu:usize,package:TaskTransfer<'static>)->Result<(),(Error,TaskTransfer<'static>)>{
        if self.cpu().is_err() {return Err((Error::UnknownThread,package));}
        let target=match self.target(cpu){Ok(t)=>t,Err(e)=>return Err((e,package))};
        if package.prepared.owner!=target.owner {return Err((Error::UnknownThread,package));}
        {
            let mut pending=self.slots[cpu].pending.lock();
            if pending.len()==self.capacity {return Err((Error::Capacity,package));}
            pending.push_back(package);
        }
        self.domain.notify_cpu(cpu);
        Ok(())
    }
    /// Only the authenticated destination removes a package. It must release
    /// this call's local queue guard before publishing to its own scheduler.
    pub fn take(&self)->Result<Option<TaskTransfer<'static>>,Error>{
        Ok(self.slots[self.cpu()?].pending.lock().pop_front())
    }
    pub fn pending(&self,cpu:usize)->Result<usize,Error>{
        if cpu>=self.cpus {return Err(Error::UnknownThread);}
        Ok(self.slots[cpu].pending.lock().len())
    }

}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use alloc::{boxed::Box, sync::Arc};
    use core::{cell::Cell, pin::Pin};
    std::thread_local! { static CPU: Cell<Option<usize>> = const {Cell::new(None)}; }
    fn cpu() -> Option<usize> { CPU.with(Cell::get) }
    struct ModelHost(usize);
    // SAFETY: hosted model only, no context switching or hardware IRQs. Every
    // operation authenticates its host thread's assigned fixed CPU identity.
    unsafe impl Host for ModelHost {
        type Mask=();
        fn disable(&self) { assert_eq!(cpu(),Some(self.0)); }
        fn restore(&self,_:()) { assert_eq!(cpu(),Some(self.0)); }
        fn now_ns(&self)->u64 { assert_eq!(cpu(),Some(self.0)); 0 }
    }
    struct Notify;
    impl crate::wait::Notify for Notify { fn notify(&self,_:usize) {} }
    struct ModelStack(alloc::boxed::Box<[u128]>);
    // SAFETY: exclusively owned aligned stable allocation; model never dispatches.
    unsafe impl crate::Stack for ModelStack {
        fn bounds(&self)->(usize,usize){let p=self.0.as_ptr() as usize;(p,p+self.0.len()*16)}
    }
    struct ModelTls;
    // SAFETY: model backend never dereferences or installs the null TP.
    unsafe impl crate::Tls for ModelTls {fn thread_pointer(&self)->usize{0}}
    fn package(target:SpawnTarget)->TaskTransfer<'static>{
        TaskTransfer::new(target.prepare_thread().unwrap(),Box::new(ModelStack(std::vec![0;512].into_boxed_slice())),Box::new(ModelTls),crate::SendTask::new(|_|crate::Exit(0)))
    }
    #[test]
    fn concurrent_homes_never_expose_a_peer_scheduler() {
        // SAFETY: host-only immutable thread-local identity, no migration/IRQ.
        let domain=crate::wait::WaitDomain::new(4,4,Arc::new(Notify)).unwrap();
        let homes=Arc::new(unsafe{Homes::<ModelHost>::new(domain.clone(),2,cpu)}.unwrap());
        assert!(homes.current().is_err());
        assert!(homes.target(0).is_err());
        let before=domain.epoch(2);
        homes.notify_home(2).unwrap();
        assert_ne!(before,domain.epoch(2));
        assert_eq!(homes.notify_home(4),Err(Error::UnknownThread));
        let barrier=std::sync::Barrier::new(4);
        std::thread::scope(|scope|{
            for id in 0..4 {
                let homes=&homes; let domain=domain.clone(); let barrier=&barrier;
                scope.spawn(move || {
                    CPU.set(Some(id));
                    // SAFETY: model scheduler never dispatches and stays on this
                    // host thread. Permanent retention preserves pinned address.
                    let scheduler=unsafe{Scheduler::new_on_cpu(ModelHost(id),1,domain,id)}.unwrap();
                    let scheduler=Box::leak(unsafe{Pin::into_inner_unchecked(scheduler)});
                    homes.install(scheduler).unwrap();
                    assert_eq!(homes.install(scheduler),Err(Error::Busy));
                    barrier.wait();
                    for peer in 0..4 { assert_eq!(homes.target(peer).unwrap().cpu(),Some(peer)); }
                    assert!(core::ptr::eq(homes.current().unwrap(),scheduler));
                    assert_eq!(homes.current().unwrap().current_id(),scheduler.current_id());
                    assert!(homes.target(4).is_err());
                    if id==0 {
                        let target=homes.target(1).unwrap();
                        let wrong=package(target);let wrong_id=wrong.id();
                        let (error,returned)=homes.submit(2,wrong).err().unwrap();
                        assert_eq!(error,Error::UnknownThread);assert_eq!(returned.id(),wrong_id);drop(returned);
                        for _ in 0..2 {assert!(homes.submit(1,package(target)).is_ok());}
                        let overflow=package(target);let overflow_id=overflow.id();
                        let (error,returned)=homes.submit(1,overflow).err().unwrap();
                        assert_eq!(error,Error::Capacity);assert_eq!(returned.id(),overflow_id);drop(returned);
                        assert_eq!(homes.pending(1),Ok(2));
                    }
                    barrier.wait();
                    if id==1 {
                        assert_eq!(homes.domain.epoch(1),2);
                        let first=homes.take().unwrap().unwrap();
                        let second=homes.take().unwrap().unwrap();
                        assert!(first.id().get()<second.id().get());
                        drop(first);drop(second);
                    }
                    barrier.wait();
                    assert_eq!(homes.pending(1),Ok(0));
                    assert!(homes.take().unwrap().is_none());
                    CPU.set(None);
                    assert!(homes.current().is_err());
                });
            }
        });
    }

    #[test]
    fn retained_thread_access_resolves_each_executing_home() {
        use crate::Thread;
        let domain=crate::wait::WaitDomain::new(4,2,Arc::new(Notify)).unwrap();
        // SAFETY: the model changes CPU identity only between calls; it never
        // dispatches a task or retains a scheduler reference across calls.
        let homes=Box::leak(Box::new(unsafe{Homes::<ModelHost>::new(domain.clone(),2,cpu)}.unwrap()));
        let access=Access::Homes(homes);
        let mut identities=std::vec![];
        for id in 0..2 {
            CPU.set(Some(id));
            let scheduler=unsafe{Scheduler::new_on_cpu(ModelHost(id),1,domain.clone(),id)}.unwrap();
            let scheduler=Box::leak(unsafe{Pin::into_inner_unchecked(scheduler)});
            homes.install(scheduler).unwrap();
            identities.push((scheduler.scheduler_id(),scheduler.id()));
        }
        assert_ne!(identities[0].0,identities[1].0);
        let token=crate::WaitToken::new().unwrap();
        for id in [0,1,0,1] {
            CPU.set(Some(id));
            assert_eq!((access.scheduler_id(),access.id()),identities[id]);
            assert_eq!(access.wake(&token,true),0);
        }
        CPU.set(None);
        assert!(access.current().is_err());
        assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(||access.id())).is_err());
    }
}

/// Shared interfaces can retain a sole-CPU reference or an authenticated home
/// service. Neither variant permits fetching a remote execution context.
pub enum Access<H: Host + 'static> {
    Local(&'static Scheduler<'static,H>),
    Homes(&'static Homes<H>),
}
impl<H:Host> Copy for Access<H> {}
impl<H:Host> Clone for Access<H> { fn clone(&self)->Self{*self} }
impl<H:Host> From<&'static Scheduler<'static,H>> for Access<H> {
    fn from(scheduler:&'static Scheduler<'static,H>)->Self{Self::Local(scheduler)}
}
impl<H:Host> From<&'static Homes<H>> for Access<H> {
    fn from(homes:&'static Homes<H>)->Self{Self::Homes(homes)}
}
impl<H:Host> Access<H> {
    /// Local retains Scheduler::new's sole-home caller contract. Homes checks
    /// current CPU on every access and fails before any unknown-slot dereference.
    pub fn current(&self)->Result<&'static Scheduler<'static,H>,Error>{
        match self {Self::Local(scheduler)=>Ok(*scheduler),Self::Homes(homes)=>homes.current()}
    }
}

/// Resolve the executing CPU for each operation. A shared filesystem client
/// can retain this access instead of retaining the scheduler that opened a
/// descriptor. This never accesses a remote scheduler's execution context.
impl<H:Host> crate::Thread for Access<H> {
    fn scheduler_id(&self)->crate::ThreadId {
        crate::Thread::scheduler_id(self.current().expect("authenticated scheduler access"))
    }
    fn id(&self)->crate::ThreadId {
        crate::Thread::id(self.current().expect("authenticated scheduler access"))
    }
    fn yield_now(&self) {
        crate::Thread::yield_now(self.current().expect("authenticated scheduler access"))
    }
    fn join(&self,handle:&mut crate::JoinHandle)->Result<crate::Exit,Error> {
        crate::Thread::join(self.current()?,handle)
    }
    fn wait(&self,token:&crate::WaitToken,deadline:Option<u64>,unchanged:&mut dyn FnMut()->bool)->crate::WaitResult {
        crate::Thread::wait(self.current().expect("authenticated scheduler access"),token,deadline,unchanged)
    }
    fn wake(&self,token:&crate::WaitToken,all:bool)->usize {
        crate::Thread::wake(self.current().expect("authenticated scheduler access"),token,all)
    }
    unsafe fn exit(&self,result:crate::Exit)->! {
        // SAFETY: caller supplies Thread::exit's foreign-stack retirement proof;
        // current() authenticates the executing CPU before forwarding it.
        unsafe {crate::Thread::exit(self.current().expect("authenticated scheduler access"),result)}
    }
}
