//! Bounded HDA control and PCM DMA lifecycle with retained transport ownership.
use crate::{Command, Commands, Event, Responses};
use core::mem::ManuallyDrop;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault { PositionJump { bytes:u64, elapsed_ns:u64, fifo:u32 }, StreamState { status:u32, control:u32 }, Io, Address, Unsupported, Timeout(u16), Protocol(crate::Error), Failed }
impl From<crate::Error> for Fault { fn from(e:crate::Error)->Self {Self::Protocol(e)} }

#[derive(Clone, Copy)]
pub enum Width { U8, U16, U32 }

/// Exclusive claimed controller and two retained, non-overlapping DMA rings.
/// Rings provide space for 256 entries each. Accessors perform checked volatile
/// device accesses; publication/acquisition supply the platform DMA barriers.
/// No PCM stream may be active when this control-plane owner is initialized.
pub trait Transport {
    fn read(&mut self, register:u16, width:Width)->Result<u32,Fault>;
    fn write(&mut self, register:u16, width:Width, value:u32)->Result<(),Fault>;
    /// Hardware property supplied by the authenticated adapter, not detected by timeout.
    fn corb_reset_self_clears(&self)->bool {false}
    fn corb_address(&self)->u64;
    fn rirb_address(&self)->u64;
    fn write_command(&mut self, index:u16, word:u32)->Result<(),Fault>;
    fn read_response(&mut self, index:u16)->Result<(u32,u32),Fault>;
    fn publish(&mut self);
    fn acquire(&mut self);
    fn now_ns(&self)->u64;
    /// Bounded yield/stall advancing the monotonic clock; never alters registers.
    fn wait(&mut self);
}

