//! Offscreen Intel session on the ordinary libc/thread/filesystem runtime.
use crate::intel_memory::{Retained,owner::{Provider,Operations,OPERATIONS}};
use core::ffi::c_void;
use alloc::{boxed::Box,vec::Vec};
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
    fn aluminos_anv_execute_video(owner:*mut c_void,address:u64,bytes:u64)->i32;
    fn aluminos_anv_execute(owner:*mut c_void,address:u64,bytes:u64)->i32;
    fn aluminos_anv_session_open(owner:*mut c_void,snapshot:*const Snapshot,session:*mut *mut c_void)->i32;
    fn aluminos_anv_session_output_address(session:*mut c_void,slot:u32)->u64;
    fn aluminos_anv_session_create_compositor(session:*mut c_void,width:u32,height:u32)->i32;
    fn aluminos_anv_session_close(session:*mut c_void);
    fn aluminos_anv_probe_h264(session:*mut c_void)->bool;
    fn aluminos_anv_session_probe_frame(session:*mut c_void,pixels:*mut u8,capacity:usize)->i32;
    fn usleep(microseconds:u32)->i32;
}
#[repr(C)]
struct Snapshot {
    pci_id:u16,pci_revision:u8,gmd:u32,geometry_dss:u32,compute_dss:u32,eu_mask:u16,
    timestamp_frequency:u64,memory_size:u64,memory_available:u64,
    hwconfig:*const u32,hwconfig_bytes:u32,vcs_ready:bool,
}
const _:()={
    assert!(core::mem::size_of::<Snapshot>()==64);
    assert!(core::mem::offset_of!(Snapshot,timestamp_frequency)==24);
    assert!(core::mem::offset_of!(Snapshot,hwconfig)==48);
};
struct Seat{keys:crate::shutdown_chord::Keys,shutdown:bool,desktop:Option<aluminos_desktop::Desktop>}
impl InputSink for Seat{
    fn batch(&mut self,events:&[Event]){if let Some(desktop)=&mut self.desktop {desktop.batch(events);}for event in events{self.shutdown|=self.keys.observe(*event);}}
}
fn check(status:i32,stage:&str){if status!=0{
    crate::application_runtime::output(alloc::format!("AluminOS: Intel C owner stage={stage} status={status}\n").as_bytes());
    crate::application_runtime::fatal("Intel C owner failed");
}}
fn device_snapshot(gpu:&Retained,frames:&crate::frame_owner::Frames)->(Snapshot,Vec<u32>){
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
        memory_size,memory_available,hwconfig:hwconfig.as_ptr(),hwconfig_bytes:(hwconfig.len()*4) as u32,vcs_ready:gpu.memory.media_queue.is_some(),
    };
    (snapshot,hwconfig)
}

