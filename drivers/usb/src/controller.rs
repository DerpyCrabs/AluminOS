//! xHCI 1.2 controller with bounded command/control transfers and queued pointer
//! interrupt transfers. Retained DMA storage is reused only after Disable Slot.
use alloc::{collections::VecDeque,vec::Vec};
use aluminos_input::{Capabilities,Event,InputSink,Led};
use crate::control::{ControlTd,PendingControl};
use crate::{hub,topology::Route};
use crate::{Error,Result,descriptors::{hid_interfaces,interval},hid::{Keyboard,Pointer},ring::Trb};
mod rings;
#[cfg(test)]
mod tests;
mod model;
mod storage;
mod bulk_regions;
mod audio;
mod capture;
pub use audio::{AudioDevice,AudioToken};
pub use storage::{DeviceId,StorageDevice,BulkTransport,BulkToken,UasDevice,EthernetDevice};
use storage::{Storage,PendingBulk};
const EXTRA_HID:usize=0x40000+(SLOTS+1)*0x90000;
const AUDIO_DMA:usize=EXTRA_HID+(SLOTS+1)*14*0x2000;
const SCRATCHPAD_ARRAY: usize = AUDIO_DMA + (SLOTS + 1) * 0x9000;
const SCRATCHPAD_LIMIT: usize = 64;
pub const MEMORY_BYTES: usize = SCRATCHPAD_ARRAY + (1 + SCRATCHPAD_LIMIT) * 4096;

fn scratchpad_count(hcs2: u32) -> usize {
    (((hcs2 >> 21 & 31) << 5) | (hcs2 >> 27)) as usize
}

#[test]
fn scratchpad_fields_are_independent_of_event_ring_capacity() {
    assert_eq!(scratchpad_count(0x1420_0054), 34);
    assert_eq!(scratchpad_count(0x0000_00f0), 0);
}
const CONTROL_BUFFER:usize=0x4000;
const FIRST_HID_BUFFER:usize=0x4800;
const CONTROL_CAPACITY:usize=FIRST_HID_BUFFER-CONTROL_BUFFER;
const ENTRIES:usize=256;
const COMMAND:usize=0x1000;
const DCBAA:usize=0x2000;
const ERST:usize=0x3000;
const SLOTS:usize=32;
fn slot_base(slot:u8)->usize {0x8000+usize::from(slot)*0x5000}
fn hid_dma(slot:u8,channel:usize)->(usize,usize) {
    if channel==0{return (slot_base(slot)+0x3000,slot_base(slot)+FIRST_HID_BUFFER);}
    let ring=EXTRA_HID+(usize::from(slot)*14+channel-1)*0x2000;
    (ring,ring+0x1000)
}
#[test]
fn retained_slot_dma_regions_do_not_overlap(){
    let mut regions=alloc::vec![(0,0x8000)];
    for slot in 1..=SLOTS{
        regions.push((slot_base(slot as u8),slot_base(slot as u8)+0x5000));
        regions.push((storage::arena(slot as u8),storage::arena(slot as u8)+0x90000));
        regions.push((audio::arena(slot as u8),audio::arena(slot as u8)+0x9000));
        for channel in 1..15 {let (ring,payload)=hid_dma(slot as u8,channel);assert_eq!(payload,ring+0x1000);regions.push((ring,ring+0x2000));}
    }
    regions.sort_unstable();
    assert!(regions.windows(2).all(|r|r[0].1<=r[1].0));
    assert!(regions.iter().all(|&(start,end)|start<end && end<=MEMORY_BYTES));
    assert!(DCBAA+(SLOTS+1)*8<=ERST);
}
/// Exclusive authority for command and transfer leases, event consumption and
/// endpoint fences. No method holds a lock across a bus operation. A rejected
/// completion never grants the driver permission to recycle a payload.
pub trait RingOwner {
    fn freeze(&mut self);
    fn preflight(&self, additional: usize) -> Result<()>;
    fn enable(&mut self, slot: u8) -> Result<()>;
    fn address(&mut self, slot: u8) -> Result<()>;
    fn bind(&mut self, slot: u8, endpoint: u8, stream: u16, base: u64) -> Result<()>;
    fn disable_slot(&mut self, slot: u8) -> Result<()>;
    fn submit(&mut self, base: u64, tds: usize, width: usize) -> Result<()>;
    fn position(&self, base: u64, offset: usize) -> Result<(usize, bool, bool)>;
    fn published(&mut self, base: u64) -> Result<()>;
    fn complete(&mut self, slot: u8, endpoint: u8, observed: u64) -> Result<()>;
    fn event(&mut self, index: usize, cycle: bool) -> Result<(usize, bool)>;
    fn bindings(&self, slot: u8) -> Result<Vec<(u8, u16)>>;
    fn begin_stop(&mut self, slot: u8, endpoint: u8, halted: bool) -> Result<()>;
    fn quiesced(&mut self, slot: u8, endpoint: u8) -> Result<()>;
    fn dequeue(&self, slot: u8, endpoint: u8, stream: u16) -> Result<u64>;
    fn stopped(&mut self, slot: u8, endpoint: u8, stream: u16, ptr: u64) -> Result<()>;
    fn retire(&mut self, slot: u8, endpoint: u8, disable: bool) -> Result<()>;
}

