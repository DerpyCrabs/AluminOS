//! QEMU PenPartner vendor mode (hw/usb/dev-wacom.c), not generic Wacom HID.
//! The emulated device exposes two pressure levels, no wheel in this mode.
use aluminos_input::{Axis,Button,Event,InputSink};
use crate::{Error,Result};

#[derive(Clone,Copy,Debug,Default,PartialEq,Eq)]
pub struct Sample {pub x:u16,pub y:u16,pub pressure:u16,pub eraser:bool,pub barrel:bool}
impl Sample {
    pub fn parse(bytes:&[u8])->Result<Self> {
        if bytes.len()!=7 || bytes[0]!=2 || bytes[5]&!0x60!=0 {return Err(Error::Descriptor);}
        let x=u16::from_le_bytes([bytes[1],bytes[2]]);
        let y=u16::from_le_bytes([bytes[3],bytes[4]]);
        if x>5040 || y>3780 || !matches!(bytes[6],0|129) {return Err(Error::Descriptor);}
        Ok(Self{x:(u32::from(x)*65535/5040) as u16,y:(u32::from(y)*65535/3780) as u16,
            pressure:if bytes[6]==0 {32767}else{0},eraser:bytes[5]&0x20!=0,barrel:bytes[5]&0x40!=0})
    }
}
#[derive(Default)]
pub struct Pen {last:Sample}
impl Pen {
    /// Admit the QEMU device revision whose vendor packet contract is known.
    pub fn matches(device:&[u8])->bool {
        device.len()==18 && device[8..14]==[0x6a,0x05,0,0,0x10,0x42]
    }
    pub fn report(&mut self,bytes:&[u8],sink:&mut dyn InputSink)->Result<()> {
        let next=Sample::parse(bytes)?;
        let mut events=[Event::Resynchronize;5];let mut n=3;
        events[0]=Event::Absolute{axis:Axis::X,position:next.x};
        events[1]=Event::Absolute{axis:Axis::Y,position:next.y};
        events[2]=Event::Pen{pressure:next.pressure,eraser:next.eraser};
        for (button,old,new) in [(Button::Primary,self.last.pressure!=0,next.pressure!=0),(Button::Secondary,self.last.barrel,next.barrel)] {
            if old!=new {events[n]=Event::Button{button,pressed:new};n+=1;}
        }
        self.last=next;sink.batch(&events[..n]);Ok(())
    }
    pub fn disconnect(&mut self,sink:&mut dyn InputSink) {
        let mut events=[Event::Pen{pressure:0,eraser:false};3];let mut n=1;
        for (button,held) in [(Button::Primary,self.last.pressure!=0),(Button::Secondary,self.last.barrel)] {
            if held {events[n]=Event::Button{button,pressed:false};n+=1;}
        }
        self.last=Sample::default();sink.batch(&events[..n]);
    }
}
