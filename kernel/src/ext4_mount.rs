//! Persistent volume lifecycle in the caller's native scheduler.
//! Transport discovery/authentication belongs to boot; ext4 validates on-disk
//! geometry against the actual device before exposing a writable owner.
#![forbid(unsafe_code)]
use alloc::{boxed::Box,rc::Rc};
use core::cell::Cell;
use core::sync::atomic::{AtomicU64, Ordering};
use aluminos_acpi::host::Host;

static VOLUME_TOTAL_BYTES: AtomicU64 = AtomicU64::new(0);
static VOLUME_FREE_BYTES: AtomicU64 = AtomicU64::new(0);

pub(crate) fn update_volume_space(total: u64, free: u64) {
    VOLUME_TOTAL_BYTES.store(total, Ordering::Relaxed);
    VOLUME_FREE_BYTES.store(free.min(total), Ordering::Relaxed);
}

/// Returns `(total_bytes, free_bytes)` of the mounted ext4 root volume.
/// Falls back to a conservative 128 GiB / 64 GiB placeholder only before mount.
pub(crate) fn volume_space_bytes() -> (u64, u64) {
    let total = VOLUME_TOTAL_BYTES.load(Ordering::Relaxed);
    if total == 0 {
        return (128u64 << 30, 64u64 << 30);
    }
    let free = VOLUME_FREE_BYTES.load(Ordering::Relaxed).min(total);
    (total, free)
}
use aluminos_scheduler::{Exit,RunResult,Task,Thread,WaitToken};
use aluminos_block::BlockDevice;
use crate::{acpi_host::BootstrapHost,frame_owner::Frames,personality_backend::NativeScheduler,thread_runtime::{PageStack,ProbeTls}};
type Transport=aluminos_virtio::block::Driver<crate::virtio_device::Backend>;
type Scheduled<T=Transport>=aluminos_block::sched::Scheduler<aluminos_block::partition::Partition<T>>;
type Device<T=Transport>=aluminos_block::cache::Cache<Scheduled<T>>;
type Owner<T=Transport>=aluminos_ext4::owner::Owner<Device<T>>;
pub(crate) fn clean_cache_limit(diagnostic:crate::browser_diagnostics::Diagnostic)->usize {
    // Program qualification exercises eviction against its historical 64 KiB
    // clean-cache budget. Ordinary applications cache file data once in the
    // unified inode-keyed `file_cache`, so the block clean cache is sized for
    // ext4 metadata (inode tables, directories, extent trees, bitmaps).
    if matches!(diagnostic,crate::browser_diagnostics::Diagnostic::Program(_)) {return 65536;}
    let heap_cap = crate::HEAP.capacity_bytes();
    let max_for_heap = (heap_cap / 6).max(16 * 1024 * 1024);
    if crate::folio_pool::physical_memory_bytes().is_some_and(|phys| phys >= 4 * 1024 * 1024 * 1024) {
        return (128 * 1024 * 1024).min(max_for_heap);
    }
    let sixteenth_heap = heap_cap / 16;
    sixteenth_heap.clamp(16 * 1024 * 1024, 64 * 1024 * 1024).min(max_for_heap)
}
pub fn mount<T:BlockDevice>(device:T,host:&'static BootstrapHost,cache_bytes:usize,clean_bytes:usize)->Result<Owner<T>,&'static str>{
    mount_with_progress(device,host,cache_bytes,clean_bytes,||Ok(()))
}
fn mount_with_progress<T:BlockDevice>(device:T,host:&'static BootstrapHost,cache_bytes:usize,clean_bytes:usize,mut progress:impl FnMut()->Result<(),&'static str>)->Result<Owner<T>,&'static str>{
    if device.geometry().read_only{return Err("ext4 read-only transport")}
    let device=crate::boot_root::open_with_progress(device,||host.now_ns(),&mut progress)?;
    let device=aluminos_block::sched::Scheduler::with_clock(device,move ||host.now_ns());
    let transfer_bytes=device.max_transfer_sectors() as usize*aluminos_block::SECTOR_BYTES;
    let device=Device::<T>::with_limits(device,cache_bytes.max(transfer_bytes),clean_bytes)
        .map_err(|_|"ext4 block cache admission")?
        .with_direct_allocator(crate::folio_pool::try_alloc_dma_span);
    let mut recovery_deadline = host.now_ns().saturating_add(60_000_000_000);
    let mut last_renewal = host.now_ns();
    let mut progress_error = None;
    let device = aluminos_ext4::recover_for_mount(device, |completed| {
        let now = host.now_ns();
        if completed {
            recovery_deadline = now.saturating_add(60_000_000_000);
            // Recovery owns the bootstrap thread before network supervision
            // starts. Only completed disk operations may renew its trial lease.
            if now.saturating_sub(last_renewal) >= 1_000_000_000 {
                crate::arch::renew_trial(now);
                last_renewal = now;
            }
        }
        progress_error = progress().err();
        if progress_error.is_none() && now >= recovery_deadline {
            progress_error = Some("ext4 journal recovery timeout");
        }
        if progress_error.is_some() { return Err(aluminos_block::Error::Timeout); }
        Ok(())
    }).map_err(|error| {
        let message = alloc::format!("AluminOS: ext4 journal recovery failed {error:?} progress={progress_error:?}\n");
        if crate::application_runtime::services().is_none() {
            for byte in message.bytes() { crate::boot_console::put(byte); }
        }
        if crate::application_runtime::services().is_some() {
            crate::application_runtime::output(message.as_bytes());
        }
        progress_error.unwrap_or("ext4 journal recovery")
    })?;
    let mut mount=aluminos_ext4::ReadMount::start(device).map_err(|_|"ext4 mount start")?;
    let deadline=host.now_ns().saturating_add(5_000_000_000);
    loop{
        progress()?;
        let polled = mount.poll().map_err(|error| {
            let message = alloc::format!("AluminOS: ext4 mount failed {error:?}\n");
            for byte in message.bytes() { crate::boot_console::put(byte); }
            "ext4 mount"
        })?;
        if let Some(session)=polled{
            let mut writable=session.into_writable().map_err(|_|"ext4 writable mount")?;
            use crate::ext4_service as owner;
            writable.install_journal_hooks(&aluminos_ext4::JournalExtentHooks {
                journal_begin: owner::journal_begin,
                journal_body_durable: owner::journal_body_durable,
                journal_commit_durable: owner::journal_commit_durable,
                journal_checkpoint: owner::journal_checkpoint,
                journal_abort: owner::journal_abort,
                reserve_blocks: owner::reserve_blocks,
                reserve_inode: owner::reserve_inode,
                rollback_allocations: owner::rollback_allocations,
                validate_extents: owner::validate_extents,
            }).map_err(|_| "ext4 transaction hooks")?;
            writable.enable_compound_transactions();
            writable.enable_metadata_readahead();
            let owner = aluminos_ext4::owner::Owner::new(writable).map_err(|_|"ext4 owner")?;
            let (total, free) = owner.volume_space_bytes();
            update_volume_space(total, free);
            return Ok(owner)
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
                let exit = match service.run(thread, || task_stop.get()) {
                    Ok(()) => Exit(0),
                    Err(error) => {
                        crate::application_runtime::log_line(format_args!(
                            "AluminOS: ext4 owner stopped error={error:?} cause={:?} stopping={} progress={:?} heap={}/{}",
                            service.failure(), task_stop.get(), crate::ext4_service::diag_ext4(),
                            crate::HEAP.used_bytes(), crate::HEAP.capacity_bytes()
                        ));
                        service.channel().owner_failed(thread, service.failure().map_or(error, |(_, cause)| cause));
                        Exit(1)
                    }
                };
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
        let m = self.service.metrics();
        {
            let (steps,replies)=self.service.channel().local_counts();
            crate::application_runtime::diagnostic(format_args!("ext4-inline steps={steps} replies={replies}"));
        }
        let owner=self.service.take_owner().map_err(|_|"ext4 sealed owner")?;
        let reads=owner.read_stats();
        let session=owner.into_session().map_err(|_|"ext4 final session")?;
        let device=session.release().map_err(|_|"ext4 dirty final mount")?;
        let stats=device.stats();
        let device=device.into_inner().map_err(|_|"ext4 dirty block cache")?;
        drop(device);
        let ra_pct = if reads.ra_issued_pages != 0 {
            reads.ra_consumed_pages.saturating_mul(100) / reads.ra_issued_pages
        } else {
            0
        };
        let fc = crate::file_cache::stats();
        crate::application_runtime::diagnostic(format_args!(
            "ext4-owner io-waits={} irq-wakes={} spin-us={} spin-hits={} yields={} busy-us={} barrier-waits={} flushes={} writes={} ra-issued={} ra-consumed={} ra-hit-pct={} fc-hits={} fc-dirty-hits={} fc-misses={} fc-wb={} direct-dma-reads={} direct-dma-kb={}",
            m.io_waits, m.irq_wakes, m.spin_ns / 1000, m.spin_hits, m.yields, m.busy_ns / 1000,
            reads.barrier_waits, stats.flushes, stats.device_writes,
            reads.ra_issued_pages, reads.ra_consumed_pages, ra_pct,
            fc.clean_hits, fc.dirty_hits, fc.misses, fc.writeback_plans,
            stats.direct_dma_reads, stats.direct_dma_read_bytes / 1024));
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
type RootDevice = Box<dyn BlockDevice>;
enum RootWake {
    Nvme(crate::nvme_block::Wake),
    Virtio(crate::block_device::Wake),
    Usb(alloc::sync::Arc<crate::completion_event::Event>),
}
pub struct MountedRoot(Owner<RootDevice>,RootWake);
impl MountedRoot {
    pub fn mount(device:Transport,source:crate::arch::irq_boot::ServiceSource,host:&'static BootstrapHost,clean_bytes:usize)->Result<Self,&'static str> {
        let (device,wake)=crate::block_device::NativeBlock::new(device,source,host);
        mount(Box::new(device) as RootDevice,host,aluminos_block::cache::MAX_DIRTY_BYTES,clean_bytes).map(|owner|Self(owner,RootWake::Virtio(wake)))
    }
    pub(crate) fn mount_usb(usb:&mut crate::usb_device::NativeUsb,host:&'static BootstrapHost,clean_bytes:usize,console:&mut impl core::fmt::Write)->Result<Option<Self>,&'static str>{
        usb.mount_boot_root(console,|client,event,controller| {
            mount_with_progress(Box::new(client) as RootDevice,host,aluminos_block::cache::MAX_DIRTY_BYTES,clean_bytes,||controller.advance_boot_storage())
                .map(|owner|Self(owner,RootWake::Usb(event)))
        })
    }
    pub(crate) fn mount_nvme(devices: &mut alloc::vec::Vec<crate::nvme_device::NativeNvme>,
        host: &'static BootstrapHost, clean_bytes:usize, console: &mut impl core::fmt::Write) -> Result<Option<Self>, &'static str> {
        use aluminos_nvme::block::Device;
        let mut selected = None;
        for (index, device) in devices.iter_mut().enumerate() {
            for ns in &device.namespaces {
                let view = Device::borrow(&mut device.controller, ns.id()).map_err(|_| "NVMe namespace view")?;
                match crate::boot_root::open(view, || host.now_ns()) {
                    Ok(_) => {
                        if selected.replace((index, ns.id())).is_some() { return Err("duplicate NVMe root GUID"); }
                    }
                    Err("boot root GUID absent" | "GPT admission" | "GPT discovery") => {}
                    Err(error) => return Err(error),
                }
            }
        }
        let Some((index, namespace)) = selected else { return Ok(None); };
        let selected_device=&mut devices[index];
        let ns=*selected_device.namespaces.iter().find(|ns|ns.id()==namespace).ok_or("NVMe root namespace")?;
        if selected_device.controller.max_transfer_bytes().map_err(|_|"NVMe transfer limit")? >= 16384
            && ns.sectors()>=32 && 4096%ns.block_bytes()==0 {
            use aluminos_nvme::{Error,controller::Operation};
            let data=aluminos_nvme::diagnostic::verify_list_read(|sector,sectors|{
                selected_device.controller.submit_read(&ns,sector,sectors)?;
                loop {
                    if let Some(done)=selected_device.controller.poll_io()? {
                        if done.operation!=Operation::Read || done.namespace!=namespace || done.sector!=sector || done.status!=0 {
                            return Err(Error::Completion);
                        }
                        return Ok(done.data);
                    }
                    core::hint::spin_loop();
                }
            }).map_err(|_|"NVMe root PRP-list read mismatch or I/O error")?;
            writeln!(console,"AluminOS: NVMe root PRP-list verified namespace={namespace} bytes={}",data.len()).ok();
        }
        let (device, wake) = crate::nvme_block::NativeNvmeBlock::new(devices.remove(index), namespace)?;
        let io_queues = device.io_queue_count();
        let owner = mount(Box::new(device) as RootDevice, host, aluminos_block::cache::MAX_DIRTY_BYTES, clean_bytes)?;
        writeln!(console, "AluminOS: mounted NVMe root namespace={namespace} queues={io_queues}").ok();
        Ok(Some(Self(owner, RootWake::Nvme(wake))))
    }
    /// Called under the bootstrap mask, after the application's scheduler homes
    /// have been admitted. Keep those homes alive until this root has stopped.
    pub fn start(mut self,host:&'static BootstrapHost,frames:&'static Frames,
        scheduler:&'static NativeScheduler,clients:crate::personality_backend::NativeSchedulerAccess,target:crate::arch::smp::ServiceDestination)
        ->Result<NativeRoot,&'static str> {
        let clients=&*Box::leak(Box::new(clients));
        let event=match self.1 {
            RootWake::Nvme(wake)=>{
                let event=crate::completion_event::Event::new().ok_or("ext4 owner event")?;
                crate::nvme_block::configure(&wake,event.clone(),target,frames);
                // Enable NVMe MSI-X on CPU 0 while the controller is idle
                // (pending_io == 0), before spawning the async ext4 owner task.
                match self.0.activate_interrupts() {
                    Ok(()) => Some(event),
                    Err(aluminos_ext4::Error::Io(aluminos_block::Error::Unsupported)) => None,
                    Err(_) => return Err("NVMe root IRQ activation"),
                }
            }
            RootWake::Virtio(wake)=>{
                let event=crate::completion_event::Event::new().ok_or("ext4 owner event")?;
                crate::block_device::configure(&wake,event.clone(),target,frames);
                Some(event)
            }
            RootWake::Usb(event)=>Some(event),
        };
        let running=Running::start_with_event(self.0,host,frames,scheduler,Some(clients),event)?;
        Ok(NativeRoot{running,clients})
    }
}
/// System filesystem service and its permanent client routing capabilities.
/// Applications receive bindings, while this owner retains the join/stop token.
pub struct NativeRoot {
    running:Running<RootDevice>,
    clients:&'static crate::personality_backend::NativeSchedulerAccess,
}
impl NativeRoot {
    pub fn read_diagnostic(&self)->crate::ext4_read_diagnostic::Binding {
        crate::ext4_read_diagnostic::Binding{channel:self.running.service.channel(),clients:self.clients}
    }
    pub fn binding(&self,maximum:aluminos_native_services::Permissions)->crate::ext4_native::Mount<'static,'static> {
        crate::fault_log::install(self.running.service.channel());
        crate::ext4_stress::install(self.running.service.channel());
        crate::ext4_native::Mount::new(self.running.service.channel(),self.clients,1,1000,1000,maximum)
    }
    pub fn stop_from_thread(self,host:&BootstrapHost,thread:&dyn Thread)->Result<aluminos_block::cache::Stats,&'static str> {
        self.running.stop_from_thread(host,thread)
    }
    pub fn stop(self,host:&BootstrapHost,scheduler:&NativeScheduler)->Result<aluminos_block::cache::Stats,&'static str> {
        self.running.stop(host,scheduler)
    }
}