/// Adapter owns and retains an exclusive BAR and zeroed coherent DMA memory.
/// Word operations are volatile; acquire/publish implement ISA DMA barriers.
/// Storage must remain allocated even if controller initialization fails.
pub trait Bus {
    fn ring_owner(&mut self) -> Option<&mut dyn RingOwner> { None }
    fn timeout(&self, _operation: &'static str, _location: usize, _detail: u32) -> Error { Error::Timeout }
    fn base(&self)->u64;
    fn read_reg(&mut self,offset:usize)->Result<u32>;
    fn write_reg(&mut self,offset:usize,value:u32)->Result<()>;
    fn read_word(&mut self,offset:usize)->Result<u32>;
    fn write_word(&mut self,offset:usize,value:u32)->Result<()>;
    fn read_bytes(&mut self,offset:usize,output:&mut[u8])->Result<()>;
    fn write_bytes(&mut self,offset:usize,input:&[u8])->Result<()>;
    fn acquire(&mut self);
    fn publish(&mut self);
    fn now_ns(&self)->u64;
    /// Optional observation after a bulk TD has remained in flight for 50 ms.
    fn bulk_waiting(&mut self,_slot:u8,_endpoint:u8,_bytes:usize) {}
    fn storage_cancelled(&mut self,_id:DeviceId) {}
    fn bulk_recovered(&mut self,_slot:u8,_endpoint:u8) {}
    fn storage_recovered(&mut self,_device:DeviceId,_protocol:&'static str) {}
    fn failed_event(&mut self,_event:Trb) {}
    fn control_failed(&mut self, _slot: u8, _setup: [u8; 8], _error: Error) {}
    fn discovery_failed(&mut self,_stage:&str,_slot:u8,_port:u8,_error:Error) {}
    fn hid_report_rejected(&mut self,_slot:u8,_endpoint:u8,_completion:u8,_bytes:&[u8]) {}
}
struct Hub {descriptor:hub::Descriptor,changes:u16,superspeed:bool}
enum Hid {Consumer(crate::hid::ConsumerButtons),Keyboard(Keyboard),Pointer(Pointer),Wacom(crate::wacom::Pen),Hub(Hub)}
const POINTER_RECEIVE_DEPTH: usize = 16;
struct HidChannel {reports:u64,rejected:u64,interface:u8,endpoint:u8,packet:u16,pending:VecDeque<(u64,usize)>,next_buffer:usize,depth:usize,state:Hid}
struct Slot {speed:u8,translator:u32,identity:Option<(u16,u16)>,generation:u64,capture_region:Option<usize>,recording:Option<capture::Stream>,capture:Vec<crate::audio::CaptureProfile>,video_config:Option<alloc::sync::Arc<[u8]>>,video:Vec<(u8,Vec<crate::video::Mode>)>,audio:Option<audio::Audio>,storage:Vec<Storage>,route:Route,parent:Option<u8>,failed:bool,hid:Vec<HidChannel>}
struct Collect<'a>(&'a mut VecDeque<Event>);
impl InputSink for Collect<'_> {fn batch(&mut self,e:&[Event]) {self.0.extend(e.iter().copied());}}
pub struct Controller<B:Bus> {
    identity:u64,
    bus:B,op:usize,runtime:usize,doorbell:usize,context:usize,ports:u8,slot_limit:usize,
    network_selection:crate::ethernet::Selection,
    bulk_regions:bulk_regions::Pool,
    model:Option<alloc::boxed::Box<model::Host>>,
    events:(usize,bool), fencing:Option<(u8,u8)>,
    slots:[Option<Slot>;SLOTS+1],
    command_wait:Option<(u64,u8)>,command_result:Option<Trb>,control_wait:Option<PendingControl>,control_result:Option<Result<usize>>,
    pending_ports:u64,output:VecDeque<Event>,failed:bool,interrupts:bool,stopped:bool,
    connected:u64,disconnected:u64,leds:u8,next_generation:u64,bulk_sequence:u64,max_streams:u16,bulk_wait:Vec<PendingBulk>,audio_wait:Vec<audio::Wait>,
}
impl<B:Bus> Controller<B> {
    pub fn initialize(bus:B)->Result<Self> {Self::initialize_with_network(bus,crate::ethernet::Selection::Auto)}
    pub fn initialize_with_network(bus:B,network_selection:crate::ethernet::Selection)->Result<Self> {
        Self::initialize_inner(bus,network_selection,false)
    }
    /// PCI admission already performed HCRST as the firmware DMA ownership fence.
    pub fn from_reset_handoff(bus:B,network_selection:crate::ethernet::Selection)->Result<Self> {
        Self::initialize_inner(bus,network_selection,true)
    }
    fn initialize_inner(mut bus:B,network_selection:crate::ethernet::Selection,reset_proved:bool)->Result<Self> {
        static NEXT_CONTROLLER:core::sync::atomic::AtomicU64=core::sync::atomic::AtomicU64::new(1);
        let identity=NEXT_CONTROLLER.try_update(core::sync::atomic::Ordering::Relaxed,core::sync::atomic::Ordering::Relaxed,|n|n.checked_add(1)).map_err(|_|Error::Bounds)?;
        let base=bus.base();
        if base%4096!=0 || base.checked_add(MEMORY_BYTES as u64).is_none() {return Err(Error::Bounds);}
        // Select the owner once. A missing native owner later is a fault,
        // never a reason to create a fresh cursor for a live segment.
        let model = if bus.ring_owner().is_none() {
            Some(alloc::boxed::Box::new(model::Host::new(base + COMMAND as u64)?))
        } else { None };
        let cap=bus.read_reg(0)?;
        let op=(cap&255) as usize;
        if op<0x20 || op>0x100 || cap>>16<0x100 {return Err(Error::Unsupported);}
        let hcs=bus.read_reg(4)?;
        let ports=(hcs>>24) as u8;
        let scratchpads = scratchpad_count(bus.read_reg(8)?);
        if hcs&255==0 || ports==0 || ports>32 || scratchpads > SCRATCHPAD_LIMIT {return Err(Error::Unsupported);}
        let hcc=bus.read_reg(0x10)?;
        if hcc&1==0 {return Err(Error::Unsupported);}
        let context=if hcc&4!=0 {64}else{32};
        let runtime=(bus.read_reg(0x18)?&!31) as usize+0x20;
        let doorbell=(bus.read_reg(0x14)?&!3) as usize;
        let mut c=Self {identity,bus,network_selection,bulk_regions:bulk_regions::Pool::new(),op,runtime,doorbell,context,ports,slot_limit:((hcs&255) as usize).min(SLOTS),model,events:(0,true),fencing:None,slots:core::array::from_fn(|_|None),command_wait:None,command_result:None,control_wait:None,control_result:None,pending_ports:0,output:VecDeque::new(),failed:false,interrupts:false,stopped:false,connected:0,disconnected:0,leds:0,next_generation:1,bulk_sequence:0,max_streams:if hcc&0xf000==0{0}else{((1u32<<(((hcc>>12)&15).min(4)+1))-1).min(16) as u16},bulk_wait:Vec::new(),audio_wait:Vec::new()};
        if reset_proved {
            if c.bus.read_reg(op)? & 3 != 0 || c.bus.read_reg(op+4)? & ((1<<11)|1) != 1 {
                return Err(Error::Controller);
            }
        } else {
            c.bus.write_reg(op,0)?;c.wait_register(op+4,1,1)?;
            c.bus.write_reg(op,2)?;c.wait_register(op,2,0)?;c.wait_register(op+4,1<<11,0)?;
        }
        if c.bus.read_reg(op+8)?&1==0 {return Err(Error::Unsupported);}
        if scratchpads == 0 {
            c.write64(DCBAA, 0)?;
        } else {
            for index in 0..scratchpads {
                let page = SCRATCHPAD_ARRAY + (index + 1) * 4096;
                c.write64(SCRATCHPAD_ARRAY + index * 8, base + page as u64)?;
            }
            c.write64(DCBAA, base + SCRATCHPAD_ARRAY as u64)?;
        }
        c.write64(ERST,base)?;c.bus.write_word(ERST+8,ENTRIES as u32)?;
        c.reg64(op+0x30,base+DCBAA as u64)?;c.reg64(op+0x18,(base+COMMAND as u64)|1)?;
        c.bus.write_reg(op+0x38,c.slot_limit as u32)?;
        c.bus.write_reg(runtime+8,1)?;c.reg64(runtime+0x10,base+ERST as u64)?;c.reg64(runtime+0x18,base)?;
        c.bus.write_reg(runtime+4,0)?;c.bus.publish();
        c.bus.write_reg(op,1)?;c.wait_register(op+4,1,0)?;
        for port in 1..=ports {
            if hcc & (1 << 3) != 0 {
                let portsc = op + 0x400 + (usize::from(port) - 1) * 16;
                let status = c.bus.read_reg(portsc)?;
                if status & (1 << 9) == 0 {
                    // Preserve the indicator and wake configuration. Writing
                    // back PED or change bits would disable or acknowledge it.
                    c.bus.write_reg(portsc, (status & 0x0e00_c000) | (1 << 9))?;
                    c.wait_register(portsc, 1 << 9, 1 << 9)?;
                }
            }
            c.pending_ports |= 1 << port;
        }
        c.service_ports()?;c.service_hubs()?;
        Ok(c)
    }
    fn wait_register(&mut self,offset:usize,mask:u32,value:u32)->Result<()> {
        let start=self.bus.now_ns();
        for _ in 0..2_000_000 {
            if self.bus.read_reg(offset)?&mask==value {return Ok(());}
            if self.bus.now_ns().saturating_sub(start)>1_000_000_000 {break;}
            core::hint::spin_loop();
        }
        let observed = self.bus.read_reg(offset)?;
        Err(self.bus.timeout("register", offset, observed))
    }
    fn write64(&mut self,offset:usize,value:u64)->Result<()> {self.bus.write_word(offset,value as u32)?;self.bus.write_word(offset+4,(value>>32) as u32)}
    fn reg64(&mut self,offset:usize,value:u64)->Result<()> {self.bus.write_reg(offset,value as u32)?;self.bus.write_reg(offset+4,(value>>32) as u32)}
    fn write_trb(&mut self,offset:usize,trb:Trb)->Result<()> {
        self.write64(offset,trb.parameter)?;self.bus.write_word(offset+8,trb.status)?;
        self.bus.publish();self.bus.write_word(offset+12,trb.control)
    }
    fn command(&mut self, trb: Trb) -> Result<Trb> {
        if self.failed || self.stopped { return Err(Error::Controller); }
        if self.command_wait.is_some() { return Err(Error::Busy); }
        self.publish_batch(COMMAND, 0, 0, 1, 1, |c, _, address| {
            c.command_wait = Some((address,trb.slot()));
            c.command_result = None;
            Ok(trb)
        }).inspect_err(|_|self.freeze())?;
        let start = self.bus.now_ns();
        for _ in 0..2_000_000 {
            self.drain(ENTRIES)?;
            if let Some(event) = self.command_result.take() {
                if event.completion() != 1 {
                    self.bus.failed_event(event);
                    self.freeze();
                    return Err(Error::Completion);
                }
                self.command_wait = None;
                return Ok(event);
            }
            if self.bus.now_ns().saturating_sub(start) > 1_000_000_000 { break; }
        }
        self.freeze();
        Err(self.bus.timeout("command", self.doorbell, trb.control))
    }

