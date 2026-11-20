//! Bulk endpoint ownership shared with BOT. One bounded TD per endpoint;
//! control and HID events continue to drain while a bulk transfer is pending.
use super::*;
use crate::bot::{self,Data,TransferResult,Transport};
use crate::{uas,ethernet,configuration::Endpoint};
const CAPACITY:usize=4096;
pub(super) fn arena(slot:u8)->usize {0x40000+usize::from(slot)*0x90000}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
/// Controller-local function identity. Interface is the class control interface
/// (BOT/UAS interface, CDC/RNDIS control, or AudioControl), not an endpoint or LUN.
pub struct DeviceId {pub(super) slot:u8,pub(super) generation:u64,pub(super) interface:u8}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct StorageDevice {pub id:DeviceId,pub interface:bot::Interface}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct UasDevice {pub id:DeviceId,pub interface:uas::Interface}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct EthernetDevice {pub id:DeviceId,pub interface:ethernet::Interface}
pub(super) struct Storage {function:u8,region:usize,ethernet:Option<ethernet::Interface>,interface:Option<bot::Interface>,uas:Option<uas::Interface>,endpoints:Vec<Endpoint>,rings:Vec<Vec<Producer>>,streams:Vec<u16>,halted:Vec<bool>}
/// Receipt identity. Reusing a ring address or USB slot never reuses a token.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct BulkToken {controller:u64,id:DeviceId,sequence:u64}
pub(super) struct PendingBulk {pub slot:u8,pub endpoint:u8,address:u64,length:usize,incoming:bool,index:usize,lane:usize,stream:u16,pub retiring:bool,pub result:Option<Result<TransferResult>>,token:BulkToken,start:u64,timeout_ns:u64,observed:bool,persistent:bool}
pub struct BulkTransport<'a,B:Bus> {controller:&'a mut Controller<B>,id:DeviceId}
impl<B:Bus> Controller<B> {
    pub fn storage_devices(&self)->Vec<StorageDevice> {
        self.slots.iter().enumerate().flat_map(|(slot,s)|s.iter().flat_map(move |s|s.storage.iter().filter_map(move |storage| {
            let interface=storage.interface?;
            Some(StorageDevice{id:DeviceId{slot:slot as u8,generation:s.generation,interface:storage.function},interface})
        }))).collect()
    }
    pub fn uas_devices(&self)->Vec<UasDevice> {
        self.slots.iter().enumerate().flat_map(|(slot,s)|s.iter().flat_map(move |s|s.storage.iter().filter_map(move |storage| {
            let interface=storage.uas?;
            Some(UasDevice{id:DeviceId{slot:slot as u8,generation:s.generation,interface:storage.function},interface})
        }))).collect()
    }
    pub fn ethernet_devices(&self)->Vec<EthernetDevice> {
        self.slots.iter().enumerate().flat_map(|(slot,s)|s.iter().flat_map(move |s|s.storage.iter().filter_map(move |storage| {
            let interface=storage.ethernet?;
            Some(EthernetDevice{id:DeviceId{slot:slot as u8,generation:s.generation,interface:storage.function},interface})
        }))).collect()
    }
    pub(super) fn configure_ethernet(&mut self,slot:u8,speed:u8,interface:ethernet::Interface)->Result<()> {
        self.configure_bulk(slot,speed,alloc::vec![interface.input,interface.output,interface.notification],None,None,Some(interface))
    }
    /// Network RX and notifications can wait indefinitely for an IRQ. Explicit
    /// cancellation, unplug and shutdown retain the ordinary endpoint fences.
    pub fn submit_ethernet_receive(&mut self,id:DeviceId,endpoint:u8,length:usize)->Result<BulkToken> {
        let interface=self.storage_slot(id)?.ethernet.ok_or(Error::Unsupported)?;
        if length==0 || (endpoint!=interface.input.address && endpoint!=interface.notification.address) ||
            (endpoint==interface.notification.address && length>usize::from(interface.notification.packet)) {return Err(Error::Bounds);}
        let token=self.submit_bulk_in(id,endpoint,length)?;
        self.bulk_wait.iter_mut().find(|p|p.token==token).unwrap().persistent=true;
        Ok(token)
    }
    pub fn storage_transport(&mut self,id:DeviceId)->Result<BulkTransport<'_,B>> {
        self.storage_slot(id)?;Ok(BulkTransport{controller:self,id})
    }
    /// Removal already fenced the slot. Its old token must still be acquired
    /// or cancelled before a replacement disk can reuse the same endpoint.
    pub(crate) fn retiring_storage_transport(&mut self,id:DeviceId)->BulkTransport<'_,B>{BulkTransport{controller:self,id}}
    fn storage_slot(&self,id:DeviceId)->Result<&Storage> {
        if self.failed || self.stopped {return Err(Error::Controller);}
        let slot=self.slots.get(usize::from(id.slot)).and_then(|s|s.as_ref()).ok_or(Error::Disconnected)?;
        if slot.generation!=id.generation {return Err(Error::Disconnected);}
        slot.storage.iter().find(|s|s.function==id.interface).ok_or(Error::Unsupported)
    }
    fn storage_slot_mut(&mut self,id:DeviceId)->Result<&mut Storage> {
        self.storage_slot(id)?;
        self.slots[usize::from(id.slot)].as_mut().unwrap().storage.iter_mut().find(|s|s.function==id.interface).ok_or(Error::Unsupported)
    }
    pub(super) fn configure_storage(&mut self,slot:u8,speed:u8,interface:bot::Interface)->Result<()> {
        self.configure_bulk(slot,speed,alloc::vec![interface.input,interface.output],Some(interface),None,None)
    }
    pub(super) fn configure_uas(&mut self,slot:u8,speed:u8,mut interface:uas::Interface)->Result<()> {
        match interface.mode {
            uas::Mode::HighSpeed if speed==3=>{},
            uas::Mode::SuperSpeed{streams} if speed>=4 && self.max_streams!=0=>{
                interface.mode=uas::Mode::SuperSpeed{streams:streams.min(self.max_streams)};
            },
            _=>return Err(Error::Unsupported),
        }
        self.configure_bulk(slot,speed,alloc::vec![interface.command,interface.status,interface.input,interface.output],None,Some(interface),None)
    }
    fn configure_bulk(&mut self,slot:u8,speed:u8,endpoints:Vec<Endpoint>,interface:Option<bot::Interface>,uas:Option<uas::Interface>,ethernet:Option<ethernet::Interface>)->Result<()> {
        if endpoints.is_empty() || endpoints.len()>4{return Err(Error::Bounds);}
        for e in &endpoints {
            if e.attributes==3 && ethernet.is_some_and(|n|n.notification==*e) {
                interval(speed,e.interval)?;
                if !match speed {1=>e.packet<=64 && e.companion.is_none(),3=>e.packet<=1024 && e.companion.is_none(),4|5=>e.packet<=1024 && e.companion.is_some_and(|c|c.attributes==0 && c.burst==0 && (1..=e.packet).contains(&c.bytes_per_interval)),_=>false} {return Err(Error::Unsupported);}
                continue;
            }
            if e.attributes!=2 {return Err(Error::Unsupported);}
            if !match speed {1=>matches!(e.packet,8|16|32|64) && e.companion.is_none(),3=>e.packet==512 && e.companion.is_none(),4|5=>e.packet==1024 && e.companion.is_some_and(|c|(c.attributes==0 || uas.is_some()) && c.bytes_per_interval==0),_=>false} {return Err(Error::Unsupported);}
        }
        let function=interface.map(|i|i.number).or(uas.map(|i|i.number)).or(ethernet.map(|i|i.control)).ok_or(Error::Unsupported)?;
        let state=self.slots[usize::from(slot)].as_ref().ok_or(Error::Disconnected)?;
        if state.storage.iter().any(|s|s.function==function || s.endpoints.iter().any(|old|endpoints.iter().any(|new|old.address==new.address))) {return Err(Error::Descriptor);}
        self.slots[usize::from(slot)].as_mut().unwrap().storage.try_reserve(1).map_err(|_|Error::Bounds)?;
        // Reserve before publishing any context. A failed configuration retains
        // this region until the owning slot's Disable Slot fence succeeds.
        let allocation=self.bulk_regions.reserve(slot)?;
        let region=arena(allocation);let mut rings=Vec::new();let mut streams=Vec::new();
        for (index,e) in endpoints.iter().enumerate(){
            let count=if e.companion.is_some_and(|c|c.attributes!=0){
                match uas.map(|u|u.mode){Some(uas::Mode::SuperSpeed{streams})=>streams,_=>return Err(Error::Unsupported)}
            }else{0};
            let start=region+index*0x22000;
            let lanes=usize::from(count.max(1));
            for offset in (0..0x1000+lanes*0x2000).step_by(0x1000){self.bus.write_bytes(start+offset,&[0;0x1000])?;}
            let mut endpoint_rings=Vec::new();
            for lane in 0..lanes {
                let ring=Producer::new(self.bus.base()+(start+0x1000+lane*0x2000) as u64,ENTRIES)?;
                if count!=0{self.write64(start+(lane+1)*16,ring.dequeue()|2)?;}
                endpoint_rings.push(ring);
            }
            rings.push(endpoint_rings);streams.push(count);
        }
        if let Some(n)=ethernet {if n.alternate!=0 {
            self.control(slot,[1,11,n.alternate,0,n.data,0,0,0],&mut[])?;
        }}
        let flags=endpoints.iter().fold(1,|flags,e|flags|(1<<e.context_index()));
        let input=self.input_context(slot,flags)?;let mut context=[0;64];
        self.bus.read_bytes(slot_base(slot),&mut context[..self.context])?;
        self.bus.write_bytes(input+self.context,&context[..self.context])?;
        let last=endpoints.iter().map(|e|e.context_index()).max().unwrap();
        let old=self.bus.read_word(input+self.context)?;
        self.bus.write_word(input+self.context,(old&0x07ff_ffff)|((old>>27).max(u32::from(last))<<27))?;
        for (index,e) in endpoints.iter().enumerate() {
            let at=input+(usize::from(e.context_index())+1)*self.context;
            let interrupt=e.attributes==3;
            if interrupt {self.bus.write_word(at,u32::from(interval(speed,e.interval)?)<<16)?;}
            self.bus.write_word(at+4,(u32::from(e.packet)<<16)|(u32::from(e.companion.map_or(0,|c|c.burst))<<8)|if interrupt{7<<3}else if e.incoming(){6<<3}else{2<<3}|3<<1)?;
            if streams[index]!=0 {
                let entries=(u32::from(streams[index])+1).next_power_of_two();
                let max_pstreams=entries.trailing_zeros()-1;
                self.bus.write_word(at,(max_pstreams<<10)|(1<<15))?;
                self.write64(at+8,self.bus.base()+(region+index*0x22000) as u64)?;
            }else{self.write64(at+8,rings[index][0].dequeue())?;}
            let interval_bytes = if interrupt { e.companion.map_or(e.packet, |c| c.bytes_per_interval) } else { 0 };
            self.bus.write_word(at+16,u32::from(e.packet)|(u32::from(interval_bytes)<<16))?;
        }
        self.bus.publish();self.command(Trb::new(12,self.bus.base()+input as u64,0,u32::from(slot)<<24))?;
        let halted=alloc::vec![false;endpoints.len()];
        self.slots[usize::from(slot)].as_mut().unwrap().storage.push(Storage{function,region,ethernet,interface,uas,endpoints,rings,streams,halted});
        Ok(())
    }
    pub(super) fn reset_endpoint(&mut self,slot:u8,endpoint:u8,dequeue:u64)->Result<()> {
        let flags=(u32::from(slot)<<24)|(u32::from(endpoint)<<16);
        self.command(Trb::new(14,0,0,flags))?;
        self.command(Trb::new(16,dequeue,0,flags))?;Ok(())
    }
    pub(super) fn bulk_event(&mut self,event:Trb)->Result<()> {
        // Stop Endpoint can report the controller's dequeue position after
        // the last completed TD. This event acknowledges no transfer. Only
        // accept that position on a ring currently being fenced.
        if matches!(event.completion(),26..=28) && event.control&4==0 {
            for pending in self.bulk_wait.iter().filter(|p|p.retiring && p.slot==event.slot() && p.endpoint==event.endpoint()) {
                if pending.address == event.parameter { return Ok(()); }
                let storage = self.storage_slot(pending.token.id)?;
                let dequeue = storage.rings[pending.index][pending.lane].dequeue() & !1;
                if event.parameter == dequeue { return Ok(()); }
            }
        }
        let p=self.bulk_wait.iter_mut().find(|p|p.slot==event.slot() && p.endpoint==event.endpoint() && p.address==event.parameter).ok_or(Error::Completion)?;
        if event.control&4!=0 {return Err(Error::Completion);}
        // Disable Slot is the ownership fence while retiring a removed disk.
        // Any already queued event for this exact TD is consumed, not reused.
        if p.retiring {return Ok(());}
        if p.result.is_some(){return Err(Error::Completion);}
        let residual=(event.status&0xffffff) as usize;
        if residual>p.length {return Err(Error::Completion);}
        let stalled=match event.completion() {
            1 if residual==0=>false,13 if p.incoming=>false,6=>true,
            4=>{p.result=Some(Err(Error::Completion));return Ok(());},
            _=>return Err(Error::Completion),
        };
        p.result=Some(Ok(TransferResult{bytes:p.length-residual,stalled}));Ok(())
    }
    /// Publish one bounded IN TD without waiting. CPU output is acquired only
    /// by poll_bulk after the matching completion and DMA acquire.
    pub fn submit_bulk_in(&mut self,id:DeviceId,endpoint:u8,length:usize)->Result<BulkToken> {
        self.submit_bulk(id,endpoint,0,true,length,None)
    }
    /// Copies OUT bytes before publishing; the caller may immediately reuse them.
    pub fn submit_bulk_out(&mut self,id:DeviceId,endpoint:u8,bytes:&[u8])->Result<BulkToken> {
        self.submit_bulk(id,endpoint,0,false,bytes.len(),Some(bytes))
    }
    pub fn submit_bulk_in_stream(&mut self,id:DeviceId,endpoint:u8,stream:u16,length:usize)->Result<BulkToken>{
        self.submit_bulk(id,endpoint,stream,true,length,None)
    }
    pub fn submit_bulk_out_stream(&mut self,id:DeviceId,endpoint:u8,stream:u16,bytes:&[u8])->Result<BulkToken>{
        self.submit_bulk(id,endpoint,stream,false,bytes.len(),Some(bytes))
    }
    fn submit_bulk(&mut self,id:DeviceId,endpoint:u8,stream:u16,incoming:bool,length:usize,bytes:Option<&[u8]>)->Result<BulkToken> {
        let storage=self.storage_slot(id)?;
        let timeout_ns=if storage.interface.is_some() || storage.uas.is_some() {30_000_000_000}else{1_000_000_000};
        let index=storage.endpoints.iter().position(|e|e.address==endpoint && e.incoming()==incoming).ok_or(Error::Bounds)?;
        let e=storage.endpoints[index];let count=storage.streams[index];let base=storage.region;
        if (count==0 && stream!=0) || (count!=0 && (stream==0 || stream>count)){return Err(Error::Bounds);}
        let lane=usize::from(stream.saturating_sub(1));
        if endpoint!=e.address || length>CAPACITY {return Err(Error::Bounds);}
        if self.bulk_wait.iter().any(|p|p.slot==id.slot && p.endpoint==e.context_index() && p.stream==stream) || storage.halted[index] {return Err(Error::Busy);}
        let sequence=self.bulk_sequence.checked_add(1).ok_or(Error::Bounds)?;
        self.bulk_sequence=sequence;let token=BulkToken{controller:self.identity,id,sequence};
        self.bulk_wait.try_reserve(1).map_err(|_|Error::Bounds)?;
        let slot=id.slot;let region=base+index*0x22000+0x1000+lane*0x2000;let payload=region+0x1000;
        let result=(|| {
            if let Some(bytes)=bytes {self.bus.write_bytes(payload,bytes)?;}
            let dma_base=self.bus.base();
            let s=self.storage_slot_mut(id)?;
            let submission=s.rings[index][lane].submit(Trb::new(1,dma_base+payload as u64,length as u32,(1<<5)|if incoming{1<<2}else{0}))?;
            let address=self.publish_submission(region,submission)?;
            self.bulk_wait.push(PendingBulk{slot,endpoint:e.context_index(),address,length,incoming,index,lane,stream,retiring:false,result:None,token,start:self.bus.now_ns(),timeout_ns,observed:false,persistent:false});
            self.bus.write_reg(self.doorbell+usize::from(slot)*4,u32::from(e.context_index())|(u32::from(stream)<<16))?;
            Ok(token)
        })();
        if result.is_err(){self.failed=true;}result
    }
    fn pending_bulk(&self,token:BulkToken)->Result<&PendingBulk> {
        self.bulk_wait.iter().find(|p|p.token==token).ok_or(Error::Bounds)
    }
    /// Deadline to use when parking on IRQ/request events. Not a polling timer.
    pub fn bulk_deadline(&self,token:BulkToken)->Result<u64> {
        let p=self.pending_bulk(token)?;
        Ok(if p.persistent{u64::MAX}else{p.start.saturating_add(p.timeout_ns+1)})
    }
    fn bulk_wake_deadline(&self,token:BulkToken)->Result<u64>{
        let p=self.pending_bulk(token)?;
        if p.persistent{return Ok(u64::MAX);}
        // One progress receipt for a slow transfer, followed by its timeout;
        // no periodic polling interval is introduced for normal completions.
        Ok(p.start.saturating_add(if p.observed{p.timeout_ns+1}else{50_000_000}))
    }
    /// At most one event-ring drain on the pending path. Error/cancellation
    /// fences still use bounded command completion; normal I/O does not spin.
    /// Wrong/stale tokens or short output slices leave live ownership intact.
    pub fn poll_bulk(&mut self,token:BulkToken,output:&mut[u8])->Result<Option<TransferResult>> {
        let p=self.pending_bulk(token)?;
        if p.incoming && output.len()<p.length {return Err(Error::Bounds);}
        let (slot,index,lane,incoming)=(p.slot,p.index,p.lane,p.incoming);
        let mut recoverable=false;
        let result=(|| {
            // An intervening topology poll may already have disabled this slot.
            // Consume that receipt before reading any replacement slot state.
            if let Some(Err(error @ (Error::Disconnected|Error::Cancelled)))=self.pending_bulk(token)?.result {
                self.bulk_wait.retain(|p|p.token!=token);recoverable=true;return Err(error);
            }
            self.storage_slot(token.id)?;
            self.drain(ENTRIES)?;
            if self.root_removed(slot)? {return self.retire_removed(token).map(Some);}
            if let Some(completed)=self.bulk_wait.iter_mut().find(|p|p.token==token).unwrap().result.take() {
                let completed=match completed {
                    Ok(completed)=>completed,
                    Err(error)=>{self.quiesce_bulk(token,index)?;recoverable=true;return Err(error);},
                };
                let s=self.storage_slot_mut(token.id)?;
                if completed.stalled {s.halted[index]=true;}else{s.rings[index][lane].complete(1)?;}
                let region=s.region;
                self.bulk_wait.retain(|p|p.token!=token);
                if incoming {self.bus.read_bytes(region+index*0x22000+0x2000+lane*0x2000,&mut output[..completed.bytes])?;}
                return Ok(Some(completed));
            }
            let p=self.bulk_wait.iter_mut().find(|p|p.token==token).unwrap();
            let elapsed=self.bus.now_ns().saturating_sub(p.start);
            if !p.persistent && !p.observed && elapsed>=50_000_000 {self.bus.bulk_waiting(slot,p.endpoint,p.length);p.observed=true;}
            if !p.persistent && elapsed>p.timeout_ns {
                self.quiesce_bulk(token,index)?;recoverable=true;return Err(Error::Timeout);
            }
            Ok(None)
        })();
        if result.is_err() && result!=Err(Error::Disconnected) && !recoverable {self.failed=true;}result
    }
    /// No successful receipt or IN payload is published for a cancelled TD.
    /// Reuse is permitted only after Stop/Reset Endpoint + Set TR Dequeue.
    pub fn cancel_bulk(&mut self,token:BulkToken)->Result<()> {
        let p=self.pending_bulk(token)?;let index=p.index;
        if matches!(self.pending_bulk(token)?.result,Some(Err(Error::Disconnected|Error::Cancelled))) {self.bulk_wait.retain(|p|p.token!=token);return Ok(());}
        self.storage_slot(token.id)?;
        let result=self.quiesce_bulk(token,index);
        if result.is_err() && result!=Err(Error::Disconnected){self.failed=true;}result
    }
    fn bulk(&mut self,id:DeviceId,endpoint:u8,data:Data<'_>)->Result<TransferResult> {
        let (token,output)=match data {
            Data::In(bytes)=>(self.submit_bulk_in(id,endpoint,bytes.len())?,bytes),
            Data::Out(bytes)=>(self.submit_bulk_out(id,endpoint,bytes)?,&mut[][..]),
            Data::None=>return Err(Error::Bounds),
        };
        loop {
            if let Some(result)=self.poll_bulk(token,output)? {return Ok(result);}
            core::hint::spin_loop();
        }
    }
    fn quiesce_bulk(&mut self,token:BulkToken,index:usize)->Result<()> {
        let p=self.pending_bulk(token)?;let slot=p.slot;let endpoint=p.endpoint;
        // Stop/Reset Endpoint fences every stream on this endpoint. Retain
        // explicit cancelled receipts for peers instead of inventing success.
        let affected:Vec<_>=self.bulk_wait.iter().filter(|p|p.slot==slot && p.endpoint==endpoint && !p.retiring).map(|p|(p.token,p.lane,p.stream)).collect();
        for p in self.bulk_wait.iter_mut().filter(|p|affected.iter().any(|(t,_,_)|*t==p.token)){p.retiring=true;p.result=None;}
        let flags=(u32::from(slot)<<24)|(u32::from(endpoint)<<16);
        self.bus.acquire();
        let state=self.bus.read_word(slot_base(slot)+usize::from(endpoint)*self.context)?&7;
        match state {
            1=>{self.command(Trb::new(15,0,0,flags))?;},
            2=>{self.command(Trb::new(14,0,0,flags))?;},
            3=>{},
            _=>return Err(Error::Controller),
        }
        if self.root_removed(slot)? {return self.retire_removed(token).map(|_|());}
        for &(_,lane,stream) in &affected {
            let dequeue=self.storage_slot(token.id)?.rings[index][lane].dequeue();
            self.command(Trb::new(16,dequeue,u32::from(stream)<<16,flags))?;
        }
        let s=self.storage_slot_mut(token.id)?;
        for &(_,lane,_) in &affected{s.rings[index][lane].complete(1)?;}
        s.halted[index]=false;
        for p in self.bulk_wait.iter_mut().filter(|p|affected.iter().any(|(t,_,_)|*t==p.token)){p.result=Some(Err(Error::Cancelled));}
        self.bulk_wait.retain(|p|p.token!=token);
        self.bus.bulk_recovered(slot,endpoint);Ok(())
    }
    fn root_removed(&mut self,slot:u8)->Result<bool> {
        let root=self.slots[usize::from(slot)].as_ref().ok_or(Error::Disconnected)?.route.root_port();
        let status=self.bus.read_reg(self.op+0x400+(usize::from(root)-1)*16)?;
        let removed=status&1==0 || status&(1<<17)!=0;
        if removed {self.pending_ports|=1<<root;}
        Ok(removed)
    }
    fn retire_removed(&mut self,token:BulkToken)->Result<TransferResult> {
        let slot=self.pending_bulk(token)?.slot;
        let route=self.slots[usize::from(slot)].as_ref().ok_or(Error::Disconnected)?.route;
        self.disconnect_branch(route)?;
        self.bulk_wait.retain(|p|p.token!=token);
        Err(Error::Disconnected)
    }
    fn clear_bulk_halt(&mut self,id:DeviceId,endpoint:u8)->Result<()> {
        let s=self.storage_slot(id)?;
        let index=s.endpoints.iter().position(|e|e.address==endpoint).ok_or(Error::Bounds)?;
        let halted=s.halted[index];let stream_count=s.streams[index];
        let context=s.endpoints[index].context_index();
        if self.bulk_wait.iter().any(|p|p.slot==id.slot && p.endpoint==context){return Err(Error::Busy);}
        let result=(|| {
            self.control(id.slot,[2,1,0,0,endpoint,0,0,0],&mut[])?;
            if halted {
                let flags=(u32::from(id.slot)<<24)|(u32::from(context)<<16);
                self.command(Trb::new(14,0,0,flags))?;
                for lane in 0..usize::from(stream_count.max(1)) {
                    let ring=&self.storage_slot(id)?.rings[index][lane];
                    let dequeue=ring.dequeue();let pending=ENTRIES-2-ring.available();
                    let stream=if stream_count==0{0}else{lane as u32+1};
                    self.command(Trb::new(16,dequeue,stream<<16,flags))?;
                    if pending!=0{self.storage_slot_mut(id)?.rings[index][lane].complete(pending)?;}
                }
                self.storage_slot_mut(id)?.halted[index]=false;
            }
            Ok(())
        })();
        if result.is_err(){self.failed=true;}result
    }
}
impl<B:Bus> Transport for BulkTransport<'_,B> {
    fn control(&mut self,setup:[u8;8],data:&mut[u8])->Result<usize> {
        self.controller.storage_slot(self.id)?;self.controller.control(self.id.slot,setup,data)
    }
    fn bulk_in(&mut self,endpoint:u8,data:&mut[u8])->Result<TransferResult> {self.controller.bulk(self.id,endpoint,Data::In(data))}
    fn bulk_out(&mut self,endpoint:u8,data:&[u8])->Result<TransferResult> {self.controller.bulk(self.id,endpoint,Data::Out(data))}
    fn clear_halt(&mut self,endpoint:u8)->Result<()> {self.controller.clear_bulk_halt(self.id,endpoint)}
}

