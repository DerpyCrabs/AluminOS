//! One local scheduler task owns each PCI/DMA capability through shutdown.
#![forbid(unsafe_code)]
use alloc::{boxed::Box,sync::Arc,vec::Vec};
use core::sync::atomic::{AtomicBool,Ordering};
use aluminos_nvme::{Error,Result,controller::Operation};
use aluminos_scheduler::{Task,Thread,JoinHandle,Exit};
use crate::{completion_event::{Event,Registration},nvme_device::NativeNvme};
fn masked<T>(f:impl FnOnce()->T)->T {crate::arch::runtime::with_local_interrupts_masked(f)}
static WRITE_REQUESTED:AtomicBool=AtomicBool::new(false);
static FAULT_REQUESTED:crate::local_lock::LocalLock<Option<aluminos_nvme::diagnostic::Fault>>=crate::local_lock::LocalLock::new(None);
pub(crate) fn capture(bytes:Option<&[u8]>)->Option<()> {
    let fault = aluminos_nvme::diagnostic::fault(bytes);
    FAULT_REQUESTED.with(|requested| *requested = fault);
    WRITE_REQUESTED.store(aluminos_nvme::diagnostic::requested(bytes)?,Ordering::Release);Some(())
}
struct Shared {stop:AtomicBool,event:Arc<Event>}
pub(crate) struct Running {shared:Arc<Shared>,task:JoinHandle}
pub(crate) fn start_all(devices:Vec<NativeNvme>,frames:&'static crate::frame_owner::Frames)->Result<Vec<Running>> {
    let mut running=Vec::new();
    running.try_reserve_exact(devices.len()).map_err(|_|Error::Resources)?;
    for device in devices {
        match start(device,frames) {
            Ok(service)=>running.push(service),
            Err(error)=>{stop_all(running)?;return Err(error);}
        }
    }
    Ok(running)
}
pub(crate) fn stop_all(running:Vec<Running>)->Result<()> {
    for service in &running {service.shared.stop.store(true,Ordering::Release);service.shared.event.notify();}
    let scheduler=crate::smp_runtime::homes().current().map_err(|_|Error::Controller)?;
    let mut failed=false;
    for mut service in running {
        let exit=scheduler.join(&mut service.task);
        crate::application_runtime::record(format_args!("NVMe service joined=1 result={}",if exit==Ok(Exit(0)){"PASS"}else{"FAIL"}));
        failed|=exit!=Ok(Exit(0));masked(||drop(service));
    }
    if failed {Err(Error::Controller)}else{Ok(())}
}
fn start(mut device:NativeNvme,frames:&'static crate::frame_owner::Frames)->Result<Running> {masked(||{
    let scheduler=crate::smp_runtime::homes().current().map_err(|_|Error::Controller)?;
    let irq=device.prepare_irq()?;
    let event=Event::new().ok_or(Error::Resources)?;
    let registration=Registration::with_event(irq.home(),irq.source(),event.clone()).ok_or(Error::Resources)?;
    let shared=Arc::new(Shared{stop:AtomicBool::new(false),event});
    let task_shared=shared.clone();
    let stack=Box::new(crate::thread_runtime::PageStack::allocate(frames,64).map_err(|_|Error::Resources)?);
    let tls=Box::new(crate::thread_runtime::ProbeTls::allocate(frames,1).map_err(|_|Error::Resources)?);
    let task=scheduler.spawn(stack,tls,Task::new(move |_|{
        crate::application_runtime::record(format_args!("NVMe service started home={} namespaces={}",
            crate::arch::runtime::current_cpu_index().unwrap_or(usize::MAX),device.namespaces.len()));
        let result=run(&mut device,&task_shared,registration.interrupt_event(),frames);
        let shutdown=masked(||device.controller.shutdown());
        let failed=result.is_err() || shutdown.is_err();
        crate::application_runtime::record(format_args!("NVMe shutdown result={:?} service={:?}",shutdown,result));
        // The route itself lives in the DMA owner and survives a failed reset.
        masked(||{drop(device);drop(registration);});
        Exit(usize::from(failed))
    })).map_err(|_|Error::Resources)?;
    Ok(Running{shared,task})
})}
fn run(device:&mut NativeNvme,shared:&Shared,interrupt:Arc<Event>,frames:&'static crate::frame_owner::Frames)->Result<()> {
    let irq_start=interrupt.snapshot();
    let mut waits=0u64;
    let mut irq_wakes=0u64;
    let mut deadline_wakes=0u64;
    // Read-only startup probe covers both capacity edges of every namespace.
    // It runs through real I/O queues and the scheduler's IRQ/deadline wait.
    let qualifies_large_read = device.controller.max_transfer_bytes()? >= 16384;
    for ns in device.namespaces.clone() {
        let sectors=ns.block_bytes()/512;
        let mut read=|sector:u64,sectors:u32|->Result<alloc::vec::Vec<u8>> {
            masked(||device.controller.submit_read(&ns,sector,sectors))?;
            loop {
                let before_irq=interrupt.snapshot();
                let epoch=shared.event.snapshot();
                if shared.stop.load(Ordering::Acquire) {return Err(Error::Busy);}
                if let Some(c)=masked(||device.controller.poll_io())? {
                    if c.status!=0 || c.namespace!=ns.id() || c.sector!=sector || c.operation!=Operation::Read
                        || c.data.len()!=sectors as usize*512 {return Err(Error::Completion);}
                    return Ok(c.data);
                }
                if masked(||device.controller.prepare_wait())? {continue;}
                let deadline=device.controller.wait_deadline()?.unwrap_or(u64::MAX);
                waits+=1;
                shared.event.wait(epoch,deadline);
                if interrupt.snapshot()!=before_irq {irq_wakes+=1;}
                else if !shared.stop.load(Ordering::Acquire) {deadline_wakes+=1;}
            }
        };
        let report=|sector:u64,data:&[u8]| {
            let hash=data.iter().fold(0xcbf29ce484222325u64,|h,&b|(h^u64::from(b)).wrapping_mul(0x100000001b3));
            crate::application_runtime::record(format_args!("NVMe read namespace={} sector={} bytes={} fnv64={hash:016x}",ns.id(),sector,data.len()));
        };
        for sector in [0,ns.sectors()-u64::from(sectors)] {
            report(sector,&read(sector,sectors)?);
        }
        // Compare a four-page list transfer with independent direct-PRP reads
        // before publishing the namespace to writers. Keep small namespaces
        // and controllers with a lower MDTS usable.
        if qualifies_large_read && ns.sectors()>=32 && 8%sectors==0 {
            let large=aluminos_nvme::diagnostic::verify_list_read(read)?;
            report(0,&large);
        }
    }
    crate::application_runtime::record(format_args!("NVMe IRQ waits={waits} irq-wakes={irq_wakes} other-wakes={deadline_wakes} notifications={}",interrupt.snapshot().wrapping_sub(irq_start)));
    let fault=FAULT_REQUESTED.with(|requested| *requested);
    if WRITE_REQUESTED.load(Ordering::Acquire) {
        if fault==Some(aluminos_nvme::diagnostic::Fault::Flush) {flush_fault_probe(device,shared,&interrupt)?;}
        write_probe(device,shared,&interrupt)?;
        block_probe(device,shared,&interrupt)?;
        retirement_probe(device,shared,frames)?;
    }
    let mut publisher=crate::nvme_storage::Publisher::new(&device.namespaces,device.controller.max_transfer_bytes()?,shared.event.clone()).map_err(block_error)?;
    crate::application_runtime::record(format_args!("NVMe namespaces published={}",device.namespaces.len()));
    let cancel_gate=if fault==Some(aluminos_nvme::diagnostic::Fault::Cancel) {Some(Event::new().ok_or(Error::Resources)?)} else {None};
    let mut consumer=if WRITE_REQUESTED.load(Ordering::Acquire) {
        Some(crate::nvme_storage::Probe::start(frames,shared.event.clone(),fault.filter(|f|*f!=aluminos_nvme::diagnostic::Fault::Flush),cancel_gate.clone()).map_err(block_error)?)
    }else{None};
    let result=(|| {
    let mut announced=false;
    let mut recovering=false;
    loop {
        let epoch=shared.event.snapshot();
        if consumer.as_ref().is_some_and(|p|p.done()) {consumer.take().unwrap().join().map_err(block_error)?;}
        if consumer.is_none() && !announced {
            crate::application_runtime::record(format_args!("NVMe probe result=PASS namespaces={}",device.namespaces.len()));announced=true;
        }
        if shared.stop.load(Ordering::Acquire) {
            return Ok(());
        }
        if let Some((namespace,work))=publisher.take() {
            let mut stats=[0;2];
            let notifications=interrupt.snapshot();
            let result=serve_request(device,shared,&interrupt,&publisher,namespace,work.request,&mut stats,cancel_gate.as_deref());
            if result.is_ok() && recovering {
                crate::application_runtime::record(format_args!("NVMe recovered I/O namespace={namespace} waits={} irq-wakes={} notifications={}",stats[0],stats[1],interrupt.snapshot().wrapping_sub(notifications)));
                recovering=false;
            }
            if result.is_err() && !shared.stop.load(Ordering::Acquire) {
                // A failed borrowed adapter fences before giving the owner
                // access back. Restore queues for independent namespace clients.
                masked(||device.controller.cancel_all())?;
                masked(||device.controller.restart_io())?;
                for ns in &device.namespaces {
                    if masked(||device.controller.namespace_info(ns.id()))?!=*ns {return Err(Error::Controller);}
                }
                recovering=true;
                crate::application_runtime::record(format_args!("NVMe recovery namespace={namespace} reset=PASS namespaces=2 replayed=0"));
            }
            if !publisher.closed(namespace) {publisher.finish(namespace,work.ticket,result).map_err(block_error)?;}
            continue;
        }
        shared.event.wait(epoch,u64::MAX);
    }
    })();
    // Closing admission wakes every client on all exits, including failed
    // recovery. Join the diagnostic consumer before retiring its service.
    let joined=retire_clients(publisher,consumer).and_then(|exit|match exit {
        None|Some(Exit(0))=>Ok(()),_=>Err(Error::Controller),
    });
    result.and(joined)
}

