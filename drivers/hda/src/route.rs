//! A discovered digital pin/converter route, with explicit stereo channel mapping.
use crate::{codec::{self,Verbs,Widget},Command,controller::Fault,pcm::Format};
#[derive(Clone,Copy,Debug)]
pub struct Route {codec:u8,pin:u8,converter:u8,selector:u8}
impl Route {
    pub fn discover(bus:&mut impl Verbs,pin:Widget,converter:Widget)->Result<Self,Fault>{
        if pin.kind()!=4 || !pin.digital() || pin.pin_caps&(1<<4)==0
            || converter.kind()!=0 || !converter.digital() || converter.capabilities&1==0
            || pin.codec!=converter.codec || pin.group!=converter.group
            || converter.formats&1==0 || converter.pcm&((1<<6)|(1<<17))!=((1<<6)|(1<<17)) {
            return Err(Fault::Unsupported);
        }
        let list=codec::connections(bus,&pin)?;
        let selector=list.nodes().iter().position(|&n|n==converter.node).ok_or(Fault::Unsupported)?;
        Ok(Self{codec:pin.codec,pin:pin.node,converter:converter.node,selector:selector as u8})
    }
    fn set(self,bus:&mut impl Verbs,node:u8,verb:u16,value:u8)->Result<(),Fault>{
        bus.execute(Command::verb8(self.codec,node,verb,value)?)?;Ok(())
    }
    fn get(self,bus:&mut impl Verbs,node:u8,verb:u16,value:u8)->Result<u32,Fault>{
        bus.execute(Command::verb8(self.codec,node,verb,value)?)
    }
    /// Caller has powered the function group and both widgets to D0. The packet
    /// is supplied by the display transport, since HDMI and DP differ on the wire.
    pub fn configure(self,bus:&mut impl Verbs,tag:u8,packet:&[u8])->Result<(),Fault>{
        if !(1..=15).contains(&tag) || packet.is_empty() || packet.len()>32{return Err(Fault::Unsupported);}
        if self.get(bus,self.pin,0xf09,0)?&0xc0000000!=0xc0000000{return Err(Fault::Unsupported);}
        let size=self.get(bus,self.pin,0xf2e,0)?;
        if size>31 || size+1<(packet.len() as u32){return Err(Fault::Unsupported);}
        self.disable(bus)?;
        self.set(bus,self.pin,0x701,self.selector)?;
        self.set(bus,self.converter,0x72d,1)?;
        bus.execute(Command::verb16(self.codec,self.converter,2,Format::WIRE)?)?;
        self.set(bus,self.converter,0x706,tag<<4)?;
        // Left/right use ASP slots 0/1; all remaining slots are explicitly silent.
        for slot in 0..8 {self.set(bus,self.pin,0x734,((if slot<2 {slot}else{15})<<4)|slot)?;}
        self.set(bus,self.pin,0x730,0)?;
        for i in 0..=size {self.set(bus,self.pin,0x731,packet.get(i as usize).copied().unwrap_or(0))?;}
        self.set(bus,self.pin,0x730,0)?;
        for i in 0..=size {
            if self.get(bus,self.pin,0xf31,0)?!=u32::from(packet.get(i as usize).copied().unwrap_or(0)) {return Err(Fault::Io);}
        }
        self.set(bus,self.converter,0x70e,0)?;
        self.set(bus,self.converter,0x70d,1)?; // PCM, valid, digital output enabled.
        self.set(bus,self.pin,0x707,0x40)?;
        self.set(bus,self.pin,0x730,0)?;
        self.set(bus,self.pin,0x732,0xc0)?;
        for (node,verb,expected) in [(self.pin,0xf01,u32::from(self.selector)),
            (self.converter,0xf2d,1),(self.converter,0xf06,u32::from(tag)<<4),
            (self.pin,0xf07,0x40),(self.pin,0xf32,0xc0)] {
            if self.get(bus,node,verb,0)?!=expected{return Err(Fault::Io);}
        }
        if bus.execute(Command::verb16(self.codec,self.converter,0xa,0)?)?!=u32::from(Format::WIRE)
            || self.get(bus,self.converter,0xf0d,0)?&255!=1 {return Err(Fault::Io);}
        Ok(())
    }
    pub fn disable(self,bus:&mut impl Verbs)->Result<(),Fault>{
        self.set(bus,self.pin,0x730,0)?;
        self.set(bus,self.pin,0x732,0)?;
        self.set(bus,self.pin,0x707,0)?;
        self.set(bus,self.converter,0x70d,0)?;
        self.set(bus,self.converter,0x706,0)
    }
}
/// CEA stereo Audio InfoFrame. Refer sample frequency/width to the PCM stream.
pub fn hdmi_stereo_packet()->[u8;14]{
    let mut packet=[0;14];packet[0]=0x84;packet[1]=1;packet[2]=10;packet[4]=1;
    packet[3]=0u8.wrapping_sub(packet.iter().copied().fold(0u8,u8::wrapping_add));packet
}