pub fn run(mut gpu:Retained,inputs:Vec<crate::input_device::NativeInput>,frames:&'static crate::frame_owner::Frames){
    let (snapshot,_hwconfig)=device_snapshot(&gpu,frames);
    let mut pixels = alloc::vec![0u8; 96 * 64 * 4];
    let mode=discover_display(&gpu);
    let mut output=gpu.take_display().expect("Intel display ownership");
    let mut session=core::ptr::null_mut();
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
        let words=crate::intel_lrc::store_batch(BASE+4100,0x56435302).expect("VCS batch encoding");
        for (index,word) in words.iter().enumerate(){batch_cpu.cast::<u32>().add(index).write(*word);}
        let video_status = aluminos_anv_execute_video(owner,BASE+8192,20);
        if let Some(error) = &provider.error {
            crate::application_runtime::output(alloc::format!("AluminOS: Intel media submission error={error:?}\n").as_bytes());
        }
        check(video_status,"execute-video");
        assert_eq!(target_cpu.cast::<u32>().add(1).read_volatile(),0x56435302,"VCS owner GPU readback");
        check(aluminos_anv_memory_unbind(owner,batch),"unbind-batch");
        check(aluminos_anv_memory_unbind(owner,target),"unbind-target");
        check(aluminos_anv_memory_release(owner,batch),"release-batch");
        check(aluminos_anv_memory_release(owner,target),"release-target");
        check(aluminos_anv_memory_zero_range(owner,BASE,8<<30,false),"zero-remove");
        check(aluminos_anv_owner_unclaim(owner),"unclaim");
        let status = aluminos_anv_session_open(owner,&snapshot,&mut session);
        if let Some(error) = provider.error.as_ref() {
            crate::application_runtime::output(alloc::format!("AluminOS: Intel Vulkan device initialization error={error:?}\n").as_bytes());
        }
        check(status,"vulkan-instance");
        assert!(aluminos_anv_probe_h264(session), "Intel Vulkan H.264 pixel verification");
        crate::application_runtime::output(b"AluminOS: ANV H264 VCS0 NV12 128x128 pixels verified\n");
        let result=aluminos_anv_session_probe_frame(session,pixels.as_mut_ptr(),pixels.len());
        check(result,"vulkan-render");
    }
    let (mut inputs,mut usb_services)=crate::arch::runtime::with_local_interrupts_masked(||{
        let mut proxies=Vec::new();let mut services=Vec::new();
        for device in inputs{if let crate::input_device::NativeInput::Usb(device)=device{
            let (proxy,service)=crate::usb_service::start(device,frames,None).expect("Intel session USB input");
            proxies.push(crate::input_device::NativeInput::UsbService(proxy));services.push(service);
        }else{proxies.push(device);}}
        (proxies,services)
    });
    let mut seat=Seat{keys:Default::default(),shutdown:false,desktop:None};
    let mut announced=false;
    let mut announce = || {
        if !announced {
            crate::application_runtime::output(b"AluminOS: Intel offscreen runtime=ready c-owner=verified gpu-value=0xc0a11c01 allocations=released triangle=verified\n");
            announced=true;
        }
    };
    if let Some((selected, timings, pll)) = mode {
        let (width,height)=(selected.width,selected.height);
        unsafe { check(aluminos_anv_session_create_compositor(session,width,height),"desktop-compositor"); }
        match crate::intel_memory::qualify_display_power(&mut output, timings, &pll, &pixels, |present| {
            use aluminos_scene::{Color,Frame,Rect,PixelFormat};
            let mut desktop=aluminos_desktop::Desktop::new(width,height).expect("Intel desktop");
            let window=desktop.add_window(Rect{x:200,y:180,width:360,height:240},
                Color::rgba(64,72,94,255)).expect("Intel desktop window");
            let content=Frame::copy_rows(96,64,384,PixelFormat::Rgba8Premultiplied,&pixels)
                .and_then(Frame::freeze).expect("Intel ANV window image");
            desktop.set_resizable(window,true).expect("Intel resize handle");
            desktop.set_content(window,content).expect("Intel desktop publication");
            seat.desktop=Some(desktop);
            let mut reference=Frame::new_with_format(width,height,width as usize * 4,PixelFormat::Bgra8Premultiplied)
                .expect("Intel desktop reference frame");
            let mut renderer=unsafe {crate::intel_scene::Renderer::new(session)};
            let mut count=0u64;
            while !seat.shutdown {
                let (scene,_)=seat.desktop.as_mut().unwrap().compose_pending(|scene,damage| {
                    if damage.is_empty() {return Ok(None);}
                    // Diagnostic oracle only. Scanout always receives the ANV result.
                    aluminos_scene::CpuRenderer.render_damage(scene,&mut reference,damage)?;
                    scene.capture_composition(width,height).map(Some)
                }).expect("desktop scene");
                if let Some(scene)=scene {
                    let status=renderer.render(&scene,0,reference.bytes().len());
                    if status!=0 {
                        crate::application_runtime::output(alloc::format!("AluminOS: Intel desktop owner error={:?}\n",provider.error.as_ref()).as_bytes());
                        check(status,"desktop-draw");
                    }
                    if let Some((offset,(actual,expected)))=renderer.pixels().iter().zip(reference.bytes())
                        .enumerate().find(|(_,pair)| pair.0.abs_diff(*pair.1)>1) {
                        crate::application_runtime::output(alloc::format!(
                            "AluminOS: Intel composite mismatch frame={} offset={offset} expected={expected} actual={actual}\n",count+1
                        ).as_bytes());
                        crate::application_runtime::fatal("Intel desktop pixel comparison failed");
                    }
                    present(renderer.pixels())?;
                    count+=1;
                    let desktop=seat.desktop.as_ref().unwrap();
                    let b=desktop.bounds(window).unwrap();
                    let (x,y)=desktop.pointer().map_or((-1,-1),|p|(p.x,p.y));
                    crate::application_runtime::output(alloc::format!(
                        "AluminOS: Intel desktop presented={count} anv-pixels={} pointer={x},{y} bounds={},{},{},{}\n",
                        renderer.pixels().len()/4,b.x,b.y,b.width,b.height).as_bytes());
                }
                announce();
                let captured=seat.desktop.as_ref().unwrap().pointer_capture().is_some();
                for device in &mut inputs {device.poll(128,&mut seat).expect("Intel desktop input");}
                let now_captured=seat.desktop.as_ref().unwrap().pointer_capture().is_some();
                if captured!=now_captured {
                    crate::application_runtime::output(alloc::format!(
                        "AluminOS: Intel desktop capture={now_captured}\n").as_bytes());
                }
                if !seat.shutdown {unsafe{check(usleep(1000),"idle");}}
            }
            crate::application_runtime::output(alloc::format!("AluminOS: Intel desktop frames={count} shutdown=true\n").as_bytes());
            Ok(())
        }) {
            Ok((before,snapshot))=>crate::application_runtime::output(alloc::format!("AluminOS: Intel display-power before={before:x?} enabled={snapshot:x?} requests=released\n").as_bytes()),
            Err(error)=>crate::application_runtime::output(alloc::format!("AluminOS: Intel display-power error={error:?}\n").as_bytes()),
        }
    }
    announce();
    while !seat.shutdown {
        for device in &mut inputs {device.poll(128,&mut seat).expect("Intel session input");}
        if !seat.shutdown {unsafe{check(usleep(1000),"idle");}}
    }
    crate::application_runtime::output(b"AluminOS: Intel offscreen shutdown-command=ctrl-alt-delete\n");
    loop{
        let service=crate::arch::runtime::with_local_interrupts_masked(||usb_services.pop());
        let Some(service)=service else{break;};service.stop().expect("Intel USB input join");
    }
    unsafe {
        aluminos_anv_session_close(session);
        check(aluminos_anv_owner_destroy(owner),"destroy");
    }
    provider.finish().expect("Intel provider release");
    gpu.return_display(output);
    crate::application_runtime::output(b"AluminOS: Intel ANV instance=verified physical-devices=1 properties=verified logical-device=verified queue=verified destroyed=true\n");
    let replies=crate::intel_memory::retire_rcs(&mut gpu.memory,gpu.device,gpu.host).expect("Intel context retirement");
    crate::application_runtime::output(alloc::format!("AluminOS: Intel RCS disabled={:?} deregistered={:?} context=1 backing=retained\n",replies[0],replies[1]).as_bytes());
    // Firmware/CT and hardware context backing remain retained through VM exit.
    let _retained=alloc::boxed::Box::leak(alloc::boxed::Box::new(gpu));
    crate::application_runtime::output(b"AluminOS: Intel offscreen shutdown=verified context=retired input=joined\n");
}

