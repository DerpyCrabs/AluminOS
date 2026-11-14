//! Borrowed native GPU owner callbacks for Mesa's C nvkmd memory objects.
use core::ffi::c_void;
use crate::nvidia_probe::{Error,RetainedDisplay};
#[repr(C)]
struct Memory {id:u64,va:u64,size:u64,cpu:*mut u8}
#[repr(C)]
struct ScanoutInfo {width:u32,height:u32,pitch:u32,format:u32,size:u64}
#[repr(C)]
struct DirectInfo {width:u32,height:u32,row_bytes:u32,block_height:u32,size:u64}
#[repr(C)]
struct Address {id:u64,address:u64}
#[repr(C)]
struct Execute {address:u64,bytes:u32,incomplete:u8,no_prefetch:u8}
#[repr(C)]
#[derive(Clone,Copy)]
pub(crate) struct Operations {
    allocate:unsafe extern "C" fn(*mut c_void,u64,u64,*mut Memory)->i32,
    free:unsafe extern "C" fn(*mut c_void,u64)->i32,
    execute:unsafe extern "C" fn(*mut c_void,*const Execute,u32)->i32,
    allocate_va:unsafe extern "C" fn(*mut c_void,u64,u64,u8,u64,*mut Address)->i32,
    bind_va:unsafe extern "C" fn(*mut c_void,u64,u64,u64,u64,u64)->i32,
    free_va:unsafe extern "C" fn(*mut c_void,u64)->i32,
    allocate_vram:unsafe extern "C" fn(*mut c_void,u64,u64,*mut Memory)->i32,
    sysmem_budget:unsafe extern "C" fn(*mut c_void,*mut u64,*mut u64)->i32,
    memory_budget:unsafe extern "C" fn(*mut c_void,*mut u64,*mut u64)->i32,
    scanout_info:unsafe extern "C" fn(*mut c_void,*mut ScanoutInfo)->i32,
    acquire_scanout:unsafe extern "C" fn(*mut c_void,*mut Memory)->i32,
    present_scanout:unsafe extern "C" fn(*mut c_void,u64,*mut u64)->i32,
    begin_scanout:unsafe extern "C" fn(*mut c_void,u64)->i32,
    poll_scanout:unsafe extern "C" fn(*mut c_void,u64,*mut u64)->i32,
    execute_begin:unsafe extern "C" fn(*mut c_void,*const Execute,u32,*mut u64)->i32,
    execute_poll:unsafe extern "C" fn(*mut c_void,u64)->i32,
    output_count:unsafe extern "C" fn(*mut c_void,*mut u32)->i32,
    output_info:unsafe extern "C" fn(*mut c_void,u32,*mut ScanoutInfo)->i32,
    acquire_output:unsafe extern "C" fn(*mut c_void,u32,*mut Memory)->i32,
    video_class:unsafe extern "C" fn(*mut c_void,*mut u32)->i32,
    video_begin:unsafe extern "C" fn(*mut c_void,*const Execute,u32,*mut u64)->i32,
    video_poll:unsafe extern "C" fn(*mut c_void,u64)->i32,
    begin_scanout_mode:unsafe extern "C" fn(*mut c_void,u64,u32)->i32,
    allocate_tiled:unsafe extern "C" fn(*mut c_void,u64,u64,u8,u16,*mut Memory)->i32,
    pool_open:unsafe extern "C" fn(*mut c_void,u32,*mut u64,*mut u32)->i32,
    pool_import:unsafe extern "C" fn(*mut c_void,u64,u32,*mut Memory)->i32,
    pool_acquire:unsafe extern "C" fn(*mut c_void,u64,*mut u64,*mut u32)->i32,
    pool_begin:unsafe extern "C" fn(*mut c_void,u64,u32)->i32,
    pool_poll:unsafe extern "C" fn(*mut c_void,u64,*mut u64)->i32,
    pool_cancel:unsafe extern "C" fn(*mut c_void,u64)->i32,
    pool_close:unsafe extern "C" fn(*mut c_void,u64)->i32,
    allocate_cpu_vram:unsafe extern "C" fn(*mut c_void,u64,u64,*mut Memory)->i32,
    direct_register:unsafe extern "C" fn(*mut c_void,u32,u64,*const DirectInfo,*mut u32)->i32,
    direct_begin:unsafe extern "C" fn(*mut c_void,u32,u32,u32)->i32,
    direct_poll:unsafe extern "C" fn(*mut c_void,u32,*mut u64)->i32,
    direct_unregister:unsafe extern "C" fn(*mut c_void,u32)->i32,
    completion_event:unsafe extern "C" fn(*mut c_void,u32,*mut crate::completion_event_abi::Handle)->i32,
    service_irq:unsafe extern "C" fn(*mut c_void,*mut u32)->i32,
    execute_ready:unsafe extern "C" fn(*mut c_void,u64)->i32,
    execute_progress:unsafe extern "C" fn(*mut c_void,*mut u64,*mut u64,*mut u64)->i32,
}
impl Operations {pub(crate) fn native()->Self {Self {allocate,free,execute,allocate_va,bind_va,free_va,allocate_vram,sysmem_budget,memory_budget,scanout_info,acquire_scanout,present_scanout,begin_scanout,poll_scanout,execute_begin,execute_poll,output_count,output_info,acquire_output,video_class,video_begin,video_poll,begin_scanout_mode,allocate_tiled,pool_open,pool_import,pool_acquire,pool_begin,pool_poll,pool_cancel,pool_close,allocate_cpu_vram,direct_register,direct_begin,direct_poll,direct_unregister,completion_event,service_irq,execute_ready,execute_progress}}}
#[track_caller]
fn status(error:Error)->i32 {
    let at=core::panic::Location::caller();
    let message=alloc::format!("AluminOS: MESA native-error at={}:{} error={:?}\n",at.file(),at.line(),error);
    crate::application_runtime::output(message.as_bytes());
    match error {Error::Host(aluminos_acpi::host::HostError::NoMemory)=>-2,_=>-4}
}
/// Initialize engine bindings and retire their first fence before accepting
/// external NVK command streams. This is startup only; each native observation
/// is masked individually, so the wait never monopolizes the browser CPU.
pub(crate) fn initialize(gpu:&mut RetainedDisplay)->Result<(),i32> {
    gpu.completion_event().ok_or(-2)?;
    let serial={
        let _mask=gpu.render_mask();
        gpu.create_render_queue().map_err(|error|status(error))?;
        gpu.render_begin_completion().map_err(|error|status(error))?
    };
    loop {
        let complete={let _mask=gpu.render_mask();gpu.render_poll_commands(serial).map_err(|error|status(error))?};
        if complete {break;}
        core::hint::spin_loop();
    }
    let video={let _mask=gpu.render_mask();gpu.create_video_queue().map_err(|error|status(error))?};
    if video {
        for _ in 0..1 {
            {let _mask=gpu.render_mask();gpu.video_begin_completion().map_err(|error|status(error))?;}
            loop {
                let complete={let _mask=gpu.render_mask();gpu.video_poll_completion().map_err(|error|status(error))?};
                if complete {break;}
                core::hint::spin_loop();
            }
        }
        {let _mask=gpu.render_mask();gpu.video_verify_owned_stream().map_err(|error|status(error))?;}
        #[cfg(feature="test-browser")] crate::browser_guest::mesa_output(b"AluminOS: NVDEC queue=shared-vm completions=2 retained-stream=verified decode=unverified\n");
        #[cfg(not(feature="test-browser"))] crate::cxx_guest::output(b"AluminOS: NVDEC queue=shared-vm completions=2 retained-stream=verified decode=unverified\n");
    }
    Ok(())
}
unsafe extern "C" fn allocate(owner:*mut c_void,bytes:u64,alignment:u64,out:*mut Memory)->i32 {
    // SAFETY: C borrows the owner and out synchronously for this callback only.
    let gpu=unsafe {&mut *owner.cast::<RetainedDisplay>()};
    let _mask=gpu.render_mask();
    let id=match gpu.render_allocate_memory(bytes,alignment) {Ok(id)=>id,Err(e)=>return status(e)};
    let (va,cpu,size)=match gpu.render_memory_map(id) {
        Ok(map)=>map,Err(e)=>{let _=unsafe {gpu.render_free_memory(id)};return status(e);}
    };
    unsafe {out.write(Memory {id,va,size:size as u64,cpu});} 0
}
unsafe extern "C" fn free(owner:*mut c_void,id:u64)->i32 {
    // SAFETY: nvkmd revoked all host/command references before its final unref.
    let gpu=unsafe {&mut *owner.cast::<RetainedDisplay>()};
    let _mask=gpu.render_mask();
    match unsafe {gpu.render_free_memory(id)} {Ok(())=>0,Err(e)=>status(e)}
}
unsafe extern "C" fn allocate_vram(owner:*mut c_void,bytes:u64,alignment:u64,out:*mut Memory)->i32 {
    let gpu=unsafe {&mut *owner.cast::<RetainedDisplay>()};
    let _mask=gpu.render_mask();
    match gpu.render_allocate_vram(bytes,alignment) {
        Ok((id,va))=>{unsafe {out.write(Memory {id,va,size:bytes,cpu:core::ptr::null_mut()});}0},
        // RM/page-table failure may have retained a partially created object.
        // Keep admission stopped rather than treating it as a retryable OOM.
        Err(e)=>if gpu.render_vram_capacity().is_ok() {status(e)}else{-4},
    }
}
unsafe extern "C" fn allocate_cpu_vram(owner:*mut c_void,bytes:u64,alignment:u64,out:*mut Memory)->i32 {
    // SAFETY: the serialized owner callback borrows both arguments exclusively.
    let gpu=unsafe {&mut *owner.cast::<RetainedDisplay>()};
    let _mask=gpu.render_mask();
    match gpu.render_allocate_cpu_vram(bytes,alignment) {
        Ok((id,va,cpu))=>{unsafe {out.write(Memory {id,va,size:bytes,cpu});}0},
        // A failed mapping publication quarantines the owner. Only clean
        // capacity exhaustion may permit the caller to choose system memory.
        Err(e)=>if gpu.render_vram_capacity().is_ok() {status(e)}else{-4},
    }
}
unsafe extern "C" fn sysmem_budget(owner:*mut c_void,total:*mut u64,available:*mut u64)->i32 {
    let gpu=unsafe {&*owner.cast::<RetainedDisplay>()};
    let _mask=gpu.render_mask();
    match unsafe {gpu.render_sysmem_capacity()} {
        Ok((size,free))=>{unsafe {total.write(size);available.write(free);}0},Err(e)=>status(e),
    }
}
unsafe extern "C" fn memory_budget(owner:*mut c_void,total:*mut u64,available:*mut u64)->i32 {
    let gpu=unsafe {&*owner.cast::<RetainedDisplay>()};
    let _mask=gpu.render_mask();
    match unsafe {gpu.render_vram_capacity()} {
        Ok((size,free))=>{unsafe {total.write(size);available.write(free);}0},Err(e)=>status(e),
    }
}
unsafe extern "C" fn scanout_info(owner:*mut c_void,out:*mut ScanoutInfo)->i32 {
    unsafe {output_info(owner,0,out)}
}
unsafe extern "C" fn output_count(owner:*mut c_void,out:*mut u32)->i32 {
    let gpu=unsafe {&*owner.cast::<RetainedDisplay>()};
    let _mask=gpu.render_mask();
    unsafe {out.write(gpu.render_output_count() as u32);}0
}
unsafe extern "C" fn output_info(owner:*mut c_void,index:u32,out:*mut ScanoutInfo)->i32 {
    let gpu=unsafe {&*owner.cast::<RetainedDisplay>()};
    let _mask=gpu.render_mask();
    match gpu.render_output_surface(index as usize) {
        Ok(s)=>{unsafe {out.write(ScanoutInfo {width:s.width,height:s.height,pitch:s.pitch,
            // C67E A8R8G8B8 (0xcf): BGRA bytes, Vulkan B8G8R8A8_UNORM.
            format:44,size:s.bytes as u64});}0},Err(e)=>status(e),
    }
}
unsafe extern "C" fn acquire_scanout(owner:*mut c_void,out:*mut Memory)->i32 {unsafe {acquire_output(owner,0,out)}}
unsafe extern "C" fn acquire_output(owner:*mut c_void,index:u32,out:*mut Memory)->i32 {
    let gpu=unsafe {&mut *owner.cast::<RetainedDisplay>()};
    let _mask=gpu.render_mask();
    let surface=match gpu.render_output_surface(index as usize) {Ok(s)=>s,Err(e)=>return status(e)};
    match gpu.render_acquire_output(index as usize) {
        Ok((id,va))=>{unsafe {out.write(Memory {id,va,size:surface.bytes as u64,cpu:core::ptr::null_mut()});}0},
        Err(e)=>status(e),
    }
}
unsafe extern "C" fn present_scanout(owner:*mut c_void,id:u64,stamp:*mut u64)->i32 {
    // SAFETY: native presentation retains the allocation and the Vulkan caller
    // has completed rendering and excludes further writes until reacquisition.
    let gpu=unsafe {&mut *owner.cast::<RetainedDisplay>()};
    let _mask=gpu.render_mask();
    match unsafe {gpu.render_present_scanout(id)} {
        Ok(value)=>{unsafe {stamp.write(value);}0},Err(e)=>status(e),
    }
}
unsafe extern "C" fn begin_scanout(owner:*mut c_void,id:u64)->i32 {
    // SAFETY: Vulkan caller completed producer writes and retains exclusive use.
    let gpu=unsafe {&mut *owner.cast::<RetainedDisplay>()};
    let _mask=gpu.render_mask();
    match unsafe {gpu.render_begin_scanout(id)} {Ok(())=>0,Err(e)=>status(e)}
}
unsafe extern "C" fn begin_scanout_mode(owner:*mut c_void,id:u64,mode:u32)->i32 {
    let mode=match mode {0=>crate::nvidia_display::PresentMode::Immediate,2=>crate::nvidia_display::PresentMode::Fifo,_=>return -3};
    let gpu=unsafe {&mut *owner.cast::<RetainedDisplay>()};
    let _mask=gpu.render_mask();
    match unsafe {gpu.render_begin_scanout_mode(id,mode)} {Ok(())=>0,Err(e)=>status(e)}
}
unsafe extern "C" fn poll_scanout(owner:*mut c_void,id:u64,stamp:*mut u64)->i32 {
    let gpu=unsafe {&mut *owner.cast::<RetainedDisplay>()};
    let _mask=gpu.render_mask();
    match unsafe {gpu.render_poll_scanout(id)} {
        Ok(Some(value))=>{unsafe {stamp.write(value);}0},Ok(None)=>1,Err(e)=>status(e),
    }
}
unsafe extern "C" fn execute(owner:*mut c_void,execs:*const Execute,count:u32)->i32 {
    let mut serial=0;
    let result=unsafe {execute_begin(owner,execs,count,&mut serial)};
    if result!=0 {return result;}
    loop {let result=unsafe {execute_poll(owner,serial)};if result!=1 {return result;}core::hint::spin_loop();}
}
unsafe extern "C" fn execute_begin(owner:*mut c_void,execs:*const Execute,count:u32,serial:*mut u64)->i32 {
    unsafe {begin_engine(owner,execs,count,serial,false)}
}
unsafe extern "C" fn video_begin(owner:*mut c_void,execs:*const Execute,count:u32,serial:*mut u64)->i32 {
    unsafe {begin_engine(owner,execs,count,serial,true)}
}
unsafe fn begin_engine(owner:*mut c_void,execs:*const Execute,count:u32,serial:*mut u64,video:bool)->i32 {
    if count==0 || count>510 || execs.is_null() || serial.is_null() {return -13;}
    // SAFETY: descriptors are borrowed only for this call. Their GPU-addressed
    // command storage stays immutable/retained until execute_poll completes.
    let execs=unsafe {core::slice::from_raw_parts(execs,count as usize)};
    let mut pushes=alloc::vec::Vec::new();
    if pushes.try_reserve_exact(execs.len()).is_err() {return -1;}
    for exec in execs {
        if exec.incomplete>1 || exec.no_prefetch>1 {return -13;}
        pushes.push(crate::nvidia_gr::Push {address:exec.address,bytes:exec.bytes,
            incomplete:exec.incomplete!=0,no_prefetch:exec.no_prefetch!=0});
    }
    let gpu=unsafe {&mut *owner.cast::<RetainedDisplay>()};
    let _mask=gpu.render_mask();
    // Admission and publication share the serialized owner. A busy queue has
    // published nothing and retains no caller references.
    unsafe {serial.write(0)};
    if !video {
        match gpu.render_commands_capacity(pushes.len()) {
            Ok(true)=>{},Ok(false)=>return 1,Err(error)=>return status(error),
        }
    }
    let result=if video {
        unsafe {gpu.video_begin_commands(&pushes)}.and_then(|()|gpu.video_pending_serial().ok_or(aluminos_acpi::host::HostError::Invalid.into()))
    }else{unsafe {gpu.render_begin_commands(&pushes)}};
    match result {
        Ok(value)=>{unsafe {serial.write(u64::from(value))};0},Err(e)=>status(e),
    }
}
unsafe extern "C" fn execute_poll(owner:*mut c_void,serial:u64)->i32 {
    let Ok(serial)=u32::try_from(serial) else{return -13;};
    let gpu=unsafe {&mut *owner.cast::<RetainedDisplay>()};
    let _mask=gpu.render_mask();
    match unsafe {gpu.render_poll_commands(serial)} {
        Ok(true)=>0,Ok(false)=>1,Err(e)=>status(e),
    }
}
// The serialized C owner retains this display until all queue users are joined.
unsafe extern "C" fn execute_progress(owner:*mut c_void,issued:*mut u64,ready:*mut u64,retired:*mut u64)->i32 {
    if issued.is_null() || ready.is_null() || retired.is_null() {return -13;}
    let gpu=unsafe {&mut *owner.cast::<RetainedDisplay>()};
    let _mask=gpu.render_mask();
    match gpu.render_progress() {
        Ok((i,r,t))=>{unsafe {issued.write(u64::from(i));ready.write(u64::from(r));retired.write(u64::from(t));}0},
        Err(e)=>status(e),
    }
}
unsafe extern "C" fn execute_ready(owner:*mut c_void,serial:u64)->i32 {
    let Ok(serial)=u32::try_from(serial) else{return -13;};
    let gpu=unsafe {&mut *owner.cast::<RetainedDisplay>()};
    let _mask=gpu.render_mask();
    match gpu.render_poll_engine_commands(serial) {
        Ok(true)=>0,Ok(false)=>1,Err(e)=>status(e),
    }
}
unsafe extern "C" fn video_class(owner:*mut c_void,out:*mut u32)->i32 {
    if out.is_null() {return -13;}
    let gpu=unsafe {&mut *owner.cast::<RetainedDisplay>()};
    match gpu.video_class() {Some(class)=>{unsafe {out.write(class);}0},None=>-8}
}
unsafe extern "C" fn video_poll(owner:*mut c_void,serial:u64)->i32 {
    let Ok(serial)=u32::try_from(serial) else {return -13;};
    let gpu=unsafe {&mut *owner.cast::<RetainedDisplay>()};
    let _mask=gpu.render_mask();
    match gpu.video_poll_serial(serial) {Ok(true)=>0,Ok(false)=>1,Err(e)=>status(e)}
}
unsafe extern "C" fn allocate_va(owner:*mut c_void,bytes:u64,alignment:u64,kind:u8,fixed:u64,out:*mut Address)->i32 {
    let gpu=unsafe {&mut *owner.cast::<RetainedDisplay>()};
    let _mask=gpu.render_mask();
    match gpu.render_allocate_view(bytes,alignment,kind,if fixed==0 {None}else{Some(fixed)}) {
        Ok((id,address))=>{unsafe {out.write(Address {id,address});}0},Err(e)=>status(e)
    }
}
unsafe extern "C" fn bind_va(owner:*mut c_void,id:u64,offset:u64,bytes:u64,memory:u64,memory_offset:u64)->i32 {
    // SAFETY: C retains old/new backing and excludes users until callback returns.
    let binding=if memory==0 {None}else{Some((memory,memory_offset))};
    let gpu=unsafe {&mut *owner.cast::<RetainedDisplay>()};
    let _mask=gpu.render_mask();
    match unsafe {gpu.render_bind_view(id,offset,bytes,binding)} {Ok(())=>0,Err(e)=>status(e)}
}
unsafe extern "C" fn free_va(owner:*mut c_void,id:u64)->i32 {
    // SAFETY: C unbound the complete view and revoked future submissions.
    let gpu=unsafe {&mut *owner.cast::<RetainedDisplay>()};
    let _mask=gpu.render_mask();
    match unsafe {gpu.render_free_view(id)} {Ok(())=>0,Err(e)=>status(e)}
}
unsafe extern "C" {
    fn aluminos_nvk_owned_qualification(owner:*mut c_void,ops:*const Operations,info:*const crate::nvidia_gsp_init::RenderInfo)->bool;
}
#[cfg(feature="test-mesa-nvidia")]
pub(crate) fn qualify(gpu:&mut RetainedDisplay) {
    // A display import owns a render mapping, not the physical scanout range.
    // Exercise cancellation, alias retention and stale handles before Vulkan.
    let surface=gpu.render_scanout_surface().expect("native scanout mode");
    let budget=gpu.render_vram_capacity().expect("scanout budget baseline");
    let mut previous=0;
    let mut retained_va=0;
    for _ in 0..2 {
        let (id,va)=gpu.render_acquire_scanout().expect("inactive scanout import");
        assert!(id!=previous && va!=0);
        if retained_va!=0 {assert_eq!(va,retained_va,"cancelled scanout reuses its retained translation");}
        retained_va=va;
        assert!(gpu.render_acquire_scanout().is_err(),"exclusive scanout producer");
        assert!(gpu.render_memory_map(id).is_err(),"scanout has no CPU mapping");
        let (alias,_)=gpu.render_allocate_view(surface.bytes as u64,4096,0,None).expect("scanout alias");
        unsafe {gpu.render_bind_view(alias,0,surface.bytes as u64,Some((id,0)))}.expect("bind scanout alias");
        assert!(unsafe {gpu.render_free_memory(id)}.is_err(),"alias retains scanout mapping");
        unsafe {gpu.render_bind_view(alias,0,surface.bytes as u64,None)}.expect("unbind scanout alias");
        unsafe {gpu.render_free_view(alias)}.expect("release scanout alias");
        unsafe {gpu.render_free_memory(id)}.expect("cancel scanout import");
        assert!(unsafe {gpu.render_free_memory(id)}.is_err(),"stale scanout import");
        assert_eq!(gpu.render_vram_capacity().unwrap(),budget,"display storage is outside render heap");
        previous=id;
    }
    let mut stamp=0;
    for _ in 0..2 {
        let (id,_)=gpu.render_acquire_scanout().expect("scanout reacquire for flip");
        // Initialization already cleared both display-owned surfaces. No render
        // producer has written this import; the native completion drains GR.
        assert!(gpu.render_poll_scanout(id).is_err(),"poll before submission");
        unsafe {gpu.render_begin_scanout(id)}.expect("GPU scanout publication");
        assert!(unsafe {gpu.render_free_memory(id)}.is_err(),"pending flip retains import");
        assert!(unsafe {gpu.render_begin_scanout(id)}.is_err(),"cannot resubmit UPDATE");
        let next=loop {
            if let Some(stamp)=gpu.render_poll_scanout(id).expect("GPU scanout observation") {break stamp;}
            core::hint::spin_loop();
        };
        assert!(gpu.render_poll_scanout(id).is_err(),"completion consumed once");
        assert!(next>stamp,"hardware presentation timestamp advances");
        assert!(unsafe {gpu.render_present_scanout(id)}.is_err(),"import presents only once");
        unsafe {gpu.render_free_memory(id)}.expect("release active scanout mapping");
        assert_eq!(gpu.render_vram_capacity().unwrap(),budget);
        stamp=next;
    }
    crate::cxx_guest::output(b"AluminOS: MESA scanout-import=exclusive alias-retained cancel-recreate=verified flip-retire=verified cpu-map=false\n");
    crate::cxx_guest::output(b"AluminOS: MESA scanout-submit=split pending-release=denied completion=once redundant-gr-fence=0\n");
    let ops=Operations::native();
    let info=gpu.render_info().expect("native GPU topology");
    crate::cxx_guest::output(alloc::format!("AluminOS: MESA topology=gsp sm={} tpc={} mp-per-tpc={} warps={} gpc={}\n",
        info.sm,info.tpc_count,info.mp_per_tpc,info.max_warps_per_mp,info.gpc_count).as_bytes());
    let id=&info.identity;
    let memory=gpu.render_memory_info().expect("native VRAM heap query");
    let (native_heap,native_free)=gpu.render_vram_capacity().expect("native VRAM arena");
    crate::cxx_guest::output(alloc::format!("AluminOS: MESA memory=fb-info-v2 physical={} heap={} free={} mappable={} native-heap={} native-free={} cpu-vram=false\n",
        memory.physical,memory.heap,memory.free,memory.mappable,native_heap,native_free).as_bytes());
    crate::cxx_guest::output(alloc::format!("AluminOS: MESA identity=pci-gsp chipset={:x} device={:x} pci={:04x}:{:02x}:{:02x}.{} classes={:x},{:x},{:x},{:x},{:x},{:x}\n",
        id.chipset,id.device_id,id.domain,id.bus,id.device,id.function,id.classes[0],id.classes[1],id.classes[2],id.classes[3],id.classes[4],id.classes[5]).as_bytes());
    // SAFETY: both borrows remain live; C destroys all nvkmd objects before it
    // returns, and callbacks cannot unwind through the non-unwind C boundary.
    if !unsafe {aluminos_nvk_owned_qualification((gpu as *mut RetainedDisplay).cast(),&ops,&info)} {
        crate::cxx_guest::output(b"AluminOS: MESA serialized native Vulkan owner failed\nAluminOS: TEST FAIL\n");
        panic!("serialized native Vulkan owner");
    }
}

