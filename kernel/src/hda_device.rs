//! Native HDA command transport. PCI/DMA authority remains in retained owners.
use aluminos_acpi::host::Host;
use aluminos_hda::{Command,controller::{Controller,Fault,Transport,Width}};
pub(crate) const PERIOD_FRAMES:u32=1024;
pub(crate) const PERIOD_SAMPLES:usize=PERIOD_FRAMES as usize*2;
pub(crate) const PERIODS:u16=4;
const PERIOD_BYTES:usize=PERIOD_SAMPLES*2;
const RIRB:usize=4096;
const BDL:usize=8192;
const SAMPLES:usize=12288;
pub(crate) const DMA_BYTES:usize=SAMPLES+PERIOD_BYTES*PERIODS as usize;
type Buffer=crate::dma::DeviceBuffer<'static,'static,'static,'static>;
struct Native {
    host:&'static crate::acpi_host::BootstrapHost,
    bar:crate::pci_device::RetainedBar<'static>,
    domain:&'static crate::dma::Domain<'static,'static>,
    buffer:Buffer,
    enabled:bool,
    self_clearing_corb:bool,
    permanent_mapping:bool,
}
fn mmio_width(w:Width)->aluminos_acpi::host::MemoryWidth {
    use aluminos_acpi::host::MemoryWidth;
    match w {Width::U8=>MemoryWidth::U8,Width::U16=>MemoryWidth::U16,Width::U32=>MemoryWidth::U32}
}
impl Transport for Native {
    fn read(&mut self,r:u16,w:Width)->Result<u32,Fault>{
        self.bar.access(r as usize,mmio_width(w),None).map(|v|v as u32).map_err(|_|Fault::Io)
    }
    fn write(&mut self,r:u16,w:Width,v:u32)->Result<(),Fault>{
        // Controller has completed CRST and programmed fresh ring addresses.
        // Never enable bus mastering while firmware stream addresses are live.
        if r==0x5c && v&2!=0 && !self.enabled {
            self.domain.enable_bus_master().map_err(|_|Fault::Io)?;self.enabled=true;
        }
        if matches!(w,Width::U8) && v>u8::MAX as u32 || matches!(w,Width::U16) && v>u16::MAX as u32 {return Err(Fault::Io);}
        self.bar.access(r as usize,mmio_width(w),Some(u64::from(v))).map(|_|()).map_err(|_|Fault::Io)
    }
    // NVIDIA HDA resets CORBRP and clears its reset bit in hardware.
    fn corb_reset_self_clears(&self)->bool {self.self_clearing_corb}
    fn corb_address(&self)->u64{self.buffer.address().get()}
    fn rirb_address(&self)->u64{self.buffer.address().get()+RIRB as u64}
    fn write_command(&mut self,index:u16,word:u32)->Result<(),Fault>{
        if index>=256{return Err(Fault::Address);}
        // SAFETY: Commands grants this unconsumed CORB slot exclusively. Hardware
        // cannot read it until the complete word is published through CORBWP.
        unsafe {
            self.buffer.write_u16(index as usize*4,word as u16).map_err(|_|Fault::Io)?;
            self.buffer.write_u16(index as usize*4+2,(word>>16) as u16).map_err(|_|Fault::Io)
        }
    }
    fn read_response(&mut self,index:u16)->Result<(u32,u32),Fault>{
        if index>=256{return Err(Fault::Address);}
        // SAFETY: controller observed RIRBWP and acquired before this completed
        // slot. Single-flight commands and disabled unsolicited traffic prevent lap.
        let word=unsafe{self.buffer.read_u64(RIRB+index as usize*8)}.map_err(|_|Fault::Io)?;
        Ok((word as u32,(word>>32) as u32))
    }
    fn publish(&mut self){self.buffer.before_doorbell();}
    fn acquire(&mut self){crate::arch::dma::acquire();}
    fn now_ns(&self)->u64{self.host.now_ns()}
    fn wait(&mut self){self.host.stall_us(10);}
}

