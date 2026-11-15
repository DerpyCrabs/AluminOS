//! Persistent volume lifecycle in the caller's native scheduler.
//! Transport discovery/authentication belongs to boot; ext4 validates on-disk
//! geometry against the actual device before exposing a writable owner.
#![forbid(unsafe_code)]
use alloc::{boxed::Box,rc::Rc};
use core::cell::Cell;
use aluminos_acpi::host::Host;
use aluminos_scheduler::{Exit,RunResult,Task,Thread,WaitToken};
use aluminos_block::BlockDevice;
use crate::{acpi_host::BootstrapHost,frame_owner::Frames,personality_backend::NativeScheduler,thread_runtime::{PageStack,ProbeTls}};
type Transport=aluminos_virtio::block::Driver<crate::virtio_device::Backend>;
type Device<T=Transport>=aluminos_block::cache::Cache<aluminos_block::partition::Partition<T>>;
type Owner<T=Transport>=aluminos_ext4::owner::Owner<Device<T>>;
pub fn mount<T:BlockDevice>(device:T,host:&BootstrapHost,cache_bytes:usize)->Result<Owner<T>,&'static str>{
    if device.geometry().read_only{return Err("ext4 read-only transport")}
    let device=crate::boot_root::open(device,||host.now_ns())?;
    let transfer_bytes=device.max_transfer_sectors() as usize*aluminos_block::SECTOR_BYTES;
    let device=Device::<T>::with_limits(device,cache_bytes.max(transfer_bytes),aluminos_block::cache::DEFAULT_CLEAN_BYTES).map_err(|_|"ext4 block cache admission")?;
    let mut mount=aluminos_ext4::ReadMount::start(device).map_err(|_|"ext4 mount start")?;
    let deadline=host.now_ns().saturating_add(5_000_000_000);
    loop{
        if let Some(session)=mount.poll().map_err(|_|"ext4 mount")?{
            return aluminos_ext4::owner::Owner::new(session.into_writable().map_err(|_|"ext4 writable mount")?).map_err(|_|"ext4 owner")
        }
        if host.now_ns()>=deadline{return Err("ext4 mount timeout")}
    }
}
pub struct Running<T:BlockDevice+'static=Transport> {
    pub service:&'static crate::ext4_service::Service<'static,Device<T>>,
    stop:Rc<Cell<bool>>,
    finished:Rc<Cell<bool>>,
    completion:Rc<WaitToken>,
    task:aluminos_scheduler::JoinHandle,
}
impl<T:BlockDevice+'static> Running<T>{
    /// Called under the bootstrap mask; only allocates and queues a task.
    pub fn start(owner:Owner<T>,host:&'static BootstrapHost,frames:&'static Frames,scheduler:&'static NativeScheduler)->Result<Self,&'static str>{
        Self::start_clients(owner,host,frames,scheduler,None)
    }
    pub fn start_clients(owner:Owner<T>,host:&'static BootstrapHost,frames:&'static Frames,scheduler:&'static NativeScheduler,
        clients:Option<&'static crate::personality_backend::NativeSchedulerAccess>)->Result<Self,&'static str>{
        Self::start_with_event(owner,host,frames,scheduler,clients,None)
    }
    fn start_with_event(owner:Owner<T>,host:&'static BootstrapHost,frames:&'static Frames,scheduler:&'static NativeScheduler,
        clients:Option<&'static crate::personality_backend::NativeSchedulerAccess>,event:Option<alloc::sync::Arc<crate::completion_event::Event>>)->Result<Self,&'static str>{
        // Retain all owners normally until the scheduler has accepted the task.
        // No task can run while this caller holds the bootstrap allocation mask.
        let mut service=Box::new(crate::ext4_service::Service::new(host,scheduler.scheduler_id(),owner).map_err(|_|"ext4 service")?);
        if let Some(event)=event{service.set_completion_event(event);}
        if let Some(clients)=clients{service.share(clients).map_err(|_|"ext4 client scheduler registry")?;}
        let stop=Rc::new(Cell::new(false));
        let finished=Rc::new(Cell::new(false));
        let completion=Rc::new(WaitToken::new().map_err(|_|"ext4 completion token")?);
        let stack=Box::new(PageStack::allocate(frames,64).map_err(|_|"ext4 owner stack")?);
        let tls=Box::new(ProbeTls::allocate(frames,1).map_err(|_|"ext4 owner TLS")?);
        let (task_stop,task_finished,task_completion)=(stop.clone(),finished.clone(),completion.clone());
        let (service,task)=crate::service_publication::after_spawn(service,|task_service|{
            scheduler.spawn(stack,tls,Task::new(move|thread|{
                let service=task_service.get().expect("ext4 service published before dispatch");
                let exit=Exit(if service.run(thread,||task_stop.get()).is_ok(){0}else{1});
                task_finished.set(true);thread.wake(&task_completion,true);exit
            })).map_err(|_|"ext4 service task")
        })?;
        service.enable_local_progress();
        Ok(Self{service,stop,finished,completion,task})
    }
    /// Shutdown from a native client task. Park on owner completion; never run
    /// a nested scheduler or retain a filesystem lock while the owner drains.
    pub fn stop_from_thread(mut self,host:&BootstrapHost,thread:&dyn Thread)->Result<aluminos_block::cache::Stats,&'static str>{
        self.stop.set(true);self.service.channel().notify_owner(thread);
        let deadline=host.now_ns().saturating_add(5_000_000_000);
        while !self.finished.get() {
            if host.now_ns()>=deadline{return Err("ext4 owner retirement timeout")}
            thread.wait(&self.completion,Some(deadline),&mut ||!self.finished.get());
        }
        if thread.join(&mut self.task).map_err(|_|"ext4 owner join")?!=Exit(0){return Err("ext4 owner exit")}
        self.release(host)
    }
    fn release(self,host:&BootstrapHost)->Result<aluminos_block::cache::Stats,&'static str>{
        let _mask=crate::ext4_channel::Mask::new(host);
        #[cfg(feature="test-cxx")]
        crate::application_runtime::diagnostic(format_args!("ext4-owner io-waits={}",self.service.io_waits()));
        #[cfg(feature="test-cxx")]
        {
            let (steps,replies)=self.service.channel().local_counts();
            crate::application_runtime::diagnostic(format_args!("ext4-inline steps={steps} replies={replies}"));
        }
        let owner=self.service.take_owner().map_err(|_|"ext4 sealed owner")?;
        #[cfg(feature="test-cxx")]
        let reads=owner.read_stats();
        let session=owner.into_session().map_err(|_|"ext4 final session")?;
        let device=session.release().map_err(|_|"ext4 dirty final mount")?;
        let stats=device.stats();
        let device=device.into_inner().map_err(|_|"ext4 dirty block cache")?;
        drop(device);
        #[cfg(feature="test-cxx")]
        crate::application_runtime::diagnostic(format_args!(
            "ext4-read-progress started={} peak-active={} cache-shared-bytes={} cache-assembly-bytes={} cache-adopted-bytes={} device-read-bytes={} peak-device-reads={}",
            reads.started,reads.peak_active,stats.cache_shared_bytes,stats.cache_assembly_bytes,
            stats.cache_adopted_bytes,stats.device_read_bytes,stats.peak_device_reads));
        Ok(stats)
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
        self.release(host)
    }
}

