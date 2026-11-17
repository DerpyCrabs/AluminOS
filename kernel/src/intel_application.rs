//! Offscreen Intel session on the ordinary libc/thread/filesystem runtime.
use crate::intel_memory::{Retained,owner::{Provider,Operations,OPERATIONS}};
use core::ffi::c_void;
use alloc::vec::Vec;
use aluminos_input::{InputSink,InputSource,Event};
unsafe extern "C"{
    fn aluminos_anv_owner_create(context:*mut c_void,ops:*const Operations)->*mut c_void;
    fn aluminos_anv_owner_claim(owner:*mut c_void)->i32;
    fn aluminos_anv_owner_unclaim(owner:*mut c_void)->i32;
    fn aluminos_anv_owner_destroy(owner:*mut c_void)->i32;
    fn aluminos_anv_memory_allocate(owner:*mut c_void,bytes:u64,handle:*mut u32,actual:*mut u64)->i32;
    fn aluminos_anv_memory_map(owner:*mut c_void,handle:u32,offset:u64,bytes:u64,out:*mut *mut u8)->i32;
    fn aluminos_anv_memory_bind(owner:*mut c_void,handle:u32,address:u64)->i32;
    fn aluminos_anv_memory_unbind(owner:*mut c_void,handle:u32)->i32;
    fn aluminos_anv_memory_release(owner:*mut c_void,handle:u32)->i32;
    fn aluminos_anv_memory_zero_range(owner:*mut c_void,address:u64,bytes:u64,install:bool)->i32;
    fn aluminos_anv_execute(owner:*mut c_void,address:u64,bytes:u64)->i32;
    fn aluminos_anv_probe_instance(owner:*mut c_void,snapshot:*const Snapshot)->i32;
    fn usleep(microseconds:u32)->i32;
}
#[repr(C)]
struct Snapshot {
    pci_id:u16,pci_revision:u8,gmd:u32,geometry_dss:u32,compute_dss:u32,eu_mask:u16,
    timestamp_frequency:u64,memory_size:u64,memory_available:u64,
    hwconfig:*const u32,hwconfig_bytes:u32,
}
const _:()={
    assert!(core::mem::size_of::<Snapshot>()==64);
    assert!(core::mem::offset_of!(Snapshot,timestamp_frequency)==24);
    assert!(core::mem::offset_of!(Snapshot,hwconfig)==48);
};
struct Seat{keys:crate::shutdown_chord::Keys,shutdown:bool}
impl InputSink for Seat{
    fn batch(&mut self,events:&[Event]){for event in events{self.shutdown|=self.keys.observe(*event);}}
}
fn check(status:i32,stage:&str){if status!=0{
    crate::application_runtime::output(alloc::format!("AluminOS: Intel C owner stage={stage} status={status}\n").as_bytes());
    crate::application_runtime::fatal("Intel C owner failed");
}}
pub fn run(mut gpu:Retained,inputs:Vec<crate::input_device::NativeInput>,frames:&'static crate::frame_owner::Frames){
    let topology=gpu.memory.topology.expect("Intel hardware topology");
    // Owned u32 storage guarantees the C snapshot's alignment and lifetime.
    let hwconfig:Vec<u32>=gpu.memory.hwconfig_copy.as_ref().expect("Intel HWCONFIG")
        .chunks_exact(4).map(|bytes|u32::from_le_bytes(bytes.try_into().unwrap())).collect();
    let (memory_size,memory_available)=frames.memory_budget();
    let snapshot=Snapshot{
        pci_id:(gpu.device.config_read(0,aluminos_acpi::host::Width::U32).expect("Intel PCI identity")>>16) as u16,
        pci_revision:gpu.device.config_read(8,aluminos_acpi::host::Width::U32).expect("Intel PCI revision") as u8,
        gmd:topology.raw.gmd,geometry_dss:topology.raw.geometry,compute_dss:topology.raw.compute,
        eu_mask:topology.eu_mask,timestamp_frequency:gpu.memory.timestamp_frequency,
        memory_size,memory_available,hwconfig:hwconfig.as_ptr(),hwconfig_bytes:(hwconfig.len()*4) as u32,
    };
    let mut provider=Provider::new(&mut gpu.memory,gpu.device,gpu.host).expect("Intel provider admission");
    // SAFETY: the native task retains the provider and serializes all C calls.
    // libc/TLS and the native thread service have already been activated.
    let owner=unsafe{aluminos_anv_owner_create((&mut provider as *mut Provider<'_>).cast(),&OPERATIONS)};
    assert!(!owner.is_null(),"Intel C owner allocation");
    let mut target=0;let mut batch=0;let mut actual=0;
    let mut target_cpu=core::ptr::null_mut();let mut batch_cpu=core::ptr::null_mut();
    const BASE:u64=0x8000000000;
    unsafe{
        check(aluminos_anv_owner_claim(owner),"claim");
        check(aluminos_anv_memory_zero_range(owner,BASE,8<<30,true),"zero-install");
        check(aluminos_anv_memory_allocate(owner,4096,&mut target,&mut actual),"allocate-target");
        assert_eq!(actual,4096);
        check(aluminos_anv_memory_allocate(owner,4096,&mut batch,&mut actual),"allocate-batch");
        assert_eq!(actual,4096);
        check(aluminos_anv_memory_map(owner,target,0,4096,&mut target_cpu),"map-target");
        check(aluminos_anv_memory_map(owner,batch,0,4096,&mut batch_cpu),"map-batch");
        check(aluminos_anv_memory_bind(owner,target,BASE+4096),"bind-target");
        check(aluminos_anv_memory_bind(owner,batch,BASE+8192),"bind-batch");
        let words=crate::intel_lrc::store_batch(BASE+4096,0xc0a11c01).expect("Intel batch encoding");
        for (index,word) in words.iter().enumerate(){batch_cpu.cast::<u32>().add(index).write(*word);}
        check(aluminos_anv_execute(owner,BASE+8192,20),"execute");
        assert_eq!(target_cpu.cast::<u32>().read_volatile(),0xc0a11c01,"Intel C owner GPU readback");
        check(aluminos_anv_memory_unbind(owner,batch),"unbind-batch");
        check(aluminos_anv_memory_unbind(owner,target),"unbind-target");
        check(aluminos_anv_memory_release(owner,batch),"release-batch");
        check(aluminos_anv_memory_release(owner,target),"release-target");
        check(aluminos_anv_memory_zero_range(owner,BASE,8<<30,false),"zero-remove");
        check(aluminos_anv_owner_unclaim(owner),"unclaim");
        check(aluminos_anv_probe_instance(owner,&snapshot),"vulkan-instance");
        crate::application_runtime::output(b"AluminOS: Intel ANV instance=verified physical-devices=1 properties=verified logical-device=verified queue=verified destroyed=true\n");
        check(aluminos_anv_owner_destroy(owner),"destroy");
    }
    provider.finish().expect("Intel provider release");
    let (mut inputs,mut usb_services)=crate::arch::runtime::with_local_interrupts_masked(||{
        let mut proxies=Vec::new();let mut services=Vec::new();
        for device in inputs{if let crate::input_device::NativeInput::Usb(device)=device{
            let (proxy,service)=crate::usb_service::start(device,frames,None).expect("Intel session USB input");
            proxies.push(crate::input_device::NativeInput::UsbService(proxy));services.push(service);
        }else{proxies.push(device);}}
        (proxies,services)
    });
    crate::application_runtime::output(b"AluminOS: Intel offscreen runtime=ready c-owner=verified gpu-value=0xc0a11c01 allocations=released triangle=verified\n");
    let mut seat=Seat{keys:Default::default(),shutdown:false};
    while !seat.shutdown{
        for device in &mut inputs{device.poll(128,&mut seat).expect("Intel session input");}
        if !seat.shutdown{unsafe{check(usleep(1000),"idle");}}
    }
    crate::application_runtime::output(b"AluminOS: Intel offscreen shutdown-command=ctrl-alt-delete\n");
    loop{
        let service=crate::arch::runtime::with_local_interrupts_masked(||usb_services.pop());
        let Some(service)=service else{break;};service.stop().expect("Intel USB input join");
    }
    let replies=crate::intel_memory::retire_rcs(&mut gpu.memory,gpu.device,gpu.host).expect("Intel context retirement");
    crate::application_runtime::output(alloc::format!("AluminOS: Intel RCS disabled={:?} deregistered={:?} context=1 backing=retained\n",replies[0],replies[1]).as_bytes());
    // Firmware/CT and hardware context backing remain retained through VM exit.
    let _retained=alloc::boxed::Box::leak(alloc::boxed::Box::new(gpu));
    crate::application_runtime::output(b"AluminOS: Intel offscreen shutdown=verified context=retired input=joined\n");
}
