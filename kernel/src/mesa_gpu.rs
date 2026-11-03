//! Borrowed native GPU owner callbacks for Mesa's C nvkmd memory objects.
use core::ffi::c_void;
use crate::nvidia_probe::{Error,RetainedDisplay};
#[repr(C)]
struct Memory {id:u64,va:u64,size:u64,cpu:*mut u8}
#[repr(C)]
struct Operations {
    allocate:unsafe extern "C" fn(*mut c_void,u64,u64,*mut Memory)->i32,
    free:unsafe extern "C" fn(*mut c_void,u64)->i32,
    submit:unsafe extern "C" fn(*mut c_void,u64,u64,u64)->i32,
}
fn status(error:Error)->i32 {
    match error {Error::Host(aluminos_acpi::host::HostError::NoMemory)=>-2,_=>-4}
}
unsafe extern "C" fn allocate(owner:*mut c_void,bytes:u64,alignment:u64,out:*mut Memory)->i32 {
    // SAFETY: C borrows the owner and out synchronously for this callback only.
    let gpu=unsafe {&mut *owner.cast::<RetainedDisplay>()};
    let id=match gpu.render_allocate_memory(bytes,alignment) {Ok(id)=>id,Err(e)=>return status(e)};
    let (va,cpu,size)=match gpu.render_memory_map(id) {
        Ok(map)=>map,Err(e)=>{let _=unsafe {gpu.render_free_memory(id)};return status(e);}
    };
    unsafe {out.write(Memory {id,va,size:size as u64,cpu});} 0
}
unsafe extern "C" fn free(owner:*mut c_void,id:u64)->i32 {
    // SAFETY: nvkmd revoked all host/command references before its final unref.
    match unsafe {(&mut *owner.cast::<RetainedDisplay>()).render_free_memory(id)} {Ok(())=>0,Err(e)=>status(e)}
}
unsafe extern "C" fn submit(owner:*mut c_void,id:u64,offset:u64,bytes:u64)->i32 {
    let (Ok(offset),Ok(bytes))=(usize::try_from(offset),usize::try_from(bytes)) else {return -4;};
    // SAFETY: trusted Mesa command allocation remains immutable until return.
    match unsafe {(&mut *owner.cast::<RetainedDisplay>()).render_submit_memory(id,offset,bytes)} {Ok(_)=>0,Err(e)=>status(e)}
}
unsafe extern "C" {
    fn aluminos_nvk_memory_qualification(owner:*mut c_void,ops:*const Operations)->bool;
}
pub(crate) fn qualify(gpu:&mut RetainedDisplay) {
    let ops=Operations {allocate,free,submit};
    // SAFETY: both borrows remain live; C destroys all nvkmd objects before it
    // returns, and callbacks cannot unwind through the non-unwind C boundary.
    assert!(unsafe {aluminos_nvk_memory_qualification((gpu as *mut RetainedDisplay).cast(),&ops)},"native nvkmd memory");
}