fn wait_completion(device:&mut NativeNvme,shared:&Shared,interrupt:&Event,stats:&mut [u64;2])->Result<aluminos_nvme::controller::IoCompletion> {
    loop {
        let before=interrupt.snapshot();
        let epoch=shared.event.snapshot();
        if shared.stop.load(Ordering::Acquire) {return Err(Error::Busy);}
        if let Some(c)=masked(||device.controller.poll_io())? {return Ok(c);}
        if masked(||device.controller.prepare_wait())? {continue;}
        let deadline=device.controller.wait_deadline()?.unwrap_or(u64::MAX);
        stats[0]+=1;shared.event.wait(epoch,deadline);
        if before!=interrupt.snapshot() {stats[1]+=1;}
    }
}
fn drain_batch(device:&mut NativeNvme,shared:&Shared,interrupt:&Event,stats:&mut [u64;2],operation:Operation,cycle:u8)->Result<()> {
    use aluminos_nvme::diagnostic as d;
    let mut seen=0u8;
    for _ in 0..4 {
        let c=wait_completion(device,shared,interrupt,stats)?;
        let namespace=match c.namespace {1=>0,9=>1,_=>return Err(Error::Completion)};
        let slot=match c.sector {128=>0,144=>1,_=>return Err(Error::Completion)};
        let bit=1<<(namespace*2+slot);
        if c.status!=0 || c.operation!=operation || c.bytes!=d::BYTES || seen&bit!=0 {return Err(Error::Completion);}
        if operation==Operation::Read && !d::verify(c.namespace,cycle,slot,&c.data) {return Err(Error::Completion);}
        seen|=bit;
    }
    if seen!=15 {return Err(Error::Completion);}Ok(())
}
fn write_probe(device:&mut NativeNvme,shared:&Shared,interrupt:&Event)->Result<()> {
    use aluminos_nvme::diagnostic as d;
    let identify=masked(||device.controller.identify_controller())?;
    d::admit(&identify[4..24],&device.namespaces)?;
    let irq_start=interrupt.snapshot();
    let mut stats=[0;2];let mut data=alloc::vec![0;d::BYTES];
    for cycle in 0..d::CYCLES {
        for ns in &device.namespaces {for slot in 0..2 {
            d::fill(ns.id(),cycle,slot,&mut data);
            masked(||device.controller.submit_write(ns,d::sector(slot),&data))?;
            data.fill(0xee); // Admission must copy caller bytes before returning.
        }}
        if device.controller.pending_io()!=4 || masked(||device.controller.submit_flush(&device.namespaces[0]))!=Err(Error::Busy) {
            return Err(Error::Completion);
        }
        drain_batch(device,shared,interrupt,&mut stats,Operation::Write,cycle)?;
        for index in 0..device.namespaces.len() {
            let ns=device.namespaces[index];masked(||device.controller.submit_flush(&ns))?;
            let c=wait_completion(device,shared,interrupt,&mut stats)?;
            if c.namespace!=ns.id() || c.operation!=Operation::Flush || c.status!=0 {return Err(Error::Completion);}
        }
        for ns in device.namespaces.iter().rev() {for slot in (0..2).rev() {
            masked(||device.controller.submit_read(ns,d::sector(slot),16))?;
        }}
        drain_batch(device,shared,interrupt,&mut stats,Operation::Read,cycle)?;
    }
    crate::application_runtime::record(format_args!("NVMe write result=PASS cycles={} writes={} reads={} flushes={} depth=4 waits={} irq-wakes={} notifications={}",
        d::CYCLES,u32::from(d::CYCLES)*4,u32::from(d::CYCLES)*4,u32::from(d::CYCLES)*2,stats[0],stats[1],interrupt.snapshot().wrapping_sub(irq_start)));
    Ok(())
}

