//! xHCI uses the shared native PCI owner, DMA domain and MSI-X routing.
//! DeviceBuffer remains permanently retained, including all failed candidates.
mod cameras;
mod xhci;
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
    let line = alloc::format!("AluminOS: {args}\n");
    if crate::application_runtime::services().is_none() {
        for byte in line.bytes() { crate::boot_console::put(byte); }
        return;
    }
    crate::application_runtime::output(line.as_bytes());
}
pub(crate) struct NativeBus {
    owner: xhci::Owner,
    vendor: u16,
    shutting_down: bool,
    host:&'static BootstrapHost,
    backend:Backend,
    memory:ManuallyDrop<DeviceBuffer<'static,'static,'static,'static>>,
}
impl NativeBus {
    fn require_active(&self) -> Result<()> {
        if self.owner.active() { Ok(()) } else { Err(Error::Controller) }
    }

    fn fault(&mut self, operation: &'static str, offset: usize) -> Error {
        self.owner.quarantine();
        Error::Adapter(operation, offset)
    }

    fn check_capture_stop(&mut self, result: Result<()>) {
        // A stale generation was already removed by a successful Disable Slot.
        // Every other failed stop leaves the recording and its DMA outstanding.
        if !matches!(result, Ok(()) | Err(Error::Disconnected)) {
            self.owner.quarantine();
        }
    }

    fn reset_owner(&mut self) -> Result<()> {
        // Use the same HCRST, Intel post-reset delay and CNR checks as PCI
        // admission. HCHalted on its own does not retire the verified leases.
        struct Registers<'a>(&'a mut Backend);
        impl crate::pci_device::Configuration for Registers<'_> {
            fn read(&mut self, offset: usize, short: bool) -> aluminos_acpi::host::Result<u32> {
                if short { return Err(aluminos_acpi::host::HostError::Unsupported); }
                self.0.bar_read(0, offset as u64, Width::U32)
                    .map(|value| value as u32).map_err(|_| aluminos_acpi::host::HostError::Mapping)
            }
            fn write(&mut self, offset: usize, short: bool, value: u32) -> aluminos_acpi::host::Result<()> {
                if short { return Err(aluminos_acpi::host::HostError::Unsupported); }
                self.0.bar_write(0, offset as u64, Width::U32, u64::from(value))
                    .map_err(|_| aluminos_acpi::host::HostError::Mapping)
            }
        }
        crate::pci_device::reset_xhci(&mut Registers(&mut self.backend), self.vendor, || Ok(self.host.now_ns()))
            .map_err(backend)?;
        self.acquire();
        self.owner.reset_confirmed()
    }
}
impl Drop for NativeBus {
    fn drop(&mut self) {
        // Enumeration can fail after starting DMA, before there is a NativeUsb
        // to shut down. Never release a claim on an unconfirmed reset.
        if !self.shutting_down {
            self.owner.quarantine();
            let _ = self.reset_owner();
        }
    }
}