/// Single system root mount, admitted before selecting the initial application.
/// The opaque owner can be transferred once into the admitted native scheduler.
pub struct MountedRoot(Owner<crate::block_device::NativeBlock>,crate::block_device::Wake);
impl MountedRoot {
    pub fn mount(device:Transport,source:crate::arch::irq_boot::ServiceSource,host:&'static BootstrapHost)->Result<Self,&'static str> {
        let (device,wake)=crate::block_device::NativeBlock::new(device,source,host);
        mount(device,host,65536).map(|owner|Self(owner,wake))
    }
    /// Called under the bootstrap mask, after the application's scheduler homes
    /// have been admitted. Keep those homes alive until this root has stopped.
    pub fn start(self,host:&'static BootstrapHost,frames:&'static Frames,
        scheduler:&'static NativeScheduler,clients:crate::personality_backend::NativeSchedulerAccess,target:crate::arch::smp::ServiceDestination)
        ->Result<NativeRoot,&'static str> {
        let clients=&*Box::leak(Box::new(clients));
        let event=crate::completion_event::Event::new().ok_or("ext4 owner event")?;
        crate::block_device::configure(&self.1,event.clone(),target,frames);
        let running=Running::start_with_event(self.0,host,frames,scheduler,Some(clients),Some(event))?;
        Ok(NativeRoot{running,clients})
    }
}
/// System filesystem service and its permanent client routing capabilities.
/// Applications receive bindings, while this owner retains the join/stop token.
pub struct NativeRoot {
    running:Running<crate::block_device::NativeBlock>,
    clients:&'static crate::personality_backend::NativeSchedulerAccess,
}
impl NativeRoot {
    #[cfg(any(feature="test-cxx-threads",feature="test-browser"))]
    pub fn read_diagnostic(&self)->crate::ext4_read_diagnostic::Binding {
        crate::ext4_read_diagnostic::Binding{channel:self.running.service.channel(),clients:self.clients}
    }
    pub fn binding(&self,maximum:aluminos_native_services::Permissions)->crate::ext4_native::Mount<'static,'static> {
        crate::ext4_native::Mount::new(self.running.service.channel(),self.clients,1,1000,1000,maximum)
    }
    pub fn stop_from_thread(self,host:&BootstrapHost,thread:&dyn Thread)->Result<aluminos_block::cache::Stats,&'static str> {
        self.running.stop_from_thread(host,thread)
    }
    pub fn stop(self,host:&BootstrapHost,scheduler:&NativeScheduler)->Result<aluminos_block::cache::Stats,&'static str> {
        self.running.stop(host,scheduler)
    }
}
