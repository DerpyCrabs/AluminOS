//! Publish a permanent service only after its local task has been admitted.
//! The caller must not dispatch the task until this function returns. Rejection
//! drops the still-owned service and any task capture normally.
extern crate alloc;
use alloc::{boxed::Box,rc::Rc};
use core::cell::Cell;
pub fn after_spawn<T:'static,H,E>(service:Box<T>,spawn:impl FnOnce(Rc<Cell<Option<&'static T>>>)->Result<H,E>)->Result<(&'static T,H),E>{
    let published=Rc::new(Cell::new(None));
    let handle=spawn(published.clone())?;
    let service=Box::leak(service);
    published.set(Some(service));
    Ok((service,handle))
}
#[cfg(test)]
mod tests {
    use super::*;
    struct Owner(Rc<Cell<usize>>);
    impl Drop for Owner {fn drop(&mut self){self.0.set(self.0.get()+1)}}
    #[test]
    fn refused_tasks_release_their_unpublished_device_owner(){
        let drops=Rc::new(Cell::new(0));
        for _ in 0..64 {
            let result=after_spawn(Box::new(Owner(drops.clone())),|capture|{
                assert!(capture.get().is_none());
                Err::<(),_>("queue full")
            });
            assert!(result.is_err());
        }
        assert_eq!(drops.get(),64);
        assert_eq!(Rc::strong_count(&drops),1);
    }
    #[test]
    fn admitted_capture_observes_published_service(){
        let (service,capture)=after_spawn(Box::new(42),|capture|Ok::<_,()>(capture)).unwrap();
        assert!(core::ptr::eq(service,capture.get().unwrap()));
        assert_eq!(*capture.get().unwrap(),42);
    }
}