impl Bus for NativeBus {
    fn timeout(&self, operation: &'static str, location: usize, detail: u32) -> Error {
        Error::HardwareTimeout(operation, location, detail)
    }
    fn base(&self)->u64 {self.memory.address().get()}
    fn read_reg(&mut self,offset:usize)->Result<u32> {
        if !self.shutting_down { self.require_active()?; }
        self.backend.bar_read(0,offset as u64,Width::U32).map(|v|v as u32)
            .map_err(|_| self.fault("read", offset))
    }
    fn write_reg(&mut self,offset:usize,value:u32)->Result<()> {
        if !self.shutting_down { self.require_active()?; }
        self.backend.bar_write(0,offset as u64,Width::U32,u64::from(value))
            .map_err(|_| self.fault("register-write", offset))
    }
    fn read_word(&mut self,offset:usize)->Result<u32> {
        self.require_active()?;
        // SAFETY: the protocol reads bounded, aligned coherent fields. Event
        // payloads are read only after their cycle bit and DMA acquire.
        unsafe { self.memory.read_u32(offset) }.map_err(|_| self.fault("read", offset))
    }
    fn write_word(&mut self,offset:usize,value:u32)->Result<()> {
        self.require_active()?;
        // SAFETY: only CPU-owned contexts/TRBs are written; cycle publication
        // hands ring entries to hardware after all other fields are complete.
        unsafe { self.memory.write_u32(offset, value) }.map_err(|_| self.fault("write", offset))
    }
    fn read_bytes(&mut self,offset:usize,output:&mut[u8])->Result<()> {
        self.require_active()?;
        // USB descriptors have byte lengths (e.g. 9 and 18), unlike virtio's
        // word-aligned bulk payload API. The entire dedicated scratch/report
        // buffer is CPU-owned after completion, including the final halfword.
        for (i,chunk) in output.chunks_mut(2).enumerate() {
            // SAFETY: completion returned this aligned buffer to the driver;
            // DeviceBuffer checks the complete halfword against retained pages.
            let word=unsafe{self.memory.read_u16(offset+i*2)}.map_err(|_|self.fault("payload-read",offset))?;
            chunk.copy_from_slice(&word.to_le_bytes()[..chunk.len()]);
        }
        Ok(())
    }
    fn write_bytes(&mut self,offset:usize,input:&[u8])->Result<()> {
        self.require_active()?;
        // SAFETY: initialization or a completed Disable Slot precedes reuse.
        if input.len()%4==0 {
            return unsafe{self.memory.write_owned_payload(offset,input)}.map_err(|_|self.fault("payload-write",offset));
        }
        // Control OUT reports may contain a single byte. The aligned scratch
        // buffer is CPU-owned here; preserve a trailing neighbouring byte.
        for (i,chunk) in input.chunks(2).enumerate() {
            let at=offset+i*2;
            let high=if chunk.len()==2 {chunk[1]} else {
                // SAFETY: the complete scratch halfword is retained and owned.
                (unsafe{self.memory.read_u16(at)}.map_err(|_|self.fault("payload-read",at))?>>8) as u8
            };
            // SAFETY: checked, aligned halfword of the CPU-owned scratch area.
            unsafe{self.memory.write_u16(at,u16::from_le_bytes([chunk[0],high]))}.map_err(|_|self.fault("payload-write",at))?;
        }
        Ok(())
    }
    fn acquire(&mut self) {crate::arch::dma::acquire();}
    fn publish(&mut self) {self.memory.before_doorbell();}
    fn now_ns(&self)->u64 {self.host.now_ns()}
    fn bulk_recovered(&mut self,slot:u8,endpoint:u8) {record(format_args!("USB bulk recovery slot={slot} endpoint={endpoint} dma=quiesced"));}
    fn storage_recovered(&mut self,device:aluminos_usb::controller::DeviceId,protocol:&'static str) {record(format_args!("USB {protocol} recovery device={device:?} completed"));}
    fn bulk_waiting(&mut self,slot:u8,endpoint:u8,bytes:usize) {record(format_args!("USB bulk pending slot={slot} endpoint={endpoint} bytes={bytes}"));}
    fn control_failed(&mut self,slot:u8,setup:[u8;8],error:Error) {
        record(format_args!("USB control failed slot={slot} setup={setup:02x?} error={error:?}"));
    }
    fn discovery_failed(&mut self,stage:&str,slot:u8,port:u8,error:Error) {
        record(format_args!("USB discovery stage={stage} slot={slot} port={port} error={error:?}"));
    }
    fn failed_event(&mut self,event:aluminos_usb::ring::Trb) {
        // Failed commands include Stop, Set Dequeue and endpoint drop. A
        // class-specific transfer error can still have a recovery path.
        if event.kind() == 33 { self.owner.quarantine(); }
        record(format_args!("USB xHCI event rejected kind={} slot={} endpoint={} code={} trb={:#x} residual={}",event.kind(),event.slot(),event.endpoint(),event.completion(),event.parameter,event.status & 0x00ff_ffff));
    }
    fn hid_report_rejected(&mut self,slot:u8,endpoint:u8,completion:u8,bytes:&[u8]) {record(format_args!("USB HID rejected slot={slot} endpoint={endpoint} completion={completion} bytes={bytes:02x?}"));}
    fn storage_cancelled(&mut self,id:aluminos_usb::controller::DeviceId) {record(format_args!("USB storage request cancelled device={id:?}"));}
}
struct RootNotification {
    owner:spin::Once<alloc::sync::Arc<dyn crate::usb_storage::RequestWake>>,
    event:alloc::sync::Arc<crate::completion_event::Event>,
}
impl aluminos_usb::storage_service::Notify for RootNotification {
    fn request(&self) {if let Some(owner)=self.owner.get(){owner.request();}}
    fn completion(&self) {if self.owner.get().is_some(){self.event.notify();}}
}
struct PublishedDevice {
    snapshot: alloc::string::String,
    wake: Option<alloc::sync::Weak<dyn crate::usb_storage::RequestWake>>,
}
static DEVICES: crate::local_lock::LocalLock<alloc::vec::Vec<PublishedDevice>> =
    crate::local_lock::LocalLock::new(alloc::vec::Vec::new());
static REQUEST: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(1);

static WAKE_PENDING:core::sync::atomic::AtomicBool=core::sync::atomic::AtomicBool::new(false);
fn request_owner_wake() {
    WAKE_PENDING.store(true,core::sync::atomic::Ordering::Release);
}
pub(crate) fn flush_owner_wakes() {
    if !WAKE_PENDING.swap(false,core::sync::atomic::Ordering::AcqRel) {return;}

    {
        let count=DEVICES.with(|devices|devices.len());
        for index in 0..count {
            let owner=DEVICES.with(|devices|
                devices.get(index)?.wake.as_ref()?.upgrade());
            if let Some(owner)=owner {owner.request();}
        }
    }
}

pub(crate) fn describe(out: &mut alloc::string::String) {
    REQUEST.fetch_add(1, core::sync::atomic::Ordering::Release);
    request_owner_wake();
    DEVICES.with(|devices| {
        for device in devices.iter() { out.push_str(&device.snapshot); }
    });
}
static LEVEL_REQUEST: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
pub(crate) fn request_microphone_level() { LEVEL_REQUEST.store(true,core::sync::atomic::Ordering::Release); request_owner_wake(); }
static CAMERA_REQUEST: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
pub(crate) fn request_camera_frames(count: u32) {
    CAMERA_REQUEST.store(count, core::sync::atomic::Ordering::Release);
    request_owner_wake();
}
struct CameraSample {
    session: Option<u64>,
    frame: alloc::vec::Vec<u8>,
    restore_dynamic_rate: bool,
    target: u32,
    received: u32,
    first_frame_ns: Option<u64>,
    last_frame_ns: Option<u64>,
    began: u64,
    id: aluminos_usb::controller::DeviceId,
    mode: aluminos_usb::video::Mode,
    deadline: u64,
}
struct LevelSample { id:aluminos_usb::controller::DeviceId, deadline:u64, samples:u32, peak:u16 }
pub(crate) struct NativeUsb {
    level:Option<LevelSample>,
    camera:Option<CameraSample>,
    snapshot_index: usize, snapshot_request: usize,
    root_notification:Option<alloc::sync::Arc<RootNotification>>,
    host:&'static BootstrapHost,
    device:&'static crate::pci_device::Device<'static>,
    has_msix:bool,
    controller:Box<Controller<NativeBus>>,
    storage:aluminos_usb::storage_service::Storage,
    diagnostic:Option<aluminos_usb::storage_diagnostic::Run>,
    publisher:Option<crate::usb_storage::Publisher>,
    network:Option<(aluminos_usb::ethernet::service::Service,crate::usb_network::Publisher)>,
    audio:Option<(aluminos_usb::audio::service::Service,crate::usb_audio::Publisher)>,
    watching:bool,writing:bool,recovering:bool,
    reconnecting:bool,
    source:Option<crate::arch::irq_boot::ServiceSource>,
    route:Option<crate::arch::irq_boot::ServiceRoute>,
    last_counts:(u64,u64),
    last_pen:Option<(u16,bool)>,
}
pub(crate) fn initialize(host:&'static BootstrapHost,mut transport:Backend,has_msix:bool)->Result<NativeUsb> {
    let _mask=Mask::new(host);
    let mut owner = xhci::Owner::claim()?;
    let device = transport.device();
    let vendor = device.config_read(0, aluminos_acpi::host::Width::U16).map_err(backend)? as u16;
    let source=Some(transport.service_source().map_err(|_|Error::Adapter("irq-source",0))?);
    let memory=ManuallyDrop::new(transport.allocate_dma(MEMORY_BYTES).map_err(|_|Error::Adapter("allocation",MEMORY_BYTES))?);
    // PCI claim completed HCRST. The new zero-filled DMA arena starts with
    // the event segment followed by the command segment.
    let events = memory.address().get();
    owner.open(events.checked_add(4096).ok_or(Error::Bounds)?, events)?;
    let mut bus = NativeBus { owner, vendor, shutting_down: false, host, backend: transport, memory };
    bus.backend.enable_dma().map_err(|_|Error::Adapter("bus-master",0))?;
    let selection=match NETWORK_SELECTION.load(core::sync::atomic::Ordering::Acquire){1=>aluminos_usb::ethernet::Selection::Cdc,2=>aluminos_usb::ethernet::Selection::Rndis,_=>aluminos_usb::ethernet::Selection::Auto};
    let mut controller=Box::new(Controller::from_reset_handoff(bus,selection)?);
    let mut storage=aluminos_usb::storage_service::Storage::default();storage.refresh(&mut controller)?;
    let last_counts=controller.counts();
    let snapshot_index = DEVICES.with(|devices| {
        devices.try_reserve(1).map_err(|_| Error::Backend)?;
        let index = devices.len();
        devices.push(PublishedDevice { snapshot: alloc::string::String::new(), wake: None });
        Ok::<usize, Error>(index)
    })?;
    cameras::refresh(snapshot_index, &controller);
    Ok(NativeUsb{camera:None,level:None,snapshot_index,snapshot_request:0,root_notification:None,host,device,has_msix,controller,storage,diagnostic:None,publisher:None,network:None,audio:None,watching:false,writing:false,recovering:false,reconnecting:false,source,route:None,last_counts,last_pen:None})
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum BootNetworkPhase { Startup, Recovery }

pub(crate) fn send_boot_journal(host:&BootstrapHost, peer:aluminos_network::Endpoint,
    key:Option<&[u8;32]>, seed:[u8;8],
    client_network:&mut Option<(aluminos_usb::ethernet::channel::Client,aluminos_network::Network)>,
    mut pump:impl FnMut()->Result<Option<aluminos_usb::ethernet::channel::Client>>)
    ->Result<Option<(aluminos_network::Config,bool)>> {
    let mut connection = None;
    let result = exchange_boot_journal(host, peer, key, seed, client_network, &mut connection, &mut pump);
    if let (Some((_, network)), Some(id)) = (client_network, connection) {
        network.release(id).map_err(backend)?;
    }
    result
}

fn exchange_boot_journal(host:&BootstrapHost, peer:aluminos_network::Endpoint,
    key:Option<&[u8;32]>, seed:[u8;8],
    client_network:&mut Option<(aluminos_usb::ethernet::channel::Client,aluminos_network::Network)>,
    connection:&mut Option<aluminos_network::Connection>,
    pump:&mut impl FnMut()->Result<Option<aluminos_usb::ethernet::channel::Client>>)
    ->Result<Option<(aluminos_network::Config,bool)>> {
    let deadline=host.now_ns().saturating_add(12_000_000_000);
    let mut message = alloc::vec::Vec::new();
    let mut sent = 0;
    let mut echoed = 0;
    let mut command = alloc::vec::Vec::new();
    let mut acknowledged = false;
    loop {
        let available = pump()?;
        let now = host.now_ns();
        if now >= deadline {
            record(format_args!("early journal timeout queued={sent} echoed={echoed}"));
            return Ok(None);
        }
        if client_network.is_none() {
            if let Some(client) = available {
                let config = aluminos_network::Config { address:[0;4], prefix_len:0, gateway:None,
                    random_seed:u64::from_ne_bytes(seed), connect_timeout_ms:0 };
                let mut network = aluminos_network::Network::new_dhcp(config, &client, now/1_000_000).map_err(backend)?;
                crate::remote_control::attach(&mut network);
                record(format_args!("early journal DHCP started ns={now}"));
                *client_network = Some((client, network));
            }
        }
        if let Some((client, network)) = &mut *client_network {
            network.poll_observed(client, now/1_000_000, |tx,frame| {
                if let Some((message,xid))=aluminos_network::dhcp_message(frame) {
                    record(format_args!("early DHCP {} {message:?} xid={xid:x} ns={now}",if tx {"TX"} else {"RX"}));
                }
            }).map_err(backend)?;
            if let Some(config) = network.ipv4_configuration() {
                // The management connection may finish before the journal collector
                // responds. Return ownership of the controller before firmware reset.
                if crate::system_power::reboot_requested() {
                    return Ok(Some((config, true)));
                }
                let id = match *connection {
                    Some(id) => id,
                    None => {
                        let [a,b,c,d] = config.address;
                        record(format_args!("early DHCP lease {a}.{b}.{c}.{d}/{} ns={now}", config.prefix_len));
                        if key.is_some() {
                            let mut nonce=[0u8;32];
                            crate::arch::entropy::fill(&mut nonce).map_err(backend)?;
                            record(format_args!("boot challenge {nonce:02x?}"));
                        }
                        message.resize(4 + crate::boot_journal::SNAPSHOT_BYTES, 0);
                        let count = crate::boot_console::snapshot(&mut message[4..]);
                        message.truncate(4 + count);
                        message[..4].copy_from_slice(&(count as u32).to_be_bytes());
                        let id = network.connect(peer, now/1_000_000).map_err(backend)?;
                        *connection = Some(id);
                        id
                    }
                };
                if let aluminos_network::State::Failed | aluminos_network::State::Closed = network.state(id).map_err(backend)? {
                    record(format_args!("early journal TCP closed queued={sent} echoed={echoed}"));
                    return Ok(None);
                }
                let end = (sent+1024).min(message.len());
                if end > sent && network.write_ready(id, end-sent).map_err(backend)? {
                    network.write(id, message[sent..end].to_vec()).map_err(backend)?;
                    sent = end;
                }
                match network.receive(id).map_err(backend)? {
                    aluminos_network::Received::Bytes(bytes) => {
                        if acknowledged {
                            if bytes.as_slice()!=b"!" {return Err(Error::Completion)}
                            return Ok(Some((config,true)));
                        }
                        if !command.is_empty() || (echoed==0 && bytes.first()==Some(&0xff)) {
                            use hmac::{Hmac,Mac};
                            if command.len()+bytes.len()>33 {return Err(Error::Completion)}
                            command.extend_from_slice(&bytes);
                            if command.len()==33 {
                                let mut mac=Hmac::<sha2::Sha256>::new_from_slice(key.ok_or(Error::Completion)?).map_err(backend)?;
                                mac.update(b"AluminOS early reboot v1");
                                mac.update(&message);
                                if mac.verify_slice(&command[1..]).is_err(){return Ok(None)}
                                network.write(id,b"REBOOT\n".to_vec()).map_err(backend)?;
                                acknowledged=true;
                            }
                            continue;
                        }
                        let end = echoed + bytes.len();
                        if message.get(echoed..end) != Some(bytes.as_slice()) {return Err(Error::Completion);}
                        echoed = end;
                        if echoed == message.len() {
                            record(format_args!("early journal echoed bytes={} ns={now}", echoed-4));
                            network.close(id).map_err(backend)?;
                            return Ok(Some((config,false)));
                        }
                    }
                    aluminos_network::Received::End => return Ok(None),
                    aluminos_network::Received::Pending => {}
                }
            }
        }
        core::hint::spin_loop();
    }
}

impl NativeUsb {
    fn poll_camera_frame(&mut self) {
        if self.camera.is_none() {
            let choice = cameras::pending(self.snapshot_index).map(|(id, mode, token)| (id, mode, 0, Some(token)))
                .or_else(|| {
                    if CAMERA_REQUEST.load(core::sync::atomic::Ordering::Acquire) == 0 { return None; }
                    let (id, mode) = self.controller.video_devices()
                        .find_map(|(id, modes)| modes.first().copied().map(|mode| (id, mode)))?;
                    let count = CAMERA_REQUEST.swap(0, core::sync::atomic::Ordering::AcqRel);
                    (count != 0).then_some((id, mode, count, None))
                });
            if let Some((id, mode, target, session)) = choice {
                    let began = self.host.now_ns();
                    match self.controller.start_video(id, mode) {
                        Ok(()) => {
                            let restore_dynamic_rate = (session.is_some() || target > 1)
                                && self.controller.dynamic_frame_rate(id) == Ok(true)
                                && self.controller.set_dynamic_frame_rate(id, false).is_ok();
                            self.camera = Some(CameraSample { session, frame: alloc::vec::Vec::new(), id, mode, target, restore_dynamic_rate,
                                received: 0, first_frame_ns: None, last_frame_ns: None, began, deadline: began+2_000_000_000 });
                        }
                        Err(e) => {
                            if let Some(token) = session { cameras::aluminos_camera_v1_close(token); }
                            record(format_args!("USB camera open failed {mode:?} {e:?}"));
                        }
                    }
            }
        }
        let Some(sample) = &mut self.camera else { return; };
        let closed = sample.session.is_some_and(|token| !cameras::active(token));
        let result = if closed { Ok(0) } else { match self.controller.exchange_video_frame(sample.id, &mut sample.frame) {
            Ok(true) => {
                let now = self.host.now_ns();
                sample.first_frame_ns.get_or_insert(now);
                sample.last_frame_ns = Some(now);
                sample.received = sample.received.saturating_add(1);
                if let Some(token) = sample.session {
                    cameras::publish(token, &mut sample.frame, now);
                    sample.deadline = now + 2_000_000_000;
                    return;
                }
                if sample.received < sample.target {
                    sample.deadline = now+2_000_000_000;
                    return;
                }
                Ok(sample.frame.len())
            }
            Ok(false) if self.host.now_ns() < sample.deadline => return,
            Ok(false) => Err(Error::Timeout),
            Err(e) => Err(e),
        }};
        self.finish_camera(result);
    }

    fn finish_camera(&mut self, result: Result<usize>) {
        let Some(sample) = self.camera.take() else { return; };
        if let Some(token) = sample.session { cameras::aluminos_camera_v1_close(token); }
        let elapsed = self.host.now_ns() - sample.began;
        let stopped = self.controller.stop_capture(sample.id);
        self.controller.bus_mut().check_capture_stop(stopped);
        if stopped.is_ok() && sample.restore_dynamic_rate {
            let restored = self.controller.set_dynamic_frame_rate(sample.id, true);
            record(format_args!("USB camera exposure dynamic-rate restore={restored:?}"));
        }
        let first_frame_after_ns = sample.first_frame_ns.map(|first| first - sample.began);
        let delivery_span_ns = sample.first_frame_ns.zip(sample.last_frame_ns).map(|(first, last)| last - first);
        record(format_args!("USB camera frame mode={:?} bytes={result:?} stop={stopped:?} frames={}/{} elapsed_ns={elapsed} first_frame_after_ns={first_frame_after_ns:?} delivery_span_ns={delivery_span_ns:?}",sample.mode,sample.received,sample.target));
    }

    fn poll_microphone_level(&mut self) {
        if self.level.is_none() && LEVEL_REQUEST.load(core::sync::atomic::Ordering::Acquire) {
            let choice=self.controller.microphones().max_by_key(|(_,p)|p.sample_rate);
            if let Some((id,profile))=choice {
                if LEVEL_REQUEST.swap(false,core::sync::atomic::Ordering::AcqRel) {
                    match self.controller.start_capture(id,profile) {
                        Ok(())=>self.level=Some(LevelSample{id,deadline:self.host.now_ns()+500_000_000,samples:0,peak:0}),
                        Err(e)=>record(format_args!("USB microphone open failed {e:?}")),
                    }
                }
            }
        }
        let Some(sample)=&mut self.level else {return;};
        let mut bytes=[0;1024];
        let mut failure=None;
        for _ in 0..16 {
            match self.controller.read_capture(sample.id,&mut bytes) {
                Ok(Some(n))=>{
                    for pair in bytes[..n].chunks_exact(2) {
                        sample.peak=sample.peak.max(i16::from_le_bytes([pair[0],pair[1]]).unsigned_abs());
                        sample.samples+=1;
                    }
                }
                Ok(None)=>break,
                Err(e)=>{failure=Some(e);break;}
            }
        }
        if failure.is_some() || self.host.now_ns()>=sample.deadline {
            let stopped=self.controller.stop_capture(sample.id);
            self.controller.bus_mut().check_capture_stop(stopped);
            record(format_args!("USB microphone samples={} peak={} error={failure:?} stop={stopped:?}",sample.samples,sample.peak));
            self.level=None;
        }
    }

    pub(crate) fn boot_ethernet(&mut self, peer: aluminos_network::Endpoint, key: Option<&[u8;32]>, phase: BootNetworkPhase) -> Result<Option<(aluminos_network::Config,bool)>> {
        use aluminos_usb::ethernet::{channel::Notify, service::Service};
        struct Polled;
        impl Notify for Polled { fn request(&self) {} fn completion(&self) {} }
        let _mask = Mask::new(self.host);
        let mut seed = [0; 8];
        crate::arch::entropy::fill(&mut seed).map_err(backend)?;
        let mut service = Service::new(alloc::sync::Arc::new(Polled));
        service.refresh(&mut self.controller)?;
        record(format_args!("early Ethernet interface setup"));
        let mut client_network = None;
        let mut result = send_boot_journal(self.host,peer,key,seed,&mut client_network,|| {
            service.advance(&mut self.controller)?;
            if let Some((_, error)) = service.errors().into_iter().next() {return Err(error);}
            Ok(service.take_clients().into_iter().next().map(|(_,client)|client))
        });
        if matches!(result,Ok(Some(_))) { record(format_args!("early Ethernet lease acquired")); }
        if phase == BootNetworkPhase::Recovery && key.is_some() && !matches!(result, Ok(Some((_, true)))) {
            if let Some((client, network)) = &mut client_network {
                record(format_args!("boot halted; remote management remains available"));
                // A failed optional journal upload cannot retire the only management
                // interface. Only firmware reset or loss of the transport ends recovery.
                loop {
                    let _ = crate::arch::idle_deadline(self.host.now_ns(), None);
                    service.advance(&mut self.controller)?;
                    network.poll(client, self.host.now_ns() / 1_000_000).map_err(backend)?;
                    if let Some(config) = network.ipv4_configuration() {
                        if crate::system_power::reboot_requested() {
                            result = Ok(Some((config, true)));
                            break;
                        }
                    }
                    core::hint::spin_loop();
                }
            }
        }
        service.close(&mut self.controller)?;
        result
    }
    pub(crate) fn advance_boot_storage(&mut self)->core::result::Result<(),&'static str> {
        self.storage.advance(&mut self.controller);
        Ok(())
    }
    pub(crate) fn mount_boot_root<T>(&mut self,console:&mut impl core::fmt::Write,mut mount:impl FnMut(crate::usb_storage::Disk,alloc::sync::Arc<crate::completion_event::Event>,&mut Self)->core::result::Result<T,&'static str>)->core::result::Result<Option<T>,&'static str> {
        let host=self.host;
        let controller=&mut self.controller;
        controller.refresh_ports().map_err(|error| {
            controller.bus_mut().owner.quarantine();
            let _ = writeln!(console,"AluminOS: USB boot discovery failed {error:?}");
            "USB boot discovery"
        })?;
        self.storage.refresh(controller).map_err(|error| {
            let _ = writeln!(console,"AluminOS: USB boot storage discovery failed {error:?} scsi={:?}",self.storage.discovery_error());
            "USB boot storage discovery"
        })?;
        for (route,vendor,product) in controller.devices() {
            let _ = writeln!(console,"AluminOS: USB boot device port={} route={:#x} id={vendor:04x}:{product:04x}",route.root_port(),route.string());
        }
        let selected=self.storage.select_client(|storage,_,client|{
            match crate::boot_root::open_with_progress(client,||host.now_ns(),||{
                storage.advance(controller);
                Ok(())
            }) {
                Ok(_)=>Ok(true),
                Err("boot root GUID absent"|"GPT admission"|"GPT discovery")=>Ok(false),
                Err(error)=>Err(error),
            }
        })?;
        let Some(mut client)=selected else{return Ok(None)};
        let event=crate::completion_event::Event::new().ok_or("USB root event")?;
        let notify=alloc::sync::Arc::new(RootNotification{event:event.clone(),owner:spin::Once::new()});
        client.set_notifier(notify.clone()).map_err(|_|"USB root notification")?;
        let mounted=mount(crate::usb_storage::Disk::new(client,event.clone()),event,self)?;
        self.root_notification=Some(notify);
        Ok(Some(mounted))
    }
    pub(crate) fn devices(&self) -> impl Iterator<Item=(aluminos_usb::topology::Route,u16,u16)> + '_ {
        self.controller.devices()
    }
    pub(crate) fn has_ethernet(&self) -> bool { !self.controller.ethernet_devices().is_empty() }
    pub(crate) fn storage_owner(&self)->Option<aluminos_usb::storage_directory::Owner> {self.publisher.as_ref().map(|p|p.owner())}
    pub(crate) fn publish_storage(&mut self,wake:alloc::sync::Arc<dyn crate::usb_storage::RequestWake>)->Result<()> {
        if self.publisher.is_some(){return Err(Error::Busy);}
        if let Some(root)=&self.root_notification {root.owner.call_once(||wake.clone());}
        let network_publisher=crate::usb_network::Publisher::new(wake.clone(),!self.controller.ethernet_devices().is_empty()).map_err(|_|Error::Backend)?;
        self.network=Some((aluminos_usb::ethernet::service::Service::new(network_publisher.notifier()),network_publisher));
        let audio_publisher=crate::usb_audio::Publisher::new(wake.clone()).map_err(|_|Error::Backend)?;
        self.audio=Some((aluminos_usb::audio::service::Service::new(audio_publisher.notifier()),audio_publisher));
        DEVICES.with(|devices|devices[self.snapshot_index].wake=Some(alloc::sync::Arc::downgrade(&wake)));
        self.publisher=Some(crate::usb_storage::Publisher::new(wake).map_err(|_|Error::Backend)?);
        self.refresh_publication()?;record(format_args!("USB storage directory ready"));Ok(())
    }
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
        if let Some(p)=self.publisher.as_ref(){return p.claim_available();}
        self.storage.take_clients()
    }
    pub(crate) fn prepare_irq(&mut self, first: Option<(crate::arch::smp::ServiceDestination, &'static crate::frame_owner::Frames)>)->Result<(usize,u32)> {
        use aluminos_virtio::InterruptSetup;
        let _mask=Mask::new(self.host);
        let source=self.source.take().ok_or(Error::Controller)?;
        let route=match first { Some((dest,frames)) => crate::arch::irq_boot::prepare_service_irq(self.host,source,dest,frames), None => crate::arch::irq_boot::add_service_irq(self.host,source) }.map_err(backend)?;
        let transport = &mut self.controller.bus_mut().backend;
        if self.has_msix {
            let vector=transport.prepare_interrupts(&route).map_err(backend)?;
            if vector!=0{return Err(Error::Unsupported);}
            transport.activate_interrupts().map_err(backend)?;
        } else {
            transport.enable_service_msi(&route).map_err(backend)?;
        }
        self.controller.enable_interrupts()?;
        let identity=(route.notification.home(),route.notification.id());self.route=Some(route);Ok(identity)
    }
    pub(crate) fn irq(&self)->Option<crate::arch::smp::ServiceIrq> {self.route.as_ref().map(|r|r.notification)}
    pub(crate) fn prepare_wait(&mut self)->Result<bool> {let _mask=Mask::new(self.host);Ok(self.storage.ready() || self.network.as_ref().is_some_and(|(s,_)|s.ready()) || self.audio.as_ref().is_some_and(|(s,_)|s.ready()) || self.controller.prepare_wait()?)}
    pub(crate) fn wait_deadline(&mut self)->Result<u64>{
        let _mask=Mask::new(self.host);let storage=self.storage.deadline(&mut self.controller)?.unwrap_or(u64::MAX);
        let network=if let Some((s,_))=&self.network{s.deadline(&mut self.controller)?.unwrap_or(u64::MAX)}else{u64::MAX};let audio=self.audio.as_ref().and_then(|(s,_)|s.deadline()).unwrap_or(u64::MAX);let capture=self.level.as_ref().map_or(u64::MAX,|s|s.deadline);
        Ok(storage.min(network).min(audio).min(capture).min(self.camera.as_ref().map_or(u64::MAX, |s| s.deadline)))
    }
    pub(crate) fn shutdown(&mut self)->Result<()> {
        cameras::remove_owner(self.snapshot_index);
        let _mask=Mask::new(self.host);
        if self.controller.bus_mut().owner.active() { self.finish_camera(Ok(0)); }
        if !self.controller.bus_mut().owner.released() {
            self.controller.bus_mut().shutting_down = true;
            self.controller.bus_mut().owner.quarantine();
            self.controller.shutdown()?;
            self.controller.bus_mut().reset_owner()?;
        }
        self.storage.close();
        {if let Some((s,_))=&mut self.network{s.close(&mut self.controller)?;}self.network=None;if let Some((s,_))=&mut self.audio{s.close(&mut self.controller)?;}self.audio=None;self.publisher=None;}
        record(format_args!("usb-shutdown completed"));
        Ok(())
    }
    pub(crate) fn shutdown_and_suspend_d3hot(mut self) -> Result<bool> {
        self.shutdown()?;
        Ok(self.device.suspend_d3hot().unwrap_or(false))
    }
}
fn input_error(error:Error)->aluminos_input::Error {
    match error {Error::Unsupported=>aluminos_input::Error::Unsupported,Error::Busy=>aluminos_input::Error::Busy,_=>aluminos_input::Error::Device}
}
impl InputSource for NativeUsb {
    fn capabilities(&self)->Capabilities {self.controller.capabilities()}
    fn poll(&mut self,budget:usize,sink:&mut dyn InputSink)->core::result::Result<usize,aluminos_input::Error> {
        let _mask=Mask::new(self.host);
        struct Observe<'a> {host:&'a BootstrapHost,sink:&'a mut dyn InputSink,pen:alloc::vec::Vec<(u16,bool)>}
        impl InputSink for Observe<'_> {fn batch(&mut self,events:&[Event]) {
            for event in events {
                use aluminos_input::{Key, KeyState, MediaKey};
                use crate::audio_session::Adjustment;
                if let Event::Key {key: Key::Media(key), state: KeyState::Pressed} = event {
                    let change = match key {
                        MediaKey::VolumeUp => Adjustment::Louder,
                        MediaKey::VolumeDown => Adjustment::Quieter,
                        MediaKey::Mute => Adjustment::ToggleMute,
                        MediaKey::BrightnessUp => { crate::intel_backlight::request_step(true); continue; }
                        MediaKey::BrightnessDown => { crate::intel_backlight::request_step(false); continue; }
                        _ => continue,
                    };
                    crate::audio_session::OUTPUT_VOLUME.adjust(change);
                }
            }
            for event in events {if let Event::Pen{pressure,eraser}=*event {self.pen.push((pressure,eraser));}}
            self.sink.batch_at(events,self.host.now_ns());
        }}
        let mut observed=Observe{host:self.host,sink,pen:alloc::vec::Vec::new()};
        let result=self.controller.poll(budget,&mut observed).and_then(|n| {
            self.storage.refresh(&mut self.controller)?;
            self.refresh_publication()?;
            let work=self.storage.advance(&mut self.controller);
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
        if result.is_err() { self.controller.bus_mut().owner.quarantine(); }
        if self.controller.bus_mut().owner.active() { self.poll_microphone_level(); }
        if self.controller.bus_mut().owner.active() { self.poll_camera_frame(); }
        let result = result.and_then(|n| self.controller.bus_mut().require_active().map(|()| n).map_err(input_error));
        let counts=self.controller.counts();
        let requested = REQUEST.load(core::sync::atomic::Ordering::Acquire);
        if requested != self.snapshot_request || counts != self.last_counts || result.is_err() {
            use core::fmt::Write;
            let mut snapshot = alloc::format!("usb-owner={} sample_ms={}\n",self.snapshot_index,self.host.now_ns()/1_000_000);
            self.controller.describe(&mut snapshot).ok();
            writeln!(snapshot,"poll={result:?}").ok();
            let previous = DEVICES.with(|devices|core::mem::replace(&mut devices[self.snapshot_index].snapshot, snapshot));
            drop(previous);
            self.snapshot_request = requested;
        }
        if counts!=self.last_counts || result.is_err() { cameras::refresh(self.snapshot_index, &self.controller); }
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