pub struct Controller<T:Transport> {
    // Failure/drop must not free memory still accessible to the device.
    io:ManuallyDrop<T>,
    commands:Commands,
    responses:Responses,
    codecs:u16,
    healthy:bool,
    output:Option<u16>,
    clock:Option<crate::pcm::LinkClock>,
    refill:Option<crate::pcm::Refill>,
    fifo:u32,
}
impl<T:Transport> Controller<T> {
    pub fn start(io:T)->Result<Self,(Self,Fault)> {
        let mut owner=Self {io:ManuallyDrop::new(io),commands:Commands::after_reset(2).unwrap(),
            responses:Responses::after_reset(2).unwrap(),codecs:0,healthy:false,output:None,clock:None,refill:None,fifo:0};
        match owner.initialize() {
            Ok(())=>{owner.healthy=true;Ok(owner)},
            Err(error)=>Err((owner,error)),
        }
    }
    pub fn codecs(&self)->u16 {self.codecs}
    pub fn power_d0(&mut self,codec:u8,node:u8)->Result<(),Fault>{
        self.execute(Command::verb8(codec,node,0x705,0)?)?;
        let start=self.io.now_ns();
        loop {
            let state=self.execute(Command::verb8(codec,node,0xf05,0)?)?;
            if state&0x100!=0{return Err(Fault::Io);}
            if state&255==0{return Ok(());}
            if self.io.now_ns().saturating_sub(start)>=100_000_000{return Err(Fault::Timeout(0xf05));}
            self.io.wait();
        }
    }
    fn read(&mut self, r:u16,w:Width)->Result<u32,Fault>{self.io.read(r,w)}
    fn write(&mut self,r:u16,w:Width,v:u32)->Result<(),Fault>{self.io.write(r,w,v)}
    fn wait_bits(&mut self,r:u16,w:Width,mask:u32,value:u32)->Result<(),Fault>{
        let start=self.io.now_ns();
        loop {
            if self.read(r,w)?&mask==value{return Ok(());}
            if self.io.now_ns().saturating_sub(start)>=100_000_000{return Err(Fault::Timeout(r));}
            self.io.wait();
        }
    }
    fn delay(&mut self,ns:u64){let start=self.io.now_ns();while self.io.now_ns().saturating_sub(start)<ns{self.io.wait();}}
    fn stop_rings(&mut self)->Result<(),Fault>{
        self.write(0x20,Width::U32,0)?; // INTCTL: polling control plane only.
        self.write(0x4c,Width::U8,0)?;
        self.write(0x5c,Width::U8,0)?;
        self.wait_bits(0x4c,Width::U8,2,0)?;
        self.wait_bits(0x5c,Width::U8,2,0)
    }
    fn initialize(&mut self)->Result<(),Fault>{
        let corb=self.io.corb_address();let rirb=self.io.rirb_address();
        let corb_end=corb.checked_add(1024).ok_or(Fault::Address)?;
        let rirb_end=rirb.checked_add(2048).ok_or(Fault::Address)?;
        if corb==0 || rirb==0 || (corb|rirb)&127!=0 || (corb<rirb_end && rirb<corb_end){return Err(Fault::Address);}
        let caps=self.read(0,Width::U16)?;
        if caps&1==0 && (corb_end>1u64<<32 || rirb_end>1u64<<32){return Err(Fault::Address);}
        if self.read(3,Width::U8)?!=1 {return Err(Fault::Unsupported);}
        self.stop_rings()?;
        let control=self.read(8,Width::U32)?&!0x101; // Disable unsolicited delivery.
        self.write(8,Width::U32,control)?;
        self.wait_bits(8,Width::U32,1,0)?;
        self.delay(100_000);
        self.write(8,Width::U32,control|1)?;
        self.wait_bits(8,Width::U32,1,1)?;
        self.delay(521_000); // All codecs have had 25 link frames to enumerate.
        self.codecs=(self.read(0x0e,Width::U16)?&0x7fff) as u16;
        self.write(0x0c,Width::U16,0)?; // WAKEEN
        let (corb_entries,corb_size)=ring_size(self.read(0x4e,Width::U8)?)?;
        let (rirb_entries,rirb_size)=ring_size(self.read(0x5e,Width::U8)?)?;
        self.write(0x4e,Width::U8,corb_size)?;
        self.write(0x5e,Width::U8,rirb_size)?;
        self.write(0x40,Width::U32,corb as u32)?;
        self.write(0x44,Width::U32,(corb>>32) as u32)?;
        self.write(0x50,Width::U32,rirb as u32)?;
        self.write(0x54,Width::U32,(rirb>>32) as u32)?;
        self.write(0x48,Width::U16,0)?;
        self.write(0x4a,Width::U16,0x8000)?;
        if !self.io.corb_reset_self_clears() {
            self.wait_bits(0x4a,Width::U16,0x8000,0x8000)?;
            self.write(0x4a,Width::U16,0)?;
        }
        self.wait_bits(0x4a,Width::U16,0xffff,0)?;
        self.write(0x58,Width::U16,0x8000)?;
        self.wait_bits(0x58,Width::U16,0xff,0)?;
        self.commands=Commands::after_reset(corb_entries)?;
        self.responses=Responses::after_reset(rirb_entries)?;
        self.write(0x5a,Width::U16,1)?;
        self.write(0x4d,Width::U8,1)?;
        self.write(0x5d,Width::U8,5)?;
        self.io.publish();
        // Latch response status for polling. INTCTL remains masked.
        self.write(0x5c,Width::U8,3)?;
        self.write(0x4c,Width::U8,2)
    }
    pub fn execute(&mut self,command:Command)->Result<u32,Fault>{
        if !self.healthy{return Err(Fault::Failed);}
        let result=self.exchange(command);
        if result.is_err(){self.healthy=false;self.commands.fail();}
        result
    }
    fn exchange(&mut self,command:Command)->Result<u32,Fault>{
        let read=(self.read(0x4a,Width::U16)?&0xff) as u16;
        let (index,word)=self.commands.submit(read,command)?;
        self.io.write_command(index,word)?;
        self.io.publish();
        self.write(0x48,Width::U16,u32::from(index))?;
        let start=self.io.now_ns();
        loop {
            if self.read(0x4d,Width::U8)?&1!=0{return Err(Fault::Io);}
            let status=self.read(0x5d,Width::U8)?;
            let write=(self.read(0x58,Width::U16)?&0xff) as u16;
            if let Some(index)=self.responses.next(write,status&4!=0)? {
                self.io.acquire();
                let (value,extended)=self.io.read_response(index)?;
                self.write(0x5d, Width::U8, 1)?;
                match self.commands.response(value,extended)? {
                    Event::Reply(value)=>return Ok(value),
                    // GCTL.UNSOL is off: such a response means initialization
                    // or ownership is broken, not a reason to extend the wait.
                    Event::Unsolicited{..}=>return Err(Fault::Protocol(crate::Error::Response)),
                }
            }
            if self.io.now_ns().saturating_sub(start)>=100_000_000{return Err(Fault::Timeout(0x58));}
            self.io.wait();
        }
    }
    /// Stop the PCM engine before allowing its descriptor/sample memory to return.
    pub fn stop_output(&mut self)->Result<(),Fault>{
        self.clock=None;self.refill=None;
        if let Some(base)=self.output {
            self.write(base,Width::U8,0)?;
            self.wait_bits(base,Width::U8,2,0)?;
            // Reset flushes the FIFO and invalidates cached descriptors.
            self.write(base,Width::U8,1)?;
            self.wait_bits(base,Width::U8,1,1)?;
            self.write(base,Width::U8,0)?;
            self.wait_bits(base,Width::U8,1,0)?;
            self.output=None;
        }
        Ok(())
    }
    /// Return genuine hardware owners only after PCM and command DMA stop.
    /// On failure this owner stays quarantined and may be retried or retained.
    pub fn stop(mut self)->Result<T,(Self,Fault)>{
        self.healthy=false;
        match self.stop_output().and_then(|()|self.stop_rings()){Ok(())=>Ok(ManuallyDrop::into_inner(self.io)),Err(e)=>Err((self,e))}
    }
}
fn ring_size(capabilities:u32)->Result<(u16,u32),Fault>{
    for (bit,entries,selection) in [(6,256,2),(5,16,1),(4,2,0)] {
        if capabilities&(1<<bit)!=0{return Ok((entries,selection));}
    }
    Err(Fault::Unsupported)
}

