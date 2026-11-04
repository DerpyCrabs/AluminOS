//! Compositor-task-owned Vulkan device. Browser State sees only mode metadata.
use alloc::{boxed::Box,vec::Vec};
use aluminos_acpi::host::Host;
use aluminos_display::{CachePolicy,DamageRect,Display,DisplayInfo,Error,Presentation};
use aluminos_scene::{Frame,Image,composition::Composition};
use crate::{mesa_gpu::OwnedRenderer,nvidia_probe::RetainedDisplay};

pub(crate) struct Geometry(pub DisplayInfo);
impl Display for Geometry {
    fn info(&self)->DisplayInfo {self.0}
    fn cache_policy(&self)->CachePolicy {CachePolicy::NonCacheable}
    fn present(&mut self,_:&Frame)->Result<(),Error> {Err(Error::Device)}
    fn present_image(&mut self,_:Image,_:&[DamageRect])->Result<Presentation,Error> {Err(Error::Device)}
}
pub(crate) struct Backend {
    device:Option<Box<RetainedDisplay>>,
    renderer:Option<OwnedRenderer>,
    pending:bool,expected:Option<Frame>,
    host:&'static crate::acpi_host::BootstrapHost,frame:u64,last_log:u64,
    // Qualification snapshot stays immutable until host capture; normal frames
    // never allocate/read back an output image.
    snapshot:Option<Vec<u8>>,
    #[cfg(feature="test-browser-mesa-stop")]
    final_snapshot:Option<Vec<u8>>,
    #[cfg(feature="test-browser-skia")]
    painting:Option<Painting>,
    #[cfg(feature="test-browser-skia")]
    painted:u64,
}
#[cfg(feature="test-browser-skia")]
struct Painting {
    image:crate::mesa_gpu::PublishedGpuImage,
    capture:alloc::sync::Arc<crate::browser_owner::shell_frames::Capture>,
    revision:u64,
    polls:u64,
}
#[cfg(feature="test-browser-skia")]
impl Backend {
    pub(crate) unsafe fn skia_context(&mut self,out:*mut core::ffi::c_void)->Result<(),i32> {
        unsafe {self.renderer.as_mut().ok_or(-13)?.skia_context(out)}
    }
    pub(crate) fn can_record(&mut self)->Result<bool,i32> {
        if self.pending || self.painting.is_some() || self.snapshot.is_none() {return Ok(false);}
        self.renderer.as_mut().ok_or(-13)?.collect_gpu_images()?;
        Ok(true)
    }
    pub(crate) fn can_compose(&self)->bool {self.painting.is_none()}
    fn observe_paint(&self,kind:u64,view:u64,frame:u64,detail:u64) {
        let saved=self.host.disable_interrupts();
        crate::ux_trace::record(self.host.now_ns(),kind,view,frame,detail);
        self.host.restore_interrupts(saved);
    }
    pub(crate) fn begin_paint_observation(&self,view:u64,frame:u64,task:u64)->Result<(),i32> {
        if self.pending || self.painting.is_some() || view==0 || frame!=self.painted.checked_add(1).ok_or(-13)? {return Err(-13);}
        self.observe_paint(50,view,frame,task);Ok(())
    }
    /// The dedicated GPU task accepts exactly one producer submission. Its
    /// ownership survives window closure until readiness is observed.
    pub(crate) fn accept_painting(&mut self,image:crate::mesa_gpu::PublishedGpuImage,
        capture:alloc::sync::Arc<crate::browser_owner::shell_frames::Capture>,revision:u64)->Result<(),i32> {
        if self.pending || self.painting.is_some() {return Err(-13);}
        self.observe_paint(51,capture.view,self.painted.checked_add(1).ok_or(-13)?,0);
        self.painting=Some(Painting{image,capture,revision,polls:0});Ok(())
    }
    pub(crate) fn poll_painting(&mut self)->Result<Option<(aluminos_scene::GpuImage,alloc::sync::Arc<crate::browser_owner::shell_frames::Capture>,u64)>,i32> {
        let Some(painting)=&mut self.painting else{return Ok(None);};
        painting.polls=painting.polls.checked_add(1).ok_or(-13)?;
        // Import makes one bounded producer readiness observation; NOT_READY
        // retains ownership and yields to input/completion polling.
        match unsafe {self.renderer.as_mut().ok_or(-13)?.import_gpu_image(&painting.image)} {
            Ok(image)=>{
                let painting=self.painting.take().unwrap();
                self.painted=self.painted.checked_add(1).ok_or(-13)?;
                self.observe_paint(52,painting.capture.view,self.painted,painting.polls);
                if self.painted==1 || self.painted%64==0 {
                    crate::browser_guest::native_failure(format_args!("gpu-painting backend=ganesh-vulkan frame={} view={} extent={}x{} publication=imported readback=0 upload=0",
                        self.painted,painting.capture.view,image.width(),image.height()));
                }
                Ok(Some((image,painting.capture,painting.revision)))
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
    pub(crate) fn new(device:Box<RetainedDisplay>,host:&'static crate::acpi_host::BootstrapHost)->Self {Self {device:Some(device),renderer:None,pending:false,expected:None,host,frame:0,last_log:0,snapshot:None,#[cfg(feature="test-browser-mesa-stop")] final_snapshot:None,#[cfg(feature="test-browser-skia")] painting:None,#[cfg(feature="test-browser-skia")] painted:0}}
    pub(crate) fn start(&mut self)->Result<(),i32> {
        if self.renderer.is_some() {return Err(-13);}
        self.renderer=Some(OwnedRenderer::new(self.device.take().ok_or(-13)?)?);Ok(())
    }
    pub(crate) fn poll(&mut self)->Result<Option<(u64,u64,usize,usize,usize,bool)>,i32> {
        if !self.pending {return Ok(None);}
        let result=self.renderer.as_mut().ok_or(-13)?.poll()?;
        let Some(r)=result else{return Ok(None);};
        self.pending=false;
        if let Some((render,copy))=self.renderer.as_ref().ok_or(-13)?.gpu_times()? {
            self.observe(&[(54,render),(55,copy)]);
        }
        let ns=self.observe(&[(47,r.uploaded),(48,r.textures as u64),(49,r.draws as u64),(46,r.stamp)]);
        let mut verified=0;
        if let Some(expected)=self.expected.take() {
            let pixels=self.renderer.as_mut().ok_or(-13)?.verify_scanout(&expected)?;
            let hash=pixels.iter().fold(0xcbf29ce484222325u64,|h,&b|(h^u64::from(b)).wrapping_mul(0x100000001b3));
            crate::browser_guest::native_failure(format_args!("gpu-capture frame={} virtual={:#x} width={} height={} pitch={} bytes={} hash={hash:016x}",
                self.frame,pixels.as_ptr() as usize,expected.width(),expected.height(),expected.stride(),pixels.len()));
            self.snapshot=Some(pixels);
            verified=expected.width() as usize*expected.height() as usize;
        }
        // Detailed frame measurements use the fixed ring, not serial I/O in
        // the hot path. Preserve startup and sparse liveness observations.
        let log=verified!=0 || ns.saturating_sub(self.last_log)>=1_000_000_000;
        if log {self.last_log=ns;}
        Ok(Some((r.stamp,r.uploaded,r.textures,r.draws,verified,log)))
    }
    /// No submitted frame may be abandoned. The compositor polls and accounts
    /// for its retirement before entering this consuming native shutdown.
    pub(crate) fn shutdown(&mut self)->Result<(usize,u64),i32> {
        if self.pending {return Err(-13);}
        #[cfg(feature="test-browser-skia")]
        if self.painting.is_some() {return Err(-13);}
        #[cfg(feature="test-browser-mesa-stop")]
        {
            if self.final_snapshot.is_some() {return Err(-13);}
            let (width,height,pixels)=self.renderer.as_mut().ok_or(-13)?.capture_scanout()?;
            let hash=pixels.iter().fold(0xcbf29ce484222325u64,|h,&b|(h^u64::from(b)).wrapping_mul(0x100000001b3));
            crate::browser_guest::native_failure(format_args!("gpu-final-capture frame={} virtual={:#x} width={width} height={height} pitch={} bytes={} hash={hash:016x}",
                self.frame,pixels.as_ptr() as usize,width as usize*4,pixels.len()));
            // Host inspection follows shutdown. This immutable CPU diagnostic
            // owns no GPU resources and never runs in the ordinary frame path.
            self.final_snapshot=Some(pixels);
        }
        #[cfg(feature="test-browser-skia")]
        {
            unsafe extern "C" {fn aluminos_gpu_renderer_shutdown();}
            // Drop pool/root context references before the shared VkDevice.
            // Imported publications retain the backend until scene destruction.
            unsafe {aluminos_gpu_renderer_shutdown();}
        }
        let device=if let Some(renderer)=self.renderer.take() {renderer.into_device()}
            else {self.device.take().ok_or(-13)?};
        self.expected=None;
        // The host captures this immutable CPU-only qualification snapshot
        // after shutdown. It owns no GPU resource and must remain readable.
        let _mask=device.render_mask();
        let result=(*device).shutdown().map_err(|_|-4)?;
        Ok((result.reclaimed_buffers,result.reclaimed_bytes))
    }
    fn observe(&self,records:&[(u64,u64)])->u64 {
        let saved=self.host.disable_interrupts();
        let ns=self.host.now_ns();
        for &(kind,detail) in records {crate::ux_trace::record(ns,kind,0,self.frame,detail);}
        self.host.restore_interrupts(saved);ns
    }
    pub(crate) fn submit(&mut self,scene:&Composition,expected:Option<Frame>,serial:u64)->Result<(),i32> {
        if self.pending {return Err(-13);}
        if serial!=self.frame.checked_add(1).ok_or(-13)? {return Err(-13);}
        self.frame=serial;
        self.observe(&[(44,0)]);
        self.renderer.as_mut().ok_or(-13)?.submit(scene)?;
        self.observe(&[(45,0)]);
        self.pending=true;self.expected=expected;Ok(())
    }
}
