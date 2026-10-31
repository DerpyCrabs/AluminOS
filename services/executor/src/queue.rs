//! Safe ownership store. Fixed admission is allocation-free; explicitly selected
//! foreign spillover is fallible. Removed values belong to the caller.
extern crate alloc;
use alloc::vec::Vec;
#[derive(Debug, PartialEq, Eq)]
pub enum Failure {
    Full,
    TokensExhausted,
    ClockOverflow,
    Allocation,
}
pub struct Entry<T> {
    pub task: T,
    pub due: u64,
    pub run: bool,
}
struct Slot<T> {
    task: T,
    token: u64,
    due: u64,
    cancelled: bool,
}
pub struct Queue<T, const N: usize> {
    slots: [Option<Slot<T>>; N],
    foreign: Vec<Option<Slot<T>>>,
    next: u64,
    quitting: bool,
}
impl<T, const N: usize> Default for Queue<T, N> {
    fn default() -> Self {
        Self {
            slots: core::array::from_fn(|_| None),
            foreign: Vec::new(),
            next: 1,
            quitting: false,
        }
    }
}
impl<T, const N: usize> Queue<T, N> {
    /// Failure returns ownership intact. No user destructor runs here.
    pub fn enqueue(&mut self, task: T, due: u64) -> Result<u64, (Failure, T)> {
        self.insert(task, due, 0, N, false)
    }
    /// Foreign captures cannot occupy the native reservation. Spill storage is
    /// actual allocator-backed metadata, without a second numeric task ceiling.
    pub fn enqueue_foreign(&mut self, task:T, due:u64, native_reserve:usize)->Result<u64,(Failure,T)> {
        let Some(end)=N.checked_sub(native_reserve) else {return Err((Failure::Full,task));};
        self.insert(task,due,0,end,true)
    }
    /// Native captures use only their preallocated slots and never allocate.
    pub fn enqueue_reserved(&mut self, task:T, due:u64, native_reserve:usize)->Result<u64,(Failure,T)> {
        let Some(start)=N.checked_sub(native_reserve) else {return Err((Failure::Full,task));};
        self.insert(task,due,start,N,false)
    }
    fn insert(&mut self, task:T, due:u64, start:usize, end:usize, grow:bool)->Result<u64,(Failure,T)> {
        if self.next == 0 {
            return Err((Failure::TokensExhausted, task));
        }
        let slot = if let Some(slot)=self.slots[start..end].iter_mut().find(|s|s.is_none()) {
            slot
        } else if grow {
            let index=if let Some(index)=self.foreign.iter().position(Option::is_none) {index} else {
                if self.foreign.try_reserve(1).is_err() {return Err((Failure::Allocation,task));}
                self.foreign.push(None);
                self.foreign.len()-1
            };
            &mut self.foreign[index]
        } else {
            return Err((Failure::Full,task));
        };
        let token = self.next;
        self.next = self.next.checked_add(1).unwrap_or(0);
        *slot = Some(Slot {
            task,
            token,
            due,
            cancelled: false,
        });
        Ok(token)
    }
    /// Cancel consumes a live token once; retirement remains queued for owner dispatch.
    pub fn cancel(&mut self, token: u64) {
        if let Some(s) = self.slots.iter_mut().chain(self.foreign.iter_mut()).flatten().find(|s| s.token == token) {
            s.cancelled = true;
        }
    }
    pub fn quit(&mut self) {
        self.quitting = true;
    }
    pub fn quitting(&self) -> bool {
        self.quitting
    }
    pub fn take(&mut self, now: u64) -> Option<Entry<T>> {
        let index = self
            .slots
            .iter()
            .chain(self.foreign.iter())
            .enumerate()
            .filter_map(|(i, s)| {
                s.as_ref()
                    .filter(|s| self.quitting || s.cancelled || s.due <= now)
                    .map(|s| (i, s.token))
            })
            .min_by_key(|(_, t)| *t)?
            .0;
        let s = if index<N {self.slots[index].take()?} else {self.foreign[index-N].take()?};
        Some(Entry {
            task: s.task,
            due: s.due,
            run: !self.quitting && !s.cancelled,
        })
    }
    pub fn deadline(&self) -> Option<u64> {
        self.slots
            .iter()
            .chain(self.foreign.iter())
            .flatten()
            .map(|s| {
                if self.quitting || s.cancelled {
                    0
                } else {
                    s.due
                }
            })
            .min()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn last_token_is_never_reused() {
        let mut q: Queue<u8, 1> = Queue::default();
        q.next = u64::MAX;
        assert_eq!(q.enqueue(1, 0), Ok(u64::MAX));
        assert_eq!(q.take(0).unwrap().task, 1);
        assert_eq!(q.enqueue(2, 0), Err((Failure::TokensExhausted, 2)));
    }
}