fn block_error(error:aluminos_block::Error)->Error {
    match error {
        aluminos_block::Error::Timeout=>Error::Timeout,aluminos_block::Error::Busy=>Error::Busy,
        aluminos_block::Error::Bounds=>Error::Bounds,aluminos_block::Error::ReadOnly=>Error::ReadOnly,
        aluminos_block::Error::Unsupported=>Error::Unsupported,aluminos_block::Error::Resources=>Error::Resources,
        aluminos_block::Error::Device=>Error::Controller,
    }
}
fn wait_block(disk:&mut aluminos_nvme::block::Device<'_,crate::nvme_device::NativeBus>,shared:&Shared,interrupt:&Event,stats:&mut [u64;2],client:Option<(&crate::nvme_storage::Publisher,u32)>)->Result<aluminos_block::Completion> {
    use aluminos_block::BlockDevice;
    loop {
        let before=interrupt.snapshot();
        let epoch=shared.event.snapshot();
        if shared.stop.load(Ordering::Acquire) || client.is_some_and(|(p,id)|p.closed(id)) {return Err(Error::Busy);}
        if let Some(c)=masked(||disk.poll()).map_err(block_error)? {return Ok(c);}
        if masked(||disk.prepare_wait()).map_err(block_error)? {continue;}
        let deadline=disk.wait_deadline().map_err(block_error)?.unwrap_or(u64::MAX);
        stats[0]+=1;shared.event.wait(epoch,deadline);
        if interrupt.snapshot()!=before {stats[1]+=1;}
    }
}
fn block_probe(device:&mut NativeNvme,shared:&Shared,interrupt:&Event)->Result<()> {
    use aluminos_block::{BlockDevice,Completion};
    let irq_start=interrupt.snapshot();
    let mut stats=[0;2];
    for nsid in [1,9] {
        let mut disk=masked(||aluminos_nvme::block::Device::borrow(&mut device.controller,nsid)).map_err(block_error)?;
        for offset in 0..8u64 {
            let sector=256+offset*32+offset;
            for count in 1..=9u32 {
                let mut payload=alloc::vec![0;count as usize*512];
                for (i,b) in payload.iter_mut().enumerate() {*b=((nsid as usize*17+offset as usize*31+count as usize*7+i)%251) as u8;}
                masked(||disk.try_write(sector,&payload)).map_err(block_error)?;
                if masked(||disk.try_flush())!=Err(aluminos_block::Error::Busy) {return Err(Error::Completion);}
                // Caller storage may be reused immediately after admission.
                payload.fill(0xee);
                if wait_block(&mut disk,shared,interrupt,&mut stats,None)?!=(Completion::Write{sector,sectors:count}) {return Err(Error::Completion);}
                masked(||disk.try_read(sector,count)).map_err(block_error)?;
                let Completion::Read{sector:original,data}=wait_block(&mut disk,shared,interrupt,&mut stats,None)? else{return Err(Error::Completion)};
                if original!=sector || data.len()!=count as usize*512 || !data.iter().enumerate().all(|(i,&b)|
                    b==((nsid as usize*17+offset as usize*31+count as usize*7+i)%251) as u8) {return Err(Error::Completion);}
            }
            masked(||disk.try_flush()).map_err(block_error)?;
            if wait_block(&mut disk,shared,interrupt,&mut stats,None)?!=Completion::Flush {return Err(Error::Completion);}
        }
        // A finished borrowed client leaves the same controller available to
        // the next namespace client without resetting queues or IRQ routing.
        masked(||drop(disk));
    }
    crate::application_runtime::record(format_args!("NVMe block result=PASS namespaces=2 writes=144 reads=144 flushes=16 offsets=8 lengths=9 waits={} irq-wakes={} notifications={}",stats[0],stats[1],interrupt.snapshot().wrapping_sub(irq_start)));
    Ok(())
}