impl<B:Bus> bot::AsyncTransport for BulkTransport<'_,B> {
    type Token=BulkToken;
    fn submit_in(&mut self,endpoint:u8,length:usize)->Result<BulkToken>{self.controller.submit_bulk_in(self.id,endpoint,length)}
    fn submit_out(&mut self,endpoint:u8,bytes:&[u8])->Result<BulkToken>{self.controller.submit_bulk_out(self.id,endpoint,bytes)}
    fn poll_transfer(&mut self,token:BulkToken,bytes:&mut[u8])->Result<Option<TransferResult>>{self.controller.poll_bulk(token,bytes)}
    fn deadline(&self,token:BulkToken)->Result<u64>{self.controller.bulk_wake_deadline(token)}
    fn cancel(&mut self,token:BulkToken)->Result<()>{self.controller.cancel_bulk(token)}
}

impl<B:Bus> uas::Transport for BulkTransport<'_,B> {
    type Token=BulkToken;
    fn clear_halt(&mut self,endpoint:u8)->Result<()>{
        let storage=self.controller.storage_slot(self.id)?;
        let index=storage.endpoints.iter().position(|ep|ep.address==endpoint).ok_or(Error::Bounds)?;
        // Stop Endpoint is not a USB STALL. UAS task recovery must not issue
        // unsolicited CLEAR_FEATURE on running/stopped, non-halted pipes.
        if storage.halted[index]{self.controller.clear_bulk_halt(self.id,endpoint)}else{Ok(())}
    }
    fn submit_in(&mut self,endpoint:u8,stream:u16,length:usize)->Result<BulkToken>{self.controller.submit_bulk_in_stream(self.id,endpoint,stream,length)}
    fn submit_out(&mut self,endpoint:u8,stream:u16,bytes:&[u8])->Result<BulkToken>{self.controller.submit_bulk_out_stream(self.id,endpoint,stream,bytes)}
    fn poll(&mut self,token:BulkToken,bytes:&mut[u8])->Result<Option<TransferResult>>{self.controller.poll_bulk(token,bytes)}
    fn cancel(&mut self,token:BulkToken)->Result<()>{self.controller.cancel_bulk(token)}
    fn deadline(&self,token:BulkToken)->Result<u64>{self.controller.bulk_wake_deadline(token)}
}

