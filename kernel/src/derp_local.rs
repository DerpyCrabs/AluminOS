//! Local response captures use the existing BrowserOwner FIFO and callbacks.
//! No callback runs with a native State borrow or allocator mask held.
use alloc::{boxed::Box,vec::Vec};
use aluminos_derp::local::{Delivery,Decision,Output};
use aluminos_browser_services::{Bytes,Header};
use aluminos_browser_runtime::BrowserTask;
use crate::browser_owner::BrowserOwner;
struct Capture{owner:&'static BrowserOwner,cpp:u64,delivery:Option<Delivery>,headers:Vec<Header>}
pub(crate) fn task(owner:&'static BrowserOwner,cpp:u64,delivery:Delivery)->Result<BrowserTask,Delivery>{
    // All allocations happen natively before executor admission. On rejection
    // the exact owned Delivery returns to its ledger, including every byte.
    let mut slots=Vec::new();if slots.try_reserve_exact(1).is_err(){return Err(delivery);}
    let mut headers=Vec::new();
    if let Output::Headers{fields,..}=delivery.output(){
        if headers.try_reserve_exact(fields.len()).is_err(){return Err(delivery);}
        for field in fields{headers.push(Header{name:Bytes::from_slice(&field.name),value:Bytes::from_slice(&field.value)});}
    }
    slots.push(Capture{owner,cpp,delivery:Some(delivery),headers});
    let capture:Box<[Capture;1]>=slots.into_boxed_slice().try_into().unwrap_or_else(|_|unreachable!());
    Ok(BrowserTask{capture:Box::into_raw(capture).cast(),run:Some(run),destroy:Some(destroy)})
}
/// # Safety
/// This authentic unadopted task came from task(); no callback or destructor has
/// run. Rejected executor admission leaves its complete ownership with caller.
pub(crate) unsafe fn reclaim(task:BrowserTask)->Delivery{
    let mut capture=unsafe{Box::from_raw(task.capture.cast::<Capture>())};
    capture.delivery.take().expect("unadopted local delivery")
}
unsafe extern "C" fn run(pointer:*mut core::ffi::c_void){
    // SAFETY: the owner FIFO retains this capture through nested callbacks.
    let capture=unsafe{&*pointer.cast::<Capture>()};capture.owner.assert_owner();
    let delivery=capture.delivery.as_ref().expect("local delivery");
    let decision=capture.owner.state(|state|state.local_decision(delivery));
    if decision==Decision::Skip{return;}
    let callbacks=capture.owner.callbacks();
    let finish_status=if decision==Decision::CancelledFinish{6}else if delivery.failure().is_some(){8}else{0};
    // SAFETY: immutable owned buffers/descriptors outlive this synchronous
    // nonthrowing callback. The state borrow and native mask ended above.
    unsafe{match delivery.output(){
        Output::Headers{status,..}=>(callbacks.headers)(capture.cpp,u32::from(*status),capture.headers.as_ptr(),capture.headers.len()),
        Output::Body(bytes)=>(callbacks.chunk)(capture.cpp,Bytes::from_slice(bytes)),
        Output::Finish=>(callbacks.finish)(capture.cpp,finish_status),
    }}
    // The FIFO retains this capture until run returns, even when the callback
    // reenters cancellation. This receipt proves actual callback dispatch, not
    // frontend decoding. No State borrow/mask or heap formatting spans it.
    if crate::browser_diagnostics::verbose_diagnostics(){
        let key=delivery.key();
        match delivery.output(){
            Output::Headers{status,..}=>crate::browser_guest::native_failure(format_args!("derp-local dispatch cpp={} generation={} key={} headers={status}",capture.cpp,key.generation().0,key.serial())),
            Output::Finish=>crate::browser_guest::native_failure(format_args!("derp-local dispatch cpp={} generation={} key={} finish={finish_status}",capture.cpp,key.generation().0,key.serial())),
            Output::Body(_)=>{},
        }
    }
}
unsafe extern "C" fn destroy(pointer:*mut core::ffi::c_void){
    let owner=unsafe{(*pointer.cast::<Capture>()).owner};owner.assert_owner();let _mask=owner.irq_mask();
    // SAFETY: exactly one matching FIFO destructor after callback return.
    let mut capture=unsafe{Box::from_raw(pointer.cast::<Capture>())};
    let delivery=capture.delivery.take().expect("local delivery retirement");
    drop(capture); // descriptors retire BEFORE the generation acknowledgement
    owner.state(|state|state.local_complete(delivery));
}
