//! Authenticated home-CPU access to permanent schedulers; no remote Core access.
use crate::{Error, Host, Scheduler, SpawnTarget, TaskTransfer, wait::WaitDomain};
use alloc::{collections::VecDeque, sync::Arc};
use core::{ptr, sync::atomic::{AtomicPtr, AtomicUsize, Ordering}};
struct Slot<H: Host + 'static> {
    scheduler: AtomicPtr<Scheduler<'static, H>>,
    target: spin::Mutex<Option<SpawnTarget>>,
    pending: spin::Mutex<VecDeque<TaskTransfer<'static>>>,
    pending_count: AtomicUsize,
}
pub struct Homes<H: Host + 'static> {
    slots: [Slot<H>; 64],
    cpus: usize,
    capacity: usize,
    domain: Arc<WaitDomain>,
    queues: Arc<crate::queues::SharedQueues>,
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
    /// A returned scheduler reference must stay on that CPU for its
    /// entire lifetime of use; the Scheduler remains !Send and !Sync. The CPU
    /// identities and this authentication function never change or get reused.
    pub unsafe fn new(domain:Arc<WaitDomain>, capacity:usize, current_cpu: fn() -> Option<usize>) -> Result<Self, Error> {
        let cpus=domain.cpu_count();
        if capacity==0 { return Err(Error::Capacity); }
        let mut slots:[Slot<H>;64]=core::array::from_fn(|_| Slot { scheduler: AtomicPtr::new(ptr::null_mut()), target: spin::Mutex::new(None), pending:spin::Mutex::new(VecDeque::new()), pending_count: AtomicUsize::new(0) });
        for slot in &mut slots[..cpus] {slot.pending.get_mut().try_reserve_exact(capacity).map_err(|_|Error::Capacity)?;}
        let queues = Arc::new(crate::queues::SharedQueues::new(cpus, capacity, Arc::clone(&domain), current_cpu));
        Ok(Self {slots,cpus,capacity,domain,queues,current_cpu})
    }
    pub fn cpu_count(&self)->usize{self.cpus}
    pub fn migration_stats(&self) -> crate::queues::MigrationStats { self.queues.stats() }
    pub fn set_migration_enabled(&self, enabled: bool) { self.queues.set_migration_enabled(enabled); }
    pub fn migration_enabled(&self) -> bool { self.queues.migration_enabled() }
    pub fn set_cpu_capacity(&self, cpu: usize, cap: u16) { self.queues.set_cpu_capacity(cpu, cap); }
    pub fn set_topology(&self, topo: crate::topology::Topology) { self.queues.set_topology(topo); }
    pub fn boost_foreground(&self, floor: u16, until_ns: u64) { self.queues.boost_foreground(floor, until_ns); }
    pub fn has_zombies(&self, cpu: usize) -> bool { self.queues.has_zombies(cpu) }
    pub fn load_snapshot(&self, cpu: usize) -> crate::topology::CpuSnapshot { self.queues.load_snapshot(cpu) }
    pub fn kick_cpu(&self, cpu: usize) { self.queues.kick_cpu(cpu); }
    pub fn pin_current(&self) -> crate::MigrationGuard<'_> { crate::MigrationGuard::new(self) }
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
        let ptr = scheduler as *const _ as *mut Scheduler<'static, H>;
        slot.scheduler.compare_exchange(ptr::null_mut(), ptr, Ordering::Release, Ordering::Relaxed).map_err(|_| Error::Busy)?;
        self.queues.install_scheduler(cpu, ptr.cast());
        scheduler.attach_queues(Arc::clone(&self.queues), cpu);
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
    pub fn submit(&self,cpu:usize,mut package:TaskTransfer<'static>)->Result<(),(Error,TaskTransfer<'static>)>{
        if self.cpu().is_err() {return Err((Error::UnknownThread,package));}
        let target=match self.target(cpu){Ok(t)=>t,Err(e)=>return Err((e,package))};
        if package.prepared.owner!=target.owner {return Err((Error::UnknownThread,package));}
        let lease = match self.domain.begin_transfer(cpu) {
            Ok(lease) => lease,
            Err(error) => return Err((error, package)),
        };
        let previous;
        {
            let mut pending=self.slots[cpu].pending.lock();
            if pending.len()==self.capacity {
                drop(pending);
                drop(lease);
                return Err((Error::Capacity,package));
            }
            previous = core::mem::replace(&mut package.lease, lease);
            pending.push_back(package);
            self.slots[cpu].pending_count.store(pending.len(), Ordering::Release);
        }
        // A package taken and submitted again may already own a reservation.
        drop(previous);
        self.domain.notify_cpu(cpu);
        Ok(())
    }
    /// Only the authenticated destination removes a package. It must release
    /// this call's local queue guard before publishing to its own scheduler.
    pub fn take(&self)->Result<Option<TaskTransfer<'static>>,Error>{
        let slot = &self.slots[self.cpu()?];
        let mut pending = slot.pending.lock();
        let item = pending.pop_front();
        slot.pending_count.store(pending.len(), Ordering::Release);
        Ok(item)
    }
    /// Lock-free check for pending cross-CPU transfer packages on `cpu`.
    pub fn has_pending(&self, cpu: usize) -> bool {
        cpu < self.cpus && self.slots[cpu].pending_count.load(Ordering::Acquire) != 0
    }
    pub fn pending(&self,cpu:usize)->Result<usize,Error>{
        if cpu>=self.cpus {return Err(Error::UnknownThread);}
        Ok(self.slots[cpu].pending.lock().len())
    }

}

