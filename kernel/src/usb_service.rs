//! Application-independent USB owner on the PCI capability's admitted home.
//! Only CPU-owned reports, commands and disk channels cross the service boundary.
#![forbid(unsafe_code)]
use alloc::{boxed::Box,collections::VecDeque,sync::Arc,vec::Vec};
use core::sync::atomic::{AtomicBool,Ordering};
use aluminos_input::{Capabilities,Event,InputSink,InputSource,Led};
use aluminos_scheduler::{Task,Thread,JoinHandle,Exit};
use aluminos_usb::{Error,storage_directory::Owner,input_queue::Queue};
use crate::{completion_event::{self,Registration},usb_device::NativeUsb,usb_storage::RequestWake,usb_storage_probe::Clients};
fn masked<T>(f:impl FnOnce()->T)->T{crate::arch::runtime::with_local_interrupts_masked(f)}
pub(crate) enum Command {Led(Led,bool),Timeout,Reconnect,WriteWatch,Watch,Clients(Clients)}
struct State {capabilities:Capabilities,input:Queue,commands:VecDeque<Command>,failed:bool}
struct Shared {state:crate::local_lock::LocalLock<State>,event:Arc<completion_event::Event>,stop:AtomicBool,notify:Option<Arc<dyn RequestWake>>}
impl RequestWake for Shared {fn request(&self){self.event.notify();}}
pub(crate) struct Proxy {shared:Arc<Shared>,owner:Owner,irq:crate::arch::smp::ServiceIrq}
pub(crate) struct Running {shared:Arc<Shared>,task:JoinHandle}
impl Proxy {
    pub(crate) fn command(&self,command:Command)->Result<(),aluminos_input::Error>{
        self.shared.state.with(|state| {
            if state.failed || self.shared.stop.load(Ordering::Acquire) { return Err(aluminos_input::Error::Device) }
            if state.commands.len() == 64 { return Err(aluminos_input::Error::Busy) }
            state.commands.try_reserve(1).map_err(|_| aluminos_input::Error::Busy)?;
            state.commands.push_back(command);
            Ok(())
        })?;
        self.shared.event.notify();
        Ok(())
    }
    pub(crate) fn clients(&self, clients: &mut Clients) -> Result<(), aluminos_input::Error> {
        let count = clients.iter().filter(|client| client.0.owner == self.owner).count();
        if count == 0 { return Ok(()) }
        let mut mine = Vec::new();
        mine.try_reserve_exact(count).map_err(|_| aluminos_input::Error::Busy)?;
        let mut index = 0;
        while index < clients.len() {
            if clients[index].0.owner == self.owner { mine.push(clients.remove(index)); }
            else { index += 1; }
        }
        self.command(Command::Clients(mine))
    }
    pub(crate) fn irq(&self)->crate::arch::smp::ServiceIrq{self.irq}
    pub(crate) fn ready(&self)->Result<bool,aluminos_virtio::Error>{self.shared.state.with(|s|{
        if s.failed {Err(aluminos_virtio::Error::Backend)}else{Ok(s.input.ready())}
    })}
    pub(crate) fn stopped(&self)->Result<(),Error>{
        if !self.shared.stop.load(Ordering::Acquire){return Err(Error::Busy);}
        if self.shared.state.with(|s|s.failed){return Err(Error::Controller);}Ok(())
    }
}
impl InputSource for Proxy {
    fn capabilities(&self)->Capabilities{self.shared.state.with(|s|s.capabilities)}
    fn poll(&mut self,budget:usize,sink:&mut dyn InputSink)->Result<usize,aluminos_input::Error>{
        for count in 0..budget {
            let report = self.shared.state.with(|s| {
                if s.failed { Err(aluminos_input::Error::Device) } else { Ok(s.input.pop()) }
            })?;
            let Some(report) = report else { return Ok(count) };
            report.deliver(sink);
        }
        Ok(budget)
    }
    fn set_led(&mut self,led:Led,enabled:bool)->Result<(),aluminos_input::Error>{self.command(Command::Led(led,enabled))}
}
impl Running {
    /// Must run before runtime/foreign-thread retirement; join without locks.
    pub(crate) fn stop(mut self)->Result<(),Error>{
        self.shared.stop.store(true,Ordering::Release);self.shared.event.notify();
        let exit=crate::smp_runtime::homes().current().map_err(|_|Error::Backend)?.join(&mut self.task).map_err(|_|Error::Backend)?;
        crate::application_runtime::record(format_args!("USB service joined=1 result={}",if exit==Exit(0){"PASS"}else{"FAIL"}));
        masked(||drop(self));if exit==Exit(0){Ok(())}else{Err(Error::Controller)}
    }
}
pub(crate) fn start(mut device:Box<NativeUsb>,frames:&'static crate::frame_owner::Frames,notify:Option<Arc<dyn RequestWake>>)->Result<(Proxy,Running),Error>{masked(||{
    let scheduler=crate::smp_runtime::homes().current().map_err(|_|Error::Backend)?;
    // PCI/DMA capabilities are !Send. A local scheduler Task preserves their
    // home; no unsafe Send shim or foreign pthread transfers that authority.
    if device.irq().is_none(){device.prepare_irq(None)?;}
    let irq=device.irq().ok_or(Error::Backend)?;
    let event=completion_event::Event::new().ok_or(Error::Backend)?;
    let registration=Registration::with_event(irq.home(),irq.source(),event.clone()).ok_or(Error::Backend)?;
    let shared=Arc::new(Shared{state:crate::local_lock::LocalLock::new(State{capabilities:device.capabilities(),input:Queue::default(),commands:VecDeque::new(),failed:false}),event,stop:AtomicBool::new(false),notify});
    device.publish_storage(shared.clone())?;
    let owner=device.storage_owner().ok_or(Error::Backend)?;
    let proxy=Proxy{shared:shared.clone(),owner,irq};
    let stack=Box::new(crate::thread_runtime::PageStack::allocate(frames,64).map_err(|_|Error::Backend)?);
    let tls=Box::new(crate::thread_runtime::ProbeTls::allocate(frames,1).map_err(|_|Error::Backend)?);
    let task_shared=shared.clone();
    let task=scheduler.spawn(stack,tls,Task::new(move |thread|{
        crate::application_runtime::record(format_args!("USB service started home={}",crate::arch::runtime::current_cpu_index().unwrap_or(usize::MAX)));
        let result=run(&mut device,&task_shared,thread);
        let shutdown=device.shutdown();
        let failed=result.is_err() || shutdown.is_err();
        task_shared.state.with(|state|{state.failed=failed;state.input.close();state.commands.clear();});
        if let Some(notify)=&task_shared.notify{notify.request();}
        // Device authority and IRQ registration are retired on this home only.
        masked(||{drop(device);drop(registration);drop(task_shared);});
        Exit(if failed{1}else{0})
    })).map_err(|_|Error::Backend)?;
    Ok((proxy,Running{shared,task}))
})}
fn run(device:&mut NativeUsb,shared:&Shared,thread:&dyn Thread)->Result<(),Error>{
    struct Sink<'a> { shared: &'a Shared, published: bool }
    impl InputSink for Sink<'_>{fn batch(&mut self,events:&[Event]){
        if events.is_empty() { return; }
        self.shared.state.with(|s|s.input.push(events));
        self.published = true;
    }
    fn batch_at(&mut self,events:&[Event],ns:u64) {
        if events.is_empty() {return;}
        self.shared.state.with(|s|s.input.push_observed(events,Some(ns)));
        self.published=true;
    }}
    loop {
        let epoch=shared.event.snapshot();
        if shared.stop.load(Ordering::Acquire){return Ok(());}
        masked(||{
        let commands=shared.state.with(|s|core::mem::take(&mut s.commands));
        for command in commands {
            match command {
                Command::Led(led,on)=>{match device.set_led(led,on){Ok(())|Err(aluminos_input::Error::Unsupported)=>{},Err(_)=>return Err(Error::Controller)}},
                Command::Timeout=>device.storage_timeout_probe(),Command::Reconnect=>device.storage_reconnect(),
                Command::WriteWatch=>device.storage_write_watch(),Command::Watch=>device.storage_watch(),
                Command::Clients(mut clients)=>{device.storage_consumer_finished(&mut clients);masked(||drop(clients));},
            }
        }
        Ok(())
        })?;
        let mut sink = Sink { shared, published: false };
        device.poll(256,&mut sink).map_err(|_|Error::Controller)?;
        // Wake the UI only after the controller released its IRQ mask.
        if sink.published {
            if let Some(notify) = &shared.notify { notify.request(); }
        }
        let capabilities = device.capabilities();
        shared.state.with(|s|s.capabilities=capabilities);
        if device.prepare_wait()? {thread.yield_now();continue;}
        shared.event.wait(epoch,device.wait_deadline()?);
    }
}