/// Native DDC discovery for the next HDMI stage. The offscreen qualification
/// still works without a connected monitor and does not claim modesetting.
pub(crate) type DisplayMode=(aluminos_display::edid::Timing,crate::intel_display_timing::Timings,crate::intel_display_timing::HdmiPll);
pub(crate) fn discover_display(gpu:&Retained) -> Option<DisplayMode> {
    // Qualified board VBT 261: DEVICE_TYPE_HDMI (0x60d2), HDMIB (1),
    // DDC pin 2, no LSPCON or lane reversal. Unrouted pins can hold the bus
    // active indefinitely; never enumerate electrical wiring by probing it.
    // This is the existing trusted Mind hardware contract, not a PCI-ID-wide
    // routing assumption for every 7d51 system.
    for pin in [2] {
        let base=match crate::intel_memory::read_display_edid_block(gpu,pin,0) {
            Ok(bytes)=>bytes,
            Err(crate::intel_gmbus::Error::Nack)=>continue,
            Err(error)=>{
                crate::application_runtime::output(alloc::format!("AluminOS: Intel DDC pin={pin} error={error:?} display=not-started\n").as_bytes());
                return None;
            },
        };
        if base[..8]!=[0,255,255,255,255,255,255,0] || base[126]>15 {
            crate::application_runtime::output(alloc::format!("AluminOS: Intel DDC pin={pin} invalid-base=true\n").as_bytes());
            return None;
        }
        let mut bytes=Vec::from(base);
        for block in 1..=base[126] {
            match crate::intel_memory::read_display_edid_block(gpu,pin,block) {
                Ok(data)=>bytes.extend_from_slice(&data),
                Err(error)=>{
                    crate::application_runtime::output(alloc::format!("AluminOS: Intel DDC pin={pin} block={block} error={error:?}\n").as_bytes());
                    return None;
                },
            }
        }
        match aluminos_display::edid::Edid::parse(&bytes) {
            Ok(edid)=>{
                let hex:alloc::string::String=bytes.iter().map(|b|alloc::format!("{b:02x}")).collect();
                crate::application_runtime::output(alloc::format!("AluminOS: Intel DDC pin={pin} bytes={} preferred={:?} raw={hex} display=not-started\n",bytes.len(),edid.preferred).as_bytes());
                let modes = edid.preferred.into_iter().chain(edid.detailed).chain(edid.cta);
                let selected = crate::intel_display_timing::select_mode(modes)?;
                let mode = selected.0;
                crate::application_runtime::output(alloc::format!(
                    "AluminOS: Intel HDMI selected={}x{} clock-hz={} pll=available scanout=not-started\n",
                    mode.width, mode.height, mode.pixel_clock_hz).as_bytes());
                return Some(selected);

            },
            Err(error)=>crate::application_runtime::output(alloc::format!("AluminOS: Intel DDC pin={pin} edid-error={error:?}\n").as_bytes()),
        }
    }
    None
}