// The host fixtures retain pinned scheduler addresses for the process lifetime.
// End their domain when the last test home registry is torn down.
#[cfg(test)]
impl<H: Host> Drop for Homes<H> {
    fn drop(&mut self) {
        self.domain.close();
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
    fn make_homes(domain: Arc<crate::wait::WaitDomain>, capacity: usize) -> Homes<ModelHost> {
        // SAFETY: host-only immutable thread-local identity, no migration/IRQ.
        unsafe { Homes::<ModelHost>::new(domain, capacity, cpu) }.unwrap()
    }
    fn make_scheduler(id: usize, domain: Arc<crate::wait::WaitDomain>) -> &'static Scheduler<'static, ModelHost> {
        // SAFETY: model scheduler never dispatches and stays on this host thread.
        // Permanent retention preserves pinned address.
        let scheduler = unsafe { Scheduler::new_on_cpu(ModelHost(id), 1, domain, id) }.unwrap();
        Box::leak(unsafe { Pin::into_inner_unchecked(scheduler) })
    }
    #[test]
    fn lease_rollback_and_join_follow_payload_ownership() {
        use crate::{Exit, State, TransferLease, queues::RqItem};
        use core::sync::atomic::AtomicU64;
        static NEXT: AtomicU64 = AtomicU64::new(1);
        static FINISHED: AtomicU64 = AtomicU64::new(0);
        static DESTROYED: AtomicU64 = AtomicU64::new(0);
        static EPOCH: AtomicU64 = AtomicU64::new(17);
        struct Publisher;
        impl crate::wait::Notify for Publisher {
            fn wake_epoch(&self) -> Option<fn(usize) -> u64> {
                Some(|_| EPOCH.load(Ordering::Acquire))
            }
            fn notify(&self, _: usize) { EPOCH.fetch_add(1, Ordering::Release); }
            fn begin_transfer(&self, cpu: usize) -> Result<Option<TransferLease>, Error> {
                let ticket = NEXT.fetch_add(1, Ordering::Relaxed);
                if ticket > 4 { return Err(Error::Busy); }
                Ok(Some(TransferLease::new(cpu, 99, ticket, |cpu, generation, ticket| {
                    assert_eq!((cpu, generation), (0, 99));
                    let bit = 1 << ticket;
                    if ticket != 2 {
                        assert_ne!(DESTROYED.load(Ordering::Acquire) & bit, 0);
                    }
                    assert_eq!(FINISHED.fetch_or(bit, Ordering::Release) & bit, 0);
                })))
            }
        }
        struct Payload(u64);
        impl Drop for Payload {
            fn drop(&mut self) { DESTROYED.fetch_or(1 << self.0, Ordering::Release); }
        }
        let domain = WaitDomain::new(2, 2, Arc::new(Publisher)).unwrap();
        let homes = make_homes(domain.clone(), 1);
        for id in 0..2 {
            CPU.set(Some(id));
            homes.install(make_scheduler(id, domain.clone())).unwrap();
        }
        homes.set_migration_enabled(true);
        let target = homes.target(0).unwrap();
        let owned = |ticket| {
            let mut p = package(target);
            let payload = Payload(ticket);
            p.task = crate::SendTask::new(move |_| { drop(payload); Exit(0) });
            p
        };
        assert_eq!(homes.submit(1, package(target)).err().unwrap().0, Error::UnknownThread);
        assert_eq!(NEXT.load(Ordering::Relaxed), 1);
        assert!(homes.submit(0, owned(1)).is_ok());
        let (error, returned) = homes.submit(0, package(target)).err().unwrap();
        assert_eq!(error, Error::Capacity);
        assert!(returned.lease.is_none());
        assert_eq!(FINISHED.load(Ordering::Acquire), 1 << 2);
        assert_eq!(domain.epoch(0), 18);

        CPU.set(Some(0));
        let s = homes.current().unwrap();
        let mut pinned = s.spawn_package(homes.take().unwrap().unwrap()).unwrap();
        assert!(homes.submit(0, owned(3)).is_ok());
        assert!(matches!(s.spawn_package(homes.take().unwrap().unwrap()), Err(Error::Capacity)));
        assert_eq!(FINISHED.load(Ordering::Acquire), 0b1100);
        s.locked(|c| {
            let (RqItem::Pinned(i, id), _) = homes.queues.with_rq(0, 0, |rq| {
                let next = rq.pick_next(0).unwrap();
                rq.finish_curr(true);
                next
            }) else { panic!() };
            assert_eq!(id, pinned.id());
            c.slots[i].as_mut().unwrap().as_local_mut().unwrap().set_state(State::Exited(Exit(1)));
        });
        assert_eq!(s.try_join(&mut pinned), Ok(Some(Exit(1))));
        assert_eq!(FINISHED.load(Ordering::Acquire), 0b1110);
        assert!(homes.submit(0, owned(4).with_migratable(2, 0)).is_ok());
        let mut migrating = s.spawn_package(homes.take().unwrap().unwrap()).unwrap();
        CPU.set(Some(1));
        let (RqItem::Mig(mut m), _) = homes.queues.with_rq(1, 0, |rq| {
            let next = rq.pick_next(0).unwrap();
            rq.finish_curr(true);
            next
        }) else { panic!() };
        m.set_state(State::Exited(Exit(4)));
        homes.queues.push_zombie(m.lifecycle_home, m);
        CPU.set(Some(0));
        assert!(s.is_exited(migrating.id()));
        assert_eq!(FINISHED.load(Ordering::Acquire), 0b1110);
        assert_eq!(s.try_join(&mut migrating), Ok(Some(Exit(4))));
        assert_eq!(FINISHED.load(Ordering::Acquire), 0b11110);
        assert_eq!(homes.submit(0, package(target)).err().unwrap().0, Error::Busy);
        assert!(!homes.has_pending(0));
        CPU.set(None);
    }

    #[test]
    fn concurrent_homes_never_expose_a_peer_scheduler() {
        let domain=crate::wait::WaitDomain::new(4,4,Arc::new(Notify)).unwrap();
        let homes=Arc::new(make_homes(domain.clone(),2));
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
                    let scheduler=make_scheduler(id,domain);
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
        let homes=Box::leak(Box::new(make_homes(domain.clone(),2)));
        let access=Access::Homes(homes);
        let mut identities=std::vec![];
        for id in 0..2 {
            CPU.set(Some(id));
            let scheduler=make_scheduler(id,domain.clone());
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

    #[test]
    fn stress_cross_home_submit_take_notify_capacity_and_accounting() {
        use core::sync::atomic::{AtomicUsize, Ordering};
        use std::collections::BTreeSet;
        use std::sync::{Barrier, Mutex};
        let cpus = 4usize;
        let per_peer = 80usize;
        let expected_per_cpu = per_peer * (cpus - 1);
        let domain = crate::wait::WaitDomain::new(16, cpus, Arc::new(Notify)).unwrap();
        let homes = Arc::new(make_homes(domain.clone(), 4));
        let ready = Arc::new(Barrier::new(cpus));
        let sent_ids: Arc<[Mutex<BTreeSet<u64>>; 4]> = Arc::new(core::array::from_fn(|_| Mutex::new(BTreeSet::new())));
        let taken_ids: Arc<[Mutex<BTreeSet<u64>>; 4]> = Arc::new(core::array::from_fn(|_| Mutex::new(BTreeSet::new())));
        let total_capacity_retries = Arc::new(AtomicUsize::new(0));
        let done_senders = Arc::new(AtomicUsize::new(0));

        std::thread::scope(|scope| {
            for id in 0..cpus {
                let homes = &homes;
                let domain = domain.clone();
                let ready = &ready;
                let sent_ids = &sent_ids;
                let taken_ids = &taken_ids;
                let retries = &total_capacity_retries;
                let done_senders = &done_senders;
                scope.spawn(move || {
                    CPU.set(Some(id));
                    let scheduler = make_scheduler(id, domain.clone());
                    homes.install(scheduler).unwrap();
                    ready.wait();

                    let targets: std::vec::Vec<_> = (0..cpus).map(|c| homes.target(c).unwrap()).collect();
                    let mut my_taken = 0usize;
                    let drain_own = |taken_count: &mut usize| {
                        while let Some(pkg) = homes.take().unwrap() {
                            let tid = pkg.id().get();
                            assert!(taken_ids[id].lock().unwrap().insert(tid), "duplicate task transfer {tid} on cpu {id}");
                            *taken_count += 1;
                            drop(pkg);
                        }
                    };

                    for round in 0..per_peer {
                        for step in 0..(cpus - 1) {
                            let actual_dest = (id + 1 + ((step + round) % (cpus - 1))) % cpus;
                            let mut pkg = package(targets[actual_dest]);
                            let tid = pkg.id().get();
                            loop {
                                match homes.submit(actual_dest, pkg) {
                                    Ok(()) => {
                                        assert!(sent_ids[actual_dest].lock().unwrap().insert(tid));
                                        break;
                                    }
                                    Err((Error::Capacity, returned)) => {
                                        assert_eq!(returned.id().get(), tid);
                                        retries.fetch_add(1, Ordering::Relaxed);
                                        pkg = returned;
                                        drain_own(&mut my_taken);
                                        std::thread::yield_now();
                                    }
                                    Err((other, _)) => panic!("unexpected submit error: {other:?}"),
                                }
                            }
                            drain_own(&mut my_taken);
                        }
                    }
                    done_senders.fetch_add(1, Ordering::Release);
                    while done_senders.load(Ordering::Acquire) < cpus || my_taken < expected_per_cpu {
                        drain_own(&mut my_taken);
                        std::thread::yield_now();
                    }
                    drain_own(&mut my_taken);
                    assert_eq!(homes.pending(id), Ok(0));
                    assert!(homes.domain.epoch(id) >= expected_per_cpu as u64);
                    CPU.set(None);
                });
            }
        });
        for cpu in 0..cpus {
            let sent = sent_ids[cpu].lock().unwrap();
            let taken = taken_ids[cpu].lock().unwrap();
            assert_eq!(*sent, *taken, "sent/taken mismatch on cpu {cpu}");
            assert_eq!(taken.len(), expected_per_cpu);
            assert_eq!(homes.pending(cpu), Ok(0));
        }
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

impl<H:Host> crate::Thread for Homes<H> {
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
    fn migrate_disable_raw(&self) {
        crate::Thread::migrate_disable_raw(self.current().expect("authenticated scheduler access"))
    }
    fn migrate_enable_raw(&self) {
        crate::Thread::migrate_enable_raw(self.current().expect("authenticated scheduler access"))
    }
    unsafe fn exit(&self,result:crate::Exit)->! {
        // SAFETY: caller supplies Thread::exit's foreign-stack retirement proof;
        // current() authenticates the executing CPU before forwarding it.
        unsafe {crate::Thread::exit(self.current().expect("authenticated scheduler access"),result)}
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
    fn migrate_disable_raw(&self) {
        crate::Thread::migrate_disable_raw(self.current().expect("authenticated scheduler access"))
    }
    fn migrate_enable_raw(&self) {
        crate::Thread::migrate_enable_raw(self.current().expect("authenticated scheduler access"))
    }
    unsafe fn exit(&self,result:crate::Exit)->! {
        // SAFETY: caller supplies Thread::exit's foreign-stack retirement proof;
        // current() authenticates the executing CPU before forwarding it.
        unsafe {crate::Thread::exit(self.current().expect("authenticated scheduler access"),result)}
    }
}
