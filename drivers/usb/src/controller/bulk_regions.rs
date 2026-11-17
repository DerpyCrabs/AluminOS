//! Retained bulk DMA reservations. A function allocation has no rollback path:
//! after context publication even an enumeration error needs a slot fence.
use crate::{Error,Result};
use super::SLOTS;

pub(super) struct Pool { owners:[u8;SLOTS+1] }
impl Pool {
    pub(super) fn new()->Self {Self{owners:[0;SLOTS+1]}}
    pub(super) fn reserve(&mut self,slot:u8)->Result<u8> {
        if slot==0 || usize::from(slot)>SLOTS{return Err(Error::Bounds);}
        let region=(1..=SLOTS).find(|&i|self.owners[i]==0).ok_or(Error::Bounds)?;
        self.owners[region]=slot;Ok(region as u8)
    }
    /// The caller supplies the result of the owning slot's Disable Slot command.
    /// An error preserves *all* reservations, including incomplete functions.
    pub(super) fn retire(&mut self,slot:u8,fence:Result<()>)->Result<()> {
        if slot==0 || usize::from(slot)>SLOTS{return Err(Error::Bounds);}
        fence?;
        for owner in &mut self.owners[1..] {if *owner==slot {*owner=0;}}
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]fn exhausted_pool_preserves_every_owner_and_never_allocates_region_zero(){
        let mut p=Pool::new();
        for i in 1..=SLOTS {assert_eq!(p.reserve((i%3+1) as u8),Ok(i as u8));}
        let before=p.owners;
        for owner in [0,1,2,3,32,33,255] {assert_eq!(p.reserve(owner),Err(Error::Bounds));assert_eq!(p.owners,before);}
        assert_eq!(p.owners[0],0);
    }
    #[test]fn failed_disable_retains_completed_and_partially_configured_functions(){
        let mut p=Pool::new();let a=p.reserve(1).unwrap();let b=p.reserve(1).unwrap();let other=p.reserve(2).unwrap();
        for error in [Error::Timeout,Error::Completion,Error::Controller] {
            let before=p.owners;assert_eq!(p.retire(1,Err(error)),Err(error));assert_eq!(p.owners,before);
        }
        assert_eq!(p.retire(0,Ok(())),Err(Error::Bounds));
        p.retire(1,Ok(())).unwrap();
        assert_eq!(p.reserve(3),Ok(a));assert_eq!(p.reserve(3),Ok(b));assert_eq!(p.owners[usize::from(other)],2);
        p.retire(1,Ok(())).unwrap();assert_eq!(p.owners[usize::from(a)],3);
    }
    #[test]fn repeated_multi_function_retirement_reuses_only_fenced_regions(){
        let mut p=Pool::new();let pinned=p.reserve(32).unwrap();
        for _ in 0..1000 {
            let one=p.reserve(1).unwrap();let two=p.reserve(1).unwrap();let peer=p.reserve(2).unwrap();
            assert_ne!(one,two);assert_ne!(two,peer);assert_ne!(peer,pinned);
            p.retire(1,Ok(())).unwrap();assert_eq!(p.owners[usize::from(peer)],2);
            p.retire(2,Ok(())).unwrap();assert_eq!(p.owners[usize::from(pinned)],32);
        }
    }
}
