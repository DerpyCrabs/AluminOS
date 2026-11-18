//! xHCI uses the shared native PCI owner, DMA domain and MSI-X routing.
//! DeviceBuffer remains permanently retained, including all failed candidates.
use alloc::boxed::Box;
use core::mem::ManuallyDrop;
use aluminos_acpi::host::Host;
use aluminos_input::{Capabilities,Event,InputSink,InputSource,Led};
use aluminos_usb::{Error,Result,controller::{Bus,Controller,MEMORY_BYTES}};
use aluminos_virtio::{Transport,Width};
use crate::{acpi_host::BootstrapHost,virtio_device::{Backend,Mask},dma::DeviceBuffer};
static NETWORK_SELECTION:core::sync::atomic::AtomicU8=core::sync::atomic::AtomicU8::new(0);
pub(crate) fn capture_network_selection(bytes:Option<&[u8]>)->Option<()> {
    use aluminos_usb::ethernet::Selection;
    let selection=match bytes{None=>Selection::Auto,Some(bytes)=>Selection::parse(bytes).ok()?};
    NETWORK_SELECTION.store(match selection{Selection::Auto=>0,Selection::Cdc=>1,Selection::Rndis=>2},core::sync::atomic::Ordering::Release);Some(())
}
fn backend(_:impl core::fmt::Debug)->Error {Error::Backend}
/// Host validators consume these acknowledgements. The emergency diagnostic
/// sink may drop a record under console contention, so use ordinary serialized
/// output after the hardware operation has completed.
fn record(args:core::fmt::Arguments<'_>) {
    crate::application_runtime::output(alloc::format!("AluminOS: {args}\n").as_bytes());
}
pub(crate) struct NativeBus {
    host:&'static BootstrapHost,
    backend:Backend,
    memory:ManuallyDrop<DeviceBuffer<'static,'static,'static,'static>>,
}
impl Bus for NativeBus {
    fn base(&self)->u64 {self.memory.address().get()}
    fn read_reg(&mut self,offset:usize)->Result<u32> {self.backend.bar_read(0,offset as u64,Width::U32).map(|v|v as u32).map_err(|_|Error::Adapter("read",offset))}
    fn write_reg(&mut self,offset:usize,value:u32)->Result<()> {self.backend.bar_write(0,offset as u64,Width::U32,u64::from(value)).map_err(|_|Error::Adapter("register-write",offset))}
    fn read_word(&mut self,offset:usize)->Result<u32> {
        // SAFETY: the protocol reads bounded, aligned coherent fields. Event
        // payloads are read only after their cycle bit and DMA acquire.
        crate::virtio_device::queue_read(offset,Width::U32,self.memory.len(),|o|unsafe{self.memory.read_u16(o)}.map_err(|_|aluminos_virtio::Error::Backend)).map(|v|v as u32).map_err(|_|Error::Adapter("read",offset))
    }
    fn write_word(&mut self,offset:usize,value:u32)->Result<()> {
        // SAFETY: only CPU-owned contexts/TRBs are written; cycle publication
        // hands ring entries to hardware after all other fields are complete.
        crate::virtio_device::queue_write(offset,Width::U32,self.memory.len(),u64::from(value),|o,v|unsafe{self.memory.write_u16(o,v)}.map_err(|_|aluminos_virtio::Error::Backend)).map_err(backend)
    }
    fn read_bytes(&mut self,offset:usize,output:&mut[u8])->Result<()> {
        // USB descriptors have byte lengths (e.g. 9 and 18), unlike virtio's
        // word-aligned bulk payload API. The entire dedicated scratch/report
        // buffer is CPU-owned after completion, including the final halfword.
        for (i,chunk) in output.chunks_mut(2).enumerate() {
            // SAFETY: completion returned this aligned buffer to the driver;
            // DeviceBuffer checks the complete halfword against retained pages.
            let word=unsafe{self.memory.read_u16(offset+i*2)}.map_err(|_|Error::Adapter("payload-read",offset))?;
            chunk.copy_from_slice(&word.to_le_bytes()[..chunk.len()]);
        }
        Ok(())
    }
    fn write_bytes(&mut self,offset:usize,input:&[u8])->Result<()> {
        // SAFETY: initialization or a completed Disable Slot precedes reuse.
        if input.len()%4==0 {
            return unsafe{self.memory.write_owned_payload(offset,input)}.map_err(|_|Error::Adapter("payload-write",offset));
        }
        // Control OUT reports may contain a single byte. The aligned scratch
        // buffer is CPU-owned here; preserve a trailing neighbouring byte.
        for (i,chunk) in input.chunks(2).enumerate() {
            let at=offset+i*2;
            let high=if chunk.len()==2 {chunk[1]} else {
                // SAFETY: the complete scratch halfword is retained and owned.
                (unsafe{self.memory.read_u16(at)}.map_err(backend)?>>8) as u8
            };
            // SAFETY: checked, aligned halfword of the CPU-owned scratch area.
            unsafe{self.memory.write_u16(at,u16::from_le_bytes([chunk[0],high]))}.map_err(backend)?;
        }
        Ok(())
    }
    fn acquire(&mut self) {crate::arch::dma::acquire();}
    fn publish(&mut self) {self.memory.before_doorbell();}
    fn now_ns(&self)->u64 {self.host.now_ns()}
    fn bulk_recovered(&mut self,slot:u8,endpoint:u8) {record(format_args!("USB bulk recovery slot={slot} endpoint={endpoint} dma=quiesced"));}
    fn storage_recovered(&mut self,device:aluminos_usb::controller::DeviceId,protocol:&'static str) {record(format_args!("USB {protocol} recovery device={device:?} completed"));}
    fn bulk_waiting(&mut self,slot:u8,endpoint:u8,bytes:usize) {record(format_args!("USB bulk pending slot={slot} endpoint={endpoint} bytes={bytes}"));}
    fn hid_report_rejected(&mut self,slot:u8,endpoint:u8,completion:u8,bytes:&[u8]) {record(format_args!("USB HID rejected slot={slot} endpoint={endpoint} completion={completion} bytes={bytes:02x?}"));}
    fn storage_cancelled(&mut self,id:aluminos_usb::controller::DeviceId) {record(format_args!("USB storage request cancelled device={id:?}"));}
}
pub(crate) struct NativeUsb {
    host:&'static BootstrapHost,
    controller:Box<Controller<NativeBus>>,
    storage:aluminos_usb::storage_service::Storage,
    diagnostic:Option<aluminos_usb::storage_diagnostic::Run>,
    #[cfg(feature="native-smp")] publisher:Option<crate::usb_storage::Publisher>,
    #[cfg(feature="native-smp")] network:Option<(aluminos_usb::ethernet::service::Service,crate::usb_network::Publisher)>,
    #[cfg(feature="native-smp")] audio:Option<(aluminos_usb::audio::service::Service,crate::usb_audio::Publisher)>,
    watching:bool,writing:bool,recovering:bool,
    reconnecting:bool,
    #[cfg(feature="test-smp-host")]
    source:Option<crate::arch::irq_boot::ServiceSource>,
    #[cfg(feature="test-smp-host")]
    route:Option<crate::arch::irq_boot::ServiceRoute>,
    last_counts:(u64,u64),
    last_pen:Option<(u16,bool)>,
}
pub(crate) fn initialize(host:&'static BootstrapHost,mut transport:Backend)->Result<NativeUsb> {
    let _mask=Mask::new(host);
    #[cfg(feature="test-smp-host")]
    let source=Some(transport.service_source().map_err(|_|Error::Adapter("irq-source",0))?);
    let memory=ManuallyDrop::new(transport.allocate_dma(MEMORY_BYTES).map_err(|_|Error::Adapter("allocation",MEMORY_BYTES))?);
    transport.enable_dma().map_err(|_|Error::Adapter("bus-master",0))?;
    let selection=match NETWORK_SELECTION.load(core::sync::atomic::Ordering::Acquire){1=>aluminos_usb::ethernet::Selection::Cdc,2=>aluminos_usb::ethernet::Selection::Rndis,_=>aluminos_usb::ethernet::Selection::Auto};
    let mut controller=Box::new(Controller::initialize_with_network(NativeBus{host,backend:transport,memory},selection)?);
    let mut storage=aluminos_usb::storage_service::Storage::default();storage.refresh(&mut controller)?;
    let last_counts=controller.counts();
    Ok(NativeUsb{host,controller,storage,diagnostic:None,#[cfg(feature="native-smp")]publisher:None,#[cfg(feature="native-smp")]network:None,#[cfg(feature="native-smp")]audio:None,watching:false,writing:false,recovering:false,reconnecting:false,#[cfg(feature="test-smp-host")]source,#[cfg(feature="test-smp-host")]route:None,last_counts,last_pen:None})
}
impl NativeUsb {
    pub(crate) fn has_ethernet(&self) -> bool { !self.controller.ethernet_devices().is_empty() }
    #[cfg(feature="native-smp")]
    pub(crate) fn storage_owner(&self)->Option<aluminos_usb::storage_directory::Owner> {self.publisher.as_ref().map(|p|p.owner())}
    #[cfg(feature="native-smp")]
    pub(crate) fn publish_storage(&mut self,wake:alloc::sync::Arc<dyn crate::usb_storage::RequestWake>)->Result<()> {
        if self.publisher.is_some(){return Err(Error::Busy);}
        let network_publisher=crate::usb_network::Publisher::new(wake.clone(),!self.controller.ethernet_devices().is_empty()).map_err(|_|Error::Backend)?;
        self.network=Some((aluminos_usb::ethernet::service::Service::new(network_publisher.notifier()),network_publisher));
        let audio_publisher=crate::usb_audio::Publisher::new(wake.clone()).map_err(|_|Error::Backend)?;
        self.audio=Some((aluminos_usb::audio::service::Service::new(audio_publisher.notifier()),audio_publisher));
        self.publisher=Some(crate::usb_storage::Publisher::new(wake).map_err(|_|Error::Backend)?);
        self.refresh_publication()?;record(format_args!("USB storage directory ready"));Ok(())
    }
    #[cfg(feature="native-smp")]
    fn refresh_publication(&mut self)->Result<()> {
        if let Some(p)=self.publisher.as_ref() {
            let ids:alloc::vec::Vec<_>=self.controller.storage_devices().iter().map(|d|d.id).chain(self.controller.uas_devices().iter().map(|d|d.id)).collect();
            let clients=self.storage.take_clients();
            for (id,lun,_) in &clients {record(format_args!("USB storage client published device={id:?} lun={lun}"));}
            p.refresh(&ids,clients).map_err(|_|Error::Backend)?;
        }
        Ok(())
    }
    pub(crate) fn storage_timeout_probe(&mut self) {
        let _mask=Mask::new(self.host);
        // Commands are broadcast to USB owners; only the owner retaining the
        // selected diagnostic participates, including after physical removal.
        let Some(diagnostic)=self.diagnostic.as_mut() else{return;};
        match diagnostic.timeout_probe() {
            Ok(verify)=>{self.watching=false;self.reconnecting=false;self.recovering=true;record(format_args!("USB storage timeout-probe started verify={verify}"));},
            Err(e)=>record(format_args!("USB storage timeout-probe rejected error={e:?}")),
        }
    }
    pub(crate) fn storage_reconnect(&mut self) {
        let _mask=Mask::new(self.host);
        let Some(diagnostic)=self.diagnostic.as_mut() else{return;};
        let result=diagnostic.retired();
        if let Err(e)=result {record(format_args!("USB storage reconnect rejected error={e:?}"));return;}
        match aluminos_usb::storage_diagnostic::Run::saved(self.take_storage()) {
            Ok(run)=>{self.diagnostic=Some(run);self.watching=false;self.writing=false;self.recovering=false;self.reconnecting=true;record(format_args!("USB storage reconnect started old-clients=retired"));},
            Err(e)=>record(format_args!("USB storage reconnect result=FAIL error={e:?}")),
        }
    }

    pub(crate) fn storage_write_watch(&mut self) {
        let _mask=Mask::new(self.host);
        if self.watching{return;}
        let Some(diagnostic)=self.diagnostic.as_mut() else{return;};
        match diagnostic.write_watch() {
            Ok(())=>{self.watching=true;self.writing=true;record(format_args!("USB storage write-watch started"));},
            Err(e)=>record(format_args!("USB storage write-watch rejected error={e:?}")),
        }
    }
    pub(crate) fn storage_watch(&mut self) {
        let _mask=Mask::new(self.host);
        if self.watching{return;}
        let Some(diagnostic)=self.diagnostic.as_mut() else{return;};
        match diagnostic.watch() {
            Ok(())=>{self.watching=true;self.writing=false;record(format_args!("USB storage read-watch started"));},
            Err(e)=>record(format_args!("USB storage read-watch rejected error={e:?}")),
        }
    }

    pub(crate) fn storage_diagnostic(&mut self) {
        let _mask=Mask::new(self.host);
        if self.diagnostic.is_some(){return;}
        let clients=self.take_storage();
        if clients.is_empty(){return;}
        match aluminos_usb::storage_diagnostic::Run::start(clients) {
            Ok(run)=>{self.diagnostic=Some(run);record(format_args!("USB storage diagnostic started"));},
            Err(e)=>record(format_args!("USB storage diagnostic result=FAIL error={e:?}")),
        }
    }
    #[cfg(feature="native-smp")]
    pub(crate) fn storage_consumer_finished(&mut self,clients:&mut crate::usb_storage_probe::Clients) {
        let Some(publisher)=self.publisher.as_ref() else{return;};
        if self.diagnostic.is_some(){return;}
        let mut mine=alloc::vec::Vec::new();let mut index=0;
        while index<clients.len() {
            if publisher.owns(clients[index].0) {
                let (key,client)=clients.remove(index);mine.push((key.device,key.lun,client));
            }else{index+=1;}
        }
        if mine.is_empty(){return;}
        match aluminos_usb::storage_diagnostic::Run::start(mine) {
            Ok(run)=>{self.diagnostic=Some(run);record(format_args!("USB storage diagnostic started"));},
            Err(e)=>record(format_args!("USB storage diagnostic result=FAIL error={e:?}")),
        }
    }
    pub(crate) fn take_storage(&mut self)->alloc::vec::Vec<(aluminos_usb::controller::DeviceId,u8,aluminos_usb::storage_service::Client)> {
        #[cfg(feature="native-smp")]
        if let Some(p)=self.publisher.as_ref(){return p.claim_available();}
        self.storage.take_clients()
    }
    #[cfg(feature="test-smp-host")]
    pub(crate) fn prepare_irq(&mut self, first: Option<(crate::arch::smp::ServiceDestination, &'static crate::frame_owner::Frames)>)->Result<(usize,u32)> {
        use aluminos_virtio::InterruptSetup;
        let _mask=Mask::new(self.host);
        let source=self.source.take().ok_or(Error::Controller)?;
        let route=match first { Some((dest,frames)) => crate::arch::irq_boot::prepare_service_irq(self.host,source,dest,frames), None => crate::arch::irq_boot::add_service_irq(self.host,source) }.map_err(backend)?;
        let vector=self.controller.bus_mut().backend.prepare_interrupts(&route).map_err(backend)?;
        if vector!=0{return Err(Error::Unsupported);}
        self.controller.bus_mut().backend.activate_interrupts().map_err(backend)?;
        self.controller.enable_interrupts()?;
        let identity=(route.notification.home(),route.notification.id());self.route=Some(route);Ok(identity)
    }
    #[cfg(feature="test-smp-host")]
    pub(crate) fn irq(&self)->Option<crate::arch::smp::ServiceIrq> {self.route.as_ref().map(|r|r.notification)}
    #[cfg(feature="test-smp-host")]
    pub(crate) fn prepare_wait(&mut self)->Result<bool> {let _mask=Mask::new(self.host);Ok(self.storage.ready() || {#[cfg(feature="native-smp")]{self.network.as_ref().is_some_and(|(s,_)|s.ready()) || self.audio.as_ref().is_some_and(|(s,_)|s.ready())}#[cfg(not(feature="native-smp"))]{false}} || self.controller.prepare_wait()?)}
    #[cfg(feature="native-smp")]
    pub(crate) fn wait_deadline(&mut self)->Result<u64>{
        let _mask=Mask::new(self.host);let storage=self.storage.deadline(&mut self.controller)?.unwrap_or(u64::MAX);
        let network=if let Some((s,_))=&self.network{s.deadline(&mut self.controller)?.unwrap_or(u64::MAX)}else{u64::MAX};let audio=self.audio.as_ref().and_then(|(s,_)|s.deadline()).unwrap_or(u64::MAX);Ok(storage.min(network).min(audio))
    }
    pub(crate) fn shutdown(&mut self)->Result<()> {
        let _mask=Mask::new(self.host);self.controller.shutdown()?;self.storage.close();
        #[cfg(feature="native-smp")] {if let Some((s,_))=&mut self.network{s.close(&mut self.controller)?;}self.network=None;if let Some((s,_))=&mut self.audio{s.close(&mut self.controller)?;}self.audio=None;self.publisher=None;}
        record(format_args!("usb-shutdown completed"));
        Ok(())
    }
}
fn input_error(error:Error)->aluminos_input::Error {
    match error {Error::Unsupported=>aluminos_input::Error::Unsupported,Error::Busy=>aluminos_input::Error::Busy,_=>aluminos_input::Error::Device}
}
impl InputSource for NativeUsb {
    fn capabilities(&self)->Capabilities {self.controller.capabilities()}
    fn poll(&mut self,budget:usize,sink:&mut dyn InputSink)->core::result::Result<usize,aluminos_input::Error> {
        let _mask=Mask::new(self.host);
        struct Observe<'a> {sink:&'a mut dyn InputSink,pen:alloc::vec::Vec<(u16,bool)>}
        impl InputSink for Observe<'_> {fn batch(&mut self,events:&[Event]) {
            for event in events {if let Event::Pen{pressure,eraser}=*event {self.pen.push((pressure,eraser));}}
            self.sink.batch(events);
        }}
        let mut observed=Observe{sink,pen:alloc::vec::Vec::new()};
        let result=self.controller.poll(budget,&mut observed).and_then(|n| {
            self.storage.refresh(&mut self.controller)?;
            #[cfg(feature="native-smp")] self.refresh_publication()?;
            let work=self.storage.advance(&mut self.controller);
            #[cfg(feature="native-smp")]
            let work=work+if let Some((service,publisher))=&mut self.network{
                service.refresh(&mut self.controller)?;let before=service.errors();let count=service.advance(&mut self.controller)?;
                for (id,error) in service.errors(){if !before.contains(&(id,error)){record(format_args!("USB network setup/session device={id:?} error={error:?}"));}}
                let ids:alloc::vec::Vec<_>=self.controller.ethernet_devices().iter().map(|d|d.id).collect();
                let clients=service.take_clients();for (id,_) in &clients{
                    let device=self.controller.ethernet_devices().into_iter().find(|d|d.id==*id).ok_or(Error::Disconnected)?;
                    let mode=match device.interface.mode{aluminos_usb::ethernet::Mode::Cdc{..}=>"cdc",aluminos_usb::ethernet::Mode::Rndis=>"rndis"};
                    record(format_args!("USB network client published device={id:?} mode={mode}"));
                }
                publisher.refresh(&ids,clients).map_err(|_|Error::Backend)?;count
            }else{0};
            #[cfg(feature="native-smp")]
            let work=work+if let Some((service,publisher))=&mut self.audio{
                service.refresh(&mut self.controller)?;let before=service.errors();let count=service.advance(&mut self.controller)?;
                for (id,error) in service.errors(){if !before.contains(&(id,error)){record(format_args!("USB audio session device={id:?} error={error:?}"));}}
                let clients=service.take_clients();for (id,_) in &clients{record(format_args!("USB audio client published device={id:?}"));}
                publisher.refresh(&service.devices(),clients).map_err(|_|Error::Backend)?;count
            }else{0};
            if let Some(result)=self.diagnostic.as_mut().and_then(|d|d.advance()) {
                if self.watching {record(format_args!("USB storage {}-watch ended result={result:?}",if self.writing{"write"}else{"read"}));}else if self.recovering {record(format_args!("USB storage timeout-probe result={result:?}"));}else if self.reconnecting {record(format_args!("USB storage reconnect result={result:?}"));}else{match result {Ok(luns)=>record(format_args!("USB storage diagnostic result=PASS luns={luns} cycles=8")),Err(e)=>record(format_args!("USB storage diagnostic result=FAIL error={e:?}"))}}
            }
            // Bulk waits may have received HID reports after the first drain.
            if work!=0 {self.controller.poll(budget,&mut observed)?;}
            Ok(n+work)
        }).map_err(|e|{record(format_args!("USB service error={e:?} discovery={:?}",self.storage.discovery_error()));input_error(e)});
        for (pressure,eraser) in observed.pen {
            if self.last_pen!=Some((pressure,eraser)) {
                record(format_args!("USB pen pressure={pressure} eraser={eraser}"));
                self.last_pen=Some((pressure,eraser));
            }
        }
        let counts=self.controller.counts();
        if counts!=self.last_counts {
            record(format_args!("USB topology connected={} disconnected={}",counts.0,counts.1));
            self.last_counts=counts;
        }
        result
    }
    fn set_led(&mut self,led:Led,enabled:bool)->core::result::Result<(),aluminos_input::Error> {
        let _mask=Mask::new(self.host);
        self.controller.set_led(led,enabled).map_err(input_error)?;
        record(format_args!("USB LED led={led:?} enabled={enabled} completed"));
        Ok(())
    }
}
