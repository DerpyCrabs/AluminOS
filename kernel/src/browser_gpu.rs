//! Compositor-task-owned Vulkan device. Browser State sees only mode metadata.
use alloc::{boxed::Box,vec::Vec};
use aluminos_acpi::host::Host;
use aluminos_display::{CachePolicy,DamageRect,Display,DisplayInfo,Error,Presentation};
use aluminos_scene::{Frame,Image,composition::Composition};
use crate::{mesa_gpu::OwnedRenderer,nvidia_probe::RetainedDisplay};
#[path="gpu_output_poll.rs"]
mod output_poll;

pub(crate) enum Device {
    Nvidia(Box<RetainedDisplay>),
    Intel(Box<crate::intel_memory::Retained>, &'static crate::frame_owner::Frames, crate::intel_application::DesktopMode, crate::intel_memory::BrowserScanout),
}

impl Device {
    pub(crate) fn refresh_choices(&self,index:usize)->Vec<u32> {
        if let Self::Intel(gpu,_,_,scanout)=self {
            let sink=match index {
                0=>scanout.dp.as_ref(),
                i=>gpu.dp_sinks.iter().filter(|s|s.active()).nth(i-1),
            };
            if let Some(sink)=sink {
                let mut rates:Vec<_>=sink.refresh_modes().map(|(_,rate)|rate).collect();
                rates.sort_unstable();
                rates.dedup();
                return rates;
            }
        }
        self.output_mode(index).ok().and_then(|(_,_,m)|m.refresh_millihz()).into_iter().collect()
    }
    pub(crate) fn output_count(&self)->usize {
        match self {Self::Intel(gpu,..)=>1+gpu.dp_sinks.iter().filter(|s|s.active()).count(),Self::Nvidia(gpu)=>gpu.render_output_count()}
    }