    fn dispatch(&mut self, event: Trb) -> Result<()> {
        match event.kind() {
            33 => {
                if !self.command_wait.is_some_and(|(address,slot)| address == event.parameter
                    && (slot == 0 || slot == event.slot())) || self.command_result.is_some() {
                    return Err(Error::Completion);
                }
                if event.completion() == 1 {
                    self.owner()?.complete(0, 0, event.parameter)?;
                }
                self.command_result = Some(event);
            }
            34 => {
                let port = (event.parameter >> 24) as u8;
                if port == 0 || port > self.ports { return Err(Error::Completion); }
                self.pending_ports |= 1 << port;
            }
            32 => self.transfer_event(event).inspect_err(|_| self.bus.failed_event(event))?,
            37 => return Err(Error::Controller),
            _ => return Err(Error::Unsupported),
        }
        Ok(())
    }

    fn drain(&mut self, budget: usize) -> Result<usize> {
        if self.failed || self.stopped { return Err(Error::Controller); }
        let mut count = 0;
        let mut cursor = self.events;
        let dispatch = (|| {
            for _ in 0..budget {
                let offset = cursor.0 * 16;
                let control = self.bus.read_word(offset + 12)?;
                let cycle = control & 1 != 0;
                if cycle != cursor.1 { break; }
                self.bus.acquire();
                let parameter = u64::from(self.bus.read_word(offset)?)
                    | (u64::from(self.bus.read_word(offset + 4)?) << 32);
                let event = Trb { parameter, status: self.bus.read_word(offset + 8)?, control };
                self.dispatch(event)?;
                cursor = self.owner()?.event(cursor.0, cycle)?;
                count += 1;
            }
            Ok(())
        })();
        // Commit only the dispatched prefix, even if the next event failed.
        // IP must clear before releasing EHB or we can erase a new interrupt.
        let result = (|| {
            if count != 0 {
                self.bus.write_reg(self.op + 4, 1 << 3)?;
                self.bus.write_reg(self.runtime, 1 | if self.interrupts { 2 } else { 0 })?;
                self.reg64(self.runtime + 0x18, (self.bus.base() + (cursor.0 * 16) as u64) | 8)?;
                self.events = cursor;
            }
            dispatch?;
            if self.bus.read_reg(self.op + 4)? & ((1 << 2) | (1 << 12)) != 0 {
                return Err(Error::Controller);
            }
            Ok(count)
        })();
        if result.is_err() { self.freeze(); }
        result
    }
    fn transfer_event(&mut self,e:Trb)->Result<()> {
        let slot=e.slot();let index=usize::from(slot);
        if index==0 || index>self.slot_limit {return Err(Error::Completion);}
        if e.control & 4 != 0 || e.endpoint() == 0 { return Err(Error::Completion); }
        let retiring = self.fencing == Some((slot, e.endpoint()))
            || self.slots[index].as_ref().is_some_and(|s| s.failed);
        // Idle endpoints (including idle UAS streams) can report the empty
        // next position with no outstanding class receipt to dispatch.
        if retiring && matches!(e.completion(),26..=28) {
            for (_,stream) in self.owner()?.bindings(slot)?.into_iter().filter(|b| b.0 == e.endpoint()) {
                if e.parameter == self.owner()?.dequeue(slot,e.endpoint(),stream)? & !1 { return Ok(()); }
            }
        }
        if e.endpoint()==1 {
            if retiring {
                return self.control_wait.as_ref().ok_or(Error::Completion)?.during_stop(e);
            }
            if self.control_result.is_some() {return Err(Error::Completion);}
            let result=self.control_wait.as_mut().ok_or(Error::Completion)?.accept(e)?;
            if matches!(result, Some(Ok(_))) { self.owner()?.complete(slot,1,e.parameter)?; }
            self.control_result=result;
            return Ok(());
        }
        if self.slots[index].as_ref().and_then(|s|s.recording.as_ref()).is_some_and(|s|s.endpoint()==e.endpoint()) {return self.capture_event(e, retiring);}
        if self.audio_wait.iter().any(|p|p.slot==slot && p.endpoint==e.endpoint()) || self.slots[index].as_ref().and_then(|s|s.audio.as_ref()).is_some_and(|a|a.profile.endpoint.context_index()==e.endpoint()) {return self.audio_event(e, retiring);}
        if self.bulk_wait.iter().any(|p|p.slot==slot && p.endpoint==e.endpoint()) {
            return self.bulk_event(e, retiring);
        }
        let s=self.slots[index].as_mut().ok_or(Error::Completion)?;
        let channel=s.hid.iter().position(|h|h.endpoint==e.endpoint()).ok_or(Error::Completion)?;
        let h=&s.hid[channel];
        if retiring {
            let owned = h.pending.iter().any(|&(address,_)| address == e.parameter);
            if owned { return Ok(()); }
            return Err(Error::Completion);
        }
        let &(expected,payload)=h.pending.front().ok_or(Error::Completion)?;
        let residual=e.status&0x00ff_ffff;
        if expected!=e.parameter || residual>u32::from(h.packet) || (e.completion()==1 && residual!=0) {
            return Err(Error::Completion);
        }
        // An unplugged port can complete its outstanding TD with USB transaction
        // error; the port change path disables the slot before any memory reuse.
        if e.completion()==4 {
            let port=s.route.root_port();
            if let Some(parent)=s.parent {
                let child=s.route.port();s.failed=true;
                if let Some(Hid::Hub(h))=self.slots[usize::from(parent)].as_mut().and_then(|s|s.hid.first_mut()).map(|h|&mut h.state) {h.changes|=1<<child;return Ok(());}
            }
            if self.bus.read_reg(self.op+0x400+(usize::from(port)-1)*16)?&1==0 {self.pending_ports|=1<<port;return Ok(());}
            return Err(Error::Completion);
        }
        if !matches!(e.completion(),1|13) { return Err(Error::Completion); }
        let n=usize::from(h.packet)-residual as usize;let mut bytes=[0;64];
        if n!=0 { self.bus.read_bytes(payload,&mut bytes[..n])?; }
        self.owner()?.complete(slot,e.endpoint(),e.parameter)?;
        let h=&mut self.slots[index].as_mut().unwrap().hid[channel];
        h.pending.pop_front();
        // A terminating zero-length USB packet is not an empty HID report.
        // usb-host can expose it after an exact-maxpacket gadget transfer.
        // Retire/rearm this TD without changing held keys or pointer state.
        if n==0 && e.completion()==13 {return self.submit_interrupt(slot,channel);}
        h.reports = h.reports.saturating_add(1);
        let mut sink=Collect(&mut self.output);
        let result=match &mut h.state {
            Hid::Consumer(c)=>c.input(&bytes[..n],&mut sink),
            Hid::Keyboard(k)=>k.report(&bytes[..n],&mut sink),Hid::Pointer(p)=>p.report(&bytes[..n],&mut sink),Hid::Wacom(p)=>p.report(&bytes[..n],&mut sink),
            Hid::Hub(h)=>{
                h.changes |= h.descriptor.changes(&bytes[..n]).map_err(|error| {
                    self.bus.hid_report_rejected(slot, e.endpoint(), e.completion(), &bytes[..n]);
                    error
                })?;
                return Ok(());
            },
        };
        if let Err(error)=result {
            h.rejected = h.rejected.saturating_add(1);
            if h.rejected == 1 { self.bus.hid_report_rejected(slot,e.endpoint(),e.completion(),&bytes[..n]); }
            // A bad class payload consumes only its own completed TD. Bulk
            // storage, Ethernet and sibling HID endpoints still own live work.
            if error != Error::Descriptor { return Err(error); }
        }
        if self.output.len()>4096 {return Err(Error::Busy);}
        // The completed buffer can now return to the receive queue.
        self.submit_interrupt(slot,channel)
    }
    fn control(&mut self,slot:u8,setup:[u8;8],payload:&mut[u8])->Result<usize> {
        if self.failed || self.stopped {return Err(Error::Controller);}
        if slot==0 || usize::from(slot)>self.slot_limit {return Err(Error::Bounds);}
        if self.control_wait.is_some() {return Err(Error::Busy);}
        let base=slot_base(slot);let data=self.bus.base()+(base+CONTROL_BUFFER) as u64;
        let td=ControlTd::new(setup,data,payload.len().min(CONTROL_CAPACITY))?;
        self.slots[usize::from(slot)].as_ref().ok_or(Error::Disconnected)?;
        let mut retired_timeout = false;
        let result=(|| {
            let ring = base + 0x2000;
            self.publish_batch(ring,slot,1,1,td.entries(),|c,offset,address| {
                if offset == 0 {
                    let dma = c.bus.base() + ring as u64;
                    let owner = c.owner()?;
                    let stage = |i| owner.position(dma,i).map(|p| dma + (p.0*16) as u64);
                    let data = td.data.map(|_| stage(1)).transpose()?;
                    let status = stage(td.entries()-1)?;
                    c.control_wait = Some(PendingControl::new(slot,td,address,data,status)?);
                    c.control_result = None;
                    if !td.incoming && td.length!=0 {c.bus.write_bytes(base+CONTROL_BUFFER,&payload[..td.length])?;}
                    Ok(td.setup)
                } else if offset == 1 { Ok(td.data.unwrap_or(td.status)) }
                else { Ok(td.status) }
            })?;
            let start=self.bus.now_ns();
            for _ in 0..2_000_000 {
                self.drain(ENTRIES)?;
                if let Some(result)=self.control_result.take() {
                    if result==Err(Error::Stall) {
                        self.fence_endpoint(slot,1,Some(2),false)?;
                        self.control_wait=None;
                        return Err(Error::Stall);
                    }
                    let transferred=result?;
                    self.control_wait=None;
                    if td.incoming && transferred!=0 {self.bus.read_bytes(base+CONTROL_BUFFER,&mut payload[..transferred])?;}
                    return Ok(transferred);
                }
                if self.bus.now_ns().saturating_sub(start)>1_000_000_000 {break;}
            }
            let timeout = self.bus.timeout("control", usize::from(slot), u32::from_le_bytes([setup[0],setup[1],setup[2],setup[3]]));
            // Stop EP0 before skipping its timed-out TD. Both commands drain
            // events, so keep PendingControl alive until the dequeue is set.
            self.fence_endpoint(slot,1,Some(1),false)?;
            self.control_wait = None;
            self.control_result = None;
            retired_timeout = true;
            Err(timeout)
        })();
        // Any error after publication retains ownership. Endpoint recovery must
        // explicitly retire/reset this TD before another request can reuse it.
        if let Err(error) = result { self.bus.control_failed(slot, setup, error); }
        if result.is_err() && result!=Err(Error::Stall) && !retired_timeout {self.freeze();}
        result
    }
    fn descriptor(&mut self,slot:u8,kind:u8,index:u16,bytes:&mut[u8])->Result<()> {
        let n=u16::try_from(bytes.len()).map_err(|_|Error::Bounds)?;
        let transferred=self.control(slot,[if kind==0x22{0x81}else{0x80},6,0,kind,index as u8,(index>>8) as u8,n as u8,(n>>8) as u8],bytes)?;if transferred!=bytes.len(){return Err(Error::Descriptor);}Ok(())
    }
    fn configuration(&mut self,slot:u8,index:u8)->Result<Vec<u8>> {
        let mut header=[0;9];
        if self.control(slot,[0x80,6,index,2,0,0,9,0],&mut header)?!=9 || header[0]!=9 || header[1]!=2 {return Err(Error::Descriptor);}
        let length=u16::from_le_bytes([header[2],header[3]]);
        if !(9..=CONTROL_CAPACITY).contains(&usize::from(length)){return Err(Error::Descriptor);}
        let mut bytes=alloc::vec![0;usize::from(length)];
        if self.control(slot,[0x80,6,index,2,0,0,length as u8,(length>>8) as u8],&mut bytes)?!=usize::from(length) || bytes[..9]!=header {return Err(Error::Descriptor);}
        Ok(bytes)
    }
    fn input_context(&mut self,slot:u8,flags:u32)->Result<usize> {
        let base=slot_base(slot)+0x1000;
        self.bus.write_bytes(base,&[0;2112])?;self.bus.write_word(base+4,flags)?;Ok(base)
    }
    fn configure_port(&mut self,port:u8)->Result<()> {
        let offset=self.op+0x400+(usize::from(port)-1)*16;
        let status=self.bus.read_reg(offset)?;
        if status&1==0 {return Ok(());}
        // Preserve only power; all change bits and PED have write-one semantics.
        self.bus.write_reg(offset,(status&(1<<9))|(1<<4))?;
        self.wait_register(offset,1<<4,0)?;
        let enabled = self.bus.read_reg(offset)?;
        if enabled & 3 != 3 {return Err(Error::Disconnected);}
        let speed=((enabled>>10)&15) as u8;
        if !matches!(speed,1..=5) {return Err(Error::Unsupported);}
        self.configure_device(Route::root(port)?,None,speed)
    }
    fn configure_device(&mut self,route:Route,parent:Option<u8>,speed:u8)->Result<()> {
        self.owner()?.preflight(1)?;
        let slot=self.command(Trb::new(9,0,0,0))?.slot();
        if slot==0 || usize::from(slot)>self.slot_limit || self.slots[usize::from(slot)].is_some() {self.freeze();return Err(Error::Completion);}
        self.owner()?.enable(slot)?;
        let base=slot_base(slot);
        self.bus.write_bytes(base,&[0;0x5000])?;
        let translator = match parent.and_then(|id| self.slots[usize::from(id)].as_ref().map(|hub| (id, hub))) {
            Some((id, hub)) if speed <= 2 && hub.speed == 3 => u32::from(id) | (u32::from(route.port()) << 8),
            Some((_, hub)) if speed <= 2 => hub.translator,
            _ => 0,
        };
        self.slots[usize::from(slot)]=Some(Slot{speed,translator,identity:None,generation:self.next_generation,capture_region:None,recording:None,capture:Vec::new(),video_config:None,video:Vec::new(),audio:None,storage:Vec::new(),route,parent,failed:false,hid:Vec::new()});
        self.next_generation=self.next_generation.checked_add(1).ok_or(Error::Bounds)?;
        self.write64(DCBAA+usize::from(slot)*8,self.bus.base()+base as u64)?;
        let input=self.input_context(slot,3)?;
        self.bus.write_word(input+self.context,route.string()|(u32::from(speed)<<20)|(1<<27))?;
        self.bus.write_word(input+self.context+4,u32::from(route.root_port())<<16)?;
        self.bus.write_word(input+self.context+8,translator)?;
        let ep=input+2*self.context;
        let initial_packet=if speed>=4{512}else if speed==3{64}else{8};
        self.bus.write_word(ep+4,initial_packet<<16|4<<3|3<<1)?;
        self.write64(ep+8,(self.bus.base()+(base+0x2000) as u64)|1)?;self.bus.write_word(ep+16,8)?;
        self.bus.publish();self.command(Trb::new(11,self.bus.base()+input as u64,0,u32::from(slot)<<24))?;
        self.owner()?.address(slot)?;
        self.bind(slot,1,0,base+0x2000)?;
        let mut first=[0;8];self.descriptor(slot,1,0,&mut first)?;
        if first[0]!=18 || first[1]!=1 || (if speed>=4{first[7]!=9}else{!matches!(first[7],8|16|32|64)}) {return Err(Error::Descriptor);}
        let packet=if speed>=4{512}else{u32::from(first[7])};
        if packet!=initial_packet {
            let input=self.input_context(slot,2)?;
            let mut ctx=[0;64];self.bus.read_bytes(base+self.context,&mut ctx[..self.context])?;
            self.bus.write_bytes(input+2*self.context,&ctx[..self.context])?;
            let old=self.bus.read_word(input+2*self.context+4)?;
            self.bus.write_word(input+2*self.context+4,(old&0xffff)|(packet<<16))?;
            self.bus.publish();self.command(Trb::new(13,self.bus.base()+input as u64,0,u32::from(slot)<<24))?;
        }
        let mut device=[0;18];self.descriptor(slot,1,0,&mut device)?;
        if device[0]!=18 || device[1]!=1 || device[17]==0 {return Err(Error::Descriptor);}
        let identity = (u16::from_le_bytes([device[8], device[9]]), u16::from_le_bytes([device[10], device[11]]));
        self.slots[usize::from(slot)].as_mut().ok_or(Error::Disconnected)?.identity = Some(identity);
        let config=self.configuration(slot,0)?;
        let parsed=crate::configuration::Configuration::parse(&config)?;
        use crate::ethernet::{Interface, Mode, Selection};
        let is_ethernet = |i: &crate::configuration::Interface<'_>| {
            i.alternate == 0 && matches!((i.class, i.subclass, i.protocol), (2, 6, 0) | (2, 2, 255))
        };
        let selection = self.network_selection;
        let first_mode = parsed.interfaces.iter().find(|i| is_ethernet(i))
            .map(|i| Interface::parse(&parsed, i.number)).transpose()?.map(|i| i.mode);
        // Some adapters expose a vendor-specific first configuration and ECM later.
        if !first_mode.is_some_and(|mode| selection.accepts(mode)
            && (selection != Selection::Auto || matches!(mode, Mode::Cdc { .. }))) {
            for index in 1..device[17] {
                let bytes = self.configuration(slot, index)?;
                let alternate = crate::configuration::Configuration::parse(&bytes)?;
                for control in alternate.interfaces.iter().filter(|i| is_ethernet(i)) {
                    let candidate = Interface::parse(&alternate, control.number)?;
                    if selection.accepts(candidate.mode)
                        && (selection != Selection::Auto || matches!(candidate.mode, Mode::Cdc { .. })) {
                        return self.configure_functions(slot, speed, &device, &bytes);
                    }
                }
            }
            if first_mode.is_some_and(|mode| !selection.accepts(mode)) {
                return Err(Error::Unsupported);
            }
        }
        self.configure_functions(slot,speed,&device,&config)
    }
    fn configure_functions(&mut self,slot:u8,speed:u8,device:&[u8;18],config:&[u8])->Result<()> {
        let parsed=crate::configuration::Configuration::parse(config)?;
        let mut video=Vec::new();
        for stream in parsed.interfaces.iter().filter(|i|(i.class,i.subclass,i.alternate)==(14,2,0)) {
            let modes=crate::video::modes(stream)?;
            if !modes.is_empty(){video.push((stream.number,modes));}
        }
        let bulk:Vec<_>=parsed.interfaces.iter().filter(|i| {
            i.alternate == 0 && (i.class == 8 || matches!((i.class, i.subclass, i.protocol), (2, 6, 0) | (2, 2, 255)))
        }).collect();
        let audio:Vec<_>=parsed.interfaces.iter().filter(|i|i.alternate==0 && (i.class,i.subclass)==(1,1)).collect();
        // Audio retains one owner; bulk functions each own separate rings and DMA.
        if audio.len()>1 {return Err(Error::Unsupported);}
        let has_hid=parsed.interfaces.iter().any(|i|i.alternate==0 && i.class==3);
        let is_hub=device[4]==9;
        if is_hub && (!bulk.is_empty() || !audio.is_empty() || has_hid) {return Err(Error::Unsupported);}
        let hid=if has_hid {hid_interfaces(config)?}else{Vec::new()};
        if !is_hub && hid.is_empty() && bulk.is_empty() && audio.is_empty() && video.is_empty() {
            // Keep the addressed slot until disconnect, even without a class driver.
            self.connected+=1;
            return Ok(());
        }
        self.control(slot,[0,9,parsed.value,0,0,0,0,0],&mut[])?;
        if !video.is_empty() {
            let owner = self.slots[usize::from(slot)].as_mut().ok_or(Error::Disconnected)?;
            owner.video_config = Some(config.into());
            owner.video = video;
        }
        for i in bulk {
            if i.class==2 {
                let interface=crate::ethernet::Interface::parse(&parsed,i.number)?;
                if !self.network_selection.accepts(interface.mode){return Err(Error::Unsupported);}
                self.configure_ethernet(slot,speed,interface)?;
            }else if i.protocol==0x62 {
                self.configure_uas(slot,speed,crate::uas::Interface::parse(&parsed,i.number,0)?)?;
            }else{
                self.configure_storage(slot,speed,crate::bot::Interface::parse(&parsed,i.number)?)?;
            }
        }
        if let Some(i)=audio.first() {
            let capture=crate::audio::CaptureProfile::discover(&parsed,i.number)?;
            self.slots[usize::from(slot)].as_mut().ok_or(Error::Disconnected)?.capture=capture;
            self.configure_audio(slot,speed,crate::audio::Profile::parse(&parsed,i.number,1)?)?;
        }
        if is_hub || !hid.is_empty(){self.configure_hid(slot,speed,device,config,hid)?;}
        self.connected+=1;
        Ok(())
    }
    fn configure_hid(&mut self,slot:u8,speed:u8,device:&[u8;18],config:&[u8],hid:Vec<crate::descriptors::HidInterface>)->Result<()> {
        let base=slot_base(slot);
        let is_hub=device[4]==9;
        let interfaces=if is_hub {
            let h=hub::Interface::parse(&config)?;
            alloc::vec![crate::descriptors::HidInterface{configuration:h.configuration,interface:0,protocol:255,boot:false,endpoint:h.endpoint,packet:h.packet,interval:h.interval,report_bytes:0}]
        }else{hid};
        if interfaces.len()>15{return Err(Error::Unsupported);}
        self.owner()?.preflight(interfaces.len())?;
        for iface in &interfaces {
            let channel = self.slots[usize::from(slot)].as_ref().ok_or(Error::Controller)?.hid.len();
            let (ring,_)=hid_dma(slot,channel);
            if channel!=0 {self.bus.write_bytes(ring,&[0;0x2000])?;}
            let hid=if is_hub {Hid::Hub(self.initialize_hub(slot,iface.packet,speed,device[8..14]==[9,4,0xaa,0x55,1,1])?)}else if crate::wacom::Pen::matches(device) {
                if iface.protocol!=2 || !iface.boot || iface.packet!=8 {return Err(Error::Descriptor);}
                self.control(slot,[0x21,9,2,3,iface.interface,0,1,0],&mut[2])?;
                // QEMU registers its absolute input handler on the first report
                // poll. Fetch once before waiting for change-only interrupts.
                let mut initial=[0;7];
                if self.control(slot,[0xa1,1,2,1,iface.interface,0,7,0],&mut initial)?!=7 {return Err(Error::Descriptor);}
                crate::wacom::Sample::parse(&initial)?;
                Hid::Wacom(crate::wacom::Pen::default())
            }else if iface.protocol==1 {
                self.control(slot,[0x21,11,0,0,iface.interface,0,0,0],&mut[])?;Hid::Keyboard(Keyboard::default())
            }else{
                let mut report=alloc::vec![0;usize::from(iface.report_bytes)];
                match self.descriptor(slot,0x22,u16::from(iface.interface),&mut report) {
                    Err(Error::Stall) if !iface.boot => continue,
                    result => result?,
                }
                // SET_PROTOCOL is defined only for boot interfaces. Report-only
                // tablets correctly STALL that request.
                if iface.boot {self.control(slot,[0x21,11,1,0,iface.interface,0,0,0],&mut[])?;}
                match Pointer::parse(&report) {
                    Ok(pointer) => Hid::Pointer(pointer),
                    // A report-only interface can carry consumer or vendor reports.
                    // Its siblings retain their own endpoint and report format.
                    Err(Error::Unsupported | Error::Descriptor) if !iface.boot => {
                        match crate::hid::ConsumerButtons::parse(&report) {
                            Ok(buttons) => Hid::Consumer(buttons),
                            Err(_) => continue,
                        }
                    }
                    Err(error) => return Err(error),
                }
            };
            if !is_hub {
                match self.control(slot,[0x21,10,0,0,iface.interface,0,0,0],&mut[]) {
                    Ok(_) => {},
                    // A device rejecting idle-rate configuration can deliver input on change.
                    Err(Error::Stall) => {},
                    Err(error) => return Err(error),
                }
            }
            let endpoint=(iface.endpoint&15)*2+1;
            let input=self.input_context(slot,1|(1<<endpoint))?;
            let mut slot_ctx=[0;64];self.bus.read_bytes(base,&mut slot_ctx[..self.context])?;self.bus.write_bytes(input+self.context,&slot_ctx[..self.context])?;
            let old=self.bus.read_word(input+self.context)?;self.bus.write_word(input+self.context,(old&0x07ff_ffff)|((old>>27).max(u32::from(endpoint))<<27))?;
            if let Hid::Hub(hub) = &hid {
                let slot_context = input + self.context;
                let flags = self.bus.read_word(slot_context)?;
                self.bus.write_word(slot_context, flags | (1 << 26))?;
                if speed == 3 {
                    let think_time = u32::from((hub.descriptor.characteristics >> 5) & 3);
                    let tt = self.bus.read_word(slot_context + 8)?;
                    self.bus.write_word(slot_context + 8, (tt & !(3 << 16)) | (think_time << 16))?;
                }
                let ports = self.bus.read_word(slot_context + 4)?;
                self.bus.write_word(slot_context + 4, (ports & 0x00ff_ffff) | (u32::from(hub.descriptor.ports) << 24))?;
            }
            let ep=input+(usize::from(endpoint)+1)*self.context;
            self.bus.write_word(ep,u32::from(interval(speed,iface.interval)?)<<16)?;
            self.bus.write_word(ep+4,u32::from(iface.packet)<<16|7<<3|3<<1)?;
            self.write64(ep+8,(self.bus.base()+ring as u64)|1)?;
            self.bus.write_word(ep+16,u32::from(iface.packet)|(u32::from(iface.packet)<<16))?;
            self.bus.publish();self.command(Trb::new(12,self.bus.base()+input as u64,0,u32::from(slot)<<24))?;
            self.bind(slot,endpoint,0,ring)?;
            let s=self.slots[usize::from(slot)].as_mut().unwrap();
            let depth=if matches!(hid,Hid::Pointer(_)) {POINTER_RECEIVE_DEPTH}else{1};
            s.hid.push(HidChannel{reports:0,rejected:0,interface:iface.interface,endpoint,packet:iface.packet,state:hid,pending:VecDeque::with_capacity(depth),next_buffer:0,depth});
            if iface.protocol==1 {
                match self.keyboard_report(slot,iface.interface,self.leds) {
                    Ok(()) | Err(Error::Stall) => {},
                    Err(error) => return Err(error),
                }
            }
        }
        if !is_hub {for channel in 0..self.slots[usize::from(slot)].as_ref().unwrap().hid.len(){self.submit_interrupt(slot,channel)?;}}
        Ok(())
    }
    fn submit_interrupt(&mut self,slot:u8,channel:usize)->Result<()> {
        let (ring,base)=hid_dma(slot,channel);
        let dma=self.bus.base();
        let index=usize::from(slot);
        let h=self.slots[index].as_mut().and_then(|s|s.hid.get_mut(channel)).ok_or(Error::Controller)?;
        if h.pending.len()==h.depth {return Err(Error::Busy);}
        let endpoint=h.endpoint;
        let count=h.depth-h.pending.len();
        self.publish_batch(ring,slot,u32::from(endpoint),count,1,|c,_,address| {
            let h=&mut c.slots[index].as_mut().unwrap().hid[channel];
            let payload=base+h.next_buffer*64;
            h.pending.push_back((address,payload));
            h.next_buffer=(h.next_buffer+1)%h.depth;
            Ok(Trb::new(1,dma+payload as u64,u32::from(h.packet),(1<<5)|(1<<2)))
        })
    }
    fn service_ports(&mut self)->Result<()> {
        let pending=core::mem::take(&mut self.pending_ports);
        for port in 1..=self.ports {
            if pending&(1<<port)==0 {continue;}
            let offset=self.op+0x400+(usize::from(port)-1)*16;
            let status=self.bus.read_reg(offset)?;
            self.bus.write_reg(offset,(status&(1<<9))|(status&0x00fe_0000))?;
            let route=Route::root(port)?;
            let existing=self.slots.iter().position(|s|s.as_ref().is_some_and(|s|s.route==route));
            if existing.is_some() {
                if status&1==0 || status&(1<<17)!=0 {self.disconnect_branch(route)?;}
                else {continue;}
            }
            if status&1!=0 {self.configure_port(port).inspect_err(|&error| self.bus.discovery_failed("configure port",0,port,error))?;}
        }
        Ok(())
    }
    /// Refresh devices before selecting boot storage; USB2 connection changes
    /// can arrive after controller startup and before the runtime event loop.
    pub fn refresh_ports(&mut self) -> Result<()> {
        if self.failed || self.stopped { return Err(Error::Controller); }
        self.drain(ENTRIES).inspect_err(|&error| self.bus.discovery_failed("events",0,0,error))?;
        for port in 1..=self.ports { self.pending_ports |= 1 << port; }
        self.service_ports().inspect_err(|&error| {
            self.bus.discovery_failed("root ports",0,0,error);
            self.freeze();
        })?;
        self.service_hubs().inspect_err(|&error| {
            self.bus.discovery_failed("hubs",0,0,error);
            self.freeze();
        })
    }
    fn initialize_hub(&mut self,slot:u8,packet:u16,speed:u8,qemu:bool)->Result<Hub> {
        let descriptor_request = |length| {
            let mut request = hub::descriptor(length);
            if speed >= 4 { request[3] = 0x2a; }
            request
        };
        let mut header=[0;7];
        if self.control(slot,descriptor_request(7),&mut header)?!=7 {return Err(Error::Descriptor);}
        let length=if qemu{hub::Descriptor::qemu_length(&header)?}else{hub::Descriptor::length(&header)?};let mut bytes=alloc::vec![0;length];
        if self.control(slot,descriptor_request(length as u8),&mut bytes)?!=length {return Err(Error::Descriptor);}
        let descriptor=if qemu{hub::Descriptor::parse_qemu(&bytes)?}else{hub::Descriptor::parse(&bytes)?};
        if usize::from(packet)<descriptor.bitmap_bytes(){return Err(Error::Descriptor);}
        if speed >= 4 {
            let depth = self.slots[usize::from(slot)].as_ref().ok_or(Error::Disconnected)?.route.depth();
            self.control(slot,[0x20,12,depth,0,0,0,0,0],&mut[])?;
        }
        for port in 1..=descriptor.ports {self.control(slot,hub::power(port)?,&mut[])?;}
        let start=self.bus.now_ns();
        while self.bus.now_ns().saturating_sub(start) < descriptor.power_good_ns {
            core::hint::spin_loop();
        }
        Ok(Hub{descriptor,superspeed:speed>=4,changes:((1u32<<(descriptor.ports+1))-2) as u16})
    }
    fn hub_status(&mut self,slot:u8,port:u8)->Result<hub::PortStatus> {
        let mut bytes=[0;4];
        if self.control(slot,hub::status(port)?,&mut bytes)?!=4 {return Err(Error::Descriptor);}
        match self.slots[usize::from(slot)].as_ref().and_then(|s|s.hid.first()).map(|h|&h.state) {
            Some(Hid::Hub(h)) if h.superspeed => hub::PortStatus::parse_superspeed(&bytes),
            Some(Hid::Hub(_)) => hub::PortStatus::parse(&bytes),
            _ => Err(Error::Disconnected),
        }
    }
    fn hub_ack(&mut self,slot:u8,port:u8,status:hub::PortStatus)->Result<()> {
        for request in status.clear_requests(port)? {self.control(slot,request,&mut[])?;}Ok(())
    }
    fn disconnect_branch(&mut self,route:Route)->Result<()> {
        // Descendants must release endpoint ownership before their hub slot.
        for depth in (route.depth()..=5).rev() {
            for index in 1..=SLOTS {
                if !self.slots[index].as_ref().is_some_and(|s|s.route.depth()==depth && (s.route==route || s.route.below(route))) {continue;}
                let fence=self.disable_slot(index as u8);
                self.bulk_regions.retire(index as u8,fence)?;
                for p in self.audio_wait.iter_mut().filter(|p|usize::from(p.slot)==index){p.result=Some(Err(Error::Disconnected));}
                for p in self.bulk_wait.iter_mut().filter(|p|usize::from(p.slot)==index) {p.result=Some(Err(Error::Disconnected));}
                let mut s=self.slots[index].take().unwrap();let mut sink=Collect(&mut self.output);
                for h in &mut s.hid {match &mut h.state {
                    Hid::Consumer(c)=>c.disconnect(&mut sink),
                    Hid::Keyboard(k)=>k.disconnect(&mut sink),Hid::Pointer(p)=>p.disconnect(&mut sink),
                    Hid::Wacom(p)=>p.disconnect(&mut sink),Hid::Hub(_)=>{},
                }}
                self.write64(DCBAA+index*8,0)?;self.disconnected+=1;
            }
        }
        Ok(())
    }
    fn service_hub_port(&mut self,slot:u8,port:u8)->Result<()> {
        let route=self.slots[usize::from(slot)].as_ref().ok_or(Error::Disconnected)?.route.child(port)?;
        let status=self.hub_status(slot,port)?;self.hub_ack(slot,port,status)?;
        let existing=self.slots.iter().position(|s|s.as_ref().is_some_and(|s|s.route==route));
        if let Some(index)=existing {
            if !status.connected() || status.changes&1!=0 || !status.ready() {self.disconnect_branch(route)?;}
            else {
                if self.slots[index].as_ref().unwrap().failed {return Err(Error::Completion);}
                return Ok(());
            }
        }
        if !status.connected() {return Ok(());}
        self.control(slot,hub::reset(port)?,&mut[])?;
        let start=self.bus.now_ns();
        for _ in 0..2_000_000 {
            let status=self.hub_status(slot,port)?;
            if !status.connected(){self.hub_ack(slot,port,status)?;return Ok(());}
            if status.ready() {
                self.hub_ack(slot,port,status)?;
                return self.configure_device(route,Some(slot),status.speed()?);
            }
            if self.bus.now_ns().saturating_sub(start)>1_000_000_000 {
                return Err(self.bus.timeout("hub reset", usize::from(port), u32::from(status.status)));
            }
        }
        Err(Error::Timeout)
    }
    fn service_hubs(&mut self)->Result<()> {
        // New nested hubs may reuse a lower slot number. Iterate to a bounded
        // fixed point before rearming any level-triggered hub notification.
        for _ in 0..=SLOTS {
            let mut worked=false;
            for slot in 1..=SLOTS {
                let changes=match self.slots[slot].as_mut().and_then(|s|s.hid.first_mut()).map(|h|&mut h.state) {
                    Some(Hid::Hub(h))=>core::mem::take(&mut h.changes),_=>continue,
                };
                if changes==0 {continue;}worked=true;
                if changes&1!=0 {
                    let mut status=[0;4];
                    if self.control(slot as u8,[0xa0,0,0,0,0,0,4,0],&mut status)?!=4 {return Err(Error::Descriptor);}
                    if status[0]&2!=0 {return Err(Error::Controller);}
                    for bit in 0..2 {if status[2]&(1<<bit)!=0 {self.control(slot as u8,[0x20,1,bit,0,0,0,0,0],&mut[])?;}}
                }
                for port in 1..=15 {if changes&(1<<port)!=0 {
                    self.service_hub_port(slot as u8,port).inspect_err(|&error| self.bus.discovery_failed("hub port",slot as u8,port,error)).map_err(|error| match error {
                        Error::Descriptor => Error::Adapter("hub port descriptor", (slot << 8) | usize::from(port)),
                        other => other,
                    })?;
                }}
            }
            if !worked {
                for slot in 1..=SLOTS {
                    if self.slots[slot].as_ref().is_some_and(|s|s.hid.first().is_some_and(|h|matches!(h.state,Hid::Hub(_)) && h.pending.is_empty())) {self.submit_interrupt(slot as u8,0)?;}
                }
                return Ok(());
            }
        }
        Err(Error::Busy)
    }
    pub fn capabilities(&self)->Capabilities {
        let mut c=Capabilities::default();
        for h in self.slots.iter().flatten().flat_map(|s|&s.hid) {match &h.state {Hid::Keyboard(_)=>c.keyboard=true,Hid::Pointer(p)=>if p.absolute(){c.absolute_pointer=true}else{c.relative_pointer=true},Hid::Wacom(_)=>c.absolute_pointer=true,Hid::Hub(_)|Hid::Consumer(_)=>{}}}
        c
    }
    fn keyboard_report(&mut self,slot:u8,interface:u8,leds:u8)->Result<()> {
        self.control(slot,[0x21,9,0,2,interface,0,1,0],&mut[leds])?;Ok(())
    }
    pub fn set_led(&mut self,led:Led,enabled:bool)->Result<()> {
        if self.failed || self.stopped {return Err(Error::Controller);}
        let bit=match led {Led::NumLock=>1,Led::CapsLock=>2,Led::ScrollLock=>4};
        let leds=if enabled {self.leds|bit}else{self.leds&!bit};
        let mut found=false;
        for slot in 1..=SLOTS {
            let interfaces:Vec<_>=self.slots[slot].iter().flat_map(|s|&s.hid).filter_map(|h|matches!(h.state,Hid::Keyboard(_)).then_some(h.interface)).collect();
            for interface in interfaces {self.keyboard_report(slot as u8,interface,leds)?;found=true;}
        }
        self.leds=leds;
        if !found {return Err(Error::Unsupported);}
        Ok(())
    }
    pub fn poll(&mut self,budget:usize,sink:&mut dyn InputSink)->Result<usize> {
        if self.failed || self.stopped{return Err(Error::Controller);}
        let result=(||{let n=self.drain(budget.min(ENTRIES))?;self.service_ports()?;self.service_hubs()?;
            let events:Vec<_>=self.output.drain(..).collect();if !events.is_empty(){sink.batch(&events);}Ok(n)})();
        if result.is_err(){self.freeze();sink.batch(&[Event::Resynchronize]);}result
    }
    pub fn enable_interrupts(&mut self)->Result<()> {
        self.bus.write_reg(self.runtime,3)?;self.bus.write_reg(self.op,5)?;self.interrupts=true;Ok(())
    }
    pub fn prepare_wait(&mut self)->Result<bool> {
        if self.failed || self.stopped{return Err(Error::Controller);}
        let capture_ready = self.slots.iter().flatten().any(|slot|
            slot.recording.as_ref().is_some_and(capture::Stream::has_ready_packets));
        let ready=capture_ready || self.audio_wait.iter().any(|p|p.result.is_some()) || self.bulk_wait.iter().any(|p|p.result.is_some()) || self.pending_ports!=0 || self.slots.iter().flatten().flat_map(|s|&s.hid).any(|h|matches!(&h.state,Hid::Hub(h) if h.changes!=0)) || !self.output.is_empty() || (self.bus.read_word(self.events.0*16+12)? & 1 != 0)==self.events.1;
        self.bus.acquire();Ok(ready)
    }
    pub fn shutdown(&mut self)->Result<()> {
        if self.stopped{return Ok(());}
        // Quarantine before the first fallible shutdown write. HCHalted
        // suffices for disconnected receipts. Only HCRST drains native leases.
        if let Some(owner)=self.bus.ring_owner() { owner.freeze(); }
        let halt = self.bus.write_reg(self.runtime,1)
            .and_then(|_|self.bus.write_reg(self.op,0))
            .and_then(|_|self.wait_register(self.op+4,1,1));
        halt.inspect_err(|_|self.failed=true)?;
        self.bus.acquire();
        for p in &mut self.bulk_wait {p.result=Some(Err(Error::Disconnected));}
        for p in &mut self.audio_wait{p.result=Some(Err(Error::Disconnected));}
        self.interrupts=false;self.stopped=true;Ok(())
    }
    pub fn video_devices(&self) -> impl Iterator<Item=(DeviceId, &[crate::video::Mode])> {
        self.slots.iter().enumerate().filter_map(|(index, slot)| Some((index, slot.as_ref()?)))
            .filter(|(_, slot)| !self.stopped && !self.failed && !slot.failed)
            .flat_map(|(index, slot)| slot.video.iter().map(move |(interface, modes)| {
                (DeviceId { slot:index as u8, generation:slot.generation, interface:*interface }, modes.as_slice())
            }))
    }