fn serve_request(device:&mut NativeNvme,shared:&Shared,interrupt:&Event,publisher:&crate::nvme_storage::Publisher,namespace:u32,request:aluminos_nvme::channel::Request,stats:&mut [u64;2],cancel_gate:Option<&Event>)->core::result::Result<aluminos_block::Completion,aluminos_block::Error> {
    use aluminos_block::BlockDevice;
    use aluminos_nvme::channel::Request;
    let cancellation=namespace==1 && matches!(&request,Request::Read{sector:1024,sectors:1}) && cancel_gate.is_some();
    let ns = device.namespaces.iter().copied().find(|n| n.id() == namespace).ok_or(aluminos_block::Error::Unsupported)?;
    let mut disk=masked(||aluminos_nvme::block::Device::borrow_admitted(&mut device.controller, ns))?;
    let admitted=masked(||match request {
        Request::Read{sector,sectors}=>disk.try_read(sector,sectors),
        Request::Write{sector,data}=>disk.try_write(sector,&data),Request::Flush=>disk.try_flush(),
    });
    if let Err(error)=admitted {masked(||drop(disk));return Err(error);}
    if cancellation {
        // Test barrier only: admission has published the SQ doorbell. Leave the
        // owned request unacquired while the independent task drops its client.
        let result=(|| {
            use aluminos_acpi::host::Host;
            let host=crate::application_runtime::services().ok_or(aluminos_block::Error::Device)?.host;
            let deadline=host.now_ns().saturating_add(1_000_000_000);
            crate::application_runtime::record(format_args!("NVMe cancellation admitted=1 acquired=0"));
            cancel_gate.unwrap().notify();
            loop {
                let epoch=shared.event.snapshot();
                if publisher.closed(namespace) || shared.stop.load(Ordering::Acquire) {break;}
                if host.now_ns()>=deadline {return Err(aluminos_block::Error::Timeout);}
                shared.event.wait(epoch,deadline);
            }
            Ok(())
        })();
        if let Err(error)=result {masked(||drop(disk));return Err(error);}
    }
    let result=wait_block(&mut disk,shared,interrupt,stats,Some((publisher,namespace)))
        .map_err(|e|match e {Error::Timeout=>aluminos_block::Error::Timeout,_=>aluminos_block::Error::Device});
    masked(||drop(disk));result
}

