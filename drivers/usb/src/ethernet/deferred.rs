//! Notifications retained across a caller's no-scheduling operation boundary.
use core::sync::atomic::{AtomicU8,Ordering};
use super::channel::Notify;
#[derive(Default)]
pub struct Deferred{pending:AtomicU8}
impl Notify for Deferred{
    fn request(&self){self.pending.fetch_or(1,Ordering::Release);}
    fn completion(&self){self.pending.fetch_or(2,Ordering::Release);}
}
impl Deferred{
    pub const fn new() -> Self { Self { pending: AtomicU8::new(0) } }
    /// Call only after leaving the protected operation, including error/unwind
    /// cleanup. A notification racing with delivery remains for the next flush.
    pub fn flush(&self,target:&dyn Notify){
        let pending=self.pending.swap(0,Ordering::AcqRel);
        if pending&1!=0{target.request();}
        if pending&2!=0{target.completion();}
    }
}
