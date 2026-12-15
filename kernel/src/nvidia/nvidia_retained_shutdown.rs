//! Consuming teardown of the retained display. All DMA backing stays owned
//! through reset; an error drops it into the existing quarantine mechanism.
use super::*;
use aluminos_acpi::host::{Host,HostError};
use crate::nvidia_gsp_init as wire;

pub(super) struct Metadata {
    pub domain:&'static crate::dma::Domain<'static,'static>,
    pub frames:&'static crate::frame_owner::Frames,
    pub non_wpr:u64,
    pub boot0:u32,pub descriptor:alloc::vec::Vec<u8>,pub image:alloc::vec::Vec<u8>,
    pub core_handles:[u32;3],pub memory:u32,
    pub routes:alloc::vec::Vec<(u32,u32,u32,u32,bool)>,
    pub dp_links:alloc::vec::Vec<(u32,crate::nvidia_display::DpLink)>,
}
#[derive(Debug)]
pub struct Evidence {pub reclaimed_buffers:usize,pub reclaimed_bytes:u64}

#[derive(Clone,Copy,Debug)]
pub enum Phase { Presentation, Blank, Objects, Interrupts, Suspend, RestoreBoot, Unload, Reset, Reclaim }
#[allow(dead_code, reason = "The derived Debug implementation reports the full native failure payload")]
#[derive(Debug)]
pub struct Failure {pub phase:Phase,pub source:Error}