impl aluminos_hda::pcm::PlaybackTransport for Native {
    fn playback_layout(&self)->aluminos_hda::pcm::Layout {
        aluminos_hda::pcm::Layout{bdl:self.buffer.address().get()+BDL as u64,samples:self.buffer.address().get()+SAMPLES as u64,period_bytes:PERIOD_BYTES as u32,periods:PERIODS}
    }
    fn write_period(&mut self,index:u16,samples:&[i16])->Result<(),Fault>{
        if index>=PERIODS || samples.len()!=PERIOD_SAMPLES{return Err(Fault::Address);}
        // SAFETY: exclusive audio worker; this allocation is output-only PCM,
        // never a device write target. Controller bounds the recycle window and
        // verifies its deadline after the copy; no DMA-backed slices are exposed.
        unsafe {self.buffer.write_output_samples(SAMPLES+index as usize*PERIOD_BYTES,samples)}.map_err(|_|Fault::Io)
    }
    fn write_descriptor(&mut self,index:u16,bytes:[u8;16])->Result<(),Fault>{
        if index>=PERIODS{return Err(Fault::Address);}
        // SAFETY: Controller writes descriptors only after completed stream reset,
        // before publishing their address and enabling RUN. Both allocations stay owned.
        unsafe {
            self.buffer.write_u64(BDL+index as usize*16,u64::from_le_bytes(bytes[..8].try_into().unwrap())).map_err(|_|Fault::Io)?;
            self.buffer.write_u64(BDL+index as usize*16+8,u64::from_le_bytes(bytes[8..].try_into().unwrap())).map_err(|_|Fault::Io)
        }
    }
}

#[derive(Default)]
pub(crate) struct Evidence {pub vendors:[u32;15],pub widgets:alloc::vec::Vec<WidgetEvidence>,pub outputs:alloc::vec::Vec<(u32,u8,u8,usize)>,pub pcm:alloc::vec::Vec<(u32,u64,u64,u64)>}
pub(crate) struct WidgetEvidence {pub widget:aluminos_hda::codec::Widget,pub connections:alloc::vec::Vec<u8>}