impl<T:crate::pcm::PlaybackTransport> Controller<T> {
    /// Start the first dedicated output engine; its index comes from GCAP, not PCI ID.
    /// Codec routing must already select the same nonzero stream tag and PCM format.
    pub fn start_output(&mut self,tag:u8)->Result<(),Fault>{
        self.start_output_with_buffer(tag, 0)
    }
    fn start_output_with_buffer(&mut self,tag:u8,codec_buffer:u32)->Result<(),Fault>{
        if !self.healthy{return Err(Fault::Failed);}
        if self.output.is_some(){return Err(Fault::Protocol(crate::Error::Busy));}
        if !(1..=15).contains(&tag){return Err(Fault::Unsupported);}
        let caps=self.read(0,Width::U16)?;
        if (caps>>12)&15==0{return Err(Fault::Unsupported);}
        let layout=self.io.playback_layout();layout.validate(caps&1!=0)?;
        for (start,len) in [(layout.bdl,u64::from(layout.periods)*16),(layout.samples,u64::from(layout.bytes()?))] {
            for (ring,size) in [(self.io.corb_address(),1024),(self.io.rirb_address(),2048)] {
                if start<ring+size && ring<start+len{return Err(Fault::Address);}
            }
        }
        let base=0x80+0x20*((caps>>8)&15) as u16;
        // Retain stop responsibility before the first possible hardware mutation.
        self.output=Some(base);
        let result=self.configure_output(base,tag,layout,codec_buffer);
        if result.is_err(){self.healthy=false;self.clock=None;}
        result
    }
    fn configure_output(&mut self,base:u16,tag:u8,layout:crate::pcm::Layout,codec_buffer:u32)->Result<(),Fault>{
        self.write(base,Width::U8,0)?;self.wait_bits(base,Width::U8,2,0)?;
        self.write(base,Width::U8,1)?;self.wait_bits(base,Width::U8,1,1)?;
        self.write(base,Width::U8,0)?;self.wait_bits(base,Width::U8,1,0)?;
        self.write(base+2,Width::U8,u32::from(tag)<<4)?;
        self.write(base+3,Width::U8,0x1c)?;
        self.write(base+8,Width::U32,layout.bytes()?)?;
        self.write(base+12,Width::U16,u32::from(layout.periods-1))?;
        self.write(base+18,Width::U16,u32::from(crate::pcm::Format::WIRE))?;
        let fifo=self.read(base+16,Width::U16)?;
        crate::pcm::LinkClock::with_granularity(layout.bytes()?,fifo,self.io.now_ns(),codec_buffer)?;
        self.fifo=fifo;
        for index in 0..layout.periods {self.io.write_descriptor(index,layout.descriptor(index)?)?;}
        self.write(base+24,Width::U32,layout.bdl as u32)?;
        self.write(base+28,Width::U32,(layout.bdl>>32) as u32)?;
        self.io.publish();
        self.clock=Some(crate::pcm::LinkClock::with_granularity(layout.bytes()?,fifo,self.io.now_ns(),codec_buffer)?);
        self.write(base,Width::U8,2)?;
        self.wait_bits(base,Width::U8,2,2)
    }
    pub fn prime_output(&mut self,samples:&[i16])->Result<(),Fault>{
        if !self.healthy || self.output.is_some(){return Err(Fault::Failed);}
        let layout=self.io.playback_layout();
        if samples.len()!=layout.period_bytes as usize/2{return Err(Fault::Address);}
        for index in 0..layout.periods {self.io.write_period(index,samples)?;}
        self.io.publish();Ok(())
    }
    pub fn stream_clock(&mut self)->Result<(crate::pcm::Position,u64,bool),Fault>{
        let position=self.output_position()?;
        let refill=self.refill.as_ref().ok_or(Fault::Failed)?;
        Ok((position,refill.next_frame(),refill.available(position.frames)?.is_some()))
    }
    /// Start continuous output from a fully initialized ring. Unlike the static
    /// probe, every consumed period must be replaced before its next fetch.
    pub fn start_stream(&mut self,tag:u8)->Result<(),Fault>{
        self.start_buffered_stream(tag, 0)
    }
    pub fn start_buffered_stream(&mut self,tag:u8,codec_buffer:u32)->Result<(),Fault>{
        self.start_output_with_buffer(tag, codec_buffer)?;
        let layout=self.io.playback_layout();
        match crate::pcm::Refill::new(layout.period_bytes,layout.periods,self.fifo) {
            Ok(refill)=>{self.refill=Some(refill);Ok(())},
            Err(e)=>{self.stop_output()?;Err(e)},
        }
    }
    pub fn try_write_period(&mut self,samples:&[i16])->Result<bool,Fault>{
        if samples.len()!=self.io.playback_layout().period_bytes as usize/2 {return Err(Fault::Address);}
        let result=(||{
            let position=self.output_position()?;
            let Some(index)=self.refill.as_ref().ok_or(Fault::Failed)?.available(position.frames)? else {return Ok(false);};
            self.io.write_period(index,samples)?;
            self.io.publish();
            let after=self.output_position()?;
            self.refill.as_mut().ok_or(Fault::Failed)?.publish(after.frames)?;
            Ok(true)
        })();
        // A PCM underrun invalidates this stream, not the independent CORB/RIRB
        // command transport. Codec route disable must remain available on close.
        if result.is_err(){self.stop_output()?;}
        result
    }
    pub fn output_position(&mut self)->Result<crate::pcm::Position,Fault>{
        if !self.healthy{return Err(Fault::Failed);}
        let result=(||{
            let base=self.output.ok_or(Fault::Failed)?;
            let status = self.read(base+3,Width::U8)?;
            let control = self.read(base,Width::U8)?;
            if status & 0x18 != 0 || control & 2 == 0 {
                return Err(Fault::StreamState { status, control });
            }
            let position=self.read(base+4,Width::U32)?;
            let now=self.io.now_ns();
            let position=self.clock.as_mut().ok_or(Fault::Failed)?.observe(position,now)?;
            if let Some(refill)=&self.refill {refill.check(position.frames)?;}
            Ok(position)
        })();
        if result.is_err(){self.stop_output()?;}result
    }
}
