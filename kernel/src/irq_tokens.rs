//! Bounded CPU-tagged generations; numbers alone do not restore hardware masks.
#![forbid(unsafe_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Error { Capacity, WrongCpu, Order }
pub(crate) struct Stack<T, const N: usize> {
    cpu: u8,
    next: usize,
    entries: [Option<(usize, T)>; N],
    len: usize,
}
impl<T, const N: usize> Stack<T, N> {
    pub(crate) const fn new(cpu: u8) -> Self {
        Self { cpu, next: 1, entries: [const { None }; N], len: 0 }
    }
    pub(crate) fn depth(&self) -> usize { self.len }
    pub(crate) fn push(&mut self, saved: T) -> Result<usize, Error> {
        if self.len == N { return Err(Error::Capacity); }
        let token = self.next.checked_mul(256).and_then(|n| n.checked_add(self.cpu as usize))
            .ok_or(Error::Capacity)?;
        self.next = self.next.checked_add(1).ok_or(Error::Capacity)?;
        self.entries[self.len] = Some((token, saved));
        self.len += 1;
        Ok(token)
    }
    pub(crate) fn pop(&mut self, token: usize) -> Result<T, Error> {
        if token & 255 != self.cpu as usize { return Err(Error::WrongCpu); }
        if self.len == 0 || self.entries[self.len - 1].as_ref().map(|e| e.0) != Some(token) {
            return Err(Error::Order);
        }
        self.len -= 1;
        Ok(self.entries[self.len].take().expect("validated token").1)
    }
}
