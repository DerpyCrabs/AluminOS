//! Bounded HDA control-plane initialization. PCM streams are a separate owner.
use crate::{Command, Commands, Event, Responses};
use core::mem::ManuallyDrop;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault { Io, Address, Unsupported, Timeout(u16), Protocol(crate::Error), Failed }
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
}
impl<T:Transport> Controller<T> {
    pub fn start(io:T)->Result<Self,(Self,Fault)> {
        let mut owner=Self {io:ManuallyDrop::new(io),commands:Commands::after_reset(2).unwrap(),
            responses:Responses::after_reset(2).unwrap(),codecs:0,healthy:false};
        match owner.initialize() {
            Ok(())=>{owner.healthy=true;Ok(owner)},
            Err(error)=>Err((owner,error)),
        }
    }
    pub fn codecs(&self)->u16 {self.codecs}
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
        self.write(0x5c,Width::U8,2)?; // RIRB before the first possible CORB reply.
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
    /// Return genuine hardware owners only after both command DMA engines stop.
    /// On failure this owner stays quarantined and may be retried or retained.
    pub fn stop(mut self)->Result<T,(Self,Fault)>{
        self.healthy=false;
        match self.stop_rings(){Ok(())=>Ok(ManuallyDrop::into_inner(self.io)),Err(e)=>Err((self,e))}
    }
}
fn ring_size(capabilities:u32)->Result<(u16,u32),Fault>{
    for (bit,entries,selection) in [(6,256,2),(5,16,1),(4,2,0)] {
        if capabilities&(1<<bit)!=0{return Ok((entries,selection));}
    }
    Err(Fault::Unsupported)
}