// Flush failure does not roll back an already completed write. Exercise the
// common adapter before the normal workload so blkdebug can fail its first flush.
fn flush_fault_probe(device:&mut NativeNvme,shared:&Shared,interrupt:&Event)->Result<()> {
    use aluminos_block::{BlockDevice,Completion};
    let identify=masked(||device.controller.identify_controller())?;
    aluminos_nvme::diagnostic::admit(&identify[4..24],&device.namespaces)?;
    let mut disk=masked(||aluminos_nvme::block::Device::borrow(&mut device.controller,1)).map_err(block_error)?;
    let result=(|| {
        masked(||disk.try_write(1024,&[0xa7;512])).map_err(block_error)?;
        if wait_block(&mut disk,shared,interrupt,&mut [0;2],None)?!=(Completion::Write{sector:1024,sectors:1}) {return Err(Error::Completion);}
        masked(||disk.try_flush()).map_err(block_error)?;
        if wait_block(&mut disk,shared,interrupt,&mut [0;2],None)!=Err(Error::Controller) {return Err(Error::Completion);}
        Ok(())
    })();
    masked(||drop(disk));result?;
    masked(||device.controller.cancel_all())?;
    masked(||device.controller.restart_io())?;
    for ns in &device.namespaces {
        if masked(||device.controller.namespace_info(ns.id()))?!=*ns {return Err(Error::Controller);}
    }
    crate::application_runtime::record(format_args!("NVMe flush fault result=PASS errors=1 reset=PASS"));
    let before=interrupt.snapshot();let mut stats=[0;2];
    let mut disk=masked(||aluminos_nvme::block::Device::borrow(&mut device.controller,9)).map_err(block_error)?;
    let result=(|| {
        masked(||disk.try_read(1024,8)).map_err(block_error)?;
        let Completion::Read{sector,data}=wait_block(&mut disk,shared,interrupt,&mut stats,None)? else {return Err(Error::Completion)};
        if sector!=1024 || data.len()!=4096 || !data.iter().enumerate().all(|(i,&b)|b==((9*17+(1024+i/512)*13+i%512)%251) as u8) {return Err(Error::Completion);}
        masked(||disk.try_flush()).map_err(block_error)?;
        if wait_block(&mut disk,shared,interrupt,&mut stats,None)?!=Completion::Flush {return Err(Error::Completion);}
        Ok(())
    })();
    masked(||drop(disk));result?;
    crate::application_runtime::record(format_args!("NVMe recovered I/O namespace=9 waits={} irq-wakes={} notifications={}",stats[0],stats[1],interrupt.snapshot().wrapping_sub(before)));
    Ok(())
}

