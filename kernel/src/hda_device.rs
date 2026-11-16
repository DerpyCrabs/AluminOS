//! Native HDA command transport. PCI/DMA authority remains in retained owners.
use aluminos_acpi::host::Host;
use aluminos_hda::{Command,controller::{Controller,Fault,Transport,Width}};
pub(crate) const PERIOD_FRAMES:u32=1024;
pub(crate) const PERIOD_SAMPLES:usize=PERIOD_FRAMES as usize*2;
pub(crate) const PERIODS:u16=4;
const PERIOD_BYTES:usize=PERIOD_SAMPLES*2;
type Buffer=crate::dma::DeviceBuffer<'static,'static,'static,'static>;
struct Native {
    host:&'static crate::acpi_host::BootstrapHost,
    bar:crate::pci_device::Bar<'static>,
    domain:&'static crate::dma::Domain<'static,'static>,
    corb:Buffer,rirb:Buffer,bdl:Buffer,samples:Buffer,
    enabled:bool,
}
impl Transport for Native {
    fn read(&mut self,r:u16,w:Width)->Result<u32,Fault>{
        match w {Width::U8=>self.bar.read8(r as usize).map(u32::from),
            Width::U16=>self.bar.read16(r as usize).map(u32::from),Width::U32=>self.bar.read32(r as usize)}.map_err(|_|Fault::Io)
    }
    fn write(&mut self,r:u16,w:Width,v:u32)->Result<(),Fault>{
        // Controller has completed CRST and programmed fresh ring addresses.
        // Never enable bus mastering while firmware stream addresses are live.
        if r==0x5c && v&2!=0 && !self.enabled {
            self.domain.enable_bus_master().map_err(|_|Fault::Io)?;self.enabled=true;
        }
        match w {Width::U8=>self.bar.write8(r as usize,v.try_into().map_err(|_|Fault::Io)?),
            Width::U16=>self.bar.write16(r as usize,v.try_into().map_err(|_|Fault::Io)?),
            Width::U32=>self.bar.write32(r as usize,v)}.map_err(|_|Fault::Io)
    }
    // NVIDIA HDA resets CORBRP and clears its reset bit in hardware.
    fn corb_reset_self_clears(&self)->bool {true}
    fn corb_address(&self)->u64{self.corb.address().get()}
    fn rirb_address(&self)->u64{self.rirb.address().get()}
    fn write_command(&mut self,index:u16,word:u32)->Result<(),Fault>{
        if index>=256{return Err(Fault::Address);}
        // SAFETY: Commands grants this unconsumed CORB slot exclusively. Hardware
        // cannot read it until the complete word is published through CORBWP.
        unsafe {
            self.corb.write_u16(index as usize*4,word as u16).map_err(|_|Fault::Io)?;
            self.corb.write_u16(index as usize*4+2,(word>>16) as u16).map_err(|_|Fault::Io)
        }
    }
    fn read_response(&mut self,index:u16)->Result<(u32,u32),Fault>{
        if index>=256{return Err(Fault::Address);}
        // SAFETY: controller observed RIRBWP and acquired before this completed
        // slot. Single-flight commands and disabled unsolicited traffic prevent lap.
        let word=unsafe{self.rirb.read_u64(index as usize*8)}.map_err(|_|Fault::Io)?;
        Ok((word as u32,(word>>32) as u32))
    }
    fn publish(&mut self){self.corb.before_doorbell();}
    fn acquire(&mut self){crate::arch::dma::acquire();}
    fn now_ns(&self)->u64{self.host.now_ns()}
    fn wait(&mut self){self.host.stall_us(10);}
}

impl aluminos_hda::pcm::PlaybackTransport for Native {
    fn playback_layout(&self)->aluminos_hda::pcm::Layout {
        aluminos_hda::pcm::Layout{bdl:self.bdl.address().get(),samples:self.samples.address().get(),period_bytes:PERIOD_BYTES as u32,periods:PERIODS}
    }
    fn write_period(&mut self,index:u16,samples:&[i16])->Result<(),Fault>{
        if index>=PERIODS || samples.len()!=PERIOD_SAMPLES{return Err(Fault::Address);}
        // SAFETY: exclusive audio worker; this allocation is output-only PCM,
        // never a device write target. Controller bounds the recycle window and
        // verifies its deadline after the copy; no DMA-backed slices are exposed.
        unsafe {self.samples.write_output_samples(index as usize*PERIOD_BYTES,samples)}.map_err(|_|Fault::Io)
    }
    fn write_descriptor(&mut self,index:u16,bytes:[u8;16])->Result<(),Fault>{
        if index>=PERIODS{return Err(Fault::Address);}
        // SAFETY: Controller writes descriptors only after completed stream reset,
        // before publishing their address and enabling RUN. Both allocations stay owned.
        unsafe {
            self.bdl.write_u64(index as usize*16,u64::from_le_bytes(bytes[..8].try_into().unwrap())).map_err(|_|Fault::Io)?;
            self.bdl.write_u64(index as usize*16+8,u64::from_le_bytes(bytes[8..].try_into().unwrap())).map_err(|_|Fault::Io)
        }
    }
}

