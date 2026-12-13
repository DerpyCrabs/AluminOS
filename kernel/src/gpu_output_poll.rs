//! A bounded, fair observation of independently completing display outputs.
#![forbid(unsafe_code)]
pub fn ready<T,E>(count:usize,cursor:&mut usize,mut poll:impl FnMut(usize)->Result<Option<T>,E>)->Result<Option<(usize,T)>,E> {
    if count==0 {return Ok(None);}
    let mut index=*cursor%count;
    for _ in 0..count {
        *cursor=(index+1)%count;
        if let Some(value)=poll(index)? {return Ok(Some((index,value)));}
        index=*cursor;
    }
    Ok(None)
}

/// Keep the programmed address pinned while the output is late. Only the
/// hardware latch observation may retire it. Timers never synthesize a flip.
#[derive(Clone, Copy)]
pub struct PendingFlip<P> {
    pub pipe: P,
    pub address: u32,
    deadline: u64,
    warned: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum PollDelay { Waiting, Late, Stalled }

impl<P> PendingFlip<P> {
    pub fn new(pipe: P, address: u32, now: u64, budget: u64) -> Self {
        Self { pipe, address, deadline: now.saturating_add(budget), warned: false }
    }

    pub fn delay(&mut self, now: u64) -> PollDelay {
        if now >= self.deadline.saturating_add(1_000_000_000) {
            PollDelay::Stalled
        } else if now >= self.deadline && !self.warned {
            self.warned = true;
            PollDelay::Late
        } else {
            PollDelay::Waiting
        }
    }
}
