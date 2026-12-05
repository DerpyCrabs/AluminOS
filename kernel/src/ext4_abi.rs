//! Libc pointer and errno boundary qualification over the retained production backend.
use alloc::boxed::Box;
use core::{ffi::{c_char,c_void},ptr};
use aluminos_libc_native_runtime::{abi,activation::{Config,Startup,Allocator,StatPolicy,Principal}};
use aluminos_native_services::{self as n,NativeServices};
use aluminos_scheduler::Thread;
use crate::{personality_backend::Backend,ext4_channel::Channel};
extern "C" fn fatal()->!{crate::component_runtime::fatal("ext4 C ABI")}
use crate::application_runtime::Runtime;
use aluminos_libc_native_runtime::activation::Activation;
// The fixture has its own file descriptors, anonymous mappings and allocator.
// It exercises the same pointer/errno boundary used by the exported libc calls.
static FIXTURE: Activation<Backend,128,8192,512> = Activation::new(fatal);


// The bridge uses the runtime's real page ledger; the first 16 bytes retain the
// exact allocation length while preserving ABI alignment for the caller.
unsafe extern "C" fn allocate(size:usize)->*mut c_void{
    let Some(length)=size.checked_add(16)else{return ptr::null_mut()};
    let mut base=ptr::null_mut();
    // SAFETY: accessible output; successful allocation owns length writable
    // bytes, aligned to a page. Its header is private to this allocator.
    unsafe{if FIXTURE.get().anon_allocate(length,&mut base)!=0{return ptr::null_mut()}
        base.cast::<usize>().write(length);base.cast::<u8>().add(16).cast()}
}
unsafe extern "C" fn free(pointer:*mut c_void){
    if pointer.is_null(){return}
    // SAFETY: caller returns exactly one live pointer issued by allocate. The
    // header survives until its authentic ledger allocation is released.
    unsafe{let base=pointer.cast::<u8>().sub(16);let length=base.cast::<usize>().read();
        if FIXTURE.get().anon_free(base.cast(),length)!=0{fatal()}}
}
static FAILURE:crate::local_lock::LocalLock<Option<&'static str>>=crate::local_lock::LocalLock::new(None);
pub fn failure()->Option<&'static str>{FAILURE.with(|failure| *failure)}
macro_rules! checked {($call:expr)=>{{let code=$call;if code==0{Ok(())}else{FAILURE.with(|failure| *failure=Some(stringify!($call)));Err(n::Error::Io)}}};}

