//! Reserved ownership slots. Metadata remains readable while an owner is edited.
#![forbid(unsafe_code)]
use spin::Mutex;
struct Slot<T, V> { reserved: bool, value: Option<T>, view: Option<V> }
pub struct Records<T, V, const N: usize> { slots: Mutex<[Slot<T, V>; N]> }
pub struct Lease<'a, T, V: Copy, const N: usize> {
    records: &'a Records<T, V, N>, index: usize, value: Option<T>, view: Option<V>,
}
impl<T, V: Copy, const N: usize> Records<T, V, N> {
    pub const fn new() -> Self { Self { slots: Mutex::new([const { Slot { reserved: false, value: None, view: None } }; N]) } }
    pub fn reserve(&self) -> Option<Lease<'_, T, V, N>> {
        let mut slots = self.slots.lock();
        let index = slots.iter().position(|s| !s.reserved && s.value.is_none())?;
        slots[index].reserved = true;
        Some(Lease { records: self, index, value: None, view: None })
    }
    pub fn edit(&self, matches: impl Fn(V) -> bool) -> Option<Lease<'_, T, V, N>> {
        let mut slots = self.slots.lock();
        let index = slots.iter().position(|s| s.view.is_some_and(&matches))?;
        let slot = &mut slots[index];
        if slot.reserved { return None; }
        slot.reserved = true;
        Some(Lease { records: self, index, value: slot.value.take(), view: slot.view })
    }
    pub fn view(&self, index: usize) -> Option<V> { self.slots.lock().get(index)?.view }
    /// Only copy metadata under the lock; no callbacks or owner access.
    pub fn views(&self) -> [Option<V>; N] {
        let slots = self.slots.lock();
        core::array::from_fn(|i| slots[i].view)
    }
    /// Predicate only compares copy metadata; never reenter, block or dispatch.
    pub fn find(&self, matches: impl Fn(V) -> bool) -> Option<V> {
        self.slots.lock().iter().filter_map(|s| s.view).find(|v| matches(*v))
    }
    /// Quiescent owner removal: a concurrently leased record cannot be removed.
    pub fn remove(&self, index: usize) -> Option<T> {
        let mut slots = self.slots.lock();
        let slot = slots.get_mut(index)?;
        if slot.reserved { return None; }
        slot.view = None;
        slot.value.take()
    }
}
impl<T, V: Copy, const N: usize> Lease<'_, T, V, N> {
    pub fn value(&mut self) -> &mut T { self.value.as_mut().expect("published owner") }
    pub fn set(&mut self, value: T, view: V) {
        assert!(self.value.is_none(), "reserved slot already owns a value");
        self.value = Some(value);
        self.update(view);
    }
    pub fn update(&mut self, view: V) {
        self.view = Some(view);
        self.records.slots.lock()[self.index].view = Some(view);
    }
}
impl<T, V: Copy, const N: usize> Drop for Lease<'_, T, V, N> {
    fn drop(&mut self) {
        let mut slots = self.records.slots.lock();
        let slot = &mut slots[self.index];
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
}
