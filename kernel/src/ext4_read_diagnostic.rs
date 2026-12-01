//! Opt-in workload on the existing shared root and public pthread ABI.
//! Fixture: /aluminos-ext4-read-pattern-v1, 131101 bytes, byte(i)=(i*37+11)%251.
use alloc::sync::Arc;
use crate::ext4_read_contract::{PATH,LENGTH,verify};
use core::{ffi::{c_int,c_void},ptr,sync::atomic::{AtomicBool,AtomicUsize,Ordering}};
use aluminos_scheduler::{Thread,WaitToken};
static REQUESTED:AtomicBool=AtomicBool::new(false);
pub fn capture(bytes:Option<&[u8]>)->Option<()> {
    let enabled=crate::ext4_read_contract::requested(bytes)?;
    REQUESTED.store(enabled,Ordering::Release);Some(())
}
#[derive(Clone,Copy)]
pub struct Binding {
    pub channel:&'static crate::ext4_channel::Channel<'static>,
    pub clients:&'static crate::personality_backend::NativeSchedulerAccess,
}
unsafe extern "C" {
    // Pinned mlibc represents pthread_t as an opaque pointer. These calls use
    // the already installed common runtime; no foreign host thread is admitted.
    fn pthread_create(out:*mut *mut c_void,attr:*const c_void,entry:unsafe extern "C" fn(*mut c_void)->*mut c_void,arg:*mut c_void)->c_int;
    fn pthread_join(thread:*mut c_void,result:*mut *mut c_void)->c_int;
}
struct Run {binding:Binding,ready:AtomicUsize,start:AtomicBool,cancel:AtomicBool,homes:AtomicUsize,changed:WaitToken}
unsafe extern "C" fn child(arg:*mut c_void)->*mut c_void {
    // SAFETY: pthread_create receives one Arc::into_raw pointer and invokes
    // this callback once. Failed creates are recovered only by the parent.
    let run=unsafe{Arc::from_raw(arg.cast::<Run>())};
    let result=work(&run);
    // The parent retains another Arc until all public joins succeed.
    let host=crate::application_runtime::services().unwrap().host;
    let _mask=crate::ext4_channel::Mask::new(host);drop(run);
    result
}
fn work(run:&Run)->*mut c_void {
    let Ok(thread)=run.binding.clients.current() else{return 1usize as *mut c_void};
    if let Some(cpu)=crate::arch::runtime::current_cpu_index(){if cpu<usize::BITS as usize{run.homes.fetch_or(1usize<<cpu,Ordering::Relaxed);}}
    let channel=run.binding.channel;
    let opened=channel.open(thread,PATH,false);
    run.ready.fetch_add(1,Ordering::Release);thread.wake(&run.changed,true);
    while !run.start.load(Ordering::Acquire){thread.wait(&run.changed,None,&mut ||!run.start.load(Ordering::Acquire));}
    let Ok(file)=opened else{return 2usize as *mut c_void};
    let result=(||{
        if run.cancel.load(Ordering::Acquire){return Err(());}
        // Chunk size deliberately does not divide the owner transfer bound.
        let mut buffer=[0u8;8191];
        for _ in 0..4 {
            let mut offset=0usize;
            while offset<LENGTH {
                let count=channel.read_at(thread,file,offset as u64,&mut buffer).map_err(|_|())?;
                if count==0 || count>LENGTH-offset{return Err(());}
                if !verify(offset,&buffer[..count]){return Err(());}
                offset+=count;
            }
            if channel.read_at(thread,file,LENGTH as u64,&mut buffer).map_err(|_|())?!=0{return Err(());}
            // Independently positioned, unaligned reread crosses a chunk boundary.
            let count=channel.read_at(thread,file,8190,&mut buffer).map_err(|_|())?;
            if count==0 || !verify(8190,&buffer[..count]){return Err(());}
        }
        Ok(())
    })();
    // Raw Channel handles close synchronously; no deferred Drop lease to drain.
    let close=channel.close(thread,file);
    if result.is_ok() && close.is_ok(){ptr::null_mut()}else{3usize as *mut c_void}
}
pub fn run(binding:Binding) { run_during(binding, || ()); }
pub fn run_during(binding:Binding, workload: impl FnOnce()) -> bool {
    if !REQUESTED.swap(false,Ordering::AcqRel){workload(); return false;}
    let homes=match binding.clients {aluminos_scheduler::home::Access::Homes(h)=>h,_=>{
        crate::application_runtime::diagnostic(format_args!("ext4-smp-read unsupported=local"));workload();return false;
    }};
    if homes.cpu_count()<2 {crate::application_runtime::diagnostic(format_args!("ext4-smp-read unsupported=single-home"));workload();return false;}
    let Ok(thread)=binding.clients.current() else{workload();return false};
    let host=crate::application_runtime::services().unwrap().host;
    let Ok(changed) = WaitToken::new() else { workload(); return false };
    let state={let _mask=crate::ext4_channel::Mask::new(host); Arc::new(Run{binding,ready:AtomicUsize::new(0),start:AtomicBool::new(false),cancel:AtomicBool::new(false),homes:AtomicUsize::new(0),changed})};
    let mut handles=[ptr::null_mut();2];let mut passed=true;
    let created=crate::ext4_read_contract::admit(|index| {
        let arg=Arc::into_raw(state.clone());
        // SAFETY: output is a live local slot; callback and Arc outlive the
        // child. Null attributes select the pinned runtime's default stack.
        if unsafe{pthread_create(&mut handles[index],ptr::null(),child,arg.cast_mut().cast())}!=0 {
            let _mask=crate::ext4_channel::Mask::new(host);
            // SAFETY: failed creation did not transfer ownership to a child.
            unsafe{drop(Arc::from_raw(arg));}return false;
        }
        true
    });
    passed &= created==2;
    use aluminos_acpi::host::Host;
    let deadline=host.now_ns().saturating_add(5_000_000_000);
    while passed && state.ready.load(Ordering::Acquire)!=created {
        if host.now_ns()>=deadline{passed=false;break;}
        thread.wait(&state.changed,Some(deadline),&mut ||state.ready.load(Ordering::Acquire)!=created);
    }
    state.cancel.store(!passed,Ordering::Release);state.start.store(true,Ordering::Release);thread.wake(&state.changed,true);
    workload();
    let joined=crate::ext4_read_contract::join_all(created,|index| {
        let handle=handles[index];
        let mut result=ptr::null_mut();
        // Join failure can leave scheduler/TLS resources alive even after the
        // callback reports completion. Do not return into application or root
        // retirement, and never retry a permanently invalid pthread handle.
        // SAFETY: each handle came from a successful create and is joined once;
        // the result slot remains live for the duration of the blocking call.
        if unsafe{pthread_join(handle,&mut result)}!=0 {
            crate::application_runtime::diagnostic(format_args!("ext4-smp-read incomplete=join pthread-resources=quarantined"));
            crate::application_runtime::fatal("ext4-read-diagnostic-unjoined-worker");
        }
        passed &= result.is_null();true
    });
    let observed=state.homes.load(Ordering::Acquire);
    passed &= joined==created && created==2 && observed.count_ones()>=2;
    crate::application_runtime::diagnostic(format_args!("ext4-smp-read result={} clients={created} homes={observed:#x} joined={joined}",if passed{"PASS"}else{"FAIL"}));
    let _mask=crate::ext4_channel::Mask::new(host);drop(state);
    passed
}

/// Host source-inclusion seam: execute the exact production worker without
/// creating pthreads or claiming scheduler/owner concurrency.
#[cfg(test)]
pub(crate) fn exercise_work(binding:Binding,cancel:bool)->usize {
    let state=Run{binding,ready:AtomicUsize::new(0),start:AtomicBool::new(true),
        cancel:AtomicBool::new(cancel),homes:AtomicUsize::new(0),changed:WaitToken::new().unwrap()};
    work(&state) as usize
}