#[path="mesa_scene.rs"]
mod scene;
pub(crate) use scene::SceneRenderer;
#[cfg(feature="test-mesa-nvidia")]
pub(crate) use scene::qualify as qualify_desktop;
#[cfg(feature="test-browser-mesa")]
pub(crate) use scene::OwnedRenderer;

#[cfg(feature="test-browser-skia")]
pub(crate) use scene::PublishedGpuImage;

unsafe extern "C" fn allocate_tiled(owner:*mut c_void,bytes:u64,alignment:u64,kind:u8,tile_mode:u16,out:*mut Memory)->i32 {
    let gpu=unsafe {&mut *owner.cast::<RetainedDisplay>()};
    let _mask=gpu.render_mask();
    match gpu.render_allocate_tiled_vram(bytes,alignment,kind,tile_mode) {
        Ok((id,va))=>{unsafe {out.write(Memory {id,va,size:bytes,cpu:core::ptr::null_mut()});}0},
        Err(e)=>if gpu.render_vram_capacity().is_ok() {status(e)}else{-4},
    }
}

unsafe extern "C" fn pool_open(owner:*mut c_void,index:u32,token:*mut u64,slots:*mut u32)->i32 {
    if token.is_null() || slots.is_null() {return -13;}
    unsafe {token.write(0);slots.write(0);}
    let gpu=unsafe {&mut *owner.cast::<RetainedDisplay>()};let _mask=gpu.render_mask();
    match gpu.render_pool_open(index as usize) {
        Ok((id,count))=>{unsafe {token.write(id);slots.write(count);}0},Err(e)=>status(e),
    }
}
unsafe extern "C" fn pool_import(owner:*mut c_void,token:u64,slot:u32,out:*mut Memory)->i32 {
    if out.is_null() {return -13;}
    let gpu=unsafe {&mut *owner.cast::<RetainedDisplay>()};let _mask=gpu.render_mask();
    match gpu.render_pool_import(token,slot) {
        Ok((id,va,size))=>{unsafe {out.write(Memory {id,va,size,cpu:core::ptr::null_mut()});}0},Err(e)=>status(e),
    }
}
unsafe extern "C" fn pool_acquire(owner:*mut c_void,token:u64,lease:*mut u64,slot:*mut u32)->i32 {
    if lease.is_null() || slot.is_null() {return -13;}
    unsafe {lease.write(0);slot.write(u32::MAX);}
    let gpu=unsafe {&mut *owner.cast::<RetainedDisplay>()};let _mask=gpu.render_mask();
    match gpu.render_pool_acquire(token) {
        Ok(Some((id,index)))=>{unsafe {lease.write(id);slot.write(index);}0},Ok(None)=>1,Err(e)=>status(e),
    }
}
unsafe extern "C" fn pool_begin(owner:*mut c_void,lease:u64,mode:u32)->i32 {
    let mode=match mode {0=>crate::nvidia_display::PresentMode::Immediate,2=>crate::nvidia_display::PresentMode::Fifo,_=>return -3};
    let gpu=unsafe {&mut *owner.cast::<RetainedDisplay>()};let _mask=gpu.render_mask();
    match unsafe {gpu.render_pool_begin(lease,mode)} {Ok(())=>0,Err(e)=>status(e)}
}
unsafe extern "C" fn pool_poll(owner:*mut c_void,lease:u64,stamp:*mut u64)->i32 {
    if stamp.is_null() {return -13;}
    let gpu=unsafe {&mut *owner.cast::<RetainedDisplay>()};let _mask=gpu.render_mask();
    match gpu.render_pool_poll(lease) {Ok(Some(value))=>{unsafe {stamp.write(value);}0},Ok(None)=>1,Err(e)=>status(e)}
}
unsafe extern "C" fn pool_cancel(owner:*mut c_void,lease:u64)->i32 {
    let gpu=unsafe {&mut *owner.cast::<RetainedDisplay>()};let _mask=gpu.render_mask();
    match gpu.render_pool_cancel(lease) {Ok(())=>0,Err(e)=>status(e)}
}
unsafe extern "C" fn pool_close(owner:*mut c_void,token:u64)->i32 {
    let gpu=unsafe {&mut *owner.cast::<RetainedDisplay>()};let _mask=gpu.render_mask();
    match gpu.render_pool_close(token) {Ok(())=>0,Err(e)=>status(e)}
}