    fn exposure_priority_address(&self, id: DeviceId) -> Result<(u8, u8)> {
        if self.stopped || self.failed { return Err(Error::Controller); }
        let slot = self.slots.get(usize::from(id.slot)).and_then(Option::as_ref)
            .filter(|slot| slot.generation == id.generation && !slot.failed).ok_or(Error::Disconnected)?;
        let config = crate::configuration::Configuration::parse(slot.video_config.as_deref().ok_or(Error::Unsupported)?)?;
        crate::video::exposure_priority(&config, id.interface).ok_or(Error::Unsupported)
    }

    pub fn dynamic_frame_rate(&mut self, id: DeviceId) -> Result<bool> {
        let (interface, terminal) = self.exposure_priority_address(id)?;
        let mut value = [0];
        if self.control(id.slot, [0xa1, 0x81, 0, 3, interface, terminal, 1, 0], &mut value)? != 1 {
            return Err(Error::Descriptor);
        }
        match value[0] { 0 => Ok(false), 1 => Ok(true), _ => Err(Error::Descriptor) }
    }

    /// Allow variable frame intervals for exposure, or request fixed cadence.
    pub fn set_dynamic_frame_rate(&mut self, id: DeviceId, enabled: bool) -> Result<()> {
        let (interface, terminal) = self.exposure_priority_address(id)?;
        let mut value = [u8::from(enabled)];
        if self.control(id.slot, [0x21, 1, 0, 3, interface, terminal, 1, 0], &mut value)? != 1 {
            return Err(Error::Descriptor);
        }
        Ok(())
    }

