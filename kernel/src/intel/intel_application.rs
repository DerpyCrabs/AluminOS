//! Offscreen Intel session on the ordinary libc/thread/filesystem runtime.
use aluminos_acpi::host::Host;
use crate::intel_memory::{Retained,owner::{Provider,Operations}};
use core::ffi::c_void;
use alloc::{boxed::Box,vec::Vec};
use aluminos_input::{InputSink,InputSource,Event};
unsafe extern "C"{
    fn aluminos_anv_owner_create_with_event(context:*mut c_void,ops:*const Operations,event:crate::completion_event_abi::Handle)->*mut c_void;
    fn aluminos_anv_owner_create(context:*mut c_void,ops:*const Operations)->*mut c_void;
    fn aluminos_anv_owner_claim(owner:*mut c_void)->i32;
    fn aluminos_anv_owner_unclaim(owner:*mut c_void)->i32;
    fn aluminos_anv_owner_destroy(owner:*mut c_void)->i32;
    fn aluminos_anv_session_attach_application(session:*mut c_void,owner:*mut c_void,
        retain:unsafe extern "C" fn(*mut c_void,*mut c_void,u64,*mut u64)->i32);
    fn aluminos_anv_probe_window_import(consumer:*mut c_void,producer:*mut c_void,
        retain:unsafe extern "C" fn(*mut c_void,*mut c_void,u64,*mut u64)->i32)->i32;
    fn aluminos_anv_memory_import_read(destination:*mut c_void,source:*mut c_void,source_handle:u32,
        retain:unsafe extern "C" fn(*mut c_void,*mut c_void,u64,*mut u64)->i32,handle:*mut u32)->i32;
    fn aluminos_anv_memory_allocate(owner:*mut c_void,bytes:u64,pat:u8,handle:*mut u32,actual:*mut u64)->i32;
    fn aluminos_anv_memory_map(owner:*mut c_void,handle:u32,offset:u64,bytes:u64,out:*mut *mut u8)->i32;
    fn aluminos_anv_memory_bind(owner:*mut c_void,handle:u32,address:u64)->i32;
    fn aluminos_anv_memory_unbind(owner:*mut c_void,handle:u32)->i32;
    fn aluminos_anv_memory_release(owner:*mut c_void,handle:u32)->i32;
    fn aluminos_anv_memory_zero_range(owner:*mut c_void,address:u64,bytes:u64,install:bool)->i32;
    fn aluminos_anv_execute_video(owner:*mut c_void,address:u64,bytes:u64)->i32;
    fn aluminos_anv_execute(owner:*mut c_void,address:u64,bytes:u64)->i32;
    fn aluminos_anv_session_open(owner:*mut c_void,snapshot:*const Snapshot,session:*mut *mut c_void)->i32;
    fn aluminos_anv_session_output_address(session:*mut c_void,slot:u32)->u64;
    fn aluminos_anv_session_add_output(session:*mut c_void,width:u32,height:u32)->i32;
    fn aluminos_anv_session_create_compositor(session:*mut c_void,width:u32,height:u32)->i32;
    fn aluminos_anv_session_close(session:*mut c_void);
    fn aluminos_anv_probe_h264(session:*mut c_void)->bool;
    fn aluminos_anv_session_probe_frame(session:*mut c_void,pixels:*mut u8,capacity:usize)->i32;
    fn usleep(microseconds:u32)->i32;
}
#[derive(Clone,Copy)]
#[repr(C)]
pub(crate) struct Snapshot {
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

#[unsafe(no_mangle)]
pub extern "C" fn aluminos_anv_sys_available_bytes() -> u64 {
    crate::folio_pool::memory_budget().map_or(0, |(_, avail)| avail)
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
    let mut switch=unsafe{crate::intel_memory::owner::ClientSwitch::new((&mut provider as *mut Provider<'_>).cast())};
    let mut clients=switch.contexts();
    let ops=&crate::intel_memory::owner::client::OPERATIONS;
    let owner=unsafe{aluminos_anv_owner_create(core::ptr::from_mut(&mut clients[0]).cast(),ops)};
    assert!(!owner.is_null(),"Intel C owner allocation");
    let mut target=0;let mut batch=0;let mut actual=0;
    let mut target_cpu=core::ptr::null_mut();let mut batch_cpu=core::ptr::null_mut();
    const BASE:u64=0x8000000000;
    unsafe{
        check(aluminos_anv_owner_claim(owner),"claim");
        check(aluminos_anv_memory_zero_range(owner,BASE,8<<30,true),"zero-install");
        check(aluminos_anv_memory_allocate(owner,4096,3,&mut target,&mut actual),"allocate-target");
        assert_eq!(actual,4096);
        check(aluminos_anv_memory_allocate(owner,4096,3,&mut batch,&mut actual),"allocate-batch");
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
        let second=aluminos_anv_owner_create(core::ptr::from_mut(&mut clients[1]).cast(),ops);
        assert!(!second.is_null());
        let mut app=core::ptr::null_mut();
        check(aluminos_anv_session_open(second,&snapshot,&mut app),"application-device");
        check(aluminos_anv_session_probe_frame(app,pixels.as_mut_ptr(),pixels.len()),"application-render");
        let mut producer=0;
        let mut consumer=0;
        check(aluminos_anv_memory_allocate(second,4096,3,&mut producer,&mut actual),"window-buffer");
        check(aluminos_anv_memory_import_read(owner,second,producer,crate::intel_memory::owner::retain_client_buffer,&mut consumer),"window-import");
        assert_eq!(aluminos_anv_memory_map(owner,consumer,0,4096,&mut batch_cpu),1);
        check(aluminos_anv_memory_release(second,producer),"window-producer-release");
        check(aluminos_anv_memory_release(owner,consumer),"window-reader-release");
        check(aluminos_anv_probe_window_import(session,app,crate::intel_memory::owner::retain_client_buffer),"window-image-import");
        aluminos_anv_session_close(app);
        check(aluminos_anv_owner_destroy(second),"application-release");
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
            let mut renderer=unsafe {crate::intel_scene::Renderer::new(session,1)};
            let mut count=0u64;
            while !seat.shutdown {
                let (scene,_)=seat.desktop.as_mut().unwrap().compose_pending(|scene,damage| {
                    if damage.is_empty() {return Ok(None);}
                    // Diagnostic oracle only. Scanout always receives the ANV result.
                    aluminos_scene::CpuRenderer.render_damage(scene,&mut reference,damage)?;
                    scene.capture_composition(width,height).map(Some)
                }).expect("desktop scene");
                if let Some(scene)=scene {
                    let full = [aluminos_scene::DamageRect::new(0, 0, width, height)];
                    if let Err(status) = renderer.render(&scene,0,reference.bytes().len(),&full) {
                        crate::application_runtime::output(alloc::format!("AluminOS: Intel desktop owner error={:?}\n",provider.error.as_ref()).as_bytes());
                        check(status,"desktop-draw");
                    }
                    if let Some((offset,(actual,expected)))=renderer.pixels(0).iter().zip(reference.bytes())
                        .enumerate().find(|(_,pair)| pair.0.abs_diff(*pair.1)>1) {
                        crate::application_runtime::output(alloc::format!(
                            "AluminOS: Intel composite mismatch frame={} offset={offset} expected={expected} actual={actual}\n",count+1
                        ).as_bytes());
                        crate::application_runtime::fatal("Intel desktop pixel comparison failed");
                    }
                    present(renderer.pixels(0))?;
                    count+=1;
                    let desktop=seat.desktop.as_ref().unwrap();
                    let b=desktop.bounds(window).unwrap();
                    let (x,y)=desktop.pointer().map_or((-1,-1),|p|(p.x,p.y));
                    crate::application_runtime::output(alloc::format!(
                        "AluminOS: Intel desktop presented={count} anv-pixels={} pointer={x},{y} bounds={},{},{},{}\n",
                        renderer.pixels(0).len()/4,b.x,b.y,b.width,b.height).as_bytes());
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
            renderer.release_all().expect("Intel desktop scene retirement");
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
pub(crate) type DesktopMode=(aluminos_display::edid::Timing,crate::intel_display_timing::Timings);
pub(crate) type DisplayMode=(aluminos_display::edid::Timing,crate::intel_display_timing::Timings,crate::intel_display_timing::HdmiPll);
pub(crate) fn discover_display(gpu:&Retained) -> Option<DisplayMode> {
    let pin = if let Some(connectors) = &gpu.connectors {
        // Current HDMI modesetting drives the DDI B PHY.
        connectors.iter().find(|c| c.device_type == 0x60d2 && c.dvo_port == 1)?.ddc_pin
    } else {
        // The existing VFIO fixture suppresses the OpRegion. Only that
        // qualified virtual configuration has a fixed HDMI wiring contract.
        crate::board::virtual_intel_hdmi_port()?
    };
    let base=match crate::intel_memory::read_display_edid_block(gpu,pin,0) {
        Ok(bytes)=>bytes,
        Err(crate::intel_gmbus::Error::Nack)=>return None,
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
    None
}

use crate::intel_memory::owner::{ClientContext, ClientSwitch, Home};

struct DesktopClients {
    _switch: Box<ClientSwitch>,
    clients: Box<[ClientContext; 2]>,
    application: *mut c_void,
}

/// Stable backing for the native Mesa owner and its copied HWCONFIG.
pub(crate) struct GraphicsOwner {
    gpu:Box<Retained>,
    provider:Box<Provider<'static>>,
    owner:*mut c_void,
    snapshot:Snapshot,
    _hwconfig:Vec<u32>,
    home:Home,
    desktop:Option<DesktopClients>,
}

impl GraphicsOwner {
    pub(crate) fn start_outputs(gpu: &mut Retained, secondary: bool)
        -> Option<(DesktopMode, crate::intel_memory::BrowserScanout)> {
        if let Some((timing, mode, pll)) = discover_display(gpu) {
            let scanout = gpu.take_display()?.start_browser(mode, &pll);
            if secondary {
                gpu.discover_type_c();
                gpu.start_secondary_link();
            }
            Some(((timing, mode), scanout))
        } else {
            let (dp, scanout) = gpu.start_primary_dp()?;
            Some(((dp.mode, dp.timings), scanout))
        }
    }

    pub fn new(mut gpu:Box<Retained>,frames:&'static crate::frame_owner::Frames,worker_access:bool)
        ->Self {
        let (snapshot,hwconfig)=device_snapshot(&gpu,frames);
        // Both boxes retain stable addresses. Only the provider accesses
        // gpu.memory until finish consumes it and retires the render engine.
        let memory=core::ptr::addr_of_mut!(gpu.memory);
        let mut provider=Box::new(Provider::new(unsafe{&mut *memory},gpu.device,gpu.host)
            .expect("Intel graphics provider"));
        provider.enable_irq_wait().expect("Intel RCS IRQ notification");
        let event=provider.render_event();
        let home=Home::new(&mut provider);
        let mut desktop = None;
        let owner = if worker_access {
            unsafe {aluminos_anv_owner_create_with_event(home.context(), &crate::intel_memory::owner::home::OPERATIONS,event)}
        } else {
            let mut switch=Box::new(unsafe {ClientSwitch::new(core::ptr::from_mut(&mut *provider).cast())});
            let mut clients=Box::new(switch.contexts());
            for client in clients.iter_mut() {client.attach(&home);}
            let [scene_client,app_client]=clients.each_mut();
            let scene=unsafe{aluminos_anv_owner_create(core::ptr::from_mut(scene_client).cast(),&crate::intel_memory::owner::client::OPERATIONS)};
            let app=unsafe{aluminos_anv_owner_create_with_event(core::ptr::from_mut(app_client).cast(),&crate::intel_memory::owner::client::PIPELINED,event)};
            assert!(!app.is_null(),"Intel application graphics owner");
            // Render receipts belong to the application queue for both windowed and direct presentation.
            desktop=Some(DesktopClients{_switch:switch,clients,application:app});
            scene
        };
        assert!(!owner.is_null(),"Intel graphics owner");
        Self{gpu,provider,owner,snapshot,_hwconfig:hwconfig,home,desktop}
    }

    pub fn dispatch(&self)->*mut c_void {self.home.context()}

    fn scene_provider<T>(&self, call:impl FnOnce(&mut Provider<'_>)->T)->T {
        let client=&self.desktop.as_ref().expect("Intel desktop graphics").clients[0];
        let mut result=None;
        let status=unsafe {client.with_provider(c"intel-scene", |p|{
            result=Some(call(&mut *p.cast::<Provider<'_>>()));
            0
        })};
        check(status,"scene-device-home");
        result.expect("Intel scene owner reply")
    }

    pub unsafe fn create_instance(&self,info:*const c_void,allocator:*const c_void,out:*mut *mut c_void)->i32 {
        unsafe extern "C" {fn aluminos_anv_create_instance(owner:*mut c_void,snapshot:*const Snapshot,worker_access:bool,info:*const c_void,allocator:*const c_void,out:*mut *mut c_void)->i32;}
        let owner=self.desktop.as_ref().map_or(self.owner, |clients| clients.application);
        unsafe{aluminos_anv_create_instance(owner,&self.snapshot,true,info,allocator,out)}
    }

    pub fn finish(mut self,output:crate::intel_memory::Display)->Result<(),i32> {
        unsafe{check(aluminos_anv_owner_destroy(self.owner),"graphics-owner-retire");}
        if let Some(clients)=self.desktop.as_ref() {
            unsafe {check(aluminos_anv_owner_destroy(clients.application),"application-owner-retire");}
        }
        self.home.finish();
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

use crate::browser_gpu::output_poll::{PendingFlip, PollDelay};

pub(crate) struct BrowserRenderer {
    graphics:GraphicsOwner,
    session:*mut c_void,
    pub scene:crate::intel_scene::Renderer,
    scanout:Box<crate::native_application::GameScanout>,
    outputs:Vec<(u64,u32)>,
    output_pitch:u32,
    output_bytes:usize,
    pub extent:(u32,u32),
    next_slot:Vec<usize>,
    dirty_regions:Vec<aluminos_scene::DamageRegion>,
    ledger:alloc::sync::Arc<crate::intel_memory::Ledger>,
    pending_flip:Vec<Option<(PendingFlip<crate::intel_display_timing::Pipe>,crate::intel_memory::Flip)>>,
    next_crc_poll:u64,
}

static CRC_REQUEST:core::sync::atomic::AtomicBool=core::sync::atomic::AtomicBool::new(false);
pub(crate) fn sample_display() {CRC_REQUEST.store(true,core::sync::atomic::Ordering::Release);}
pub(crate) fn crc_requested() -> bool {CRC_REQUEST.load(core::sync::atomic::Ordering::Acquire)}
pub(crate) fn clear_crc_request() {CRC_REQUEST.store(false,core::sync::atomic::Ordering::Release);}

impl BrowserRenderer {
    pub(crate) fn service_power_sample(&mut self) {
        let now = self.graphics.gpu.host.now_ns();
        let want_power = crate::intel_memory::power_sample_pending();
        let want_idle_release = crate::intel_memory::owner::idle_power_due(now);
        let want_backlight = crate::intel_backlight::has_pending();
        let want_crc = CRC_REQUEST.load(core::sync::atomic::Ordering::Acquire) && {
            if now >= self.next_crc_poll { self.next_crc_poll = now + 4_000_000; true } else { false }
        };
        if !want_power && !want_idle_release && !want_backlight && !want_crc { return; }
        let status = unsafe { crate::intel_memory::owner::on_home(self.graphics.dispatch(), |context| {
            if want_idle_release {
                let p = &mut *context.cast::<Provider<'_>>();
                let _ = p.release_idle_power(now, false);
            }
            if want_backlight {
                crate::intel_backlight::service_pending(self.graphics.gpu.device, self.graphics.gpu.host);
            }
            if want_power { self.graphics.gpu.service_power_sample(); }
            if want_crc {
                match self.scanout.display.lock().poll_pipe_crc(now) {
                    Ok(done) => i32::from(done),
                    Err(e) => { crate::application_runtime::record(format_args!("Intel CRC sample failed {e:?}")); -1 }
                }
            } else { 0 }
        }) };
        if want_crc && status != 0 { CRC_REQUEST.store(false, core::sync::atomic::Ordering::Release); }
    }
    pub fn new(gpu:Box<Retained>,frames:&'static crate::frame_owner::Frames,display:DesktopMode,scanout:crate::intel_memory::BrowserScanout)->Self {
        let timing=display.0;
        // ANV copies to a tightly packed XRGB buffer. A padded pitch would
        // make the display fetch each subsequent row from the wrong offset.
        let output_pitch=timing.width.checked_mul(4).expect("display pitch");
        let output_bytes=(output_pitch as usize).checked_mul(timing.height as usize).expect("display extent");
        assert_eq!(display.1.linear_plane(output_bytes).map(|(_,pitch)|pitch),Some(output_pitch));
        let graphics=GraphicsOwner::new(gpu,frames,false);
        let mut session=core::ptr::null_mut();
        unsafe {
            check(aluminos_anv_session_open(graphics.owner,&graphics.snapshot,&mut session),"browser-instance");
            aluminos_anv_session_attach_application(session,graphics.desktop.as_ref().unwrap().application,crate::intel_memory::owner::retain_client_buffer);
            check(aluminos_anv_session_create_compositor(session,timing.width,timing.height),"browser-compositor");
        }
        let mut slot_count=2;
        for sink in graphics.gpu.dp_sinks.iter().filter(|sink|sink.active()) {
            let mode=sink.selected_mode();
            unsafe {check(aluminos_anv_session_add_output(session,mode.mode.width,mode.mode.height),"Intel compositor output");}
            slot_count+=2;
        }
        let outputs: Vec<(u64, u32)> = (0..slot_count).map(|slot|{
            let address=unsafe{aluminos_anv_session_output_address(session,slot)};
            graphics.scene_provider(|p| {
                p.scanout_mapping(address,true).expect("Intel compositor GGTT mapping");
                (address,p.scanout_address(address).expect("Intel compositor output"))
            })
        }).collect();
        let ledger=scanout.ledger();
        let scanout=crate::native_application::GameScanout::for_desktop(core::ptr::from_ref(&graphics.desktop.as_ref().unwrap().clients[1]) as usize,graphics.dispatch(),scanout);
        let direct = scanout.display.lock().supports_direct_tile4().then(|| core::ptr::from_ref(&*scanout) as usize);
        crate::desktop_window::install(direct,graphics.desktop.as_ref().unwrap().application,graphics.snapshot,frames,timing);
        Self{graphics,session,outputs,ledger,scene:unsafe {crate::intel_scene::Renderer::new(session,slot_count as usize/2)},
            scanout,output_pitch,output_bytes,extent:(timing.width,timing.height),next_slot:alloc::vec![0;slot_count as usize/2],dirty_regions:alloc::vec![aluminos_scene::DamageRegion::Full;slot_count as usize],pending_flip:alloc::vec![None;slot_count as usize/2],next_crc_poll:0}
    }

    pub unsafe fn skia_context(&self,out:*mut c_void)->Result<(),i32> {
        unsafe extern "C" {fn aluminos_anv_session_skia_context(session:*mut c_void,out:*mut c_void)->i32;}
        let status=unsafe{aluminos_anv_session_skia_context(self.session,out)};
        if status==0 {Ok(())} else {Err(status)}
    }

    pub fn restore_queue(&mut self)->Result<(),i32>{
        unsafe extern "C"{fn aluminos_anv_session_restore_queue(session:*mut c_void)->i32;}
        match unsafe{aluminos_anv_session_restore_queue(self.session)}{0=>Ok(()),error=>Err(error)}
    }
    pub fn present(&mut self,index:usize,scene:&aluminos_scene::composition::Composition,frame_damage:aluminos_scene::DamageRegion)->Result<crate::mesa_gpu::Presented,i32> {
        if self.pending_flip.get(index).ok_or(-13)?.is_some() {return Err(-4);}
        let slot=2*index + *self.next_slot.get(index).ok_or(-13)?;
        let bytes=if index==0 {self.output_bytes} else {self.graphics.gpu.dp_sinks.iter().filter(|s|s.active()).nth(index-1).ok_or(-13)?.selected_mode().bytes};
        for damage in &mut self.dirty_regions[index*2..index*2+2] { damage.include(frame_damage); }
        let (width, height) = scene.extent();
        let copy_rects = self.dirty_regions[slot].disjoint_rects(width, height);
        if copy_rects.is_empty() { return Err(-13); }
        let stats = self.scene.render(scene,slot as u32,bytes,&copy_rects)?;
        // Plane programming and PPGTT changes use windows of the same PCI
        // BAR. Both must finish on the serialized device home before another
        // client can borrow an overlapping window.
        let base=self.outputs[slot].1;
        let scanout=&mut self.scanout;
        let dispatch=self.graphics.dispatch();
        let gpu=&mut self.graphics.gpu;
        let status=unsafe {crate::intel_memory::owner::on_home(dispatch,|_| {
            let mut primary;
            let sink=if index==0 {
                primary=scanout.display.lock();
                if primary.dp.is_none() {
                    let Some(cookie)=self.ledger.present(0,base) else{return 4;};
                    if primary.primary_linear_step(base,self.output_pitch,true,&frame_damage).is_err(){return 4;}
                    self.pending_flip[index]=Some((PendingFlip::new(crate::intel_display_timing::Pipe::A, base, gpu.host.now_ns(), 75_000_000),cookie));
                    return 0;
                }
                primary.dp.as_mut()
            } else {
                gpu.dp_sinks.iter_mut().filter(|s|s.active()).nth(index-1)
            };
            let Some(sink)=sink else{return 4;};
            let Some(pipe)=sink.pipe() else{return 4;};
            let Some(cookie)=self.ledger.present(pipe.index() as usize,base) else{return 4;};
            if sink.arm(gpu.device,gpu.host,base,&frame_damage).is_err(){return 4;}
            self.pending_flip[index]=Some((PendingFlip::new(pipe, base, gpu.host.now_ns(), 200_000_000),cookie));
            0
        })};
        if status!=0{self.ledger.poison();return Err(-4);}
        crate::browser_idle::page_flip();
        self.dirty_regions[slot]=aluminos_scene::DamageRegion::Clean;
        self.next_slot[index] ^= 1;
        Ok(stats)
    }

    pub fn poll_output(&mut self,index:usize)->Result<Option<u64>,i32> {
        let pending=self.pending_flip.get_mut(index).ok_or(-13)?;
        let (flip,cookie) = pending.as_mut().ok_or(-13)?;
        let (pipe, address) = (flip.pipe, flip.address);
        let gpu=&self.graphics.gpu;
        let mut stamp=None;
        let display30 = crate::intel_gpu::is_panther_lake(gpu.memory.pci_id);
        let status=unsafe {crate::intel_memory::owner::on_home(self.graphics.dispatch(),|_| {
            let result=if index==0 && self.scanout.display.lock().dp.is_none() {
                self.scanout.display.lock().primary_linear_step(address,self.output_pitch,false,&aluminos_scene::DamageRegion::Clean)
            } else {
                crate::intel_memory::DisplayPortSink::poll_for(gpu.device,gpu.host,pipe,address,display30)
            };
            match result {
                Ok(result)=>{
                    if result.is_some() && !self.ledger.ack(*cookie,address){return 4;}
                    stamp=result;
                    0
                }
                Err(_)=>{
                    crate::intel_memory::DisplayPortSink::release_wakelock(gpu.device,gpu.host,display30);
                    4
                }
            }
        })};
        if status != 0 {
            self.ledger.poison();
            crate::browser_guest::native_failure(format_args!("intel-poll-output-failed index={index} status={status} address={address:#x}"));
            return Err(-4);
        }
        if stamp.is_none() {
            match flip.delay(gpu.host.now_ns()) {
                PollDelay::Waiting => {}
                PollDelay::Late => crate::application_runtime::record(format_args!(
                    "intel-poll-output-late index={index} address={address:#x}")),
                PollDelay::Stalled => {
                    self.ledger.poison();
                    // There is no safe plane reset here. Keep the pending slot
                    // and display power ownership intact on device failure.
                    crate::browser_guest::native_failure(format_args!(
                        "intel-poll-output-stalled index={index} address={address:#x}"));
                    return Err(-4);
                }
            }
        }
        if stamp.is_some() {
            if index==0 {
                self.scanout.display.lock().desktop_presented(address,self.output_pitch);
            }
            *pending=None;
        }
        Ok(stamp)
    }
    pub fn select_refresh(&mut self, output:usize, rate:u32)->Result<bool,i32> {
        let next=*self.next_slot.get(output).ok_or(-13)?;
        if self.pending_flip[output].is_some() {return Ok(false);}
        let address=self.outputs[2*output+(next^1)].1;
        let home=self.graphics.dispatch();
        let gpu=&mut self.graphics.gpu;
        let display=&self.scanout.display;
        let status=unsafe {crate::intel_memory::owner::on_home(home,|_| {
            let mut primary;
            let sink=match output {
                0=>{primary=display.lock(); primary.dp.as_mut()},
                i=>gpu.dp_sinks.iter_mut().filter(|s|s.active()).nth(i-1),
            };
            let Some(sink)=sink else {return 4;};
            let index=sink.refresh_modes().find(|(_,r)|*r==rate).map(|(i,_)|i);
            let Some(index)=index else {return 4;};
            match sink.select_refresh(gpu.device,gpu.host,index,address,&self.ledger) {
                Ok(())=>0, Err(error)=>{crate::application_runtime::record(format_args!("Intel DP mode failed {error:?}"));4}
            }
        })};
        if status==0 {Ok(true)} else {Err(-4)}
    }

    pub fn allocated_bytes(&self)->u64 {self.graphics.desktop.as_ref().unwrap().clients[0].allocated_bytes()}
    pub fn pixels(&self,index:usize)->&[u8] {self.scene.pixels(index)}
    pub fn shutdown(mut self)->Result<(usize,u64),i32> {
        crate::desktop_window::uninstall();
        let reclaimed=self.graphics.scene_provider(|p|(p.allocation_count(),p.allocated_bytes()));
        self.scene.release_all()?;
        let primary=self.scanout.display.lock().connector().1 as usize;
        self.graphics.gpu.stop_secondary_link().map_err(|_|{self.ledger.poison();-4})?;
        self.ledger.stop_head(primary^1);
        let output=self.scanout.display.into_inner().stop();
        for (address,_) in self.outputs {self.graphics.scene_provider(|p|p.scanout_mapping(address,false))?;}
        unsafe{aluminos_anv_session_close(self.session);}
        self.graphics.finish(output)?;
        Ok(reclaimed)
    }
}