    pub(crate) fn output_mode(&self,index:usize)->Result<(u32,u32,aluminos_display::edid::Timing),i32> {
        match self {
            // The shared output identity combines a connector mask and pipe index.
            Self::Intel(_,_,(timing,_),scanout) if index==0=>{let (port,pipe)=scanout.connector();Ok((port,pipe,*timing))},
            Self::Intel(gpu,..)=>gpu.dp_sinks.iter().filter(|s|s.active()).nth(index-1)
                .and_then(|sink|Some((1<<sink.dvo_port,sink.pipe()?.index(),sink.selected_mode().mode))).ok_or(-13),
            Self::Nvidia(gpu)=>gpu.render_output_mode(index).map_err(|_|-4),
        }
    }
}

enum Renderer {
    Nvidia(OwnedRenderer),
    Intel(crate::intel_application::BrowserRenderer,Vec<Option<crate::mesa_gpu::Presented>>),
}

impl Renderer {
    fn render_ready(&mut self)->Result<bool,i32> {
        match self {Self::Nvidia(r)=>r.render_ready(),Self::Intel(_,_)=>Ok(true)}
    }
    fn collect_gpu_images(&mut self)->Result<(),i32> {
        match self {Self::Nvidia(r)=>r.collect_gpu_images().map(|_|()),Self::Intel(r,_)=>r.scene.collect()}
    }
    unsafe fn skia_context(&mut self,out:*mut core::ffi::c_void)->Result<(),i32> {
        match self {Self::Nvidia(r)=>unsafe{r.skia_context(out)},Self::Intel(r,_)=>unsafe{r.skia_context(out)}}
    }
    unsafe fn import_gpu_image(&mut self,image:&crate::mesa_gpu::PublishedGpuImage)->Result<aluminos_scene::GpuImage,i32> {
        match self {Self::Nvidia(r)=>unsafe{r.import_gpu_image(image)},Self::Intel(r,_)=>unsafe{r.scene.import(image)}}
    }
    fn submit_output(&mut self,index:usize,scene:&Composition,region:aluminos_scene::DamageRegion)->Result<(),i32> {
        match self {
            Self::Nvidia(r)=>r.submit_output(index,scene,region),
            Self::Intel(r,pending)=>{
                let pending=pending.get_mut(index).ok_or(-13)?;
                if pending.is_some() {return Err(-13);}
                r.present(index,scene,region)?;
                let mut uploaded=0;let mut textures=0;
                for draw in scene.draws() {
                    match draw.source {
                        aluminos_scene::composition::Source::Image{image,..}=>{
                            uploaded+=u64::from(image.width())*u64::from(image.height())*4;
                            textures+=1;
                        },
                        aluminos_scene::composition::Source::GpuImage{..}=>textures+=1,
                        _=>{}
                    }
                }
                *pending=Some(crate::mesa_gpu::Presented{stamp:r.stamp,uploaded,textures,draws:scene.draws().len()});
                Ok(())
            }
        }
    }
    fn poll_output(&mut self,index:usize)->Result<Option<crate::mesa_gpu::Presented>,i32> {
        match self {Self::Nvidia(r)=>r.poll_output(index),Self::Intel(renderer,p)=>{
            let slot=p.get_mut(index).ok_or(-13)?;
            if let Some(frame)=slot {
                let Some(stamp)=renderer.poll_output(index,frame.stamp)? else {return Ok(None);};
                frame.stamp=stamp;
            }
            Ok(slot.take())
        }}
    }
    fn gpu_times(&self)->Result<Option<(u64,u64)>,i32> {
        match self {Self::Nvidia(r)=>r.gpu_times(),Self::Intel(_,_)=>Ok(None)}
    }
    fn allocated_memory_bytes(&self)->Result<(u64,u64),i32> {
        match self {Self::Nvidia(r)=>r.allocated_memory_bytes(),Self::Intel(r,_)=>Ok((r.allocated_bytes(),0))}
    }
    fn capture_scanout(&mut self)->Result<(u32,u32,Vec<u8>),i32> {
        match self {Self::Nvidia(r)=>r.capture_scanout(),Self::Intel(r,_)=>Ok((r.extent.0,r.extent.1,r.pixels(0).to_vec()))}
    }
    fn capture_screenshot_rle(&mut self)->Result<Option<Vec<u8>>,i32> {
        match self {
            Self::Nvidia(r)=>{
                let (w,h,bgra)=r.capture_scanout()?;
                Ok(pack_screenshot_rle(w,h,&bgra))
            }
            Self::Intel(r,_)=>Ok(pack_screenshot_rle(r.extent.0,r.extent.1,r.pixels(0))),
        }
    }
    fn verify_scanout(&mut self,index:usize,expected:&Frame)->Result<Vec<u8>,i32> {
        match self {
            Self::Nvidia(r)=>r.verify_scanout(expected),
            Self::Intel(r,_)=>{
                let pixels=r.pixels(index);
                if pixels.len()!=expected.bytes().len() || pixels.iter().zip(expected.bytes()).any(|(a,b)|a.abs_diff(*b)>1) {return Err(-13);}
                Ok(pixels.to_vec())
            }
        }
    }
    fn shutdown(self)->Result<(usize,u64),i32> {
        match self {
            Self::Nvidia(r)=>{let result=r.into_device().shutdown().map_err(|_|-4)?;Ok((result.reclaimed_buffers,result.reclaimed_bytes))}
            Self::Intel(r,_)=>r.shutdown(),
        }
    }
}

pub(crate) fn output_layout(device:&Device)->Result<aluminos_desktop::outputs::Layout,i32> {
    let mut extents = Vec::new();
    for index in 0..device.output_count() {
        let extent = match device {
            Device::Nvidia(gpu) => {
                let surface = gpu.render_output_surface(index).map_err(|_| -4)?;
                (surface.width, surface.height)
            }
            Device::Intel(..) => {
                let (_, _, timing) = device.output_mode(index)?;
                (timing.width, timing.height)
            }
        };
        extents.push(extent);
    }
    aluminos_desktop::outputs::Layout::horizontal(&extents).map_err(|_| -13)
}
pub(crate) struct Geometry(pub DisplayInfo);
impl Display for Geometry {
    fn info(&self)->DisplayInfo {self.0}
    fn cache_policy(&self)->CachePolicy {CachePolicy::NonCacheable}
    fn present(&mut self,_:&Frame)->Result<(),Error> {Err(Error::Device)}
    fn present_image(&mut self,_:Image,_:&[DamageRect])->Result<Presentation,Error> {Err(Error::Device)}
}
pub(crate) struct Backend {
    device:Option<Device>,
    renderer:Option<Renderer>,
    pending:Vec<bool>,expected:Vec<Option<Frame>>,serials:Vec<u64>,next_poll:usize,current_output:usize,
    host:&'static crate::acpi_host::BootstrapHost,frame:u64,last_log:Vec<u64>,
    // Qualification snapshot stays immutable until host capture; normal frames
    // never allocate/read back an output image.
    snapshot:Option<Vec<u8>>,
    native_snapshot_after:Option<u64>,
    final_snapshot:Option<Vec<u8>>,
    painting:Option<Painting>,
    painted:u64,
}
#[derive(Clone,Copy)]
pub(crate) struct PaintDamage {
    pub previous:u64, pub publication:u64, pub rect:aluminos_scene::Rect,
}
struct Painting {
    damage:PaintDamage,
    image:crate::mesa_gpu::PublishedGpuImage,
    capture:alloc::sync::Arc<crate::browser_owner::shell_frames::Capture>,
    revision:u64,
    polls:u64,
}
impl Backend {
    pub(crate) unsafe fn skia_context(&mut self,out:*mut core::ffi::c_void)->Result<(),i32> {
        unsafe {self.renderer.as_mut().ok_or(-13)?.skia_context(out)}
    }
    pub(crate) unsafe fn import_window_image(&mut self,image:&crate::mesa_gpu::PublishedGpuImage)->Result<aluminos_scene::GpuImage,i32>{
        unsafe {self.renderer.as_mut().ok_or(-13)?.import_gpu_image(image)}
    }
    pub(crate) fn can_record(&mut self)->Result<bool,i32> {
        if crate::desktop_window::scanout_requested(){return Ok(false);}
        // Per-view occlusion gating runs in aluminos_gpu_v1_live/enabled via
        // State::gpu_view_visible so multi-monitor visible views never stall.
        // GPU producers may supply the first shell frame. Diagnostic CPU
        // readback is not a prerequisite for accepting a GPU publication.
        if self.painting.is_some() || !self.renderer.as_mut().ok_or(-13)?.render_ready()? {return Ok(false);}
        self.renderer.as_mut().ok_or(-13)?.collect_gpu_images()?;
        Ok(true)
    }
    fn observe_paint(&self,kind:u64,view:u64,frame:u64,detail:u64) {
        let saved=self.host.disable_interrupts();
        crate::ux_trace::record(self.host.now_ns(),kind,view,frame,detail);
        self.host.restore_interrupts(saved);
    }
    pub(crate) fn begin_paint_observation(&self,view:u64,frame:u64,task:u64)->Result<(),i32> {
        if self.painting.is_some() || view==0 || frame!=self.painted.checked_add(1).ok_or(-13)? {return Err(-13);}
        self.observe_paint(50,view,frame,task);Ok(())
    }
    pub(crate) fn observe_video_sample(&self,view:u64,frame:u64,video:u64,timestamp:i64,duration:i64,sampled:i64,clock:i64,epoch:u64,flags:u32)->Result<(),i32> {
        if self.painting.is_some() || view==0 || frame!=self.painted.checked_add(1).ok_or(-13)? || duration<0 {return Err(-13);}
        self.observe_paint(62,view,frame,video);
        self.observe_paint(63,video,timestamp as u64,duration as u64);
        self.observe_paint(64,video,frame,sampled as u64);
        self.observe_paint(65,video,frame,clock as u64);
        self.observe_paint(66,video,frame,epoch.checked_mul(4).and_then(|v|v.checked_add(u64::from(flags))).ok_or(-13)?);Ok(())
    }
    /// The dedicated GPU task accepts exactly one producer submission. Its
    /// ownership survives window closure until readiness is observed.
    pub(crate) fn accept_painting(&mut self,image:crate::mesa_gpu::PublishedGpuImage,
        capture:alloc::sync::Arc<crate::browser_owner::shell_frames::Capture>,revision:u64,damage:PaintDamage)->Result<(),i32> {
        if self.painting.is_some() {return Err(-13);}
        self.observe_paint(51,capture.view,self.painted.checked_add(1).ok_or(-13)?,0);
        self.painting=Some(Painting{image,capture,revision,damage,polls:0});Ok(())
    }
    pub(crate) fn poll_painting(&mut self)->Result<Option<(aluminos_scene::GpuImage,alloc::sync::Arc<crate::browser_owner::shell_frames::Capture>,u64,PaintDamage)>,i32> {
        if !crate::desktop_window::scanout_requested() && let Some(Renderer::Intel(renderer,_)) = &mut self.renderer {
            renderer.service_power_sample();
        }
        if !self.is_active()
            && !crate::desktop_window::scanout_requested()
            && SCREENSHOT_REQUEST.load(core::sync::atomic::Ordering::Acquire)
        {
            if let Some(renderer) = self.renderer.as_mut() {
                if let Ok(Some(packed)) = renderer.capture_screenshot_rle() {
                    if let Some(mut slot) = SCREENSHOT_DATA.try_lock() {
                        *slot = Some(packed);
                        SCREENSHOT_REQUEST.store(false, core::sync::atomic::Ordering::Release);
                    }
                }
            }
        }
        let Some(painting)=&mut self.painting else{return Ok(None);};
        painting.polls=painting.polls.checked_add(1).ok_or(-13)?;
        // Import makes one bounded producer readiness observation; NOT_READY
        // retains ownership and yields to input/completion polling.
        match unsafe {self.renderer.as_mut().ok_or(-13)?.import_gpu_image(&painting.image)} {
            Ok(image)=>{
                let painting=self.painting.take().unwrap();
                self.painted=self.painted.checked_add(1).ok_or(-13)?;
                self.observe_paint(52,painting.capture.view,self.painted,painting.polls);
                self.observe_paint(59,painting.capture.view,self.painted,image.serial());
                if cfg!(aluminos_current_resources) && painting.capture.view==2 && self.snapshot.is_none() && self.native_snapshot_after.is_none() {
                    self.native_snapshot_after=Some(self.serials[0].checked_add(1).ok_or(-13)?);
                }
                if self.painted==1 || self.painted%64==0 {
                    crate::browser_guest::native_failure(format_args!("gpu-painting backend=ganesh-vulkan frame={} view={} extent={}x{} publication=imported readback=0 upload=0",
                        self.painted,painting.capture.view,image.width(),image.height()));
                }
                Ok(Some((image,painting.capture,painting.revision,painting.damage)))
            },
            Err(1)=>Ok(None),
            Err(error)=>{
                crate::browser_guest::native_failure(format_args!("gpu-painting failed completed={} view={} viewport={:?} error={error}",self.painted,painting.capture.view,painting.capture.viewport));
                Err(error)
            },
        }
    }
    pub(crate) fn drain_painting(&mut self)->Result<bool,i32> {
        let Some(painting)=&self.painting else{return Ok(true);};
        match unsafe {(painting.image.poll_ready)(painting.image.owner)} {
            1=>Ok(false),
            0=>{let painting=self.painting.take().unwrap();
                self.observe_paint(53,painting.capture.view,self.painted.checked_add(1).ok_or(-13)?,painting.polls);
                unsafe {(painting.image.release)(painting.image.owner)};Ok(true)},
            error=>Err(error),
        }
    }
}
impl Backend {
    pub(crate) fn restore_desktop_queue(&mut self)->Result<(),i32>{
        match self.renderer.as_mut().ok_or(-13)?{
            Renderer::Nvidia(r)=>r.restore_queue(),Renderer::Intel(r,_)=>r.restore_queue(),
        }
    }
    pub(crate) fn can_compose(&mut self)->Result<bool,i32> {
        if crate::desktop_window::suspend_scanout(||{
            if self.painting.is_some() || self.pending.iter().any(|p|*p){return Ok(false);}
            match self.renderer.as_mut().ok_or(-13)?{
                Renderer::Nvidia(r)=>r.yield_primary_output(),
                Renderer::Intel(_,_)=>Ok(true),
            }
        })?{return Ok(false);}
        if self.painting.is_some() {return Ok(false);}
        self.renderer.as_mut().ok_or(-13)?.render_ready()
    }
    pub(crate) fn new(device:Device,host:&'static crate::acpi_host::BootstrapHost)->Self {let count=device.output_count();Self {device:Some(device),renderer:None,pending:alloc::vec![false;count],expected:(0..count).map(|_|None).collect(),serials:alloc::vec![0;count],next_poll:0,current_output:0,host,frame:0,last_log:alloc::vec![0;count],snapshot:None,native_snapshot_after:None,final_snapshot:None,painting:None,painted:0}}
    pub(crate) fn start(&mut self)->Result<&'static str,i32> {
        if self.renderer.is_some() {return Err(-13);}
        let (renderer,driver)=match self.device.take().ok_or(-13)? {
            Device::Nvidia(gpu)=>(Renderer::Nvidia(OwnedRenderer::new(gpu)?),"nvk"),
            Device::Intel(gpu,frames,mode,scanout)=>(Renderer::Intel(crate::intel_application::BrowserRenderer::new(gpu,frames,mode,scanout),(0..self.pending.len()).map(|_|None).collect()),"anv"),
        };
        self.renderer=Some(renderer);
        Ok(driver)
    }
    pub(crate) fn select_refresh(&mut self,index:usize,rate:u32)->Result<(),i32> {
        match self.renderer.as_mut() {Some(Renderer::Intel(r,_))=>r.select_refresh(index,rate),_=>Err(-13)}
    }
    pub(crate) fn is_active(&self) -> bool {
        self.pending.iter().any(|&p| p) || self.painting.is_some()
    }
    pub(crate) fn poll(&mut self)->Result<Option<(usize,u64,u64,usize,usize,usize,bool)>,i32> {
        let count=self.pending.len();
        let mut cursor=self.next_poll;
        let result=output_poll::ready(count,&mut cursor,|index| {
            if !self.pending[index] {return Ok(None);}
            // A diagnostic readback reuses the scene command buffer. Retiring this
            // output does not imply another output's render has completed.
            let capture=index==0 && self.snapshot.is_none() && self.native_snapshot_after.is_some_and(|serial|self.serials[0]>=serial);
            if (self.expected[index].is_some() || capture) && !self.renderer.as_mut().ok_or(-13)?.render_ready()? {return Ok(None);}
            self.renderer.as_mut().ok_or(-13)?.poll_output(index)
        });
        self.next_poll=cursor;
        let Some((index,r))=result? else{return Ok(None);};
        let capture=index==0 && self.snapshot.is_none() && self.native_snapshot_after.is_some_and(|serial|self.serials[0]>=serial);
        self.pending[index]=false;self.frame=self.serials[index];self.current_output=index;
        if let Some((render,copy))=self.renderer.as_ref().ok_or(-13)?.gpu_times()? {
            self.observe(&[(54,render),(55,copy)]);
        }
        let ns=self.observe(&[(47,r.uploaded),(48,r.textures as u64),(49,r.draws as u64),(46,r.stamp)]);
        let mut verified=0;
        if let Some(expected)=self.expected[index].take() {
            let pixels=self.renderer.as_mut().ok_or(-13)?.verify_scanout(index,&expected)?;
            let hash=pixels.iter().fold(0xcbf29ce484222325u64,|h,&b|(h^u64::from(b)).wrapping_mul(0x100000001b3));
            crate::browser_guest::native_failure(format_args!("gpu-capture frame={} virtual={:#x} width={} height={} pitch={} bytes={} hash={hash:016x}",
                self.frame,pixels.as_ptr() as usize,expected.width(),expected.height(),expected.stride(),pixels.len()));
            self.snapshot=Some(pixels);
            verified=expected.width() as usize*expected.height() as usize;
        }
        if capture {
            let (width,height,pixels)=self.renderer.as_mut().ok_or(-13)?.capture_scanout()?;
            let hash=pixels.iter().fold(0xcbf29ce484222325u64,|h,&b|(h^u64::from(b)).wrapping_mul(0x100000001b3));
            crate::browser_guest::native_failure(format_args!("gpu-native-capture frame={} virtual={:#x} width={width} height={height} pitch={} bytes={} hash={hash:016x}",self.serials[index],pixels.as_ptr() as usize,width as usize*4,pixels.len()));
            self.snapshot=Some(pixels);
        }
        // Detailed frame measurements use the fixed ring, not serial I/O in
        // the hot path. Preserve startup and sparse liveness observations.
        let log=capture || verified!=0 || ns.saturating_sub(self.last_log[index])>=1_000_000_000;
        if log {self.last_log[index]=ns;}
        if log && index==0 {
            let (sysmem,vram)=self.renderer.as_ref().ok_or(-13)?.allocated_memory_bytes()?;
            crate::browser_guest::native_failure(format_args!("video-memory ns={ns} heap={} mapped={} sysmem={sysmem} vram={vram}",crate::HEAP.used_bytes(),crate::browser_guest::mapped_memory_bytes()));
        }
        Ok(Some((index,r.stamp,r.uploaded,r.textures,r.draws,verified,log)))
    }
    /// No submitted frame may be abandoned. The compositor polls and accounts
    /// for its retirement before entering this consuming native shutdown.
    pub(crate) fn retirement_ready(&mut self)->Result<bool,i32> {
        if self.pending.iter().any(|pending|*pending) {return Ok(false);}
        self.renderer.as_mut().ok_or(-13)?.render_ready()
    }
    pub(crate) fn shutdown(&mut self)->Result<(usize,u64),i32> {
        if self.pending.iter().any(|p|*p) {return Err(-13);}
        if self.painting.is_some() {return Err(-13);}
        {
            if self.final_snapshot.is_some() {return Err(-13);}
            let (width,height,pixels)=self.renderer.as_mut().ok_or(-13)?.capture_scanout()?;
            let hash=pixels.iter().fold(0xcbf29ce484222325u64,|h,&b|(h^u64::from(b)).wrapping_mul(0x100000001b3));
            crate::browser_guest::native_failure(format_args!("gpu-final-capture frame={} virtual={:#x} width={width} height={height} pitch={} bytes={} hash={hash:016x}",
                self.serials[0],pixels.as_ptr() as usize,width as usize*4,pixels.len()));
            // Host inspection follows shutdown. This immutable CPU diagnostic
            // owns no GPU resources and never runs in the ordinary frame path.
            self.final_snapshot=Some(pixels);
        }
        {
            unsafe extern "C" {fn aluminos_gpu_renderer_shutdown();}
            // Drop pool/root context references before the shared VkDevice.
            // Imported publications retain the backend until scene destruction.
            unsafe {aluminos_gpu_renderer_shutdown();}
        }
        let renderer=self.renderer.take().ok_or(-13)?;
        for expected in &mut self.expected {*expected=None;}
        // The host captures this immutable CPU-only qualification snapshot
        // after shutdown. It owns no GPU resource and must remain readable.
        // Consuming shutdown joins the native dispatch workers. Like the
        // application owner, enter without a host mask so those workers can run.
        renderer.shutdown()
    }
    fn observe(&self,records:&[(u64,u64)])->u64 {
        let saved=self.host.disable_interrupts();
        let ns=self.host.now_ns();
        for &(kind,detail) in records {crate::ux_trace::record(ns,kind,self.current_output as u64,self.frame,detail);}
        self.host.restore_interrupts(saved);ns
    }
    pub(crate) fn submit(&mut self,index:usize,scene:&Composition,expected:Option<Frame>,serial:u64,region:aluminos_scene::DamageRegion)->Result<(),i32> {
        if self.pending.get(index)!=Some(&false) || serial<=self.serials[index] {return Err(-13);}
        self.frame=serial;self.current_output=index;self.serials[index]=serial;
        self.observe(&[(44,0)]);
        // These are the immutable images sampled by this output's commands,
        // not all publications acknowledged when the desktop receipt retires.
        let mut sources=0;
        for draw in scene.draws() {
            if let aluminos_scene::composition::Source::GpuImage {image,..}=draw.source {
                self.observe(&[(60,image.serial())]);sources+=1;
            }
        }
        self.observe(&[(61,sources)]);
        self.renderer.as_mut().ok_or(-13)?.submit_output(index,scene,region)?;
        self.observe(&[(45,0)]);
        self.pending[index]=true;self.expected[index]=expected;Ok(())
    }
}

static SCREENSHOT_REQUEST: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
static SCREENSHOT_DATA: spin::Mutex<Option<Vec<u8>>> = spin::Mutex::new(None);

pub(crate) fn request_screenshot() {
    if let Some(mut slot) = SCREENSHOT_DATA.try_lock() {
        *slot = None;
    }
    SCREENSHOT_REQUEST.store(true, core::sync::atomic::Ordering::Release);
}

pub(crate) fn take_screenshot() -> Option<Vec<u8>> {
    SCREENSHOT_DATA.try_lock()?.take()
}

pub(crate) fn screenshot_pending() -> bool {
    SCREENSHOT_REQUEST.load(core::sync::atomic::Ordering::Acquire)
}

fn pack_screenshot_rle(width: u32, height: u32, bgra: &[u8]) -> Option<Vec<u8>> {
    let w = usize::try_from(width).ok()?;
    let h = usize::try_from(height).ok()?;
    if w == 0 || h == 0 || bgra.len() < w.checked_mul(h)?.checked_mul(4)? {
        return None;
    }
    let step = if w > 1920 { 3usize } else if w > 1280 { 2usize } else { 1usize };
    let out_w = w.div_ceil(step);
    let out_h = h.div_ceil(step);
    let pixels = out_w.checked_mul(out_h)?;
    let mut row_buf = Vec::new();
    row_buf.try_reserve_exact(out_w).ok()?;
    let mut out = Vec::new();
    out.try_reserve(20usize.checked_add(pixels / 2)?).ok()?;
    out.extend_from_slice(b"AS56");
    out.extend_from_slice(&(out_w as u32).to_be_bytes());
    out.extend_from_slice(&(out_h as u32).to_be_bytes());
    out.extend_from_slice(&width.to_be_bytes());
    out.extend_from_slice(&height.to_be_bytes());
    let flush_literals = |lits: &[u16], dst: &mut Vec<u8>| -> Option<()> {
        for chunk in lits.chunks(128) {
            dst.try_reserve(1 + chunk.len() * 2).ok()?;
            dst.push((chunk.len() - 1) as u8);
            for &px in chunk {
                dst.extend_from_slice(&px.to_le_bytes());
            }
        }
        Some(())
    };
    let mut literals = Vec::new();
    literals.try_reserve_exact(128).ok()?;
    for oy in 0..out_h {
        let row = (oy * step) * w * 4;
        row_buf.clear();
        for ox in 0..out_w {
            let off = row + (ox * step) * 4;
            let b = u16::from(bgra[off]);
            let g = u16::from(bgra[off + 1]);
            let r = u16::from(bgra[off + 2]);
            row_buf.push(((r >> 3) << 11) | ((g >> 2) << 5) | (b >> 3));
        }
        let mut i = 0usize;
        while i < out_w {
            let px = row_buf[i];
            let mut run = 1usize;
            while i + run < out_w && run < 129 && row_buf[i + run] == px {
                run += 1;
            }
            if run >= 3 {
                if !literals.is_empty() {
                    flush_literals(&literals, &mut out)?;
                    literals.clear();
                }
                out.try_reserve(3).ok()?;
                out.push(0x80 | ((run - 2) as u8));
                out.extend_from_slice(&px.to_le_bytes());
                i += run;
            } else {
                literals.push(px);
                if literals.len() == 128 {
                    flush_literals(&literals, &mut out)?;
                    literals.clear();
                }
                i += 1;
            }
        }
    }
    if !literals.is_empty() {
        flush_literals(&literals, &mut out)?;
    }
    Some(out)
}
