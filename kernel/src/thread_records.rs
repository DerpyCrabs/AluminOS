//! Reserved ownership slots. Metadata remains readable while an owner is edited.
#![forbid(unsafe_code)]
extern crate alloc;
use alloc::vec::Vec;
use spin::Mutex;
struct Slot<T, V> { reserved: bool, value: Option<T>, view: Option<V> }
enum Storage<T,V,const N:usize> { Fixed([Slot<T,V>;N]), Memory(Vec<Slot<T,V>>) }
impl<T,V,const N:usize> Storage<T,V,N> {
    fn slice(&self)->&[Slot<T,V>] {match self {Self::Fixed(s)=>s,Self::Memory(s)=>s}}
    fn slice_mut(&mut self)->&mut [Slot<T,V>] {match self {Self::Fixed(s)=>s,Self::Memory(s)=>s}}
    fn available(&mut self)->Option<usize> {
        if let Some(index)=self.slice().iter().position(|s|!s.reserved&&s.value.is_none()) {return Some(index);}
        let Self::Memory(slots)=self else{return None;};
        slots.try_reserve(1).ok()?;
        let index=slots.len();slots.push(Slot{reserved:false,value:None,view:None});Some(index)
    }
}
pub struct Records<T, V, const N: usize> { slots: Mutex<Storage<T,V,N>> }
pub struct Lease<'a, T, V: Copy, const N: usize> {
    records: &'a Records<T, V, N>, index: usize, value: Option<T>, view: Option<V>,
}
impl<T, V: Copy, const N: usize> Records<T, V, N> {
    pub const fn new() -> Self { Self { slots: Mutex::new(Storage::Fixed([const { Slot { reserved: false, value: None, view: None } }; N])) } }
    /// Stable indices, fallible metadata growth, and no owner movement across a
    /// live lease: leased values are retained by the Lease, never a slot borrow.
    pub const fn memory_backed()->Self {Self {slots:Mutex::new(Storage::Memory(Vec::new()))}}
    pub fn len(&self)->usize {self.slots.lock().slice().len()}
    pub fn reserve(&self) -> Option<Lease<'_, T, V, N>> {
        let mut slots = self.slots.lock();
        let index = slots.available()?;
        slots.slice_mut()[index].reserved = true;
        Some(Lease { records: self, index, value: None, view: None })
    }
    pub fn edit(&self, matches: impl Fn(V) -> bool) -> Option<Lease<'_, T, V, N>> {
        let mut slots = self.slots.lock();
        let index = slots.slice().iter().position(|s| s.view.is_some_and(&matches))?;
        let slot = &mut slots.slice_mut()[index];
        if slot.reserved { return None; }
        slot.reserved = true;
        Some(Lease { records: self, index, value: slot.value.take(), view: slot.view })
    }
    pub fn view(&self, index: usize) -> Option<V> { self.slots.lock().slice().get(index)?.view }
    /// Only copy metadata under the lock; no callbacks or owner access.
    pub fn views(&self) -> Vec<Option<V>> {
        let slots = self.slots.lock();
        slots.slice().iter().map(|s|s.view).collect()
    }
    /// Predicate only compares copy metadata; never reenter, block or dispatch.
    pub fn find(&self, matches: impl Fn(V) -> bool) -> Option<V> {
        self.slots.lock().slice().iter().filter_map(|s| s.view).find(|v| matches(*v))
    }
    pub fn leased(&self, matches: impl Fn(V) -> bool) -> bool {
        self.slots.lock().slice().iter().any(|s|s.reserved && s.view.is_some_and(&matches))
    }
    /// Snapshot only: the caller must exclude future owner construction/use.
    /// Reservations without published metadata are also active ownership.
    pub fn all_unleased(&self, idle: impl Fn(V)->bool)->bool {
        self.slots.lock().slice().iter().all(|s| !s.reserved && s.view.is_none_or(&idle))
    }
    /// Quiescent owner removal: a concurrently leased record cannot be removed.
    #[cfg(test)]
    pub fn remove(&self, index: usize) -> Option<T> {
        let mut slots = self.slots.lock();
        let slot = slots.slice_mut().get_mut(index)?;
        if slot.reserved { return None; }
        slot.view = None;
        slot.value.take()
    }
}
impl<T, V: Copy, const N: usize> Lease<'_, T, V, N> {
    /// Keep the slot reserved and its published view until this lease drops.
    /// The caller can destroy the taken owner before publishing removal.
    pub fn take(&mut self) -> Option<T> { self.view=None;self.value.take() }
    pub fn value(&mut self) -> &mut T { self.value.as_mut().expect("published owner") }
    pub fn set(&mut self, value: T, view: V) {
        assert!(self.value.is_none(), "reserved slot already owns a value");
        self.value = Some(value);
        self.update(view);
    }
    pub fn update(&mut self, view: V) {
        self.view = Some(view);
        self.records.slots.lock().slice_mut()[self.index].view = Some(view);
    }
}
impl<T, V: Copy, const N: usize> Drop for Lease<'_, T, V, N> {
    fn drop(&mut self) {
        let mut slots = self.records.slots.lock();
        let slot = &mut slots.slice_mut()[self.index];
        assert!(slot.reserved && slot.value.is_none(), "exclusive slot lease");
        slot.value = self.value.take();
        slot.view = self.view;
        slot.reserved = false;
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn destruction_finishes_before_removal_is_published() {
        let records=Records::<usize,bool,1>::new();
        let mut lease=records.reserve().unwrap();lease.set(7,true);drop(lease);
        let mut lease=records.edit(|v|v).unwrap();
        assert!(records.leased(|v|v));
        assert_eq!(lease.take(),Some(7));
        assert_eq!(records.find(|v|v),Some(true));
        assert!(records.reserve().is_none());
        assert!(records.remove(0).is_none());
        drop(lease);
        assert!(!records.leased(|v|v));
        assert!(records.find(|v|v).is_none());
        assert!(records.reserve().is_some());
    }
    #[test]
    fn quiescence_rejects_unpublished_and_edited_owners() {
        let records=Records::<usize,bool,1>::new();
        assert!(records.all_unleased(|live|!live));
        let mut lease=records.reserve().unwrap();
        assert!(!records.all_unleased(|live|!live));
        lease.set(1,false);
        assert!(!records.all_unleased(|live|!live));
        drop(lease);
        assert!(records.all_unleased(|live|!live));
        let mut lease=records.edit(|_|true).unwrap();
        lease.update(true);drop(lease);
        assert!(!records.all_unleased(|live|!live));
        records.remove(0);
        assert!(records.all_unleased(|live|!live));
    }
    #[test]
    fn owner_edit_retains_identity_and_capacity_until_return() {
        let records = Records::<usize, usize, 1>::new();
        let mut lease = records.reserve().unwrap();
        assert!(records.reserve().is_none());
        lease.set(7, 11);
        assert_eq!(records.view(0), Some(11));
        assert!(records.edit(|v| v == 11).is_none());
        drop(lease);
        let mut lease = records.edit(|v| v == 11).unwrap();
        assert_eq!(records.view(0), Some(11));
        assert!(records.remove(0).is_none());
        assert!(records.reserve().is_none());
        *lease.value() = 8;
        lease.update(12);
        drop(lease);
        assert_eq!(records.remove(0), Some(8));
        assert_eq!(records.view(0), None);
        drop(records.reserve().unwrap()); // Failed construction releases reservation.
        assert!(records.reserve().is_some());
    }
    #[test]
    fn concurrent_reservations_never_reuse_leased_owners() {
        let records = Records::<usize, usize, 4>::new();
        std::thread::scope(|scope| {
            for id in 0..4 {
                let records = &records;
                scope.spawn(move || {
                    for round in 0..1000 {
                        let mut lease = loop { if let Some(l) = records.reserve() { break l; } std::thread::yield_now(); };
                        lease.set(round, id);
                        assert!(records.edit(|v| v == id).is_none());
                        drop(lease);
                        let mut lease = records.edit(|v| v == id).unwrap();
                        assert_eq!(*lease.value(), round);
                        drop(lease);
                        let index = records.views().iter().position(|v| *v == Some(id)).unwrap();
                        assert_eq!(records.remove(index), Some(round));
                    }
                });
            }
        });
        assert!(records.views().iter().all(Option::is_none));
    }
    #[test]
    fn memory_backed_growth_keeps_active_leases_and_quarantined_owners() {
        use std::sync::{Arc,atomic::{AtomicUsize,Ordering}};
        struct Owner { id:usize, drops:Arc<AtomicUsize> }
        impl Drop for Owner {fn drop(&mut self){self.drops.fetch_add(1,Ordering::SeqCst);}}
        let drops=Arc::new(AtomicUsize::new(0));
        let records=Records::<Owner,(usize,bool),1>::memory_backed();
        let mut first=records.reserve().unwrap();first.set(Owner{id:0,drops:drops.clone()},(0,true));
        for id in 1..600 {
            let mut lease=records.reserve().unwrap();lease.set(Owner{id,drops:drops.clone()},(id,false));
        }
        assert_eq!(records.len(),600);assert_eq!(records.views().iter().flatten().count(),600);
        assert_eq!(drops.load(Ordering::SeqCst),0);
        assert_eq!(first.value().id,0);assert_eq!(records.view(0),Some((0,true)));
        assert!(records.edit(|v|v.0==0).is_none());assert!(records.remove(0).is_none());
        first.update((0,false));drop(first);
        assert_eq!(drops.load(Ordering::SeqCst),0,"departed/quarantined owners remain retained");
        for index in 0..records.len() {assert_eq!(records.remove(index).unwrap().id,index);}
        assert_eq!(drops.load(Ordering::SeqCst),600);
        assert!(records.views().iter().all(Option::is_none));
        assert!(records.reserve().is_some());assert_eq!(records.len(),600,"vacant indices are reused without shifting live leases");
    }
    #[test]
    fn concurrent_memory_growth_preserves_every_record_identity() {
        let records=Records::<usize,usize,1>::memory_backed();
        std::thread::scope(|scope| {
            for producer in 0..4 {
                let records=&records;
                scope.spawn(move || {
                    for index in 0..100 {
                        let id=producer*100+index;
                        let mut lease=records.reserve().unwrap();lease.set(id,id);
                    }
                });
            }
        });
        assert_eq!(records.len(),400);
        let mut views=records.views().into_iter().flatten().collect::<Vec<_>>();views.sort_unstable();
        assert_eq!(views,(0..400).collect::<Vec<_>>());
    }
    #[test]
    fn detached_thread_reclamation_reuses_slots_across_repeated_lifecycles() {
        use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};
        struct TlsBacking { reclaimed: Arc<AtomicUsize> }
        impl Drop for TlsBacking { fn drop(&mut self) { self.reclaimed.fetch_add(1, Ordering::SeqCst); } }
        #[derive(Clone, Copy)]
        struct View { id: usize, home: usize, live: bool, prepared: bool, has_handle: bool, released: bool }
        struct Record { id: usize, home: usize, live: bool, prepared: bool, has_handle: bool, released: bool, _tls: TlsBacking }
        impl Record {
            fn view(&self) -> View {
                View { id: self.id, home: self.home, live: self.live, prepared: self.prepared, has_handle: self.has_handle, released: self.released }
            }
        }
        let reclaimed = Arc::new(AtomicUsize::new(0));
        let records = Records::<Record, View, 0>::memory_backed();
        let reap_home = |home: usize| {
            for index in 0..records.len() {
                let Some(v) = records.view(index).filter(|v| v.home == home && v.released && !v.live && !v.prepared && !v.has_handle) else { continue };
                let mut lease = records.edit(|c| c.id == v.id).expect("unleased retired record");
                let r = lease.take().expect("owned record");
                drop(r);
                drop(lease);
            }
        };
        let mut next_id = 1usize;
        // Simulate 16 sequential app launches x 36 detached threads = 576 threads
        // (both detach-before-exit and detach-after-exit orderings). Peak slots
        // must remain bounded by live concurrency (36 << 128), never leaking.
        for launch in 0..16usize {
            let mut ids = Vec::with_capacity(36);
            for i in 0..36usize {
                let id = next_id;
                next_id += 1;
                let home = 1 + (i % 3);
                let mut lease = records.reserve().unwrap();
                let rec = Record { id, home, live: true, prepared: false, has_handle: true, released: false, _tls: TlsBacking { reclaimed: reclaimed.clone() } };
                let view = rec.view();
                lease.set(rec, view);
                drop(lease);
                ids.push((id, home, (launch + i) % 2 == 0));
            }
            for &(id, home, detach_before_exit) in &ids {
                if detach_before_exit {
                    // Detach while still running: must NOT reclaim until thread exits.
                    let mut lease = records.edit(|v| v.id == id).unwrap();
                    lease.value().released = true;
                    let view = lease.value().view();
                    lease.update(view);
                    drop(lease);
                    reap_home(home);
                    assert!(records.find(|v| v.id == id).is_some(), "live detached thread must not be reclaimed");
                }
                // Thread exits and scheduler try_join retires handle/published state.
                {
                    let mut lease = records.edit(|v| v.id == id).unwrap();
                    lease.value().live = false;
                    lease.value().has_handle = false;
                    let view = lease.value().view();
                    lease.update(view);
                }
                reap_home(home);
                if !detach_before_exit {
                    // Before detach, exited thread stays quarantined (unsafe to free).
                    assert!(records.find(|v| v.id == id).is_some(), "unreleased exited thread must stay quarantined");
                    let mut lease = records.edit(|v| v.id == id).unwrap();
                    lease.value().released = true;
                    let view = lease.value().view();
                    lease.update(view);
                    drop(lease);
                    reap_home(home);
                }
                assert!(records.find(|v| v.id == id).is_none(), "detached retired thread must be reclaimed");
            }
            assert!(records.len() <= 36, "slot count grew to {} across launch {}", records.len(), launch);
            assert!(records.views().iter().all(Option::is_none));
        }
        assert_eq!(reclaimed.load(Ordering::SeqCst), 16 * 36);
        assert!(records.len() <= 36, "576 threads across 16 lifecycles reused <=36 slots (far below 128)");
    }
    #[test]
    fn drain_ready_waits_for_concurrent_detach_lease() {
        use std::sync::{Arc, Barrier};
        #[derive(Clone, Copy)]
        struct View { id: usize, released: bool, has_handle: bool }
        struct Record { _id: usize, released: bool, has_handle: bool }
        let records = Arc::new(Records::<Record, View, 0>::memory_backed());
        for id in 1..=64usize {
            let mut lease = records.reserve().unwrap();
            lease.set(
                Record { _id: id, released: false, has_handle: false },
                View { id, released: false, has_handle: false },
            );
            drop(lease);
            let barrier = Arc::new(Barrier::new(2));
            let r_detach = records.clone();
            let b_detach = barrier.clone();
            let detacher = std::thread::spawn(move || {
                b_detach.wait();
                loop {
                    if let Some(mut lease) = r_detach.edit(|v| v.id == id) {
                        lease.value().released = true;
                        let v = View { id, released: true, has_handle: lease.value().has_handle };
                        lease.update(v);
                        break;
                    }
                    core::hint::spin_loop();
                }
            });
            barrier.wait();
            let mut lease = loop {
                if let Some(lease) = records.edit(|v| v.id == id) {
                    break lease;
                }
                assert!(records.find(|v| v.id == id).is_some(), "leased record must remain visible to find()");
                core::hint::spin_loop();
            };
            lease.value().has_handle = true;
            let v = View { id, released: lease.value().released, has_handle: true };
            lease.update(v);
            drop(lease);
            detacher.join().unwrap();
            let view = records.find(|v| v.id == id).unwrap();
            assert!(view.released && view.has_handle);
            let mut lease = records.edit(|v| v.id == id).unwrap();
            let _ = lease.take();
        }
    }
}