#[derive(Default)]
pub(crate) struct Evidence {pub vendors:[u32;15],pub widgets:alloc::vec::Vec<WidgetEvidence>,pub outputs:alloc::vec::Vec<(u32,u8,u8,usize)>,pub pcm:alloc::vec::Vec<(u32,u64,u64,u64)>}
pub(crate) struct WidgetEvidence {pub widget:aluminos_hda::codec::Widget,pub connections:alloc::vec::Vec<u8>}

pub(crate) struct Device {controller:Controller<Native>,evidence:Evidence,host:&'static crate::acpi_host::BootstrapHost,route:Option<aluminos_hda::route::Route>,playable:alloc::vec::Vec<u32>}

// This constructor admits the passed-through NVIDIA audio function. The HDA
// service ABI and stream lifecycle do not require that particular device.
#[cfg(feature="test-nvidia")]
pub(crate) fn start(gpu:&crate::pci_device::Device<'static>,
    inventory:&crate::pci_guest::Inventory<'static>,host:&'static crate::acpi_host::BootstrapHost,
    interpreter:&'static aluminos_acpi::pci::Interpreter<'static>,frames:&'static crate::frame_owner::Frames,
    proof:&crate::boot_launch::VerifiedNvidiaDma,stage:&mut crate::pci_device::ClaimStage)->Result<Device,Fault>{
    let device=crate::pci_device::claim_nvidia_audio(gpu,inventory,stage).map_err(|_|Fault::Io)?;
    let device=alloc::boxed::Box::leak(alloc::boxed::Box::new(device));
    device.enable_memory().map_err(|_|Fault::Io)?;
    let mut bar=device.bar(0).map_err(|_|Fault::Io)?;
    let mask=if bar.read16(0).map_err(|_|Fault::Io)?&1!=0{(1u64<<40)-1}else{u32::MAX as u64};
    let platform=crate::board::dma::Platform::from_vfio_contract(interpreter,proof).map_err(|_|Fault::Io)?;
    let domain=crate::dma::Domain::admit(device,platform).map_err(|_|Fault::Io)?;
    let domain=alloc::boxed::Box::leak(alloc::boxed::Box::new(domain));
    let allocate=|count|->Result<Buffer,Fault>{
        let pages=frames.allocate(count,1).map_err(|_|Fault::Io)?;
        let mut cpu=domain.map_owned(pages,crate::dma::Direction::Bidirectional,mask).map_err(|_|Fault::Address)?;
        cpu.as_bytes_mut().fill(0);Ok(cpu.publish())
    };
    let io=Native{host,bar,domain,corb:allocate(1)?,rirb:allocate(1)?,bdl:allocate(1)?,samples:allocate((PERIOD_BYTES as u64*u64::from(PERIODS)).div_ceil(4096))?,enabled:false};
    let mut controller=match Controller::start(io){Ok(c)=>c,Err((c,e))=>{let _=c.stop();return Err(e);}};
    let mut evidence=Evidence::default();
    let result=(||{
        if controller.codecs()==0{return Err(Fault::Unsupported);}
        for codec in 0..15 {
            if controller.codecs()&(1<<codec)==0{continue;}
            let vendor=controller.execute(Command::parameter(codec,0,0)?)?;
            if vendor==0 || vendor==u32::MAX{return Err(Fault::Io);}
            evidence.vendors[codec as usize]=vendor;
            let mut widgets=alloc::vec::Vec::new();
            aluminos_hda::codec::discover(&mut controller,codec,|w|{widgets.push(w);Ok(())})?;
            for widget in &widgets {
                let connections=aluminos_hda::codec::connections(&mut controller,widget)?;
                if connections.nodes().iter().any(|node| !widgets.iter().any(|w|w.node==*node && w.group==widget.group)) {
                    return Err(Fault::Protocol(aluminos_hda::Error::Response));
                }
                evidence.widgets.push(WidgetEvidence{widget:*widget,connections:connections.nodes().into()});
            }
        }
        Ok(evidence)
    })();
    match result {
        Ok(evidence)=>Ok(Device{controller,evidence,host,route:None,playable:alloc::vec::Vec::new()}),
        Err(e)=>{let _=controller.stop();Err(e)},
    }
}
impl Device {
    pub(crate) fn match_eld(&mut self,display:u32,expected:&[u8])->Result<(),Fault>{
        let mut matched=None;
        for row in &self.evidence.widgets {
            let w=row.widget;if w.kind()!=4 || !w.digital(){continue;}
            let sense=self.controller.execute(Command::verb8(w.codec,w.node,0xf09,0)?)?;
            if sense&0xc0000000!=0xc0000000{continue;}
            let size=self.controller.execute(Command::verb8(w.codec,w.node,0xf2e,8)?)?;
            if size>255 || (size as usize)+1<expected.len(){continue;}
            let mut matches=true;
            for (offset,&byte) in expected.iter().enumerate(){
                let value=self.controller.execute(Command::verb8(w.codec,w.node,0xf2f,offset as u8)?)?;
                if value!=0x80000000|u32::from(byte){matches=false;break;}
            }
            if matches {
                if matched.replace((w.codec,w.node)).is_some(){return Err(Fault::Protocol(aluminos_hda::Error::Response));}
            }
        }
        let (codec,pin)=matched.ok_or(Fault::Unsupported)?;
        self.evidence.outputs.push((display,codec,pin,expected.len()));Ok(())
    }
    pub(crate) fn add_pcm_output(&mut self,display:u32){self.playable.push(display);}
    pub(crate) fn default_output(&self)->Option<u32>{self.playable.first().copied()}
    pub(crate) fn begin(&mut self,display:u32)->Result<(),Fault>{
        if self.route.is_some() || !self.playable.contains(&display){return Err(Fault::Unsupported);}
        let route=self.prepare_route(display)?;
        self.route=Some(route);
        self.controller.prime_output(&[0;PERIOD_SAMPLES])?;
        route.configure(&mut self.controller,1,&aluminos_hda::route::hdmi_stereo_packet())?;
        self.controller.start_stream(1)
    }
    pub(crate) fn end(&mut self)->Result<(),Fault>{
        self.controller.stop_output()?;
        if let Some(route)=self.route {route.disable(&mut self.controller)?;self.route=None;}
        Ok(())
    }
    pub(crate) fn write(&mut self,samples:&[i16])->Result<bool,Fault>{self.controller.try_write_period(samples)}
    /// Final playback observation does not require room for another period copy.
    pub(crate) fn position(&mut self)->Result<aluminos_hda::pcm::Position,Fault>{self.controller.output_position()}
    pub(crate) fn clock(&mut self)->Result<(aluminos_hda::pcm::Position,u64,bool),Fault>{self.controller.stream_clock()}
    /// Bounded silent streaming test: validates hardware link progress and stop,
    /// not audible output. The same route and stream owner will serve the mixer.
    fn prepare_route(&mut self,display:u32)->Result<aluminos_hda::route::Route,Fault>{
        let &(_,codec,pin,_)=self.evidence.outputs.iter().find(|o|o.0==display).ok_or(Fault::Unsupported)?;
        let row=self.evidence.widgets.iter().find(|w|w.widget.codec==codec && w.widget.node==pin).ok_or(Fault::Unsupported)?;
        let converter=self.evidence.widgets.iter().find(|w|w.widget.codec==codec && w.widget.kind()==0
            && w.widget.digital() && row.connections.contains(&w.widget.node)).ok_or(Fault::Unsupported)?.widget;
        let widget=row.widget;
        let route=aluminos_hda::route::Route::discover(&mut self.controller,widget,converter)?;
        self.controller.power_d0(codec,widget.group)?;
        for w in [widget,converter] {if w.capabilities&(1<<10)!=0 {self.controller.power_d0(codec,w.node)?;}}
        Ok(route)
    }
    pub(crate) fn probe_pcm(&mut self,display:u32)->Result<(),Fault>{
        let result=(||{
            self.begin(display)?;
            let start=self.host.now_ns();let mut frames=0;let mut refills=0;let silence=[0i16;PERIOD_SAMPLES];
            while self.host.now_ns()-start<1_000_000_000 {
                frames=self.controller.output_position()?.frames;
                if self.controller.try_write_period(&silence)? {refills+=1;}
                self.host.stall_us(250);
            }
            let elapsed=self.host.now_ns()-start;
            if !(46_000..=50_000).contains(&frames) || refills<40{return Err(Fault::Io);}
            Ok((frames,elapsed,refills))
        })();
        let disabled=self.end();
        let (frames,elapsed,refills)=result?;disabled?;self.evidence.pcm.push((display,frames,elapsed,refills));Ok(())
    }
    pub(crate) fn stop(mut self)->Result<Evidence,Fault>{
        self.end()?;
        let io=match self.controller.stop(){Ok(io)=>io,Err((_,e))=>return Err(e)};
        // SAFETY: Controller stopped command DMA and completed PCM stop/reset.
        unsafe {drop(io.corb.reclaim_quiesced());drop(io.rirb.reclaim_quiesced());drop(io.bdl.reclaim_quiesced());drop(io.samples.reclaim_quiesced());}
        Ok(self.evidence)
    }
}