fn retire_clients(publisher:crate::nvme_storage::Publisher,consumer:Option<crate::nvme_storage::Probe>)->Result<Option<Exit>> {
    drop(publisher);
    consumer.map(|probe|probe.join_exit().map_err(block_error)).transpose()
}
fn retirement_probe(device:&mut NativeNvme,shared:&Shared,frames:&'static crate::frame_owner::Frames)->Result<()> {
    use aluminos_acpi::host::Host;
    use crate::nvme_storage::{Publisher,Probe};
    let mut publisher=Publisher::new(&device.namespaces,device.controller.max_transfer_bytes()?,shared.event.clone()).map_err(block_error)?;
    let descriptors=crate::nvme_storage::list().map_err(block_error)?;
    if descriptors.len()!=2 {return Err(Error::Completion);}
    let key=descriptors[0].key;
    let host=crate::application_runtime::services().ok_or(Error::Controller)?.host;
    let consumer=Probe::waiting_client(frames,shared.event.clone(),key).map_err(block_error)?;
    let deadline=host.now_ns().saturating_add(1_000_000_000);
    let taken=loop {
        let epoch=shared.event.snapshot();
        if let Some((_,work))=publisher.take() {drop(work);break true;}
        if consumer.done() || host.now_ns()>=deadline {break false;}
        shared.event.wait(epoch,deadline);
    };
    // This is the same close-before-join path as a failed service loop. A real
    // joined Exit(1), not a join error, proves the blocked client was awakened.
    let exit=retire_clients(publisher,Some(consumer))?;
    if !taken || exit!=Some(Exit(1)) || !crate::nvme_storage::list().map_err(block_error)?.is_empty() {return Err(Error::Completion);}
    if !matches!(crate::nvme_storage::claim(key),Err(aluminos_block::Error::Device)) {return Err(Error::Completion);}
    crate::application_runtime::record(format_args!("NVMe retirement result=PASS pending=1 joined-exit=1 stale-claims=0 namespaces=0"));
    Ok(())
}