pub fn qualify(backend:&'static Backend,channel:&Channel<'_>,thread:&dyn Thread)->n::Result<()>{
    let runtime={let _mask=backend.mask();
        let argument=Box::leak(Box::new(*b"ext4-abi\0"));
        let argv=Box::leak(Box::new([argument.as_mut_ptr().cast::<c_char>(),ptr::null_mut()]));
        let envp=Box::leak(Box::new([ptr::null_mut::<c_char>()]));
        // SAFETY: retained backend, vectors and callback code. Runtime and
        // mutable startup storage become permanent before any boundary call.
        Box::leak(Box::new(unsafe{Runtime::new(backend,Config{
            startup:Startup{argc:1,argv:argv.as_mut_ptr(),envc:0,envp:envp.as_mut_ptr()},cwd:b"/",fini:&[],
            allocator:Allocator{allocate,free},stat:StatPolicy{volumes: &[aluminos_libc_native_runtime::activation::StorageDevice { storage: 1, device: 1 }],principal:Principal{uid:1000,gid:1000},
                block_size:4096,read_mode:0o400,write_mode:0o200,execute_mode:0o100,diagnostic_device:2},
        },[None,None,None])}?))};
    FIXTURE.install(runtime)?;
    // SAFETY: all C inputs are retained literals or valid stack buffers, outputs
    // are aligned/live for their declared bounds. Descriptors are obtained from
    // this runtime and closed once. Calls finish before any buffers expire.
    unsafe{
        let allocation=allocate(37);if allocation.is_null(){return Err(n::Error::Exhausted)}
        allocation.cast::<u8>().write_bytes(0x5a,37);free(allocation);
        let mut link=[0xa5u8;32];let mut link_length=-1;
        checked!(runtime.readlinkat(-100,c"/native/soft".as_ptr(),link.as_mut_ptr().cast(),link.len(),&mut link_length))?;
        if link_length!=15||&link[..15]!=b"renamed/payload"||link[15]!=0xa5{return Err(n::Error::Io)}
        let mut parent=-1;checked!(runtime.open(c"/native".as_ptr(),abi::O_DIRECTORY,0,&mut parent))?;
        link.fill(0xa5);
        checked!(runtime.readlinkat(parent,c"soft".as_ptr(),link.as_mut_ptr().cast(),4,&mut link_length))?;
        if link_length!=4||&link[..4]!=b"rena"||link[4]!=0xa5{return Err(n::Error::Io)}
        link_length=-7;
        if runtime.readlinkat(parent,c"hard".as_ptr(),link.as_mut_ptr().cast(),32,&mut link_length)!=22||link_length!=-7{return Err(n::Error::Io)}
        if runtime.readlinkat(-1,c"soft".as_ptr(),link.as_mut_ptr().cast(),32,&mut link_length)!=9{return Err(n::Error::Io)}
        if runtime.readlinkat(-100,c"/native/soft".as_ptr(),link.as_mut_ptr().cast(),0,&mut link_length)!=22{return Err(n::Error::Io)}
        checked!(runtime.readlinkat(-1,c"/native/soft".as_ptr(),link.as_mut_ptr().cast(),32,&mut link_length))?;
        link.fill(0);link[..12].copy_from_slice(b"/native/soft");
        checked!(runtime.readlinkat(-100,link.as_ptr().cast(),link.as_mut_ptr().cast(),32,&mut link_length))?;
        if link_length!=15||&link[..15]!=b"renamed/payload"{return Err(n::Error::Io)}
        checked!(runtime.renameat(-100,c"/native/hard".as_ptr(),-100,c"/native/renamed/payload".as_ptr()))?;
        checked!(runtime.renameat(parent,c"hard".as_ptr(),parent,c"hard".as_ptr()))?;
        checked!(runtime.close(parent))?;
        checked!(runtime.mkdir(c"/native/abi".as_ptr(),0o700))?;
        let mut directory=-1;checked!(runtime.open(c"/native/abi".as_ptr(),abi::O_DIRECTORY,0,&mut directory))?;
        let mut file=-1;checked!(runtime.openat(directory,c"payload".as_ptr(),2|0o100|0o200,0o600,&mut file))?;
        let mut count=-1;checked!(runtime.write(file,b"libc-ext4".as_ptr().cast(),9,&mut count))?;
        if count!=9{return Err(n::Error::Io)}checked!(runtime.sync_file(file,false))?;
        let mut stat=abi::Stat::default();checked!(runtime.stat(2,file,ptr::null(),0,&mut stat))?;
        if stat.size!=9||stat.uid!=1000||stat.gid!=1000||stat.mode&0o777!=0o600{return Err(n::Error::Io)}
        let mut replacement=-1;checked!(runtime.openat(directory,c"replacement".as_ptr(),2|0o100|0o200,0o600,&mut replacement))?;
        checked!(runtime.write(replacement,b"new".as_ptr().cast(),3,&mut count))?;
        if runtime.renameat(-1,c"replacement".as_ptr(),directory,c"payload".as_ptr())!=9{return Err(n::Error::Io)}
        checked!(runtime.renameat(directory,c"replacement".as_ptr(),-1,c"/native/abi/payload".as_ptr()))?;
        checked!(runtime.stat(2,file,ptr::null(),0,&mut stat))?;
        if stat.links!=0{return Err(n::Error::Io)}
        checked!(runtime.renameat(-100,c"/native/abi/payload".as_ptr(),-100,c"/native/abi/moved".as_ptr()))?;
        checked!(runtime.renameat(-1,c"/native/abi/moved".as_ptr(),directory,c"payload".as_ptr()))?;
        let mut published=-1;checked!(runtime.openat(directory,c"payload".as_ptr(),0,0,&mut published))?;
        let mut new_bytes=[0;8];checked!(runtime.pread(published,new_bytes.as_mut_ptr().cast(),new_bytes.len(),0,&mut count))?;
        if count!=3||&new_bytes[..3]!=b"new"{return Err(n::Error::Io)}
        checked!(runtime.close(published))?;checked!(runtime.close(replacement))?;
        let mut duplicate=-1;checked!(runtime.duplicate(file,0,&mut duplicate))?;
        checked!(runtime.truncate_file(file,4))?;
        checked!(runtime.unlinkat(directory,c"payload".as_ptr(),0))?;
        if runtime.stat(3,directory,c"payload".as_ptr(),0,&mut stat)!=2{return Err(n::Error::Io)}
        checked!(runtime.close(file))?;
        let mut bytes=[0u8;8];checked!(runtime.pread(duplicate,bytes.as_mut_ptr().cast(),bytes.len(),0,&mut count))?;
        if count!=4||&bytes[..4]!=b"libc"{return Err(n::Error::Io)}
        checked!(runtime.close(duplicate))?;checked!(runtime.close(directory))?;
        while channel.retirement_status().0!=0{thread.yield_now();}
        checked!(runtime.unlinkat(-100,c"/native/abi".as_ptr(),0x200))?;
    }
    Ok(())
}