/// Stable backing for the native Mesa owner and its copied HWCONFIG.
pub(crate) struct GraphicsOwner {
    gpu:Box<Retained>,
    provider:Box<Provider<'static>>,
    owner:*mut c_void,
    snapshot:Snapshot,
    _hwconfig:Vec<u32>,
    home:Option<crate::intel_memory::owner::Home>,
}

impl GraphicsOwner {
    pub fn new(mut gpu:Box<Retained>,frames:&'static crate::frame_owner::Frames,display:DisplayMode,worker_access:bool)
        ->(Self,crate::intel_memory::BrowserScanout) {
        let (_,mode,pll)=display;
        let (snapshot,hwconfig)=device_snapshot(&gpu,frames);
        let scanout=gpu.take_display().expect("Intel display").start_browser(mode,&pll);
        // Both boxes retain stable addresses. Only the provider accesses
        // gpu.memory until finish consumes it and retires the render engine.
        let memory=core::ptr::addr_of_mut!(gpu.memory);
        let mut provider=Box::new(Provider::new(unsafe{&mut *memory},gpu.device,gpu.host)
            .expect("Intel graphics provider"));
        if worker_access {provider.enable_irq_wait().expect("Intel RCS IRQ notification");}
        let home=worker_access.then(||crate::intel_memory::owner::Home::new(&mut provider));
        let (context,ops)=match &home {
            Some(home)=>(home.context(),&crate::intel_memory::owner::home::OPERATIONS),
            None=>((&mut *provider as *mut Provider<'_>).cast(),&OPERATIONS),
        };
        let owner=unsafe{aluminos_anv_owner_create(context,ops)};
        assert!(!owner.is_null(),"Intel graphics owner");
        (Self{gpu,provider,owner,snapshot,_hwconfig:hwconfig,home},scanout)
    }

    pub fn dispatch(&self)->*mut c_void {self.home.as_ref().expect("application device home").context()}

    pub unsafe fn create_instance(&self,info:*const c_void,allocator:*const c_void,out:*mut *mut c_void)->i32 {
        unsafe extern "C" {fn aluminos_anv_create_instance(owner:*mut c_void,snapshot:*const Snapshot,worker_access:bool,info:*const c_void,allocator:*const c_void,out:*mut *mut c_void)->i32;}
        unsafe{aluminos_anv_create_instance(self.owner,&self.snapshot,self.home.is_some(),info,allocator,out)}
    }

    pub fn finish(mut self,output:crate::intel_memory::Display)->Result<(),i32> {
        unsafe{check(aluminos_anv_owner_destroy(self.owner),"graphics-owner-retire");}
        if let Some(home)=self.home.take(){home.finish();}
        self.provider.finish().map_err(|_|-4)?;
        self.gpu.return_display(output);
        let replies=crate::intel_memory::retire_rcs(&mut self.gpu.memory,self.gpu.device,self.gpu.host).map_err(|_|-4)?;
        crate::application_runtime::output(alloc::format!(
            "AluminOS: Intel RCS disabled={:?} deregistered={:?} context=1 backing=retained\n",replies[0],replies[1]).as_bytes());
        // The GuC still owns its firmware and CT backing through VM exit.
        Box::leak(self.gpu);
        Ok(())
    }
}

pub(crate) struct BrowserRenderer {
    graphics:GraphicsOwner,
    session:*mut c_void,
    pub scene:crate::intel_scene::Renderer,
    scanout:crate::intel_memory::BrowserScanout,
    outputs:[(u64,u32);2],
    pub extent:(u32,u32),
    next_slot:usize,
    pub stamp:u64,
}

impl BrowserRenderer {
    pub fn new(gpu:Box<Retained>,frames:&'static crate::frame_owner::Frames,display:DisplayMode)->Self {
        let timing=display.0;
        let (mut graphics,scanout)=GraphicsOwner::new(gpu,frames,display,false);
        let mut session=core::ptr::null_mut();
        unsafe {
            check(aluminos_anv_session_open(graphics.owner,&graphics.snapshot,&mut session),"browser-instance");
            check(aluminos_anv_session_create_compositor(session,timing.width,timing.height),"browser-compositor");
        }
        let outputs=[0,1].map(|slot|{
            let address=unsafe{aluminos_anv_session_output_address(session,slot)};
            graphics.provider.scanout_mapping(address,true).expect("Intel compositor GGTT mapping");
            (address,graphics.provider.scanout_address(address).expect("Intel compositor output"))
        });
        Self{graphics,session,outputs,scene:unsafe {crate::intel_scene::Renderer::new(session)},
            scanout,extent:(timing.width,timing.height),next_slot:0,stamp:0}
    }

    pub unsafe fn skia_context(&self,out:*mut c_void)->Result<(),i32> {
        unsafe extern "C" {fn aluminos_anv_session_skia_context(session:*mut c_void,out:*mut c_void)->i32;}
        let status=unsafe{aluminos_anv_session_skia_context(self.session,out)};
        if status==0 {Ok(())} else {Err(status)}
    }

    pub fn present(&mut self,scene:&aluminos_scene::composition::Composition)->Result<(),i32> {
        let slot=self.next_slot;
        let status=self.scene.render(scene,slot as u32,crate::intel_display_timing::SCANOUT_BYTES);
        if status!=0 {return Err(status);}
        self.stamp=self.scanout.flip_linear(self.outputs[slot].1).map_err(|_|-4)?;
        self.next_slot ^= 1;
        Ok(())
    }

    pub fn allocated_bytes(&self)->u64 {self.graphics.provider.allocated_bytes()}
    pub fn pixels(&self)->&[u8] {self.scene.pixels()}
    pub fn shutdown(mut self)->Result<(usize,u64),i32> {
        let reclaimed=(self.graphics.provider.allocation_count(),self.graphics.provider.allocated_bytes());
        self.scene.release_all()?;
        let output=self.scanout.stop();
        for (address,_) in self.outputs {self.graphics.provider.scanout_mapping(address,false)?;}
        unsafe{aluminos_anv_session_close(self.session);}
        self.graphics.finish(output)?;
        Ok(reclaimed)
    }
}
