//! Owned foreground IRQ notifications. An epoch prompts a receipt recheck;
//! it never proves that a GPU command or display flip has completed.
#![forbid(unsafe_code)]
use alloc::sync::{Arc,Weak};
use core::sync::atomic::{AtomicBool,AtomicU64,Ordering};
use aluminos_platform::{IrqSource,IrqObservation,IrqObservations,IRQ_OBSERVATION_CAPACITY};
use aluminos_scheduler::{Thread,WaitToken};

pub(crate) struct Event {epoch:AtomicU64,closed:AtomicBool,token:WaitToken}
impl Event {
    pub(crate) fn new()->Option<Arc<Self>> {
        Some(Arc::new(Self {epoch:AtomicU64::new(0),closed:AtomicBool::new(false),token:WaitToken::new().ok()?}))
    }
    pub(crate) fn snapshot(&self)->u64 {self.epoch.load(Ordering::Acquire)}
    pub(crate) fn notify(&self) {
        self.epoch.fetch_add(1,Ordering::Release);
        crate::smp_runtime::homes().current().expect("event notification home").wake(&self.token,true);
    }
    pub(crate) fn wait(&self,observed:u64,deadline:u64) {
        for _ in 0..32 {
            if self.closed.load(Ordering::Acquire) || self.snapshot()!=observed {return;}
            core::hint::spin_loop();
        }
        // The caller retains this Event across registration and suspension.
        // WaitDomain rechecks under its registration lock, closing the race
        // with an IRQ or host signal between the original poll and parking.
        crate::smp_runtime::homes().current().expect("event waiter home")
            .wait(&self.token,(deadline!=u64::MAX).then_some(deadline),&mut ||
                !self.closed.load(Ordering::Acquire) && self.snapshot()==observed);
    }
    fn close(&self) {self.closed.store(true,Ordering::Release);self.notify();}
}
struct Entry {event:Weak<Event>,interrupt:Weak<Event>,home:usize,source:IrqSource,seen:IrqObservation}
static EVENTS:spin::Mutex<[Option<Entry>;IRQ_OBSERVATION_CAPACITY]>=spin::Mutex::new([const{None};IRQ_OBSERVATION_CAPACITY]);
static EVENTS_HOME_MASK:AtomicU64=AtomicU64::new(0);
static SERVICE_EPOCH:AtomicU64=AtomicU64::new(0);
pub(crate) fn service_epoch()->u64 {SERVICE_EPOCH.load(Ordering::Acquire)}
fn refresh_events_mask(entries:&[Option<Entry>;IRQ_OBSERVATION_CAPACITY]) {
    let mut mask = 0u64;
    for entry in entries.iter().flatten() {
        if entry.home < 64 { mask |= 1u64 << entry.home; }
    }
    EVENTS_HOME_MASK.store(mask, Ordering::Release);
}
/// The device owns registration; waiters own only an independent notification.
/// Dropping registration removes the producer and wakes retained waiters before
/// device storage can disappear. No raw device pointer reaches a waiter.
pub(crate) struct Registration {event:Arc<Event>,interrupt:Arc<Event>}
impl Registration {
    pub(crate) fn new(home:usize,source:IrqSource)->Option<Self> {
        Self::with_event(home,source,Event::new()?)
    }
    pub(crate) fn with_event(home:usize,source:IrqSource,event:Arc<Event>)->Option<Self> {
        if !crate::smp_runtime::admitted() || home>=crate::smp_runtime::homes().cpu_count(){return None;}
        let interrupt=Event::new()?;
        let installed=crate::arch::runtime::with_local_interrupts_masked(||{
            let mut entries=EVENTS.lock();
            let Some(slot)=entries.iter_mut().find(|slot|slot.is_none()) else{return false;};
            *slot=Some(Entry {event:Arc::downgrade(&event),interrupt:Arc::downgrade(&interrupt),home,source,seen:source.observe()});
            refresh_events_mask(&entries);
            true
        });
        if !installed{return None;}
        crate::smp_runtime::notify_home(home);
        Some(Self {event,interrupt})
    }
    pub(crate) fn event(&self)->Arc<Event> {self.event.clone()}
    /// Source-only event: client/software notifications cannot wake the IRQ worker.
    pub(crate) fn interrupt_event(&self)->Arc<Event> {self.interrupt.clone()}
}
impl Drop for Registration {
    fn drop(&mut self) {
        let close_shared_event = crate::arch::runtime::with_local_interrupts_masked(||{
            let mut entries=EVENTS.lock();
            for slot in entries.iter_mut() {
                if slot.as_ref().is_some_and(|entry|entry.interrupt.as_ptr()==Arc::as_ptr(&self.interrupt)){*slot=None;break;}
            }
            refresh_events_mask(&entries);
            !entries.iter().flatten().any(|entry| entry.event.as_ptr() == Arc::as_ptr(&self.event))
        });
        self.interrupt.close();
        if close_shared_event { self.event.close(); }
    }
}
/// Capture before servicing; the idle boundary rechecks these observations.
pub(crate) fn observations(home:usize)->IrqObservations {
    if home >= 64 || (EVENTS_HOME_MASK.load(Ordering::Acquire) & (1u64 << home)) == 0 {
        return IrqObservations::default();
    }
    crate::arch::runtime::with_local_interrupts_masked(||{
        let entries=EVENTS.lock();let mut result=IrqObservations::default();
        for entry in entries.iter().flatten().filter(|entry|entry.home==home) {
            // Multiple devices/events may share the permanently owned IRQ.
            result.add(entry.source.observe());
        }
        result
    })
}
pub(crate) fn has_pending(home:usize)->bool {
    if home >= 64 || (EVENTS_HOME_MASK.load(Ordering::Acquire) & (1u64 << home)) == 0 {
        return false;
    }
    let Some(entries) = EVENTS.try_lock() else {
        return true;
    };
    entries.iter().flatten().any(|entry| entry.home == home && !entry.seen.is_current())
}
pub(crate) fn service(home:usize) {
    if home >= 64 || (EVENTS_HOME_MASK.load(Ordering::Acquire) & (1u64 << home)) == 0 {
        return;
    }
    let pending=crate::arch::runtime::with_local_interrupts_masked(||{
        let mut entries=EVENTS.lock();let mut pending:[Option<(Arc<Event>,Arc<Event>)>;IRQ_OBSERVATION_CAPACITY]=[const{None};IRQ_OBSERVATION_CAPACITY];
        for (index,entry) in entries.iter_mut().flatten().filter(|entry|entry.home==home).enumerate() {
            let now=entry.source.observe();
            if !entry.seen.is_current(){pending[index]=entry.event.upgrade().zip(entry.interrupt.upgrade());}
            // Capture before checking the old value: a later IRQ remains pending.
            entry.seen=now;
        }
        pending
    });
    // Scheduler wakeups run after releasing the registry and local mask.
    let mut fired = false;
    for (event,interrupt) in pending.into_iter().flatten(){fired=true;interrupt.notify();event.notify();}
    if fired {SERVICE_EPOCH.fetch_add(1,Ordering::Release);}
}