pub(crate) struct Device {controller:Controller<Native>,evidence:Evidence,host:&'static crate::acpi_host::BootstrapHost,route:Option<aluminos_hda::route::Route>,playable:alloc::vec::Vec<u32>}

fn output_route(bus:&mut impl aluminos_hda::codec::Verbs,widgets:&[WidgetEvidence],pin:&WidgetEvidence)
    ->Result<(aluminos_hda::route::Route,aluminos_hda::codec::Widget,Option<aluminos_hda::codec::Widget>),Fault>{
    let same_group=|row:&&WidgetEvidence|row.widget.codec==pin.widget.codec && row.widget.group==pin.widget.group;
    for via in core::iter::once(None).chain(widgets.iter().filter(same_group).filter(|row|
        !pin.widget.digital() && matches!(row.widget.kind(),2|3) && pin.connections.contains(&row.widget.node)).map(Some)) {
        let inputs=&via.unwrap_or(pin).connections;
        for dac in widgets.iter().filter(same_group).map(|w|w.widget).filter(|w|w.kind()==0 && inputs.contains(&w.node)){
            let intermediate=via.map(|row|row.widget);
            match aluminos_hda::route::Route::discover_via(bus,pin.widget,intermediate,dac) {
                Ok(route)=>return Ok((route,dac,intermediate)),
                Err(Fault::Unsupported)=>continue,
                Err(error)=>return Err(error),
            }
        }
    }
    Err(Fault::Unsupported)
}

pub(crate) enum DmaSetup<'a> {
    Platform(crate::board::dma::Platform<'static>),
    Discovered(&'static aluminos_acpi::pci::Interpreter<'static>, &'a crate::boot_launch::Verified),
}
pub(crate) fn start(device:crate::pci_device::Device<'static>,
    host:&'static crate::acpi_host::BootstrapHost,frames:&'static crate::frame_owner::Frames,
    setup:DmaSetup<'_>)->Result<Device,Fault>{
    let device=alloc::boxed::Box::leak(alloc::boxed::Box::new(device));
    device.enable_memory().map_err(|_|Fault::Io)?;
    let mut bar=device.bar(0).map_err(|_|Fault::Io)?;
    let mask=if bar.read16(0).map_err(|_|Fault::Io)?&1!=0{(1u64<<40)-1}else{u32::MAX as u64};
    let (domain,buffer,permanent_mapping)=match setup {
        DmaSetup::Discovered(interpreter,_) if interpreter.dma_tables().map_err(|_|Fault::Io)?.dmar.is_some() => {
            let (domain,buffer)=crate::dma::Domain::admit_dmar(host,device,frames,interpreter).map_err(|_|Fault::Address)?;
            (domain,buffer,true)
        }
        setup=>{
            let platform=match setup {
                DmaSetup::Platform(platform)=>platform,
                DmaSetup::Discovered(interpreter,launch)=>launch.platform(interpreter).map_err(|_|Fault::Address)?,
            };
            let domain=crate::dma::Domain::admit(device,platform).map_err(|_|Fault::Io)?;
            let domain:&'static _=alloc::boxed::Box::leak(alloc::boxed::Box::new(domain));
            let pages=frames.allocate(DMA_BYTES.div_ceil(4096) as u64,1).map_err(|_|Fault::Io)?;
            let mut cpu=domain.map_owned(pages,crate::dma::Direction::Bidirectional,mask).map_err(|_|Fault::Address)?;
            cpu.as_bytes_mut().fill(0);
            (domain,cpu.publish(),false)
        }
    };
    if buffer.len()<DMA_BYTES || buffer.address().get().checked_add(DMA_BYTES as u64-1).is_none_or(|end|end>mask){
        return Err(Fault::Address);
    }
    let pci_id = device.config_read(0, aluminos_acpi::host::Width::U32).map_err(|_| Fault::Io)?;
    // SAFETY: the HDA owner retains this function through controller stop on CPU0.
    let bar=unsafe {bar.into_retained()}.map_err(|_|Fault::Io)?;
    let io=Native{self_clearing_corb:pci_id == 0x228e10de,host,bar,domain,buffer,permanent_mapping,enabled:false};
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
        Ok(mut evidence) => {
            let mut playable = alloc::vec::Vec::new();
            for row in &evidence.widgets {
                let pin = row.widget;
                if pin.kind() != 4 || pin.digital() { continue; }
                match output_route(&mut controller,&evidence.widgets,row) {
                    Ok(_) => {
                        let id=0x8000_0000|(u32::from(pin.codec)<<8)|u32::from(pin.node);
                        evidence.outputs.push((id,pin.codec,pin.node,0));
                        playable.push(id);
                    }
                    Err(Fault::Unsupported)=>continue,
                    Err(error)=>{let _=controller.stop();return Err(error);}
                }
            }
            Ok(Device { controller, evidence, host, route: None, playable })
        }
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
        // QEMU's HDA codec fills its 8192-byte private playback buffer by
        // advancing LPIB ahead of the nominal link rate at startup.
        let codec_buffer = self.evidence.outputs.iter().find(|row| row.0 == display)
            .filter(|row| self.evidence.vendors[row.1 as usize] >> 16 == 0x1af4)
            .map_or(0, |_| 8192);
        self.controller.start_buffered_stream(1, codec_buffer)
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
        let widget = row.widget;
        let (route,converter,intermediate)=output_route(&mut self.controller,&self.evidence.widgets,row)?;
        self.controller.power_d0(codec,widget.group)?;
        for w in [Some(widget),intermediate,Some(converter)].into_iter().flatten(){
            if w.capabilities&(1<<10)!=0 {self.controller.power_d0(codec,w.node)?;}
        }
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
        // DMAR retains the requester mapping for the system lifetime. Its pages
        // cannot be returned to the allocator while that mapping is installed.
        if !io.permanent_mapping {unsafe {drop(io.buffer.reclaim_quiesced());}}
        Ok(self.evidence)
    }
}