unsafe extern "C" fn direct_register(owner:*mut c_void,index:u32,memory:u64,info:*const DirectInfo,out:*mut u32)->i32 {
    if info.is_null() || out.is_null() {return -13;}
    // SAFETY: serialized callback borrows owner and caller's fixed-size ABI records.
    let info=unsafe {&*info};let gpu=unsafe {&mut *owner.cast::<RetainedDisplay>()};
    let Ok(block)=u8::try_from(info.block_height) else {return -3;};
    unsafe {out.write(0);}
    let _mask=gpu.render_mask();
    match gpu.render_register_direct(index as usize,memory,info.width,info.height,info.row_bytes,block,info.size) {
        Ok(context)=>{unsafe {out.write(context);}0},Err(e)=>status(e),
    }
}
unsafe extern "C" fn direct_begin(owner:*mut c_void,index:u32,context:u32,mode:u32)->i32 {
    let mode=match mode {0=>crate::nvidia_display::PresentMode::Immediate,2=>crate::nvidia_display::PresentMode::Fifo,_=>return -3};
    let gpu=unsafe {&mut *owner.cast::<RetainedDisplay>()};let _mask=gpu.render_mask();
    // SAFETY: the presenter has completed the producer fence and retains the
    // image without writes through retirement by a later display flip.
    match unsafe {gpu.render_begin_direct(index as usize,context,mode)} {Ok(())=>0,Err(e)=>status(e)}
}
unsafe extern "C" fn direct_poll(owner:*mut c_void,index:u32,stamp:*mut u64)->i32 {
    if stamp.is_null() {return -13;}
    let gpu=unsafe {&mut *owner.cast::<RetainedDisplay>()};let _mask=gpu.render_mask();
    match gpu.render_poll_direct(index as usize) {Ok(Some(value))=>{unsafe {stamp.write(value);}0},Ok(None)=>1,Err(e)=>status(e)}
}
unsafe extern "C" fn direct_unregister(owner:*mut c_void,context:u32)->i32 {
    let gpu=unsafe {&mut *owner.cast::<RetainedDisplay>()};let _mask=gpu.render_mask();
    match gpu.render_unregister_direct(context) {Ok(())=>0,Err(e)=>status(e)}
}

