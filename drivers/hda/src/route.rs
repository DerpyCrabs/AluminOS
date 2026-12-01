//! Discovered direct analog and digital pin/converter routes.
use crate::{codec::{self,Verbs,Widget},Command,controller::Fault,pcm::Format};
#[derive(Clone,Copy,Debug)]
pub struct Route {codec:u8,pin:u8,converter:u8,selector:u8, intermediate:Option<Intermediate>,analog:Option<AnalogOutput>}
#[derive(Clone, Copy, Debug)]
struct AnalogOutput { pin_amp:Option<u8>, dac_amp:Option<u8>, eapd:bool, headphone:bool }
#[derive(Clone,Copy,Debug)]
struct Intermediate {
    node:u8, select:bool, input:u8, input_gain:Option<u8>, output_gain:Option<u8>,
}
fn amp_gain(bus:&mut impl Verbs,widget:Widget,input:bool)->Result<Option<u8>,Fault>{
    let capability=if input {1<<1} else {1<<2};
    if widget.capabilities & capability==0 {return Ok(None);}
    let node=if widget.capabilities & (1<<3)!=0 {widget.node} else {widget.group};
    let parameter=if input {0x0d} else {0x12};
    Ok(Some((bus.execute(Command::parameter(widget.codec,node,parameter)?)? & 0x7f) as u8))
}
impl Route {
    pub fn discover(bus:&mut impl Verbs,pin:Widget,converter:Widget)->Result<Self,Fault>{
        Self::discover_via(bus,pin,None,converter)
    }
    pub fn discover_via(bus:&mut impl Verbs,pin:Widget,via:Option<Widget>,converter:Widget)->Result<Self,Fault>{
        if pin.kind()!=4 || pin.pin_caps&(1<<4)==0
            || converter.kind()!=0 || converter.digital()!=pin.digital() || converter.capabilities&1==0
            || pin.codec!=converter.codec || pin.group!=converter.group
            || converter.formats&1==0 || converter.pcm&((1<<6)|(1<<17))!=((1<<6)|(1<<17)) {
            return Err(Fault::Unsupported);
        }
        let list=codec::connections(bus,&pin)?;
        let target=via.map_or(converter.node,|w|w.node);
        let selector=list.nodes().iter().position(|&n|n==target).ok_or(Fault::Unsupported)?;
        let intermediate=if let Some(w)=via {
            if pin.digital() || w.digital() || w.codec!=pin.codec || w.group!=pin.group || !matches!(w.kind(),2|3) {
                return Err(Fault::Unsupported);
            }
            let connections=codec::connections(bus,&w)?;
            let input=connections.nodes().iter().position(|&n|n==converter.node).ok_or(Fault::Unsupported)?;
            let input_gain=amp_gain(bus,w,true)?;
            if input_gain.is_some() && input>15 {return Err(Fault::Unsupported);}
            Some(Intermediate{node:w.node,select:w.kind()==3,input:input as u8,input_gain,
                output_gain:amp_gain(bus,w,false)?})
        }else{None};
        let analog = if pin.digital() { None } else {
            // Fixed speaker, line-out and headphone pins may drive a DAC directly.
            let device = (pin.configuration >> 20) & 15;
            if pin.configuration >> 30 == 1 || device > 2 { return Err(Fault::Unsupported); }
            Some(AnalogOutput { pin_amp: amp_gain(bus,pin,false)?, dac_amp: amp_gain(bus,converter,false)?,
                eapd: pin.pin_caps & (1 << 16) != 0, headphone: device == 2 && pin.pin_caps & 8 != 0 })
        };
        Ok(Self{codec:pin.codec,pin:pin.node,converter:converter.node,selector:selector as u8,intermediate,analog})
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
        if !(1..=15).contains(&tag) { return Err(Fault::Unsupported); }
        if let Some(output) = self.analog {
            self.disable(bus)?;
            self.set(bus, self.pin, 0x701, self.selector)?;
            if let Some(w)=self.intermediate {
                if w.select {self.set(bus,w.node,0x701,w.input)?;}
                if let Some(gain)=w.input_gain {
                    bus.execute(Command::verb16(self.codec,w.node,3,0x7000|(u16::from(w.input)<<8)|u16::from(gain))?)?;
                }
                if let Some(gain)=w.output_gain {
                    bus.execute(Command::verb16(self.codec,w.node,3,0xb000|u16::from(gain))?)?;
                }
            }
            bus.execute(Command::verb16(self.codec, self.converter, 2, Format::WIRE)?)?;
            self.set(bus, self.converter, 0x706, tag << 4)?;
            for (node, gain) in [(self.pin, output.pin_amp), (self.converter, output.dac_amp)] {
                if let Some(gain) = gain {
                    bus.execute(Command::verb16(self.codec, node, 3, 0xb000 | u16::from(gain))?)?;
                }
            }
            if output.eapd {
                let current = self.get(bus, self.pin, 0xf0c, 0)? as u8;
                self.set(bus, self.pin, 0x70c, current | 2)?;
            }
            self.set(bus, self.pin, 0x707, if output.headphone { 0xc0 } else { 0x40 })?;
            return Ok(());
        }
        if packet.is_empty() || packet.len()>32{return Err(Fault::Unsupported);}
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
        if self.analog.is_some() {
            self.set(bus,self.pin,0x707,0)?;
            return self.set(bus,self.converter,0x706,0);
        }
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