impl RetainedControl {
    fn teardown_request(&mut self,device:&crate::pci_device::Device<'_>,host:&crate::acpi_host::BootstrapHost,
        request:[u8;4096])->Result<[u8;4096],Error> {
        if self.failed || self.pending.is_some() {return Err(HostError::Denied.into());}
        self.failed=true;
        let reply=queue_exchange(device,host,&mut self.queues,&mut self.tx,&mut self.rx,&request)?;
        check_rm_reply(&reply,&request)?;
        self.sequence=self.sequence.checked_add(1).ok_or(HostError::Invalid)?;
        self.failed=false;Ok(reply)
    }
}
impl RetainedDisplay {
    fn release_rm(&mut self,parent:u32,object:u32)->Result<(),Error> {
        let request=wire::rm_free(self.control.sequence,self.control.client,parent,object).map_err(Error::GspInit)?;
        self.control.teardown_request(self.copy.device,self.copy.host,request).map(|_|())
    }
    fn teardown_control(&mut self,object:u32,command:u32,parameters:&[u8])->Result<(),Error> {
        let request=wire::rm_control(self.control.sequence,self.control.client,object,command,parameters).map_err(Error::GspInit)?;
        let reply=self.control.teardown_request(self.copy.device,self.copy.host,request)?;
        if command==0x731343 {
            let status=u32::from_le_bytes(reply[112..116].try_into().unwrap());
            if !crate::nvidia_display::DpLink::training_status(status) {return Err(Error::Control {command,status});}
        }
        Ok(())
    }
    fn wait_core(&self,slot:u32)->Result<(),Error> {
        let device=self.copy.device;let host=self.copy.host;
        let mut registers=device.bar_window(0,self._core.bar,4096)?;
        crate::nvidia_display::drain_ring(||registers.read32(4),||host.now_ns(),self._core.put as u32,2_000_000_000,20_000_000)
            .map_err(|_|Error::DisplayCommit {phase:(slot-32)/16,step:0,observed:registers.read32(4).unwrap_or(u32::MAX),expected:self._core.put as u32})?;
        crate::nvidia_display::drain(||crate::nvidia_display::completion_progress(read_display_notifier(&self.notifier,slot as usize)?).map_err(|_|HostError::Invalid),
            ||host.now_ns(),4,2_000_000_000,20_000_000).map_err(|_|Error::DisplayCommit {phase:(slot-32)/16,step:1,observed:read_display_notifier(&self.notifier,slot as usize).unwrap_or(u32::MAX),expected:0x80000000})?;
        Ok(())
    }
    fn blank_outputs(&mut self)->Result<(),Error> {
        let device=self.copy.device;let host=self.copy.host;
        let mask=self.outputs.iter().try_fold(0u32,|mask,output| {
            if output.window>=32 {return Err(HostError::Invalid);}Ok(mask|(1<<output.window))
        })?;
        // These notifier slots are reserved by initialization phases 4 and 5;
        // retained initialization exits at phase 2, so neither was published.
        let mut words=alloc::vec::Vec::new();
        for &(_,head,sor,protocol,_) in &self.shutdown.routes {
            let (method,value)=crate::nvidia_display::routed_output(sor,head,protocol,true).map_err(Error::DisplayCaps)?;
            words.extend_from_slice(&[(1<<18)|method,value]);
        }
        words.extend_from_slice(&crate::nvidia_display::interlocked_update(self.notify_context,96,mask).map_err(Error::DisplayCaps)?);
        self._core.submit(&words)?;
        for output in &mut self.outputs {
            let mut words=alloc::vec![0x60000001];
            for plane in 0..6 {words.extend_from_slice(&[(1<<18)|0x240+plane*4,0]);}
            let slot=288+output.window*64;
            arm_window_notifier(&mut self.notifier,slot as usize)?;
            words.extend_from_slice(&[(1<<18)|0x21c,self.notify_context,(1<<18)|0x220,slot]);
            words.extend_from_slice(&crate::nvidia_display::window_update(mask));
            output.commands.submit(&words)?;
        }
        self.wait_core(96)?;
        for output in &self.outputs {
            let mut registers=device.bar_window(0,output.commands.bar,4096)?;
            crate::nvidia_display::drain_ring(||registers.read32(4),||host.now_ns(),output.commands.put as u32,2_000_000_000,20_000_000).map_err(|_|Error::DisplayRing {bar:output.commands.bar,put:output.commands.put,get:registers.read32(4).unwrap_or(u32::MAX),wrap:false})?;
            let slot=(288+output.window*64) as usize;
            crate::nvidia_display::drain(||crate::nvidia_display::presentation_progress(read_display_notifier(&self.notifier,slot)?).map_err(|_|HostError::Invalid),
                ||host.now_ns(),4,2_000_000_000,20_000_000).map_err(|_|Error::DisplayCommit {phase:4,step:4,observed:read_display_notifier(&self.notifier,slot).unwrap_or(u32::MAX),expected:0x40000000})?;
            wait_blank_stamp(&self.notifier,host,slot,output.stamp)?;
        }
        let mut words=alloc::vec::Vec::new();
        for &(_,head,sor,protocol,_) in &self.shutdown.routes {
            let (method,value)=crate::nvidia_display::routed_output(sor,head,protocol,false).map_err(Error::DisplayCaps)?;
            words.extend_from_slice(&[(1<<18)|method,value]);
        }
        words.extend_from_slice(&crate::nvidia_display::interlocked_update(self.notify_context,112,0).map_err(Error::DisplayCaps)?);
        self._core.submit(&words)?;self.wait_core(112)?;
        let mut armed=device.bar_window(0,0x688000,4096)?;
        for &(_,_,sor,_,_) in &self.shutdown.routes {
            if armed.read32((0x300+sor*32) as usize)?&255!=0 {return Err(HostError::Invalid.into());}
        }
        Ok(())
    }
    /// Ownership is consumed before any stop command, excluding new frames.
    /// No backing is reclaimed until firmware unload, requester reset, fresh
    /// boot completion and removal of the old sysmem-flush pointer all succeed.
    pub fn shutdown(self)->Result<Evidence,Failure> {
        {
            unsafe extern "C" {fn aluminos_nvk_dispatch_finish()->bool;}
            // SAFETY: consuming device retirement, after renderer teardown.
            // The native service rejects live leases before stopping any task.
            if !unsafe{aluminos_nvk_dispatch_finish()} {
                return Err(Failure{phase:Phase::Objects,source:HostError::Denied.into()});
            }
        }
        let mut phase=Phase::Presentation;
        self.shutdown_inner(&mut phase).map_err(|source|Failure {phase,source})
    }
    fn shutdown_inner(mut self,phase:&mut Phase)->Result<Evidence,Error> {
        use aluminos_display::{Display,PresentProgress};
        let device=self.copy.device;let host=self.copy.host;
        while self.presentation.is_some() {
            match self.poll_present().map_err(|_|HostError::Internal)? {
                PresentProgress::Pending=>core::hint::spin_loop(),PresentProgress::Complete(_)=>{},
            }
        }
        // A pending presentation can still need its CE submit or scanout
        // pin. Finish it before stopping admission under the consumed owner.
        self.copy.ledger.stop()?;
        self.drain_video_queue()?;
        if let Some(render)=&mut self.render {
            if let Some(serial)=render.channel.pending_serial() {
                while !render.channel.poll_serial(serial)? {core::hint::spin_loop();}
            }
            render.channel.require_idle()?;
        }
        if self.copy.failed || self.copy.pending.is_some() {return Err(HostError::Denied.into());}
        self.control.finish(device,host)?;
        *phase=Phase::Blank;
        if let Some(retirement)=self.audio_retirement.take() {self.audio=Some(retirement.stop().map_err(Error::Hda)?);}
        if let Some(audio)=self.audio.take() {
            let evidence=audio.stop().map_err(Error::Hda)?;
            for &(display,_,_,_) in &evidence.outputs {
                let params=crate::nvidia_display::eld_audio(display,None,0,7).map_err(Error::DisplayCaps)?;
                self.teardown_control(self._rm_state.2,0x731144,&params)?;
            }
        }
        self.blank_outputs()?;
        self.copy.ledger.retire_blanked()?;
        *phase=Phase::Objects;
        self.close_render()?;
        for i in 0..self.shutdown.routes.len() {
            let (id,_,_,_,hdmi)=self.shutdown.routes[i];
            if hdmi {
                let params=crate::nvidia_display::hdmi_enable(id,false).map_err(Error::DisplayCaps)?;
                self.teardown_control(self._rm_state.2,0x730273,&params)?;
            }
        }
        for i in 0..self.shutdown.dp_links.len() {
            let (id,link)=self.shutdown.dp_links[i];
            self.teardown_control(self._rm_state.2,0x731343,&link.training(id,false).map_err(Error::DisplayCaps)?)?;
        }
        let [group,context,channel,copy]=self.copy.rm_handles;
        self.teardown_control(group,0xa06c0101,&[0,0,0])?;
        for (parent,object) in [(channel,copy),(group,channel),(group,context),(self._rm_state.0,group)] {self.release_rm(parent,object)?;}
        for i in 0..self.outputs.len() {
            let (channel,context,memory)=self.outputs[i]._handles;
            for (parent,object) in [(self._rm_state.1,channel),(self._rm_state.0,context),(self._rm_state.0,memory)] {self.release_rm(parent,object)?;}
        }
        for i in 0..self._aliases.len() {self.release_rm(self._rm_state.0,self._aliases[i])?;}
        let [channel,context,memory]=self.shutdown.core_handles;
        for (parent,object) in [(self._rm_state.1,channel),(self._rm_state.0,context),(self._rm_state.0,memory),
            (self._rm_state.0,self._rm_state.1),(self._rm_state.0,self._rm_state.2)] {self.release_rm(parent,object)?;}
        unset_external_root(device,host,&mut self.control.queues,&mut self.control.tx,&mut self.control.rx,&mut self.control.sequence,
            self.control.client,self._rm_state.0,self._rm_state.3)?;
        for (parent,object) in [(self._rm_state.0,self.shutdown.memory),(self._rm_state.0,self._rm_state.3),
            (self._rm_state.0,self.control.subdevice),(self.control.client,self._rm_state.0),(0,self.control.client)] {self.release_rm(parent,object)?;}
        *phase=Phase::Interrupts;
        let mut interrupts=device.bar_window(0,0xb81000,4096)?;
        interrupts.write32(0x610,u32::MAX)?;
        for bank in 0..8 {interrupts.write32(0x400+bank*4,u32::MAX)?;}
        drop(interrupts);
        device.disable_msi(self.copy.irq.route)?;
        *phase=Phase::Suspend;
        let suspend=wire::suspend_request(u64::from(self.control.sequence)).map_err(Error::GspInit)?;
        queue_submit(device,host,&mut self.control.queues,&mut self.control.tx,self.control.rx,&suspend)?;
        let mut core=Falcon {bar:device.bar_window(0,0x110000,4096)?,host};
        crate::nvidia_falcon::wait_bounded(&mut core,0x40,1<<31,1<<31,5_000_000_000,10_000_000)?;drop(core);
        *phase=Phase::RestoreBoot;
        let mut descriptor=[0;11];for (v,b) in descriptor.iter_mut().zip(self.shutdown.descriptor.chunks_exact(4)) {*v=u32::from_le_bytes(b.try_into().unwrap());}
        let failure=|source|Error::Fwsec {source,descriptor};
        let program=crate::nvidia_fwsec::Program::parse(&self.shutdown.descriptor,&self.shutdown.image).map_err(failure)?;
        let mut fuses=device.bar_window(0,0x824000,4096)?;let bits=fuses.read32(0x1c0+4*(program.ucode as usize-1))?;drop(fuses);
        let allocate=|bytes:usize| {
            let pages=self.shutdown.frames.allocate(bytes.div_ceil(4096) as u64,1).map_err(|_|HostError::NoMemory)?;
            self.shutdown.domain.map_owned(pages,crate::dma::Direction::ToDevice,(1<<40)-1).map_err(|_|HostError::Denied)
        };
        let mut cpu=allocate(program.size())?;
        program.prepare_command(cpu.as_bytes_mut(),bits,crate::nvidia_fwsec::Command::RestoreBoot).map_err(failure)?;
        let expected=cpu.as_bytes_mut()[program.code_bytes..program.code_bytes+program.data_bytes].to_vec();
        let restore=cpu.publish();let (cpu,mailbox)=run_fwsec(device,host,&program,restore.address().get(),&expected,self.shutdown.boot0)?;
        let mut bus=device.bar_window(0,0x1000,4096)?;let scratch=bus.read32(0x454)?;drop(bus);
        let mut gc6=Falcon {bar:device.bar_window(0,0x118000,4096)?,host};
        crate::nvidia_falcon::wait_bounded(&mut gc6,0x234,0xff,0xff,5_000_000_000,10_000_000)?;
        if scratch&0xffff!=0 || gc6.bar.read32(0x128)?&1==0 {return Err(Error::FwsecResult{cpu,mailbox,scratch,lo:0,hi:0,expected:0});}drop(gc6);
        *phase=Phase::Unload;
        let unload=crate::nvidia_firmware::embedded_unload().map_err(Error::Firmware)?;
        let mut fuses=device.bar_window(0,0x824000,4096)?;let bits=fuses.read32(0x140+4*(unload.ucode_id as usize-1))?;drop(fuses);
        let mut cpu=allocate(unload.image.len())?;unload.prepare(cpu.as_bytes_mut(),bits).map_err(Error::Firmware)?;
        let unload_image=cpu.publish();let (cpu,mailbox)=run_booter(device,host,&unload,unload_image.address().get(),self.shutdown.boot0,0x000000ff000000ff)?;
        let mut mmu=device.bar_window(0,0x1fa000,4096)?;let low=mmu.read32(0x824)?;let high=mmu.read32(0x828)?;drop(mmu);
        if mailbox!=0 || high>>4!=0 {return Err(Error::FwsecResult{cpu,mailbox,scratch,lo:low,hi:high,expected:0});}
        *phase=Phase::Reset;
        device.nvidia_reset().map_err(|source|Error::FinalReset{source})?;
        device.enable_memory()?;
        let mut gc6=Falcon {bar:device.bar_window(0,0x118000,4096)?,host};crate::nvidia_falcon::wait_gfw_boot(&mut gc6)?;drop(gc6);
        let mut core=Falcon {bar:device.bar_window(0,0x110000,4096)?,host};
        crate::nvidia_falcon::wait_bounded(&mut core,0x100,0x10,0x10,2_050_000_000,10_000_000)?;drop(core);
        let mut mmu=device.bar_window(0,0x1fa000,4096)?;let low=mmu.read32(0x824)?;let high=mmu.read32(0x828)?;drop(mmu);
        if high>>4!=0 {return Err(Error::PostResetWpr{low,high});}
        let mut niso=device.bar_window(0,0x100000,4096)?;let high=niso.read32(0xc40)?&0xff000000;
        niso.write32(0xc40,high)?;niso.write32(0xc10,0)?;
        if niso.read32(0xc10)?!=0 || niso.read32(0xc40)?!=high {return Err(HostError::Mapping.into());}drop(niso);
        if device.config_read(4,aluminos_acpi::host::Width::U16)?&7!=2 {return Err(HostError::Denied.into());}
        // FLR, fresh boot, stale flush pointer removal and PCI bus-master
        // disable have all been observed. Only now cancel and unpin storage.
        self.copy.ledger.finish_fenced()?;
        *phase=Phase::Reclaim;
        let mut buffers=self._backing;
        buffers.extend([restore,unload_image,self.control.queues,self.notifier,self.display_instance,self._core.push,
            self.copy.commands,self.copy._methods,self.copy._tables]);
        buffers.extend(self.copy.data);buffers.extend(self.copy.readback);
        buffers.extend(self.outputs.into_iter().map(|output|output.commands.push));
        let mut gr_storage=(0,0);
        if let Some(render)=self.render {
            gr_storage=render.channel.graphics_storage();
            // SAFETY: the same verified FLR revoked this independent GR VM.
            unsafe {render.channel.reclaim_quiesced();}
        }
        let evidence=Evidence {reclaimed_buffers:buffers.len()+gr_storage.0,reclaimed_bytes:buffers.iter().map(|b|b.len() as u64).sum::<u64>()+gr_storage.1};
        for buffer in buffers {
            // SAFETY: exact requester unload + FLR completed, DMA is disabled,
            // new GFW boot completed, and the old flush pointer was removed.
            // Consuming self prevents any future submission of these addresses.
            drop(unsafe {buffer.reclaim_quiesced()});
        }
        Ok(evidence)
    }
}

fn wait_blank_stamp(notifier:&RetainedBuffer,host:&crate::acpi_host::BootstrapHost,slot:usize,previous:u64)->Result<(),Error> {
    wait_window_stamp(notifier,host,slot,previous)?;
    Ok(())
}
