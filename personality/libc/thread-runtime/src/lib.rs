#![no_std]
//! Pinned mlibc thread ABI only. Native scheduling and ownership stay typed.
pub mod mapping;
#[cfg(feature="smp-probe")]
pub mod smp_probe;
use core::{ffi::c_void, sync::atomic::{AtomicPtr, Ordering}};
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error { Invalid, Unsupported, Exhausted, Busy, Denied }
pub type Result<T> = core::result::Result<T, Error>;
impl Error {
    pub fn errno(self) -> i32 { match self { Self::Invalid=>22, Self::Unsupported=>38, Self::Exhausted=>11, Self::Busy=>16, Self::Denied=>1 } }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StackRequest { pub bytes: usize, pub guard: usize }
impl StackRequest {
    pub fn new(raw: usize, bytes: usize, guard: usize) -> Result<Self> {
        if raw != 0 || guard > 4096 { return Err(Error::Unsupported); }
        let bytes = if bytes == 0 { 1024*1024 } else { bytes };
        if bytes < mapping::MIN_STACK { return Err(Error::Invalid); }
        let bytes = bytes.checked_add(4095).filter(|v| *v <= isize::MAX as usize).ok_or(Error::Invalid)? & !4095;
        Ok(Self { bytes, guard:4096 })
    }
}
/// A report, never accepted as ownership authority by native construction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StackInfo { pub base:usize, pub size:usize }
impl StackInfo {
    pub fn contains(self, address:usize, size:usize)->bool {
        size != 0 && address >= self.base && address.checked_add(size).zip(self.base.checked_add(self.size)).is_some_and(|(end,top)|end<=top)
    }
}
#[derive(Clone, Copy)]
pub struct PreparedStack { pub info:StackInfo, pub guard:usize, pub cookie:usize }
/// # Safety
/// Immortal component; every entry authenticates actual fixed foreground context.
/// A Local implementation admits only its designated CPU. An SMP implementation
/// must synchronize all shared state explicitly and resolve scheduler operations
/// only on the current home. Local IRQ masking alone is never shared exclusion.
/// Foreign child transfer requires the caller's actual lifetime/sharing contract;
/// raw numeric fields do not independently provide Send authority.
/// Returned TCBs own initialized same-image TLS, real reserved scheduler IDs and
/// owned stacks. spawn publishes asynchronously with installed TLS and the exact
/// upstream helper, never calls the entry inline. Raw values are lookup keys,
/// not authority. No borrow/guard survives a foreign nonreturning exit.
pub unsafe trait NativeServices {
    fn current_home(&self)->Result<usize>{Err(Error::Unsupported)}
    fn exchange_creation_home(&self,_home:Option<usize>)->Result<Option<usize>>{Err(Error::Unsupported)}
    fn allocate_tcb(&self)->Result<usize>;
    /// # Safety
    /// Successful libc join consumed the return value and all joiner TCB
    /// accesses. No other foreign reference may access this terminated thread.
    /// The native owner must still wait for scheduler departure before freeing.
    unsafe fn release_joined_tcb(&self,_tcb:usize)->Result<()> {Err(Error::Unsupported)}
    /// # Safety
    /// Libc transitioned this thread to detached state so no future joiner can
    /// read its return value or TCB handle. Non-blocking: the native owner
    /// reclaims TLS/slot only after scheduler departure completes.
    unsafe fn release_detached_tcb(&self,_tcb:usize)->Result<()> {Err(Error::Unsupported)}
    fn prepare_stack(&self,tcb:usize,entry:usize,argument:usize,request:StackRequest)->Result<PreparedStack>;
    fn spawn(&self,tcb:usize,cookie:usize)->Result<i32>;
    fn validate_current_tcb(&self,tcb:usize)->Result<()>;
    fn current_stack(&self)->Result<StackInfo>;
    fn terminate_component(&self,status:i32)->!;
    fn fatal(&self)->!;
    fn is_current_context(&self)->bool;
}
/// Publication stores a shared immortal reference; never creates mutable globals.
pub struct Activation<N> { pointer:AtomicPtr<N>, fatal:extern "C" fn()->! }
// SAFETY: atomic publication of permanent ownership; NativeServices requires
// authenticated home access and explicit synchronization of every shared field.
unsafe impl<N:NativeServices> Sync for Activation<N> {}
impl<N:NativeServices> Activation<N> {
    pub const fn new(fatal:extern "C" fn()->!)->Self { Self { pointer:AtomicPtr::new(core::ptr::null_mut()),fatal } }
    pub fn install(&self,native:&'static N)->Result<()> {
        if !native.is_current_context() { return Err(Error::Denied); }
        self.pointer.compare_exchange(core::ptr::null_mut(),native as *const N as *mut N,Ordering::Release,Ordering::Relaxed).map(|_|()).map_err(|_|Error::Busy)
    }
    pub fn get(&self)->&N {
        let pointer=self.pointer.load(Ordering::Acquire);
        if pointer.is_null() { (self.fatal)(); }
        let native=unsafe { &*pointer };
        if !native.is_current_context() { (self.fatal)(); }
        native
    }
}
/// # Safety
/// Pointers must identify live aligned writable ABI outputs; input/output slots
/// are disjoint. This in-image boundary is not an untrusted address-space gate.
pub unsafe fn prepare<N:NativeServices>(n:&N,stack:*mut *mut c_void,entry:*mut c_void,arg:*mut c_void,tcb:*mut c_void,bytes:*mut usize,guard:*mut usize,base:*mut *mut c_void)->i32 {
    if stack.is_null() || bytes.is_null() || guard.is_null() || base.is_null() || tcb.is_null() || entry.is_null() { return Error::Invalid.errno(); }
    let request=match StackRequest::new(unsafe { *stack } as usize,unsafe { *bytes },unsafe { *guard }) { Ok(v)=>v,Err(e)=>return e.errno() };
    match n.prepare_stack(tcb as usize,entry as usize,arg as usize,request) {
        Err(e)=>e.errno(), Ok(p)=>{ unsafe { *stack=p.cookie as *mut c_void; *bytes=p.info.size; *guard=p.guard; *base=p.info.base as *mut c_void; } 0 }
    }
}
#[macro_export]
macro_rules! export_threads {
    ($slot:ident,$backend:ty,$fatal:path) => {
        pub static $slot:$crate::Activation<$backend>=$crate::Activation::new($fatal);
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn aluminos_thread_v1_current_home(output:*mut usize)->i32 {
            use $crate::NativeServices;
            if output.is_null(){return $crate::Error::Invalid.errno();}
            match $slot.get().current_home(){Ok(home)=>{unsafe{*output=home};0},Err(e)=>e.errno()}
        }
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn aluminos_thread_v1_creation_home(home:usize,previous:*mut usize)->i32 {
            use $crate::NativeServices;
            if previous.is_null(){return $crate::Error::Invalid.errno();}
            match $slot.get().exchange_creation_home((home!=usize::MAX).then_some(home)) {
                Ok(old)=>{unsafe{*previous=old.unwrap_or(usize::MAX)};0},Err(e)=>e.errno()
            }
        }
        #[unsafe(no_mangle)]
        pub extern "C" fn aluminos_libc_v1_AllocateTcb()->*mut core::ffi::c_void {
            use $crate::NativeServices;
            let n=$slot.get(); n.allocate_tcb().unwrap_or_else(|_|n.fatal()) as *mut core::ffi::c_void
        }
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn aluminos_thread_v1_release_joined(tcb:*mut core::ffi::c_void)->i32 {
            use $crate::NativeServices;
            unsafe{$slot.get().release_joined_tcb(tcb as usize)}.map_or_else(|e|e.errno(),|_|0)
        }
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn aluminos_thread_v1_release_detached(tcb:*mut core::ffi::c_void)->i32 {
            use $crate::NativeServices;
            unsafe{$slot.get().release_detached_tcb(tcb as usize)}.map_or_else(|e|e.errno(),|_|0)
        }
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn aluminos_libc_v1_PrepareStack(stack:*mut *mut core::ffi::c_void,entry:*mut core::ffi::c_void,arg:*mut core::ffi::c_void,tcb:*mut core::ffi::c_void,bytes:*mut usize,guard:*mut usize,base:*mut *mut core::ffi::c_void)->i32 {
            unsafe { $crate::prepare($slot.get(),stack,entry,arg,tcb,bytes,guard,base) }
        }
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn aluminos_libc_v1_Clone(tcb:*mut core::ffi::c_void,pid:*mut i32,stack:*mut core::ffi::c_void)->i32 {
            use $crate::NativeServices;
            if pid.is_null() { return $crate::Error::Invalid.errno(); }
            match $slot.get().spawn(tcb as usize,stack as usize) { Ok(id)=>{unsafe { *pid=id; } 0},Err(e)=>e.errno() }
        }
        #[unsafe(no_mangle)]
        pub extern "C" fn aluminos_libc_v1_TcbSet(tcb:*mut core::ffi::c_void)->i32 {
            use $crate::NativeServices;
            $slot.get().validate_current_tcb(tcb as usize).map_or_else(|e|e.errno(),|_|0)
        }
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn aluminos_libc_v1_GetCurrentStackInfo(base:*mut *mut core::ffi::c_void,bytes:*mut usize)->i32 {
            use $crate::NativeServices;
            if base.is_null() || bytes.is_null() { return $crate::Error::Invalid.errno(); }
            match $slot.get().current_stack() { Ok(s)=>{unsafe { *base=s.base as *mut core::ffi::c_void; *bytes=s.size; } 0},Err(e)=>e.errno() }
        }
        #[unsafe(no_mangle)]
        pub extern "C" fn aluminos_libc_v1_Exit(status:i32)->! {
            use $crate::NativeServices;
            $slot.get().terminate_component(status)
        }
    }
}
