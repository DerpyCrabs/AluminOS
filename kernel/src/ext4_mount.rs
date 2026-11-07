//! Persistent volume lifecycle in the caller's native scheduler.
//! Transport discovery/authentication belongs to boot; ext4 validates on-disk
//! geometry against the actual device before exposing a writable owner.
#![forbid(unsafe_code)]
use alloc::boxed::Box;
use core::cell::Cell;
use aluminos_acpi::host::Host;
use aluminos_scheduler::{Exit,RunResult,Task,Thread};
use aluminos_block::BlockDevice;
use crate::{acpi_host::BootstrapHost,frame_owner::Frames,personality_backend::NativeScheduler,thread_runtime::{PageStack,ProbeTls}};
type Transport=aluminos_virtio::block::Driver<crate::virtio_device::Backend>;
type Device=aluminos_block::cache::Cache<Transport>;
type Owner=aluminos_ext4::owner::Owner<Device>;
pub fn mount(device:Transport,host:&BootstrapHost,cache_bytes:usize)->Result<Owner,&'static str>{
    if device.geometry().read_only{return Err("ext4 read-only transport")}
    let device=Device::new(device,cache_bytes).map_err(|_|"ext4 block cache admission")?;
    let mut mount=aluminos_ext4::ReadMount::start(device).map_err(|_|"ext4 mount start")?;
    let deadline=host.now_ns().saturating_add(5_000_000_000);
    loop{
        if let Some(session)=mount.poll().map_err(|_|"ext4 mount")?{
            return aluminos_ext4::owner::Owner::new(session.into_writable().map_err(|_|"ext4 writable mount")?).map_err(|_|"ext4 owner")
        }
        if host.now_ns()>=deadline{return Err("ext4 mount timeout")}
    }
}
pub struct Running {
    pub service:&'static crate::ext4_service::Service<'static,Device>,
    stop:&'static Cell<bool>,
    task:aluminos_scheduler::JoinHandle,
}
impl Running{
    /// Called under the bootstrap mask; only allocates and queues a task.
    pub fn start(owner:Owner,host:&'static BootstrapHost,frames:&'static Frames,scheduler:&'static NativeScheduler)->Result<Self,&'static str>{
        let service=Box::leak(Box::new(crate::ext4_service::Service::new(host,scheduler.scheduler_id(),owner).map_err(|_|"ext4 service")?));
        let service:&'static crate::ext4_service::Service<'static,Device>=service;
        let stop:&'static Cell<bool>=Box::leak(Box::new(Cell::new(false)));
        let stack=Box::new(PageStack::allocate(frames,64).map_err(|_|"ext4 owner stack")?);
        let tls=Box::new(ProbeTls::allocate(frames,1).map_err(|_|"ext4 owner TLS")?);
        let task=scheduler.spawn(stack,tls,Task::new(move|thread|{
            Exit(if service.run(thread,||stop.get()).is_ok(){0}else{1})
        })).map_err(|_|"ext4 service task")?;
        Ok(Self{service,stop,task})
    }
    pub fn stop(mut self,host:&BootstrapHost,scheduler:&NativeScheduler)->Result<aluminos_block::cache::Stats,&'static str>{
        self.stop.set(true);self.service.channel().notify_owner(scheduler);
        let deadline=host.now_ns().saturating_add(5_000_000_000);
        loop{
            let state=scheduler.run(64).map_err(|_|"ext4 owner dispatch")?;
            if let Some(exit)=scheduler.try_join(&mut self.task).map_err(|_|"ext4 owner join")?{
                if exit!=Exit(0){return Err("ext4 owner exit")}
                break
            }
            if host.now_ns()>=deadline||matches!(state,RunResult::Idle{next_deadline:None}){return Err("ext4 owner retirement")}
            host.dispatch().map_err(|_|"ext4 owner events")?;
        }
        let _mask=crate::ext4_channel::Mask::new(host);
        let owner=self.service.take_owner().map_err(|_|"ext4 sealed owner")?;
        let session=owner.into_session().map_err(|_|"ext4 final session")?;
        let device=session.release().map_err(|_|"ext4 dirty final mount")?;
        let stats=device.stats();
        let device=device.into_inner().map_err(|_|"ext4 dirty block cache")?;
        drop(device);Ok(stats)
    }
}
