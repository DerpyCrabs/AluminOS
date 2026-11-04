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
}
impl Backend {
    pub(crate) fn new(device:Box<RetainedDisplay>,host:&'static crate::acpi_host::BootstrapHost)->Self {Self {device:Some(device),renderer:None,pending:false,expected:None,host,frame:0,last_log:0,snapshot:None}}
    pub(crate) fn start(&mut self)->Result<(),i32> {
        if self.renderer.is_some() {return Err(-13);}
        self.renderer=Some(OwnedRenderer::new(self.device.take().ok_or(-13)?)?);Ok(())
    }
    pub(crate) fn poll(&mut self)->Result<Option<(u64,u64,usize,usize,usize,bool)>,i32> {
        if !self.pending {return Ok(None);}
        let result=self.renderer.as_mut().ok_or(-13)?.poll()?;
        let Some(r)=result else{return Ok(None);};
        self.pending=false;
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
