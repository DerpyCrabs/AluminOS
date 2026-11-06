//! HDA 1.0a §7.3 codec topology. Node IDs come from enumeration, never board tables.
use crate::{Command,Error,controller::{Controller,Fault,Transport}};
pub trait Verbs {fn execute(&mut self,command:Command)->Result<u32,Fault>;}
impl<T:Transport> Verbs for Controller<T> {
    fn execute(&mut self,command:Command)->Result<u32,Fault>{Controller::execute(self,command)}
}
fn malformed()->Fault{Fault::Protocol(Error::Response)}
fn parameter(bus:&mut impl Verbs,codec:u8,node:u8,id:u8)->Result<u32,Fault>{bus.execute(Command::parameter(codec,node,id)?)}
fn children(value:u32)->Result<core::ops::Range<u16>,Fault>{
    let start=((value>>16)&255) as u16;let count=(value&255) as u16;
    if value&0xff00ff00!=0 || (count!=0 && start==0) || start+count>256{return Err(malformed());}
    Ok(start..start+count)
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct Widget {
    pub codec:u8,pub group:u8,pub node:u8,pub capabilities:u32,
    pub pcm:u32,pub formats:u32,pub pin_caps:u32,pub configuration:u32,
}
impl Widget {
    pub fn kind(&self)->u8{((self.capabilities>>20)&15) as u8}
    pub fn digital(&self)->bool{self.capabilities&(1<<9)!=0}
    pub fn has_connections(&self)->bool{self.capabilities&(1<<8)!=0}
}
/// Enumerate every audio group and widget, rejecting overlapping node ranges.
/// The visitor may collect descriptors or inspect routes; enumeration itself
/// never changes power, selection, pin state or stream routing.
pub fn discover(bus:&mut impl Verbs,codec:u8,mut visit:impl FnMut(Widget)->Result<(),Fault>)->Result<usize,Fault>{
    let groups=children(parameter(bus,codec,0,4)?)?;
    let mut occupied=[false;256];occupied[0]=true;
    for group in groups.clone(){occupied[group as usize]=true;}
    let mut count=0;
    for group in groups {
        let group=group as u8;
        if parameter(bus,codec,group,5)?&255!=1{continue;}
        let pcm=parameter(bus,codec,group,0x0a)?;
        let formats=parameter(bus,codec,group,0x0b)?;
        for node in children(parameter(bus,codec,group,4)?)? {
            if occupied[node as usize]{return Err(malformed());}
            occupied[node as usize]=true;
            let node=node as u8;let capabilities=parameter(bus,codec,node,9)?;
            let kind=(capabilities>>20)&15;
            let mut widget=Widget{codec,group,node,capabilities,pcm:0,formats:0,pin_caps:0,configuration:0};
            if kind<=1 {
                if capabilities&(1<<4)!=0 {
                    widget.pcm=parameter(bus,codec,node,0x0a)?;
                    widget.formats=parameter(bus,codec,node,0x0b)?;
                } else {widget.pcm=pcm;widget.formats=formats;}
            }
            if kind==4 {
                widget.pin_caps=parameter(bus,codec,node,0x0c)?;
                widget.configuration=bus.execute(Command::verb8(codec,node,0xf1c,0)?)?;
            }
            visit(widget)?;count+=1;
        }
    }
    Ok(count)
}
#[derive(Debug)]
pub struct Connections {nodes:[u8;256],len:usize}
impl Connections {pub fn nodes(&self)->&[u8]{&self.nodes[..self.len]}}
/// Expand the wire list without losing selector indices. A range includes nodes
/// after the preceding entry up to its encoded endpoint; the first entry cannot
/// be a range. Both short and long wire representations are accepted.
pub fn connections(bus:&mut impl Verbs,widget:&Widget)->Result<Connections,Fault>{
    let mut result=Connections{nodes:[0;256],len:0};
    if !widget.has_connections(){return Ok(result);}
    let description=parameter(bus,widget.codec,widget.node,0x0e)?;
    if description&!255!=0{return Err(malformed());}
    let long=description&128!=0;let count=(description&127) as usize;
    let (per_word,bits,range_bit)=if long{(2,16,0x8000)}else{(4,8,0x80)};
    for offset in (0..count).step_by(per_word) {
        let word=bus.execute(Command::verb8(widget.codec,widget.node,0xf02,offset as u8)?)?;
        for part in 0..per_word.min(count-offset) {
            let entry=(word>>(part*bits))&((range_bit<<1)-1);
            let node=entry&(range_bit-1);
            if node==0 || node>255{return Err(malformed());}
            let first=if entry&range_bit!=0 {
                if result.len==0{return Err(malformed());}
                let previous=u32::from(result.nodes[result.len-1]);
                if node<=previous{return Err(malformed());}
                previous+1
            } else {node};
            for n in first..=node {
                if result.len==result.nodes.len(){return Err(malformed());}
                result.nodes[result.len]=n as u8;result.len+=1;
            }
        }
    }
    Ok(result)
}