    pub fn negotiate_video(&mut self, id: DeviceId, mode: crate::video::Mode)
        -> Result<(u8, crate::configuration::Endpoint, usize, usize)> {
        let slot = self.slots.get(usize::from(id.slot)).and_then(Option::as_ref)
            .filter(|s| s.generation == id.generation && !s.failed).ok_or(Error::Disconnected)?;
        if slot.speed != 3 { return Err(Error::Unsupported); }
        let bytes = slot.video_config.clone().ok_or(Error::Unsupported)?;
        let config = crate::configuration::Configuration::parse(&bytes)?;
        crate::video::negotiate(&config, id.interface, mode, |setup, data| self.control(id.slot, setup, data))
    }

    pub fn describe(&self, out: &mut impl core::fmt::Write) -> core::fmt::Result {
        writeln!(out, "xhci failed={} stopped={} connected={} disconnected={}", self.failed, self.stopped, self.connected, self.disconnected)?;
        for (id, slot) in self.slots.iter().enumerate().filter_map(|(i,s)| Some((i,s.as_ref()?))) {
            let Some((vendor, product)) = slot.identity else { continue };
            writeln!(out, "usb slot={id} port={} route={:#x} id={vendor:04x}:{product:04x} failed={}", slot.route.root_port(), slot.route.string(), slot.failed)?;
            if let Some(audio) = &slot.audio { Self::describe_playback(audio, out)?; }
            for profile in &slot.capture {
                writeln!(out,"  audio-input interface={} alternate={} channels={} rate={} endpoint={:#x}",
                    profile.stream,profile.alternate,profile.channels,profile.sample_rate,profile.endpoint.address)?;
            }
            for (interface,modes) in &slot.video {
                writeln!(out,"  video interface={interface} modes={}",modes.len())?;
            }
            for channel in &slot.hid {
                if let Hid::Pointer(pointer)=&channel.state && let Some([x,y])=pointer.touchpad_resolution() { writeln!(out,"  touchpad-resolution x={x} y={y} counts/mm")?; }
                let class = match &channel.state { Hid::Consumer(_) => "media-keys", Hid::Keyboard(_) => "keyboard", Hid::Pointer(_) => "pointer", Hid::Wacom(_) => "pen", Hid::Hub(_) => "hub" };
                writeln!(out, "  {class} interface={} dci={} reports={} rejected={} armed={}", channel.interface, channel.endpoint, channel.reports, channel.rejected, !channel.pending.is_empty())?;
            }
        }
        Ok(())
    }
    pub fn devices(&self) -> impl Iterator<Item=(Route,u16,u16)> + '_ {
        self.slots.iter().flatten().filter_map(|slot| {
            slot.identity.map(|(vendor, product)| (slot.route, vendor, product))
        })
    }
    pub fn counts(&self)->(u64,u64) {(self.connected,self.disconnected)}
    pub fn bus_mut(&mut self)->&mut B {&mut self.bus}
}
