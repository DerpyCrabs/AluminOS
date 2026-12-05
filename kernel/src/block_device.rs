//! Sole native block owner. IRQ notifications prompt rechecking the used ring;
//! they never transfer DMA ownership or manufacture a completion.
#![forbid(unsafe_code)]
use alloc::sync::Arc;
use aluminos_block::{BlockDevice,Completion,Error,Geometry};
use crate::{acpi_host::BootstrapHost,completion_event::{Event,Registration}};
pub(crate) struct Setup {event:Option<Arc<Event>>,target:Option<crate::arch::smp::ServiceDestination>,frames:Option<&'static crate::frame_owner::Frames>}
pub(crate) type Wake=Arc<crate::local_lock::LocalLock<Setup>>;
pub(crate) fn configure(wake:&Wake,event:Arc<Event>,target:crate::arch::smp::ServiceDestination,frames:&'static crate::frame_owner::Frames){
    wake.with(|setup| {
        assert!(setup.event.is_none());
        setup.event=Some(event);setup.target=Some(target);setup.frames=Some(frames);
    });
}
pub(crate) struct NativeBlock {
    driver:aluminos_virtio::block::Driver<crate::virtio_device::Backend>,
    host:&'static BootstrapHost,
    source:Option<crate::arch::irq_boot::ServiceSource>,
    route:Option<crate::arch::irq_boot::ServiceRoute>,
    registration:Option<Registration>,
    wake:Wake,
    failed:bool,
}
impl NativeBlock {
    pub(crate) fn new(driver:aluminos_virtio::block::Driver<crate::virtio_device::Backend>,source:crate::arch::irq_boot::ServiceSource,host:&'static BootstrapHost)->(Self,Wake){
        let wake=Arc::new(crate::local_lock::LocalLock::new(Setup{event:None,target:None,frames:None}));
        (Self{driver,host,source:Some(source),route:None,registration:None,wake:wake.clone(),failed:false},wake)
    }
    fn arm(&mut self)->Result<bool,Error>{
        if self.failed{return Err(Error::Device)}
        let _mask=crate::virtio_device::Mask::new(self.host);
        if self.route.is_none(){
            // Mount admission may poll before schedulers exist. The production
            // service installs its shared request/IRQ event before publication.
            let (event,target,frames)=self.wake.with(|setup| {
                let event = setup.event.clone().ok_or(Error::Unsupported)?;
                let frames = setup.frames.ok_or(Error::Device)?;
                let target = setup.target.take().ok_or(Error::Device)?;
                Ok::<_, Error>((event, target, frames))
            })?;
            let source=self.source.take().ok_or(Error::Device)?;
            let route=crate::arch::irq_boot::prepare_service_irq(self.host,source,target,frames).map_err(|_|Error::Device)?;
            // Retain the route before enabling any source. Failure is terminal;
            // the DMA owner is never reset/reused by this adapter.
            let route=self.route.insert(route);
            let irq=route.notification;
            self.registration=Some(Registration::with_event(irq.home(),irq.source(),event).ok_or(Error::Resources)?);
            self.driver.enable_interrupts(route).map_err(|_|Error::Device)?;
        }
        self.driver.prepare_wait()
    }
}
impl BlockDevice for NativeBlock {
    fn geometry(&self)->Geometry{self.driver.geometry()}
    fn queue_depth(&self)->usize{self.driver.queue_depth()}
    fn read_queue_depth(&self)->usize{self.driver.read_queue_depth()}
    fn max_transfer_sectors(&self)->u32{self.driver.max_transfer_sectors()}
    fn supports_flush(&self)->bool{self.driver.supports_flush()}
    fn supports_fua(&self)->bool{self.driver.supports_fua()}
    fn set_io_class(&mut self,class:aluminos_block::IoClass){self.driver.set_io_class(class)}
    fn try_read(&mut self,s:u64,n:u32)->Result<(),Error>{if self.failed{return Err(Error::Device)}self.driver.try_read(s,n)}
    fn try_write(&mut self,s:u64,b:&[u8])->Result<(),Error>{if self.failed{return Err(Error::Device)}self.driver.try_write(s,b)}
    fn try_write_fua(&mut self,s:u64,b:&[u8])->Result<(),Error>{if self.failed{return Err(Error::Device)}self.driver.try_write_fua(s,b)}
    fn try_flush(&mut self)->Result<(),Error>{if self.failed{return Err(Error::Device)}self.driver.try_flush()}
    fn poll(&mut self)->Result<Option<Completion>,Error>{if self.failed{return Err(Error::Device)}self.driver.poll()}
    fn prepare_wait(&mut self)->Result<bool,Error>{
        let result=self.arm();
        if result.is_err(){self.failed=true;}
        result
    }
}