unsafe extern "C" fn completion_event(owner:*mut c_void,kind:u32,out:*mut crate::completion_event_abi::Handle)->i32 {
    if owner.is_null() || out.is_null(){return -13;}
    // SAFETY: serialized synchronous owner callback; output is C-owned storage.
    let gpu=unsafe {&mut *owner.cast::<RetainedDisplay>()};
    let Some(event)=(match kind {0=>gpu.completion_event(),1=>gpu.interrupt_event(),_=>return -13}) else{return -2;};
    // SAFETY: transfer one independent Arc lease into the authenticated output.
    unsafe {out.write(crate::completion_event_abi::Handle::new(event));}0
}

unsafe extern "C" fn service_irq(owner:*mut c_void,out:*mut u32)->i32 {
    if owner.is_null() || out.is_null(){return -13;}
    // SAFETY: the dispatcher serializes this owner borrow; the joined device
    // worker cannot outlive the C owner lease. No borrow crosses a suspension.
    let gpu=unsafe {&mut *owner.cast::<RetainedDisplay>()};let _mask=gpu.render_mask();
    match gpu.service_completion_interrupts() {
        Ok(flags)=>{ // SAFETY: caller supplies live exclusive u32 output storage.
            unsafe {out.write(flags);}0
        },Err(error)=>status(error),
    }
}
