//! Reserved, allocation-free deferred work. Callers serialize access and release
//! their lock before invoking a dequeued item; callbacks may free their own item.
#![forbid(unsafe_code)]

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Capacity,
    InvalidId,
    Busy,
    IdExhausted,
}

/// Queue-local identifier, never reused. This is not physical-memory authority.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WorkId(usize);
impl WorkId {
    pub fn get(self) -> usize { self.0 }
}

struct Slot<W> {
    id: usize,
    pending: Option<W>,
    next: Option<usize>,
}

/// Each reserved item can hold one pending callback. Dequeue transfers ownership
/// before execution, permitting a new schedule while the previous callback runs.
/// Duplicate pending schedules return the unconsumed work; no item is dropped.
pub struct WorkQueue<W, const N: usize> {
    slots: [Slot<W>; N],
    next_id: usize,
    head: Option<usize>,
    tail: Option<usize>,
    pending: usize,
}
impl<W, const N: usize> Default for WorkQueue<W, N> {
    fn default() -> Self { Self::new() }
}
impl<W, const N: usize> WorkQueue<W, N> {
    pub const fn new() -> Self {
        Self {
            slots: [const { Slot { id: 0, pending: None, next: None } }; N],
            next_id: 1,
            head: None,
            tail: None,
            pending: 0,
        }
    }
    pub fn reserve(&mut self) -> Result<WorkId, Error> {
        let slot = self.slots.iter_mut().find(|slot| slot.id == 0).ok_or(Error::Capacity)?;
        if self.next_id == 0 { return Err(Error::IdExhausted); }
        let id = self.next_id;
        self.next_id = id.checked_add(1).unwrap_or(0);
        slot.id = id;
        Ok(WorkId(id))
    }
    pub fn resolve(&self, raw: usize) -> Option<WorkId> {
        if raw == 0 { return None; }
        self.slots.iter().any(|slot| slot.id == raw).then_some(WorkId(raw))
    }
    fn index(&self, id: WorkId) -> Result<usize, Error> {
        self.slots.iter().position(|slot| slot.id == id.0).ok_or(Error::InvalidId)
    }
    pub fn release(&mut self, id: WorkId) -> Result<(), Error> {
        let slot = &mut self.slots[self.index(id)?];
        if slot.pending.is_some() { return Err(Error::Busy); }
        slot.id = 0;
        Ok(())
    }
    pub fn enqueue(&mut self, id: WorkId, work: W) -> Result<(), (Error, W)> {
        let index = match self.index(id) {
            Ok(index) => index,
            Err(error) => return Err((error, work)),
        };
        if self.slots[index].pending.is_some() { return Err((Error::Busy, work)); }
        self.slots[index].pending = Some(work);
        self.slots[index].next = None;
        if let Some(tail) = self.tail {
            self.slots[tail].next = Some(index);
        } else {
            self.head = Some(index);
        }
        self.tail = Some(index);
        self.pending += 1;
        Ok(())
    }
    /// Move the callback out before releasing the lock and executing it. There
    /// is no borrowed slot to access after a self-freeing callback returns.
    pub fn dequeue(&mut self) -> Option<W> {
        let index = self.head?;
        let slot = &mut self.slots[index];
        self.head = slot.next.take();
        if self.head.is_none() { self.tail = None; }
        self.pending -= 1;
        slot.pending.take()
    }
    pub fn pending(&self) -> usize { self.pending }
}
