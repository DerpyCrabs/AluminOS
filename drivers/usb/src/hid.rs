//! HID 1.11 reports. Keyboard boot protocol, descriptor-driven pointer reports.
use aluminos_input::{Axis,Button,Event,InputSink,Key,KeyState};
use crate::{Error,Result};
#[derive(Default)]
pub struct Keyboard {held:[u8;8]}
impl Keyboard {
    pub fn report(&mut self,bytes:&[u8],sink:&mut dyn InputSink)->Result<()> {
        if bytes.len()!=8 || bytes[1]!=0 {return Err(Error::Descriptor);}
        // Rollover reports cannot identify released keys. Retain the previous
        // state until the keyboard supplies a valid complete report.
        if bytes[2..].iter().any(|v|matches!(v,1..=3)) {return Ok(());}
        let mut events=[Event::Resynchronize;32];let mut count=0;
        for bit in 0..8 {
            if (self.held[0]^bytes[0])&(1<<bit)!=0 {
                events[count]=Event::Key{key:key(0xe0+bit).unwrap(),state:if bytes[0]&(1<<bit)!=0 {KeyState::Pressed}else{KeyState::Released}};count+=1;
            }
        }
        for (old,new,state) in [(&self.held[2..],&bytes[2..],KeyState::Released),(&bytes[2..],&self.held[2..],KeyState::Pressed)] {
            for (i,&usage) in old.iter().enumerate() {
                if usage!=0 && !new.contains(&usage) && !old[..i].contains(&usage) {
                    if let Some(key)=key(usage) {events[count]=Event::Key{key,state};count+=1;}
                }
            }
        }
        self.held.copy_from_slice(bytes);
        if count!=0 {sink.batch(&events[..count]);}
        Ok(())
    }
    pub fn disconnect(&mut self,sink:&mut dyn InputSink) {let _=self.report(&[0;8],sink);}
}
fn key(usage:u8)->Option<Key> {
    Some(match usage {
        4..=29=>Key::Us((b'a'+usage-4) as char),
        30..=39=>Key::Us(b"1234567890"[(usage-30) as usize] as char),
        40=>Key::Enter,41=>Key::Escape,42=>Key::Backspace,43=>Key::Tab,44=>Key::Us(' '),
        45..=49=>Key::Us(b"-=[]\\"[(usage-45) as usize] as char),
        51..=56=>Key::Us(b";'`,./"[(usage-51) as usize] as char),
        57=>Key::CapsLock,58..=69=>Key::Function(usage-57),71=>Key::ScrollLock,
        73=>Key::Insert,74=>Key::Home,75=>Key::PageUp,76=>Key::Delete,77=>Key::End,78=>Key::PageDown,
        79=>Key::Right,80=>Key::Left,81=>Key::Down,82=>Key::Up,83=>Key::NumLock,
        0xe0=>Key::LeftControl,0xe1=>Key::LeftShift,0xe2=>Key::LeftAlt,0xe3=>Key::LeftMeta,
        0xe4=>Key::RightControl,0xe5=>Key::RightShift,0xe6=>Key::RightAlt,0xe7=>Key::RightMeta,
        _=>return None,
    })
}
#[derive(Clone,Copy,Default,Debug)]
struct Field {offset:u16,size:u8,page:u16,usage:u16,relative:bool,min:i32,max:i32}
#[derive(Clone,Copy,Default)]
struct Globals {page:u16,min:i32,max:i32,size:u8,count:u16}
#[derive(Debug)]
pub struct Pointer {fields:[Field;16],count:usize,bits:u16,id:Option<u8>,buttons:u8}
impl Pointer {
    pub fn parse(descriptor:&[u8])->Result<Self> {
        let mut g=Globals::default();let mut stack=[Globals::default();4];let mut depth=0;
        let mut usages=[0u16;32];let mut usages_count=0;let mut usage_min=None;let mut usage_max=None;
        let mut p=Self{fields:[Field::default();16],count:0,bits:0,id:None,buttons:0};
        let mut at=0;let mut collection=0usize;
        while at<descriptor.len() {
            let prefix=descriptor[at];at+=1;
            if prefix==0xfe {return Err(Error::Unsupported);}
            let size=match prefix&3 {3=>4,v=>v as usize};
            if at+size>descriptor.len() {return Err(Error::Descriptor);}
            let mut raw=[0;4];raw[..size].copy_from_slice(&descriptor[at..at+size]);at+=size;
            let unsigned=u32::from_le_bytes(raw);
            let signed=if size==0 {0}else{((unsigned<<(32-size*8)) as i32)>>(32-size*8)};
            let kind=(prefix>>2)&3;let tag=prefix>>4;
            match (kind,tag) {
                (1,0)=>{g.page=u16::try_from(unsigned).map_err(|_|Error::Unsupported)?;},
                (1,1)=>g.min=signed,
                (1,2)=>g.max=if g.min<0 {signed}else{i32::try_from(unsigned).map_err(|_|Error::Unsupported)?},
                (1,7)=>{if unsigned>32 {return Err(Error::Unsupported);}g.size=unsigned as u8;},
                (1,8)=>{
                    if unsigned==0 || unsigned>255 || p.id.is_some() || p.bits!=0 {return Err(Error::Unsupported);}
                    p.id=Some(unsigned as u8);p.bits=8;
                },
                (1,9)=>{g.count=u16::try_from(unsigned).map_err(|_|Error::Unsupported)?;},
                (1,10)=>{if depth==stack.len(){return Err(Error::Unsupported);}stack[depth]=g;depth+=1;},
                (1,11)=>{if depth==0{return Err(Error::Descriptor);}depth-=1;g=stack[depth];},
                (2,0)=>{if usages_count==usages.len() || unsigned>65535 {return Err(Error::Unsupported);}usages[usages_count]=unsigned as u16;usages_count+=1;},
                (2,1)=>usage_min=Some(u16::try_from(unsigned).map_err(|_|Error::Unsupported)?),
                (2,2)=>usage_max=Some(u16::try_from(unsigned).map_err(|_|Error::Unsupported)?),
                (0,8)=>{
                    if g.size==0 || g.count==0 {return Err(Error::Descriptor);}
                    let end=u32::from(p.bits)+u32::from(g.size)*u32::from(g.count);
                    if end>512 {return Err(Error::Unsupported);}
                    if unsigned&1==0 {
                        if unsigned&2==0 {return Err(Error::Unsupported);}
                        for index in 0..g.count {
                            let usage=if (index as usize)<usages_count {usages[index as usize]}
                                else if let (Some(min),Some(max))=(usage_min,usage_max) {
                                    let value=min.checked_add(index).ok_or(Error::Descriptor)?;
                                    if value>max {return Err(Error::Descriptor);}value
                                } else {return Err(Error::Descriptor);};
                            if (g.page==1 && matches!(usage,0x30|0x31|0x38)) || (g.page==9 && (1..=5).contains(&usage)) {
                                if p.count==p.fields.len() || g.max<g.min {return Err(Error::Unsupported);}
                                p.fields[p.count]=Field{offset:p.bits+index*u16::from(g.size),size:g.size,page:g.page,usage,relative:unsigned&4!=0,min:g.min,max:g.max};p.count+=1;
                            }
                        }
                    }
                    p.bits=end as u16;
                },
                (0,10)=>collection+=1,
                (0,12)=>{collection=collection.checked_sub(1).ok_or(Error::Descriptor)?;},
                _=>{}
            }
            if kind==0 {usages_count=0;usage_min=None;usage_max=None;}
        }
        if depth!=0 || collection!=0 || ![0x30,0x31].iter().all(|u|p.fields[..p.count].iter().any(|f|f.page==1 && f.usage==*u)) {return Err(Error::Descriptor);}
        Ok(p)
    }
    pub fn absolute(&self)->bool {self.fields[..self.count].iter().any(|f|f.page==1 && f.usage==0x30 && !f.relative)}
    pub fn report(&mut self,bytes:&[u8],sink:&mut dyn InputSink)->Result<()> {
        if bytes.len()<usize::from(self.bits).div_ceil(8) {return Err(Error::Descriptor);}
        if self.id.is_some_and(|id|bytes[0]!=id) {return Ok(());}
        let mut events=[Event::Resynchronize;16];let mut count=0;
        // A report describes one pointer position and its button state. Move
        // first so a press/release targets that position, including the final
        // motion of a drag; descriptor field order is not event order.
        let fields=&self.fields[..self.count];
        for f in fields.iter().filter(|f|f.page!=9).chain(fields.iter().filter(|f|f.page==9)) {
            let mut raw=0u32;
            for bit in 0..f.size {
                let offset=usize::from(f.offset)+usize::from(bit);
                raw|=u32::from((bytes[offset/8]>>(offset%8))&1)<<bit;
            }
            let value=if f.min<0 {((raw<<(32-f.size)) as i32)>>(32-f.size)}else{i32::try_from(raw).map_err(|_|Error::Descriptor)?};
            let event=if f.page==9 {
                let mask=1<<(f.usage-1);let pressed=value!=0;
                let changed=(self.buttons&mask!=0)!=pressed;
                if pressed {self.buttons|=mask;}else{self.buttons&=!mask;}
                changed.then_some(Event::Button{button:button(f.usage),pressed})
            } else if f.usage==0x38 {(value!=0).then_some(Event::Scroll{axis:Axis::Y,steps:value.saturating_neg()})}
            else {
                let axis=if f.usage==0x30{Axis::X}else{Axis::Y};
                if f.relative {(value!=0).then_some(Event::Relative{axis,delta:value})}
                else {
                    if f.max<=f.min {return Err(Error::Descriptor);}
                    let value=i64::from(value.clamp(f.min,f.max))-i64::from(f.min);
                    Some(Event::Absolute{axis,position:(value*65535/(i64::from(f.max)-i64::from(f.min))) as u16})
                }
            };
            if let Some(e)=event {events[count]=e;count+=1;}
        }
        if count!=0 {sink.batch(&events[..count]);}Ok(())
    }
    pub fn disconnect(&mut self,sink:&mut dyn InputSink) {
        let mut events=[Event::Resynchronize;5];let mut count=0;
        for usage in 1..=5 {if self.buttons&(1<<(usage-1))!=0 {events[count]=Event::Button{button:button(usage),pressed:false};count+=1;}}
        self.buttons=0;if count!=0 {sink.batch(&events[..count]);}
    }
}
fn button(usage:u16)->Button {match usage {1=>Button::Primary,2=>Button::Secondary,3=>Button::Middle,4=>Button::Back,_=>Button::Forward}}
