//! Software ownership for one SQ/CQ pair. Bus code publishes SQ bytes before
//! ringing the returned tail, and acquires CQ bytes before calling complete.
//! A poisoned queue retains every command. Only a controller DMA fence permits
//! its owner to discard it and construct a fresh queue over cleared DMA pages.
use crate::{wire::{Command, Completion}, Error, Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Pending { cid: u16, position: u64 }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Submission {
    pub command: Command,
    pub sq_index: u16,
    pub tail: u16,
    /// Index into the driver's independently owned payload/request array.
    pub owner: usize,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Receipt {
    pub completion: Completion,
    pub owner: usize,
    pub cq_head: u16,
}

pub struct Pair<const N: usize> {
    id: u16,
    entries: u32,
    published: u64,
    consumed: u64,
    next_cid: u16,
    cq_head: u32,
    phase: bool,
    failed: bool,
    pending: [Option<Pending>; N],
    free_stack: [usize; N],
    free_len: usize,
    pending_count: usize,
    /// Bitmask of occupied slots when `N <= 64`, enabling O(live) CID lookup.
    live_mask: u64,
}
impl<const N: usize> Pair<N> {
    pub fn new(id: u16, entries: u32) -> Result<Self> {
        if !(2..=65536).contains(&entries) || N == 0 || N >= 65536 {
            return Err(Error::Bounds);
        }
        // Pop in ascending owner order (0, 1, 2, ...) to keep slot allocation deterministic.
        let free_stack = core::array::from_fn(|i| N - 1 - i);
        Ok(Self { id, entries, published: 0, consumed: 0, next_cid: 0,
            cq_head: 0, phase: true, failed: false, pending: [None; N],
            free_stack, free_len: N, pending_count: 0, live_mask: 0 })
    }
    pub fn capacity(&self) -> usize { N.min((self.entries - 1) as usize) }
    pub fn pending(&self) -> usize { self.pending_count }
    pub fn cq_index(&self) -> u16 { self.cq_head as u16 }
    pub fn phase(&self) -> bool { self.phase }
    pub fn poison(&mut self) { self.failed = true; }

    fn find_cid(&self, cid: u16) -> Option<usize> {
        if N <= 64 {
            let mut mask = self.live_mask;
            while mask != 0 {
                let idx = mask.trailing_zeros() as usize;
                if self.pending[idx].is_some_and(|p| p.cid == cid) {
                    return Some(idx);
                }
                mask &= mask - 1;
            }
            None
        } else {
            self.pending.iter().position(|p| p.is_some_and(|p| p.cid == cid))
        }
    }

    /// Admission has no side effects on Busy/Bounds. Once admitted, a failed
    /// DMA write or doorbell is terminal, never an excuse to roll ownership back.
    pub fn submit(&mut self, mut command: Command) -> Result<Submission> {
        if self.failed { return Err(Error::Controller); }
        if self.published - self.consumed >= u64::from(self.entries - 1) || self.free_len == 0 {
            return Err(Error::Busy);
        }
        let next = self.published.checked_add(1).ok_or(Error::Bounds)?;
        let owner = self.free_stack[self.free_len - 1];
        self.free_len -= 1;
        let mut cid = self.next_cid;
        // At most N-1 identifiers are live, and N < 65536.
        while self.find_cid(cid).is_some() { cid = cid.wrapping_add(1); }
        command.0[0] = (command.0[0] & 0xffff) | (u32::from(cid) << 16);
        let sq_index = (self.published % u64::from(self.entries)) as u16;
        self.pending[owner] = Some(Pending { cid, position: self.published });
        self.pending_count += 1;
        if N <= 64 { self.live_mask |= 1u64 << owner; }
        self.next_cid = cid.wrapping_add(1);
        self.published = next;
        Ok(Submission { command, sq_index, tail: (next % u64::from(self.entries)) as u16, owner })
    }

    /// A phase mismatch means the CQ slot is not ready. Malformed identities or
    /// an impossible SQ head poison the pair without freeing any request.
    pub fn complete(&mut self, completion: Completion) -> Result<Option<Receipt>> {
        if self.failed { return Err(Error::Controller); }
        if completion.phase != self.phase { return Ok(None); }
        let checked = self.validate(completion);
        let (owner, consumed) = match checked {
            Ok(value) => value,
            Err(error) => { self.poison(); return Err(error); }
        };
        self.consumed = consumed;
        self.pending[owner] = None;
        self.pending_count -= 1;
        if N <= 64 { self.live_mask &= !(1u64 << owner); }
        self.free_stack[self.free_len] = owner;
        self.free_len += 1;
        self.cq_head += 1;
        if self.cq_head == self.entries { self.cq_head = 0; self.phase = !self.phase; }
        Ok(Some(Receipt { completion, owner, cq_head: self.cq_head as u16 }))
    }
    fn validate(&self, c: Completion) -> Result<(usize, u64)> {
        if c.sq_id != self.id || u32::from(c.sq_head) >= self.entries { return Err(Error::Completion); }
        let owner = self.find_cid(c.cid).ok_or(Error::Completion)?;
        let current = self.consumed % u64::from(self.entries);
        let advance = (u64::from(c.sq_head) + u64::from(self.entries) - current) % u64::from(self.entries);
        if advance > self.published - self.consumed { return Err(Error::Completion); }
        let consumed = self.consumed + advance;
        if self.pending[owner].unwrap().position >= consumed { return Err(Error::Completion); }
        Ok((owner, consumed))
    }
}