impl<B:Bus> ethernet::setup::Control for BulkTransport<'_,B> {
    fn control(&mut self,setup:[u8;8],data:&mut[u8])->Result<usize> {
        self.controller.storage_slot(self.id)?.ethernet.ok_or(Error::Unsupported)?;
        self.controller.control(self.id.slot,setup,data)
    }
}

impl<B:Bus> ethernet::transmit::Transport for BulkTransport<'_,B> {
    type Token=BulkToken;
    fn submit(&mut self,endpoint:u8,bytes:&[u8])->Result<BulkToken> {
        let interface=self.controller.storage_slot(self.id)?.ethernet.ok_or(Error::Unsupported)?;
        if endpoint!=interface.output.address{return Err(Error::Bounds);}
        self.controller.submit_bulk_out(self.id,endpoint,bytes)
    }
    fn poll(&mut self,token:BulkToken)->Result<Option<TransferResult>>{self.controller.poll_bulk(token,&mut[])}
    fn cancel(&mut self,token:BulkToken)->Result<()>{self.controller.cancel_bulk(token)}
    fn deadline(&self,token:BulkToken)->Result<u64>{self.controller.bulk_wake_deadline(token)}
}

impl<B:Bus> ethernet::receive::Transport for BulkTransport<'_,B> {
    type Token=BulkToken;
    fn receive(&mut self,endpoint:u8,length:usize)->Result<BulkToken> {
        let interface=self.controller.storage_slot(self.id)?.ethernet.ok_or(Error::Unsupported)?;
        if endpoint!=interface.input.address{return Err(Error::Bounds);}
        self.controller.submit_ethernet_receive(self.id,endpoint,length)
    }
    fn poll(&mut self,token:BulkToken,bytes:&mut[u8])->Result<Option<TransferResult>>{self.controller.poll_bulk(token,bytes)}
    fn cancel(&mut self,token:BulkToken)->Result<()>{self.controller.cancel_bulk(token)}
}
