//! NVDEC channel sharing the retained renderer's external GPU address space.
//! Ring, method-save and instance backing remain owned through RM teardown/FLR.
use super::*;
use aluminos_acpi::host::{Host,HostError};
use crate::{nvidia_gsp_init as wire,nvidia_ce as ce};
const GROUP:u32=0xc400a06c;
const CONTEXT:u32=0xc4009067;
const CHANNEL:u32=0xc400c56f;
const OBJECT:u32=0xc40000b0;

pub(super) struct VideoQueue {
    memory:u64,va:u64,cpu:usize,instance:u64,class_engine:u32,token:u32,
    pending:Option<ce::ValueCompletion>,fenced:bool,failed:bool,serial:u32,put:u32,next:u32,entries:alloc::vec::Vec<[u32;2]>,
}

impl VideoQueue {
    pub(super) fn pending_serial(&self)->Option<u32> {self.pending.as_ref().map(|_|self.serial+1)}
}

impl RetainedDisplay {
    pub fn create_video_queue(&mut self)->Result<bool,Error> {
        if self.render.as_ref().is_none_or(|r|!r.live || r.video.is_some()) {return Err(HostError::Denied.into());}
        self.render.as_ref().ok_or(HostError::Invalid)?.channel.require_idle()?;
        let device=self._rm_state.0;let client=self.control.client;
        let classes=self.render_control(device,0x800292,&[0;804])?;
        let mut class=None;
        for candidate in [0xc9b0,0xc7b0,0xc6b0,0xc5b0] {
            if wire::class_supported(&classes,candidate).map_err(Error::GspInit)? {class=Some(candidate);break;}
        }
        let Some(class)=class else {return Ok(false);};
        let mut base=0u32;let mut descriptor=None;
        loop {
            let mut request=[0u8;3340];request[..4].copy_from_slice(&base.to_le_bytes());
            let table=self.render_control(self.control.subdevice,0x20801112,&request)?;
            let (found,next)=crate::nvidia_video::engine_descriptor(&table,base,0x1d).map_err(|_|HostError::Invalid)?;
            if let Some(found)=found {
                if descriptor.replace(found).is_some() {return Err(HostError::Invalid.into());}
            }
            match next {Some(next)=>base=next,None=>break}
        }
        let descriptor=descriptor.ok_or(HostError::Unsupported)?;
        let falcons=self.render_control(self.control.subdevice,0x208001b0,&[0;1284])?;
        let context_bytes=crate::nvidia_video::context_bytes(&falcons,descriptor).map_err(|_|HostError::Invalid)?;
        let allocation=context_bytes.div_ceil(4096)*4096;
        self.copy.ledger.admit(4)?;
        let (context_memory,context_va)=self.render_allocate_vram(allocation,65536)?;
        let context_physical=self.render.as_ref().unwrap().channel.vram_physical(context_memory)?;
        let zeros=alloc::vec![0u8;allocation as usize];
        upload_scanout_vram(self.copy.device,(context_physical,allocation),&zeros)?;
        let methods=self.render_control(self.control.subdevice,0x20802a08,&[0;4])?;
        let method_bytes=u32::from_le_bytes(methods[..4].try_into().unwrap()) as usize;
        if method_bytes==0 || method_bytes>1<<20 {return Err(HostError::Invalid.into());}
        let memory=self.render_allocate_memory(3*4096,4096)?;
        let (va,cpu,_)=self.render_memory_map(memory)?;
        let method_memory=self.render_allocate_memory(method_bytes.div_ceil(4096) as u64*4096,4096)?;
        let methods=self.render.as_ref().unwrap().channel.memory_physical(method_memory)?;
        let (instance_memory,_)=self.render_allocate_vram(65536,65536)?;
        let instance=self.render.as_ref().unwrap().channel.vram_physical(instance_memory)?;
        clear_instance_backing(self.copy.device,instance)?;
        let engine=wire::ChannelEngine::VideoDecode(0);
        let mut params=[0;28];params[8..12].copy_from_slice(&super::retained_render::VA.to_le_bytes());
        params[12..16].copy_from_slice(&engine.rm_type().to_le_bytes());
        self.render_request(wire::rm_alloc(self.control.sequence,client,device,GROUP,0xa06c,&params).map_err(Error::GspInit)?)?;
        let mut params=[0;12];params[..4].copy_from_slice(&super::retained_render::VA.to_le_bytes());
        self.render_request(wire::rm_alloc(self.control.sequence,client,GROUP,CONTEXT,0x9067,&params).map_err(Error::GspInit)?)?;
        self.render_request(wire::rm_engine_channel_at(self.control.sequence,client,GROUP,CHANNEL,CONTEXT,
            engine,instance,instance+4096,methods,method_bytes,va+4096).map_err(Error::GspInit)?)?;
        self.render_request(wire::rm_alloc(self.control.sequence,client,CHANNEL,OBJECT,class,
            &wire::video_allocation(0).map_err(Error::GspInit)?).map_err(Error::GspInit)?)?;
        // The Falcon object must exist before its externally mapped context
        // can be bound through the documented virtual-address promotion path.
        let promotion=crate::nvidia_video::promote(client,CHANNEL,0,context_va,context_bytes).map_err(|_|HostError::Invalid)?;
        self.render_control(self.control.subdevice,0x2080012b,&promotion)?;
        let mut query=[0;16];query[..4].copy_from_slice(&OBJECT.to_le_bytes());
        let object=self.render_control(CHANNEL,0x906f0101,&query)?;
        if u32::from_le_bytes(object[8..12].try_into().unwrap())!=class {return Err(HostError::Invalid.into());}
        let class_engine=u32::from_le_bytes(object[4..8].try_into().unwrap());
        crate::nvidia_video::release(class_engine,va+8192,1).map_err(|_|HostError::Invalid)?;
        let reply=self.render_control(CHANNEL,0xc36f0108,&[0;4])?;
        let token=u32::from_le_bytes(reply[..4].try_into().unwrap());
        // RAMFC non-stall routing follows the runlist engine, as for GR.
        // MC_ENGINE_IDX_NVDEC0 is 65; obtain its actual vector from firmware.
        let interrupts=self.render_control(self.control.subdevice,0x20800a5c,&[0;2112])?;
        let vector=wire::notification_vector(&interrupts,65).map_err(Error::GspInit)?;
        self.copy.irq.enable_video(self.copy.device,vector)?;
        // Publish ownership before enabling the runlist. Every failure retains backing.
        self.render.as_mut().unwrap().video=Some(VideoQueue {memory,va,cpu:cpu as usize,instance,
            class_engine,token,pending:None,fenced:false,failed:false,serial:0,put:0,next:0,entries:alloc::vec![[0;2];511]});
        self.render_control(GROUP,0xa06c0101,&[1,0,0])?;
        Ok(true)
    }
    pub fn video_begin_completion(&mut self)->Result<(),Error> {
        // SAFETY: an empty batch references only the retained internal fence.
        unsafe {self.video_begin_commands(&[])}
    }
    /// Trusted resident commands and referenced resources remain immutable and
    /// owned until completion. Failed publication quarantines the shared VM.
    pub unsafe fn video_begin_commands(&mut self,pushes:&[crate::nvidia_gr::Push])->Result<(),Error> {
        if self.control.failed {return Err(HostError::Denied.into());}
        let render=self.render.as_mut().filter(|r|r.live).ok_or(HostError::Invalid)?;
        let q=render.video.as_mut().ok_or(HostError::Invalid)?;
        if q.failed || q.pending.is_some() {return Err(HostError::Denied.into());}
        let serial=q.serial.checked_add(1).ok_or(HostError::Invalid)?;
        let words=crate::nvidia_video::completion(q.class_engine,q.va+8192,serial).map_err(|_|HostError::Invalid)?;
        let completion=crate::nvidia_gr::Push {address:q.va,bytes:(words.len()*4) as u32,incomplete:false,no_prefetch:false};
        if pushes.len()>510 {return Err(HostError::Invalid.into());}
        let count=pushes.len()+1;
        let next=crate::nvidia_gr::fifo_batch(pushes,completion,q.put,&mut q.entries[..count]).map_err(|_|HostError::Invalid)?;
        let ledger=&self.copy.ledger;
        let mut batch=ledger.reserve(channel::VIDEO,q.put,count,serial,0,words.len()*4)?;
        if batch.next!=next {return Err(HostError::Invalid.into());}
        render.channel.attach_vm(ledger,&batch)?;
        render.channel.begin_external_stream(pushes,ledger)?;
        q.failed=true;
        if video_userd(self.copy.device,q.instance,0x88,None).inspect_err(|_|channel::fault(ledger.epoch,channel::VIDEO))?!=q.put {
            channel::fault(ledger.epoch,channel::VIDEO);
            return Err(HostError::Denied.into());
        }
        // SAFETY: internal ring allocation is retained by the shared VM, and
        // previous semaphore plus GET completion revoked all GPU reads.
        unsafe {
            for (i,word) in words.iter().enumerate() {(q.cpu as *mut u32).add(i).write_volatile(*word);}
            for (i,entry) in q.entries[..count].iter().enumerate() {
                for (j,word) in entry.iter().enumerate() {
                    ((q.cpu+4096) as *mut u32).add(((q.put as usize+i)%512)*2+j).write_volatile(*word);
                }
            }
        }
        render.channel.memory_publish(q.memory).inspect_err(|_|channel::fault(ledger.epoch,channel::VIDEO))?;
        q.next=next;
        batch.commit().inspect_err(|_|channel::fault(ledger.epoch,channel::VIDEO))?;
        if video_userd(self.copy.device,q.instance,0x8c,Some(next))?!=next {
            return Err(HostError::Denied.into());
        }
        self.copy.device.bar_window(0,0xbb0000,4096)?.write32(0x90,q.token)?;
        q.pending=Some(ce::ValueCompletion::new(serial,self.copy.host.now_ns(),2_000_000_000,10_000_000));
        batch.published();
        q.fenced=false;q.failed=false;Ok(())
    }
    /// Qualify resident command submission and its shared-VM lifetime guard.
    pub fn video_verify_owned_stream(&mut self)->Result<(),Error> {
        let memory=self.render_allocate_memory(4096,4096)?;
        let (address,cpu,_)=self.render_memory_map(memory)?;
        let q=self.render.as_ref().and_then(|r|r.video.as_ref()).ok_or(HostError::Invalid)?;
        let words=crate::nvidia_video::release(q.class_engine,q.va+8192,0).map_err(|_|HostError::Invalid)?;
        // SAFETY: fresh owned allocation, no GPU reader until publication below.
        unsafe {core::ptr::copy_nonoverlapping(words.as_ptr(),cpu.cast::<u32>(),words.len());}
        let push=crate::nvidia_gr::Push {address,bytes:(words.len()*4) as u32,incomplete:false,no_prefetch:false};
        unsafe {self.video_begin_commands(&[push])?;}
        // Neither a second writer nor backing release may bypass NVDEC ownership.
        if self.render_begin_completion().is_ok()
            || !matches!(self.render_allocate_vram(65536,65536),Err(Error::Host(HostError::Denied)))
            || unsafe {self.render_free_memory(memory)}.is_ok() {
            return Err(HostError::Denied.into());
        }
        while !self.video_poll_completion()? {core::hint::spin_loop();}
        // SAFETY: completion and FIFO drain revoked every reader of this buffer.
        unsafe {self.render_free_memory(memory)?;}
        Ok(())
    }
    pub fn video_class(&self)->Option<u32> {
        self.render.as_ref().filter(|r|r.live).and_then(|r|r.video.as_ref()).filter(|q|!q.failed).map(|q|q.class_engine)
    }
    pub fn video_pending_serial(&self)->Option<u32> {
        self.render.as_ref().and_then(|r|r.video.as_ref()).and_then(VideoQueue::pending_serial)
    }
    pub fn video_poll_serial(&mut self,serial:u32)->Result<bool,Error> {
        let q=self.render.as_ref().and_then(|r|r.video.as_ref()).ok_or(HostError::Invalid)?;
        if q.failed || self.control.failed {return Err(HostError::Denied.into());}
        if serial==0 {return Err(HostError::Invalid.into());}
        if serial<=q.serial {return Ok(true);}
        if self.video_pending_serial()!=Some(serial) {return Err(HostError::Invalid.into());}
        self.video_poll_completion()
    }
    pub fn video_poll_completion(&mut self)->Result<bool,Error> {
        let render=self.render.as_mut().ok_or(HostError::Invalid)?;
        let result=Self::observe_video(&mut self.copy,render);
        if let Err(ref err)=result && self.render.as_ref().and_then(|r|r.video.as_ref()).is_some_and(|q|q.failed || q.pending.is_some()) {
            self.report_engine_fault(err);
        }
        result
    }
    pub(super) fn observe_video(copy:&mut RetainedCopy,render:&mut retained_render::Render)->Result<bool,Error> {
        let q=render.video.as_mut().ok_or(HostError::Invalid)?;
        let result=Self::poll_video_queue(copy,q);
        if result.is_err() && (q.failed || q.pending.is_some()) {channel::fault(copy.ledger.epoch,channel::VIDEO);}
        if matches!(result,Ok(true)) {render.channel.end_external_stream();}
        result
    }
    fn poll_video_queue(copy:&mut RetainedCopy,q:&mut VideoQueue)->Result<bool,Error> {
        copy.irq.acknowledge_video(copy.device)?;
        if q.failed {return Err(HostError::Denied.into());}
        let mut pending=q.pending.take().ok_or(HostError::Invalid)?;
        q.failed=true;
        let next=q.next;
        if !q.fenced {
            // SAFETY: retained coherent fence page; only the GPU writes this word.
            let value=unsafe {((q.cpu+8192) as *const u32).read_volatile()};
            if !pending.poll(value,copy.host.now_ns()).map_err(|source|Error::VideoQueue {
                class:q.class_engine,serial:q.serial+1,draining:false,value,
                get:video_userd(copy.device,q.instance,0x88,None).unwrap_or(u32::MAX),next,source})? {
                q.pending=Some(pending);q.failed=false;return Ok(false);
            }
            core::sync::atomic::fence(core::sync::atomic::Ordering::Acquire);
            q.fenced=true;
            pending=ce::ValueCompletion::new(next,copy.host.now_ns(),2_000_000_000,10_000_000);
        }
        let get=video_userd(copy.device,q.instance,0x88,None)?;
        if !pending.poll(get,copy.host.now_ns()).map_err(|source|Error::VideoQueue {
            class:q.class_engine,serial:q.serial+1,draining:true,value:get,get,next,source})? {
            q.pending=Some(pending);q.failed=false;return Ok(false);
        }
        channel::complete(copy.ledger.epoch,channel::VIDEO,q.serial+1,get)?;
        q.put=next;q.serial+=1;q.failed=false;
        Ok(true)
    }
    pub(super) fn drain_video_queue(&mut self)->Result<(),Error> {
        while self.video_pending_serial().is_some() {
            if !self.video_poll_completion()? {core::hint::spin_loop();}
        }
        if self.render.as_ref().and_then(|r|r.video.as_ref()).is_some_and(|q|q.failed) {
            return Err(HostError::Denied.into());
        }
        Ok(())
    }
    pub(super) fn close_video_queue(&mut self)->Result<(),Error> {
        let Some(q)=self.render.as_ref().and_then(|r|r.video.as_ref()) else {return Ok(());};
        if q.failed || q.pending.is_some() {return Err(HostError::Denied.into());}
        self.render_control(GROUP,0xa06c0101,&[0,0,0])?;
        for (parent,object) in [(CHANNEL,OBJECT),(GROUP,CHANNEL),(GROUP,CONTEXT),(self._rm_state.0,GROUP)] {
            self.render_request(wire::rm_free(self.control.sequence,self.control.client,parent,object).map_err(Error::GspInit)?)?;
        }
        self.render.as_mut().unwrap().video=None;Ok(())
    }
}

fn video_userd(device:&crate::pci_device::Device<'_>,instance:u64,offset:usize,write:Option<u32>)->Result<u32,Error> {
    let mut bus=device.bar_window(0,0x1000,4096)?;let saved=bus.read32(0x700)?;
    bus.write32(0x700,(saved&0xfc000000)|((instance>>16) as u32))?;drop(bus);
    let result=(|| {
        let mut bar=device.bar_window(0,0x701000,4096)?;
        if let Some(value)=write {bar.write32(offset,value)?;}
        Ok(bar.read32(offset)?)
    })();
    device.bar_window(0,0x1000,4096)?.write32(0x700,saved)?;result
}
